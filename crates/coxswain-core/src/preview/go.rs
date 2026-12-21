//! The Go preview (#1351, `docs/previews/go.md`): an SGF file as blocks. Its games are a `table`
//! by range, listed on a thread of its own as the file is read (`go::File`). A game opened is a
//! `grid` on points (the board), a `timeline` of its moves, a `note` with the players, the move
//! shown, who is to play, the stones taken and the comment, and `choice`s for the moves that go
//! on from here and for the other variations of this move. The game is bragd's
//! `bragd_boards::Game`, which holds the rules: every empty point can be picked, and the pick
//! plays a stone there when it is legal (not on a stone, not without liberties, not retaking a
//! ko), as a new variation. Nothing is written: a stone played is not saved.
//!
//! The board's arrows step as the old Go views did (`GridKeys::Step`): Left and Right, Up and
//! Down to another variation, Home and End; PgUp and PgDn give the previous or next game, Esc
//! goes back to the table. **Place stones** (Space, or Enter on the board) gives the board a
//! point cursor until Esc (**Done**).

use std::ops::Range;
use std::path::{Path, PathBuf};

use bragd_boards::{Event as BoardEvent, Game};

use super::{
    Arena, Block, Button, Cell, Count, Error, Event, Files, GridKeys, GridOn, Kind, Marks, Next, Offer, Preview, Role,
    Source, Span, Step, Target, Text, Tint, Want, MAX_ROWS,
};
use crate::go::{self, Info};

/// Block ids, fixed for the session.
const ROOT: u32 = 0;
const TABLE: u32 = 1;
const BOARD: u32 = 2;
const SIDE: u32 = 3;
const HEADING: u32 = 4;
const MOVES: u32 = 5;
const BRANCHES: u32 = 6;
const VARIATIONS: u32 = 7;
const COMMENT: u32 = 8;
const BUTTONS: u32 = 9;
const TABLE_BUTTONS: u32 = 10;

/// The most moves a choice lists (`Variations:`, `Variation k of n`).
const MAX_BRANCHES: usize = 52;

/// The game shown.
struct Shown {
    /// Its index in the file, from 0.
    index: usize,
    game: Game,
}

/// What to open once the list has come far enough.
enum Waiting {
    /// Game `n` at step `s` (a state), once listed.
    At(usize, u32),
    /// The game a Find hit is in, found: opened once listed, unless the user opened one
    /// meanwhile; only **Stop** drops it.
    Found(usize),
    /// A file of one game, on its board, once the list is done.
    One,
    /// The game of a Find hit's snippet, looked for on a thread of its own (it may read far
    /// into the file); Esc (**Stop**) stops it.
    Hit(std::sync::mpsc::Receiver<Option<u32>>, std::sync::Arc<std::sync::atomic::AtomicBool>),
}

/// An SGF file open in a preview.
pub struct Go {
    path: PathBuf,
    /// The file's games; none when it could not be opened (a locked archive), with why.
    file: Option<go::File>,
    error: Option<String>,
    shown: Option<Shown>,
    /// The table row the cursor was on, for going back to it.
    cursor: u64,
    /// The games listed at the last view, and whether listing was done then.
    listed: (u64, bool),
    waiting: Option<Waiting>,
    /// The board has a point cursor (**Place stones**) instead of stepping.
    placing: bool,
    /// The board's and the timeline's revisions: new when the keys or the line change.
    board_rev: u32,
    line_rev: u32,
    line: Vec<u32>,
    /// A line for the status bar until the next input.
    said: Option<String>,
    /// The game is longer than Coxswain reads: said with the game's place.
    capped: bool,
    fetched: Fetched,
    rows: Vec<Info>,
    texts: Texts,
}

enum Fetched {
    None,
    Rows,
    Labels(Range<u64>),
}

/// The texts of the view, in the user's language, made once so views borrow them.
struct Texts {
    columns: [String; 12],
    start: String,
    back: String,
    prev: String,
    next: String,
    place: String,
    done: String,
    stop: String,
    branches: String,
}

impl Texts {
    fn new() -> Texts {
        let t = |k: &str| crate::t!(k);
        Texts {
            columns: [
                "#".into(),
                t("chess.col_black"),
                t("go.col_rank"),
                t("chess.col_white"),
                t("go.col_rank"),
                t("chess.col_result"),
                t("chess.col_event"),
                t("chess.col_date"),
                t("go.col_size"),
                t("go.col_komi"),
                t("go.col_handicap"),
                t("chess.col_moves"),
            ],
            start: t("go.start"),
            back: t("chess.back"),
            prev: t("chess.prev_game"),
            next: t("chess.next_game"),
            place: t("go.place"),
            done: t("go.place_done"),
            stop: t("go.stop"),
            branches: crate::t!("go.branches", "list" => ""),
        }
    }
}

impl std::fmt::Debug for Go {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Go").field("path", &self.path).finish_non_exhaustive()
    }
}

/// Stops a Find hit's looking when the session goes.
impl Drop for Go {
    fn drop(&mut self) {
        if let Some(Waiting::Hit(_, stop)) = &self.waiting {
            stop.store(true, std::sync::atomic::Ordering::Relaxed);
        }
    }
}

impl Go {
    /// Whether this preview reads the file at `path`: an SGF file.
    pub fn reads(path: &Path) -> bool {
        go::is_sgf(path)
    }

    /// The work done for the game shown, for tests.
    pub fn work(&self) -> bragd_boards::Work {
        self.shown.as_ref().map(|s| s.game.work()).unwrap_or_default()
    }

    fn progress(&self) -> Option<crate::chess::Progress> {
        self.file.as_ref().map(|f| go::progress(&f.games))
    }

    fn count(&self) -> Count {
        match self.progress() {
            Some(p) if !p.done => Count::AtLeast(p.games as u64),
            Some(p) => Count::Exact(p.games as u64),
            None => Count::Exact(0),
        }
    }

    fn open_game(&mut self, index: usize) -> Result<(), Error> {
        let Some(f) = &self.file else { return Ok(()) };
        let (bytes, longer) = f.bytes(index).map_err(|e| Error::Failed(e.to_string()))?;
        let game = Game::open(crate::chess::Format::Sgf, &bytes);
        self.capped = longer || game.go_tree().is_some_and(|g| g.capped);
        self.shown = Some(Shown { index, game });
        self.cursor = index as u64;
        self.placing = false;
        self.board_rev = self.board_rev.wrapping_add(1);
        // Another game's labels, even when its line has the same node numbers.
        self.line_rev = self.line_rev.wrapping_add(1);
        self.follow_line();
        Ok(())
    }

    /// The timeline's labels change with the line.
    fn follow_line(&mut self) {
        let Some(s) = &self.shown else { return };
        let line = &s.game.view().line;
        if *line != self.line {
            self.line.clone_from(line);
            self.line_rev = self.line_rev.wrapping_add(1);
        }
    }

    fn board(&mut self, e: BoardEvent) -> Next {
        let Some(s) = &mut self.shown else { return Next::Same };
        if !s.game.apply(e) {
            return Next::Same;
        }
        self.follow_line();
        Next::View
    }

    /// The node shown (0: before the first move).
    fn node(s: &Shown) -> u32 {
        let v = s.game.view();
        v.step.checked_sub(1).and_then(|i| v.line.get(i as usize).copied()).unwrap_or(0)
    }

    /// The other variations of the move shown: its parent's children, itself among them.
    fn siblings(s: &Shown) -> Vec<u32> {
        let Some(g) = s.game.go_tree() else { return vec![] };
        let n = Self::node(s);
        if n == 0 { vec![] } else { g.siblings(n) }
    }

    /// To the `i`th variation of the move shown: back one move, then that branch.
    fn variation(&mut self, i: usize) -> Next {
        let Some(s) = &mut self.shown else { return Next::Same };
        let sibs = Self::siblings(s);
        if sibs.len() < 2 || i >= sibs.len() || sibs[i] == Self::node(s) {
            return Next::Same;
        }
        let step = s.game.view().step;
        s.game.apply(BoardEvent::Go(step - 1));
        s.game.apply(BoardEvent::Branch(i as u32));
        self.follow_line();
        Next::View
    }

    /// Opens what [`Waiting`] waits for once the list has it; true when it opened a game.
    fn settle(&mut self) -> Result<bool, Error> {
        if let Some(Waiting::Hit(rx, _)) = &self.waiting {
            match rx.try_recv() {
                // Not over a game the user opened meanwhile.
                Ok(Some(_)) if self.shown.is_some() => self.waiting = None,
                Ok(Some(n)) => self.waiting = Some(Waiting::Found(n as usize)),
                Ok(None) | Err(std::sync::mpsc::TryRecvError::Disconnected) => self.waiting = None,
                Err(std::sync::mpsc::TryRecvError::Empty) => return Ok(false),
            }
        }
        let (Some(w), Some(p)) = (&self.waiting, self.progress()) else { return Ok(false) };
        let open = match *w {
            Waiting::Found(_) if self.shown.is_some() => {
                self.waiting = None;
                None
            }
            Waiting::At(n, step) if n < p.games => Some((n, step)),
            Waiting::Found(n) if n < p.games => Some((n, 0)),
            Waiting::One if p.done && p.games == 1 => Some((0, 0)),
            _ if p.done => {
                self.waiting = None;
                None
            }
            _ => None,
        };
        let Some((n, step)) = open else { return Ok(false) };
        self.waiting = None;
        self.open_game(n)?;
        self.board(BoardEvent::Go(step));
        Ok(true)
    }

    fn table_view<'s>(&'s self, out: &mut Arena<'s>) {
        let root = out.block(ROOT, 0, Block::Split { across: false, children: 0..0, shares: 0..0 });
        let columns = out.texts(self.texts.columns.iter().map(String::as_str));
        let table = out.block(TABLE, 0, Block::Table { columns, rows: self.count(), sorted: None, query: None });
        let finding = matches!(self.waiting, Some(Waiting::Hit(..) | Waiting::Found(_)));
        let k = out.children.len() as u32;
        let sh = out.shares.len() as u32;
        if finding {
            let start = out.buttons.len() as u32;
            out.buttons.push(Button { id: "stop".into(), label: self.texts.stop.as_str().into(), key: "esc".into(), enabled: true, ..Button::default() });
            let buttons = out.block(TABLE_BUTTONS, 0, Block::Buttons { buttons: start..out.buttons.len() as u32 });
            out.children.extend([buttons, table]);
            out.shares.extend([8, 92]);
        } else {
            out.children.push(table);
            out.shares.push(100);
        }
        let n = out.children.len() as u32 - k;
        out.blocks[root as usize].block = Block::Split { across: false, children: k..k + n, shares: sh..sh + n };
        out.head.title = Text::Borrowed(self.path.file_name().and_then(|n| n.to_str()).unwrap_or_default());
        out.head.busy = !matches!(self.count(), Count::Exact(_)) || self.waiting.is_some();
        out.head.focus = Some((table, Target::Row(self.cursor)));
        // How many, how far the reading has come, where it stopped; the hit looked for.
        let mut text = match self.progress() {
            Some(p) => {
                let mut t = crate::t!("chess.games", "shown" => p.games, "total" => p.games);
                if !p.done {
                    t = format!("{t} · {}", crate::t!("chess.reading", "percent" => p.read * 100 / p.size.max(1)));
                }
                if p.capped {
                    t = format!("{t} · {}", crate::t!("chess.capped", "n" => p.games));
                }
                if let Some(e) = &p.error {
                    t = format!("{t} · {e}");
                } else if p.done && p.games == 0 {
                    t = crate::t!("go.no_games");
                }
                t
            }
            None => self.error.clone().unwrap_or_default(),
        };
        if finding {
            text = format!("{} · {text}", crate::t!("go.finding"));
        }
        out.head.status = match &self.said {
            Some(said) => out.make(format_args!("{said} · {text}")),
            None => out.make(format_args!("{text}")),
        };
    }

    fn game_view<'s>(&'s self, s: &'s Shown, out: &mut Arena<'s>) {
        let v = s.game.view();
        let Some(g) = s.game.go_tree() else { return };
        let root = out.block(ROOT, 0, Block::Split { across: true, children: 0..0, shares: 0..0 });
        let node = Self::node(s);
        let p = g.position(node);
        // The board: stones, the star points, the last stone, and the moves that go on from
        // here marked A, B, … on their points.
        let cells = out.cells.len() as u32;
        let stars = go::stars(p.width, p.height);
        let branches = g.branches(node);
        // Each point's letter, the first move that goes there: one pass over the moves.
        let w = p.width.max(1) as usize;
        let mut letters = vec![None; v.cells.len()];
        for (k, &b) in branches.iter().enumerate() {
            if let Some((x, y)) = g.nodes[b as usize].mv.and_then(|m| m.at)
                && let Some(slot) = letters.get_mut(y as usize * w + x as usize)
            {
                slot.get_or_insert(k);
            }
        }
        for (i, c) in v.cells.iter().enumerate() {
            let (x, y) = ((i % w) as u8, (i / w) as u8);
            let letter = letters[i];
            let symbol = match (c.piece, letter) {
                (Some(piece), _) => Text::Borrowed(piece),
                (None, Some(k)) => out.make(format_args!("text:{}", (b'A' + (k % 26) as u8) as char)),
                (None, None) if stars.contains(&(x, y)) => Text::Borrowed("go:+"),
                (None, None) => Text::Borrowed(""),
            };
            let tint = if letter.is_some() && c.piece.is_none() { Tint::Red } else { Tint::None };
            out.cells.push(Cell { symbol, marks: marks(c.marks), tint });
        }
        let column_labels = out.texts(v.files.iter().copied());
        let row_labels = out.texts(v.ranks.iter().copied());
        let keys = if self.placing { GridKeys::Cursor } else { GridKeys::Step };
        let board = out.block(
            BOARD,
            self.board_rev,
            Block::Grid { on: GridOn::Points, keys, columns: v.columns as u32, rows: v.rows as u32, cells: cells..out.cells.len() as u32, column_labels, row_labels, arrows: 0..0 },
        );
        let side = out.block(SIDE, 0, Block::Split { across: false, children: 0..0, shares: 0..0 });
        let mut kids = vec![];
        let mut shares = vec![];
        // The heading: the players, the game's facts, the move shown, who plays, the captures.
        let first = out.lines.len() as u32;
        for (line, role) in heading(g, &p, node, &self.texts.start) {
            let text = out.make(format_args!("{line}"));
            out.line([Span { text, role, ..Span::default() }]);
        }
        kids.push(out.block(HEADING, self.line_rev.wrapping_add(self.board_rev).wrapping_add(v.step), Block::Note { lines: first..out.lines.len() as u32 }));
        shares.push(30);
        kids.push(out.block(MOVES, self.line_rev, Block::Timeline { steps: Count::Exact(v.line.len() as u64 + 1), current: v.step as u64 }));
        shares.push(25);
        // The moves that go on from here, A, B, …
        if branches.len() > 1 {
            let id = out.text("branch");
            let label = out.text(self.texts.branches.trim_end());
            let start = out.texts.len() as u32;
            // shortcut: the first MAX_BRANCHES moves only, as a choice can list; a file with more on one move is hostile.
            for (k, &b) in branches.iter().enumerate().take(MAX_BRANCHES) {
                let t = out.make(format_args!("{} {}", (b'A' + (k % 26) as u8) as char, go::move_text(g, b)));
                out.texts.push(t);
            }
            kids.push(out.block(BRANCHES, 0, Block::Choice { id, label, options: start..out.texts.len() as u32, chosen: 0 }));
            shares.push(10);
        }
        // The other variations of this move: "Variation 2 of 3", Up and Down on the board.
        let sibs = Self::siblings(s);
        if sibs.len() > 1 {
            let k = sibs.iter().position(|&x| x == node).unwrap_or(0);
            let id = out.text("variation");
            let label = out.make(format_args!("{}", crate::t!("go.variation_of", "n" => k + 1, "total" => sibs.len())));
            let label = out.text(label);
            let start = out.texts.len() as u32;
            for &b in sibs.iter().take(MAX_BRANCHES) {
                let t = out.make(format_args!("{}", go::move_text(g, b)));
                out.texts.push(t);
            }
            kids.push(out.block(VARIATIONS, 0, Block::Choice { id, label, options: start..out.texts.len() as u32, chosen: k as u32 }));
            shares.push(10);
        }
        // The node's name and its comment.
        let n = &g.nodes[node as usize];
        if !n.name.is_empty() || !n.comment.is_empty() {
            let first = out.lines.len() as u32;
            if !n.name.is_empty() {
                out.line([Span { text: Text::Borrowed(n.name.as_str()), role: Role::Strong, ..Span::default() }]);
            }
            for l in n.comment.lines() {
                out.line([Span { text: Text::Borrowed(l), role: Role::Emphasis, ..Span::default() }]);
            }
            kids.push(out.block(COMMENT, 0, Block::Note { lines: first..out.lines.len() as u32 }));
            shares.push(20);
        }
        let start = out.buttons.len() as u32;
        let total = self.count().get();
        let mut button = |id: &'static str, label: &'s str, key: &'static str, enabled: bool| {
            out.buttons.push(Button { id: id.into(), label: label.into(), key: key.into(), enabled, ..Button::default() });
        };
        if self.placing {
            button("done", &self.texts.done, "esc", true);
        } else {
            button("place", &self.texts.place, "space", true);
            // A file of one game has no table to go back to: Esc closes it, as before.
            if total > 1 {
                button("back", &self.texts.back, "esc", true);
            }
        }
        if total > 1 {
            button("prev", &self.texts.prev, "pageup", s.index > 0);
            button("next", &self.texts.next, "pagedown", (s.index as u64) + 1 < total);
        }
        kids.push(out.block(BUTTONS, 0, Block::Buttons { buttons: start..out.buttons.len() as u32 }));
        shares.push(10);
        // Shares of 100, as a split's are: each its weight's part, the last what is left.
        let sum: u32 = shares.iter().map(|&x| x as u32).sum();
        let mut used = 0u32;
        let n = shares.len();
        for (i, x) in shares.iter_mut().enumerate() {
            let share = if i + 1 == n { 100 - used } else { (*x as u32 * 100 / sum).max(1) };
            *x = share as u8;
            used += share;
        }
        let k = out.children.len() as u32;
        out.children.extend(&kids);
        let sh = out.shares.len() as u32;
        out.shares.extend(&shares);
        out.blocks[side as usize].block = Block::Split { across: false, children: k..k + kids.len() as u32, shares: sh..sh + shares.len() as u32 };
        let k = out.children.len() as u32;
        out.children.extend([board, side]);
        let sh = out.shares.len() as u32;
        out.shares.extend([60, 40]);
        out.blocks[root as usize].block = Block::Split { across: true, children: k..k + 2, shares: sh..sh + 2 };
        out.head.title = Text::Borrowed(self.path.file_name().and_then(|n| n.to_str()).unwrap_or_default());
        let mid = ((v.columns / 2) as u32, (v.rows / 2) as u32);
        out.head.focus = Some((board, Target::Cell(mid.0, mid.1)));
        out.head.busy = !matches!(self.count(), Count::Exact(_));
        let mut status = crate::t!("chess.game_of", "n" => s.index + 1, "total" => total);
        if self.capped {
            status = format!("{} · {status}", crate::t!("go.capped", "n" => g.nodes.len()));
        }
        if self.placing {
            status = format!("{} · {status}", crate::t!("go.placing"));
        }
        out.head.status = match &self.said {
            Some(said) => out.make(format_args!("{said} · {status}")),
            None => out.make(format_args!("{status}")),
        };
        out.state.extend_from_slice(format!("{} {}", s.index, v.step).as_bytes());
    }
}

/// The game's heading as the old views showed it: the players and the result; the name, event,
/// round, place and date; the board, komi, handicap and rules; the move shown and how far
/// along the line it is; who plays next; the stones taken.
fn heading(g: &go::Game, p: &go::Position, node: u32, start: &str) -> Vec<(String, Role)> {
    let i = &g.info;
    let mut out = vec![];
    let players = if i.black.is_empty() && i.white.is_empty() { String::new() } else { i.players() };
    let top = format!("{players}  {}", i.result).trim().to_string();
    if !top.is_empty() {
        out.push((top, Role::Strong));
    }
    let about = [&i.name, &i.event, &i.round, &i.place, &i.date].into_iter().filter(|s| !s.is_empty()).map(String::as_str).collect::<Vec<_>>().join(" · ");
    if !about.is_empty() {
        out.push((about, Role::Dim));
    }
    let mut facts = vec![format!("{} {}", crate::t!("go.col_size"), i.size())];
    if !i.komi.is_empty() {
        facts.push(format!("{} {}", crate::t!("go.col_komi"), i.komi));
    }
    if !i.handicap.is_empty() && i.handicap != "0" {
        facts.push(format!("{} {}", crate::t!("go.col_handicap"), i.handicap));
    }
    if !i.rules.is_empty() {
        facts.push(i.rules.clone());
    }
    out.push((facts.join(" · "), Role::Dim));
    let total = g.nodes[g.end_of_line(node) as usize].number;
    let mv = go::move_text(g, node);
    let now = if mv.is_empty() { start.to_string() } else { format!("{mv}  ({})", crate::t!("go.move_of", "n" => p.number, "total" => total)) };
    out.push((now, Role::Heading));
    out.push((crate::t!(if p.black_next { "chess.black_to_move" } else { "chess.white_to_move" }), Role::Dim));
    out.push((crate::t!("go.captures", "black" => p.captures[0], "white" => p.captures[1]), Role::Plain));
    out
}

/// bragd's marks as the contract's.
fn marks(m: bragd_boards::Marks) -> Marks {
    use bragd_boards::Marks as B;
    let mut out = Marks::NONE;
    // Not bragd's PICKABLE: every empty point is one, and both apps draw a pickable cell.
    for (b, c) in [(B::LAST, Marks::LAST)] {
        if m.has(b) {
            out |= c;
        }
    }
    out
}

impl Preview for Go {
    fn open(files: Files, _kind: &str, offer: &Offer, state: Option<&[u8]>) -> Result<(Self, Kind), Error> {
        let path = match files.source(0) {
            Some(Source::Path(p)) => p,
            _ => return Err(Error::Failed("no file".into())),
        };
        // A locked archive is said, and asked about (`locked`); anything else fails the open.
        let (file, error) = match go::File::open(&path) {
            Ok(f) => (Some(f), None),
            Err(e) if e.to_string().contains(crate::archive::LOCKED) => (None, Some(e.to_string())),
            Err(e) => return Err(Error::Failed(e.to_string())),
        };
        let mut g = Go {
            path,
            file,
            error,
            shown: None,
            cursor: 0,
            listed: (0, false),
            waiting: None,
            placing: false,
            board_rev: 0,
            line_rev: 0,
            line: vec![],
            said: None,
            capped: false,
            fetched: Fetched::None,
            rows: vec![],
            texts: Texts::new(),
        };
        // A state: the game and the step it was at; or `hit:` and a Find hit's snippet.
        let state = state.and_then(|s| std::str::from_utf8(s).ok());
        let at = state.and_then(|s| {
            let (n, step) = s.split_once(' ')?;
            Some((n.parse::<usize>().ok()?, step.parse::<u32>().ok()?))
        });
        // Nothing to wait for without a file (a locked archive's): the view is not busy.
        g.waiting = g.file.is_some().then(|| match (at, state.and_then(|s| s.strip_prefix("hit:"))) {
            (Some((n, step)), _) => Waiting::At(n, step),
            (None, Some(snippet)) => {
                let (tx, rx) = std::sync::mpsc::channel();
                let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
                let (path, snippet, st) = (g.path.clone(), snippet.to_string(), stop.clone());
                std::thread::spawn(move || {
                    let _ = tx.send(go::game_of_hit(&path, &snippet, &st));
                });
                Waiting::Hit(rx, stop)
            }
            (None, None) => Waiting::One,
        });
        g.settle()?;
        let c = g.count();
        g.listed = (c.get(), matches!(c, Count::Exact(_)));
        Ok((g, offer.choose(&[Kind::Blocks]).unwrap_or(Kind::Blocks)))
    }

    fn open_text(_files: Files, _kind: &str) -> Result<Self, Error> {
        // Search keeps its own reader (`go::search_text`).
        Err(Error::Failed("Go games are read for search by their own reader".into()))
    }

    fn event(&mut self, event: Event<'_>) -> Result<Next, Error> {
        if event.is_input() {
            self.said = None;
            // The user's first input wins over a game waited for; a hit looked for is stopped
            // only by Stop.
            if matches!(self.waiting, Some(Waiting::At(..) | Waiting::One)) {
                self.waiting = None;
            }
        }
        Ok(match event {
            Event::Pick(TABLE, Target::Row(r)) => {
                if r >= self.count().get() {
                    return Ok(Next::Same);
                }
                self.open_game(r as usize)?;
                Next::View
            }
            // Enter on the stepping board starts placing.
            Event::Pick(BOARD, Target::Item(_)) if !self.placing => {
                self.placing = true;
                self.board_rev = self.board_rev.wrapping_add(1);
                Next::View
            }
            Event::Pick(BOARD, Target::Cell(c, r)) => {
                let (columns, rows) = self.shown.as_ref().map_or((0, 0), |s| (s.game.view().columns as u32, s.game.view().rows as u32));
                if c >= columns || r >= rows {
                    return Ok(Next::Same);
                }
                match self.board(BoardEvent::Pick(r * columns + c)) {
                    Next::Same => {
                        self.said = Some(crate::t!("go.illegal"));
                        Next::View
                    }
                    n => n,
                }
            }
            Event::Pick(MOVES, Target::Item(step)) => self.board(BoardEvent::Go(step.min(u32::MAX as u64) as u32)),
            Event::Step(MOVES | BOARD, step) => match step {
                Step::By(n) => self.board(BoardEvent::Step(n.clamp(i32::MIN as i64, i32::MAX as i64) as i32)),
                Step::First => self.board(BoardEvent::First),
                Step::Last => self.board(BoardEvent::Last),
                Step::Aside(n) => {
                    let Some(s) = &self.shown else { return Ok(Next::Same) };
                    let sibs = Self::siblings(s);
                    let k = sibs.iter().position(|&x| x == Self::node(s)).unwrap_or(0) as i64;
                    self.variation(k.saturating_add(n).clamp(0, sibs.len().saturating_sub(1) as i64) as usize)
                }
            },
            Event::Choose("branch", i) => self.board(BoardEvent::Branch(i)),
            Event::Choose("variation", i) => self.variation(i as usize),
            Event::Press("place", _) if self.shown.is_some() => {
                self.placing = true;
                self.board_rev = self.board_rev.wrapping_add(1);
                Next::View
            }
            Event::Press("done", _) => {
                self.placing = false;
                self.board_rev = self.board_rev.wrapping_add(1);
                Next::View
            }
            Event::Press("back", _) if self.shown.is_some() => {
                self.shown = None;
                self.placing = false;
                Next::View
            }
            Event::Press("stop", _) => {
                if let Some(Waiting::Hit(_, stop)) = self.waiting.take() {
                    stop.store(true, std::sync::atomic::Ordering::Relaxed);
                }
                Next::View
            }
            Event::Press(which @ ("prev" | "next"), _) => {
                let Some(at) = self.shown.as_ref().map(|s| s.index) else { return Ok(Next::Same) };
                let to = if which == "next" { at + 1 } else { at.wrapping_sub(1) };
                if (to as u64) >= self.count().get() {
                    return Ok(Next::Same);
                }
                self.open_game(to)?;
                Next::View
            }
            Event::Tick => {
                // A wait that ended with nothing (a hit's game not found) takes "Looking…" and
                // Stop away: a new view.
                let waited = self.waiting.is_some();
                let opened = self.settle()? || waited != self.waiting.is_some();
                let c = self.count();
                let now = (c.get(), matches!(c, Count::Exact(_)));
                if now == self.listed && !opened {
                    return Ok(Next::Same);
                }
                self.listed = now;
                Next::View
            }
            _ => Next::Same,
        })
    }

    fn view<'s>(&'s self, out: &mut Arena<'s>) {
        match &self.shown {
            Some(s) => self.game_view(s, out),
            None => self.table_view(out),
        }
    }

    fn fetch(&mut self, block: u32, revision: u32, want: Want) -> Result<(), Error> {
        self.fetched = Fetched::None;
        match (block, want) {
            (TABLE, Want::Rows(r)) => {
                let end = r.end.min(r.start.saturating_add(MAX_ROWS)).min(self.count().get());
                let from = r.start.min(end);
                self.rows = self.file.as_ref().map_or_else(Vec::new, |f| f.games.games(from as usize, (end - from) as usize));
                self.fetched = Fetched::Rows;
            }
            (MOVES, Want::Lines(r)) => {
                if revision != self.line_rev {
                    return Err(Error::Stale);
                }
                let steps = self.line.len() as u64 + 1;
                let end = r.end.min(r.start.saturating_add(super::MAX_LINES)).min(steps);
                self.fetched = Fetched::Labels(r.start.min(end)..end);
            }
            _ => return Err(Error::Stale),
        }
        Ok(())
    }

    fn chunk<'s>(&'s self, out: &mut Arena<'s>) {
        match &self.fetched {
            Fetched::None => {}
            Fetched::Rows => {
                out.got = super::Got::Rows;
                for g in &self.rows {
                    let first = out.lines.len() as u32;
                    let n = out.make(format_args!("{}", g.n));
                    let event = out.make(format_args!("{}", [g.event.as_str(), g.name.as_str()].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ")));
                    let size = out.make(format_args!("{}", g.size()));
                    let moves = out.make(format_args!("{}", g.moves));
                    for text in [
                        n,
                        Text::Borrowed(g.black.as_str()),
                        Text::Borrowed(g.black_rank.as_str()),
                        Text::Borrowed(g.white.as_str()),
                        Text::Borrowed(g.white_rank.as_str()),
                        Text::Borrowed(g.result.as_str()),
                        event,
                        Text::Borrowed(g.date.as_str()),
                        size,
                        Text::Borrowed(g.komi.as_str()),
                        Text::Borrowed(g.handicap.as_str()),
                        moves,
                    ] {
                        out.line([Span { text, ..Span::default() }]);
                    }
                    out.rows.push(first..out.lines.len() as u32);
                }
            }
            Fetched::Labels(r) => {
                out.got = super::Got::Lines;
                let Some(g) = self.shown.as_ref().and_then(|s| s.game.go_tree()) else { return };
                for step in r.clone() {
                    let text = match step {
                        0 => Text::Borrowed(self.texts.start.as_str()),
                        k => match self.line.get(k as usize - 1) {
                            Some(&n) => out.make(format_args!("{}", go::move_text(g, n))),
                            None => Text::Borrowed(""),
                        },
                    };
                    out.line([Span { text, ..Span::default() }]);
                }
            }
        }
    }

    fn locked(&self) -> Option<PathBuf> {
        self.error.as_deref().is_some_and(|e| e.contains(crate::archive::LOCKED)).then(|| self.path.clone())
    }

    fn text(&mut self, _cursor: u64, _out: &mut String) -> Result<Option<u64>, Error> {
        Ok(None)
    }
}

#[cfg(test)]
mod tests;
