//! The backgammon preview (#1323, `docs/previews/backgammon.md`): a match file (`.mat`, or an SGF
//! file of backgammon games) as blocks. Its games are a `table`; a game opened is a `grid` (the
//! board: the 24 points, the bar, the checkers borne off, the dice and the cube), a `timeline` of
//! its actions (rolls and the checkers moved, doubles, takes, drops), a `note` with the players,
//! the score, the action shown, the cube, the pip counts, the bar and the checkers off, and
//! buttons for the table and the other games. Reading only: nothing is played or analysed.
//!
//! The match is read and played out once, when the file opens (`backgammon::read`, at most
//! `backgammon::MAX_BYTES`): every action keeps the position after it, so a step only draws.
//!
//! The board is drawn from White's side, numbered as White counts: White's home (points 1 to 6)
//! at the bottom right, Black's at the top right. Its 14 columns are six points, the bar, six
//! points and the tray of checkers borne off; its 13 rows are the top numbers, five checkers
//! down from the top edge, the middle (dice and cube), five up from the bottom edge and the
//! bottom numbers. A point with more than five checkers shows four and their count.
//!
//! The board's arrows step (`GridKeys::Step`): Left and Right, Home and End; PgUp and PgDn give
//! the previous or next game, Esc goes back to the table.

use std::path::{Path, PathBuf};

use super::{
    Arena, Block, Button, Cell, Count, Error, Event, Files, GridKeys, GridOn, Kind, Marks, Next, Offer, Preview, Role,
    Source, Span, Step, Target, Text, Tint, Want, MAX_ROWS,
};
use crate::backgammon::{self, Cube, Destination, Kind as Act, Match, Side};

/// Block ids, fixed for the session.
const ROOT: u32 = 0;
const TABLE: u32 = 1;
const BOARD: u32 = 2;
const SIDE: u32 = 3;
const HEADING: u32 = 4;
const MOVES: u32 = 5;
const BUTTONS: u32 = 9;

/// The board's size: 6 points, the bar, 6 points, the tray; numbers, 5, the middle, 5, numbers.
pub const COLUMNS: u32 = 14;
pub const ROWS: u32 = 13;
const BAR: u32 = 6;
const TRAY: u32 = 13;
const MIDDLE: u32 = 6;
/// The most checkers drawn on one point; more show four and their count.
const STACK: u32 = 5;

/// What was read of the file: counted, for the tests (`work`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Work {
    /// Times the file was read and played out.
    pub reads: u32,
    pub bytes: u64,
}

/// A match file open in a preview.
pub struct Backgammon {
    path: PathBuf,
    /// The match; none when the file could not be read (a locked archive), with why.
    matched: Option<Match>,
    error: Option<String>,
    capped: bool,
    /// The game shown, by its index, and the step: 0 before the first action, k after the kth.
    shown: Option<(usize, u32)>,
    /// The table row the cursor was on, for going back to it.
    cursor: u64,
    /// The board's and the timeline's revisions: a new game is a new timeline.
    line_rev: u32,
    fetched: Fetched,
    work: Work,
    texts: Texts,
}

enum Fetched {
    None,
    Rows(std::ops::Range<usize>),
    Labels(std::ops::Range<u64>),
}

/// The texts of the view, in the user's language, made once so views borrow them.
struct Texts {
    columns: [String; 7],
    start: String,
    back: String,
    prev: String,
    next: String,
}

impl Texts {
    fn new() -> Texts {
        let t = |k: &str| crate::t!(k);
        Texts {
            columns: [
                "#".into(),
                t("chess.col_white"),
                t("chess.col_black"),
                t("backgammon.col_score"),
                t("chess.col_result"),
                t("backgammon.col_points"),
                t("chess.col_moves"),
            ],
            start: t("go.start"),
            back: t("chess.back"),
            prev: t("chess.prev_game"),
            next: t("chess.next_game"),
        }
    }
}

impl std::fmt::Debug for Backgammon {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Backgammon").field("path", &self.path).finish_non_exhaustive()
    }
}

/// The board column of White's point `n` (1 to 24), and whether it is in the top half.
pub fn column_of(n: u8) -> (u32, bool) {
    let n = n as u32;
    match n {
        1..=6 => (13 - n, false),
        7..=12 => (12 - n, false),
        13..=18 => (n - 13, true),
        _ => (n - 12, true),
    }
}

/// The row of the `k`th checker (from 0) of a stack in the top or the bottom half.
fn row_of(k: u32, top: bool) -> u32 {
    if top { 1 + k } else { ROWS - 2 - k }
}

impl Backgammon {
    /// Whether this preview reads the file at `path`: a `.mat` or `.sgf` file whose bytes are a
    /// backgammon match's (`backgammon::sniff`).
    pub fn reads(path: &Path) -> bool {
        backgammon::sniff(path)
    }

    /// What was read, for tests.
    pub fn work(&self) -> Work {
        self.work
    }

    fn games(&self) -> &[backgammon::Game] {
        self.matched.as_ref().map_or(&[], |m| m.games.as_slice())
    }

    fn count(&self) -> u64 {
        self.games().len() as u64
    }

    fn open_game(&mut self, index: usize, step: u32) {
        let Some(g) = self.games().get(index) else { return };
        let step = step.min(g.actions.len() as u32);
        self.shown = Some((index, step));
        self.cursor = index as u64;
        self.line_rev = self.line_rev.wrapping_add(1);
    }

    /// To step `to`, within the game shown.
    fn go(&mut self, to: i64) -> Next {
        let Some((i, step)) = self.shown else { return Next::Same };
        let last = self.games()[i].actions.len() as i64;
        let to = to.clamp(0, last) as u32;
        if to == step {
            return Next::Same;
        }
        self.shown = Some((i, to));
        Next::View
    }

    fn table_view<'s>(&'s self, out: &mut Arena<'s>) {
        let root = out.block(ROOT, 0, Block::Split { across: false, children: 0..0, shares: 0..0 });
        let columns = out.texts(self.texts.columns.iter().map(String::as_str));
        let table = out.block(TABLE, 0, Block::Table { columns, rows: Count::Exact(self.count()), sorted: None, query: None });
        let k = out.children.len() as u32;
        let sh = out.shares.len() as u32;
        out.children.push(table);
        out.shares.push(100);
        out.blocks[root as usize].block = Block::Split { across: false, children: k..k + 1, shares: sh..sh + 1 };
        out.head.title = Text::Borrowed(self.path.file_name().and_then(|n| n.to_str()).unwrap_or_default());
        out.head.focus = Some((table, Target::Row(self.cursor)));
        let text = match &self.matched {
            Some(m) => {
                let mut parts = vec![];
                if m.games.is_empty() {
                    parts.push(crate::t!("go.no_games"));
                } else {
                    parts.push(crate::t!("chess.games", "shown" => m.games.len(), "total" => m.games.len()));
                }
                parts.push(backgammon::length_text(m));
                if let Some(e) = &m.error {
                    parts.push(error_text(e));
                }
                if self.capped {
                    parts.push(crate::t!("backgammon.capped", "mb" => backgammon::MAX_BYTES >> 20));
                }
                parts.join(" · ")
            }
            None => self.error.clone().unwrap_or_default(),
        };
        out.head.status = out.make(format_args!("{text}"));
    }

    fn game_view<'s>(&'s self, index: usize, step: u32, out: &mut Arena<'s>) {
        let Some(m) = &self.matched else { return };
        let g = &m.games[index];
        let action = step.checked_sub(1).and_then(|k| g.actions.get(k as usize));
        let (position, cube) = action.map_or((g.start, g.cube), |a| (a.after, a.cube));
        let root = out.block(ROOT, 0, Block::Split { across: true, children: 0..0, shares: 0..0 });
        // The board.
        let cells = out.cells.len() as u32;
        let mut grid: Vec<(String, Marks)> = vec![(String::new(), Marks::NONE); (COLUMNS * ROWS) as usize];
        let mut put = |c: u32, r: u32, s: String, m: Marks| grid[(r * COLUMNS + c) as usize] = (s, m);
        let checker = |s: Side| if s == Side::White { "backgammon:w" } else { "backgammon:b" };
        // The top checker's cell of each stack the action ended on: marked as the last move.
        let mut ended: Vec<(u32, bool)> = vec![];
        if let Some(a) = action
            && let Act::Move { turn: Some(t), .. } = &a.kind
        {
            for p in t.plays() {
                match p.to {
                    Destination::Point(n) if (1..=24).contains(&n) => {
                        // The mover counts from their own end: Black's n is White's 25 - n.
                        let white_n = if a.side == Side::White { n } else { 25u8.saturating_sub(n) };
                        ended.push(column_of(white_n));
                    }
                    Destination::Off => ended.push((TRAY, a.side == Side::Black)),
                    Destination::Point(_) => {}
                }
            }
        }
        let stack = |put: &mut dyn FnMut(u32, u32, String, Marks), col: u32, top: bool, side: Side, n: u32| {
            if n == 0 {
                return;
            }
            let shown = n.min(STACK);
            for k in 0..shown {
                let last = k + 1 == shown && ended.contains(&(col, top));
                let m = if last { Marks::LAST } else { Marks::NONE };
                let s = if n > STACK && k + 1 == STACK { format!("text:{n}") } else { checker(side).to_string() };
                put(col, row_of(k, top), s, m);
            }
        };
        for n in 1..=24u8 {
            let p = position.point(Side::White, n);
            let (col, top) = column_of(n);
            put(col, if top { 0 } else { ROWS - 1 }, format!("text:{n}"), Marks::NONE);
            if let Some(owner) = p.owner() {
                stack(&mut put, col, top, owner, p.count() as u32);
            }
        }
        // White's checkers on the bar wait to enter Black's home, at the top; Black's at the
        // bottom. Each side's tray is by its home.
        stack(&mut put, BAR, true, Side::White, position.bar(Side::White) as u32);
        stack(&mut put, BAR, false, Side::Black, position.bar(Side::Black) as u32);
        stack(&mut put, TRAY, false, Side::White, position.off(Side::White) as u32);
        stack(&mut put, TRAY, true, Side::Black, position.off(Side::Black) as u32);
        // The dice of the roll shown, on the mover's right as they are thrown; the cube on the bar.
        if let Some(a) = action
            && let Act::Move { roll, .. } = &a.kind
        {
            let at = if a.side == Side::White { 9 } else { 2 };
            put(at, MIDDLE, format!("text:{}", roll.high()), Marks::NONE);
            put(at + 1, MIDDLE, format!("text:{}", roll.low()), Marks::NONE);
        }
        if cube.in_play() {
            put(BAR, MIDDLE, format!("text:{}", cube.value()), Marks::NONE);
        }
        for (s, m) in grid {
            let symbol = if s.is_empty() { Text::Borrowed("") } else { out.make(format_args!("{s}")) };
            out.cells.push(Cell { symbol, marks: m, tint: Tint::None });
        }
        let none = out.texts(std::iter::empty::<&str>());
        let board = out.block(
            BOARD,
            0,
            Block::Grid { on: GridOn::Cells, keys: GridKeys::Step, columns: COLUMNS, rows: ROWS, cells: cells..out.cells.len() as u32, column_labels: none.clone(), row_labels: none, arrows: 0..0 },
        );
        let side = out.block(SIDE, 0, Block::Split { across: false, children: 0..0, shares: 0..0 });
        let first = out.lines.len() as u32;
        let total = g.actions.len();
        for (line, role) in heading(m, g, action, step, total, position, cube, &self.texts.start) {
            let text = out.make(format_args!("{line}"));
            out.line([Span { text, role, ..Span::default() }]);
        }
        let heading = out.block(HEADING, self.line_rev.wrapping_add(step), Block::Note { lines: first..out.lines.len() as u32 });
        let moves = out.block(MOVES, self.line_rev, Block::Timeline { steps: Count::Exact(total as u64 + 1), current: step as u64 });
        let start = out.buttons.len() as u32;
        let games = self.count();
        let mut button = |id: &'static str, label: &'s str, key: &'static str, enabled: bool| {
            out.buttons.push(Button { id: id.into(), label: label.into(), key: key.into(), enabled, ..Button::default() });
        };
        // A file of one game has no table to go back to: Esc closes it.
        if games > 1 {
            button("back", &self.texts.back, "esc", true);
            button("prev", &self.texts.prev, "pageup", index > 0);
            button("next", &self.texts.next, "pagedown", (index as u64) + 1 < games);
        }
        let buttons = out.block(BUTTONS, 0, Block::Buttons { buttons: start..out.buttons.len() as u32 });
        let k = out.children.len() as u32;
        out.children.extend([heading, moves, buttons]);
        let sh = out.shares.len() as u32;
        out.shares.extend([45, 45, 10]);
        out.blocks[side as usize].block = Block::Split { across: false, children: k..k + 3, shares: sh..sh + 3 };
        let k = out.children.len() as u32;
        out.children.extend([board, side]);
        let sh = out.shares.len() as u32;
        out.shares.extend([60, 40]);
        out.blocks[root as usize].block = Block::Split { across: true, children: k..k + 2, shares: sh..sh + 2 };
        out.head.title = Text::Borrowed(self.path.file_name().and_then(|n| n.to_str()).unwrap_or_default());
        out.head.focus = Some((board, Target::Cell(COLUMNS / 2, MIDDLE)));
        let status = crate::t!("chess.game_of", "n" => index + 1, "total" => games);
        out.head.status = out.make(format_args!("{status}"));
        out.state.extend_from_slice(format!("{index} {step}").as_bytes());
    }
}

/// Why a match or a game is not read to its end, as said.
fn error_text(e: &backgammon::Error) -> String {
    match e {
        backgammon::Error::Unsupported(what) => crate::t!("backgammon.unsupported", "what" => what),
        backgammon::Error::Unreadable { action, .. } | backgammon::Error::Refused { action, .. } => crate::t!("backgammon.unread", "n" => action),
        backgammon::Error::Result => crate::t!("backgammon.result"),
        backgammon::Error::TooLong => crate::t!("backgammon.too_long", "n" => backgammon::MAX_ACTIONS),
    }
}

/// The game's heading: the players and the score, the match, the action shown and how far
/// along, the cube, the pip counts, the bar and the trays, and at the end how it ended.
#[allow(clippy::too_many_arguments)]
fn heading(
    m: &Match,
    g: &backgammon::Game,
    action: Option<&backgammon::Action>,
    step: u32,
    total: usize,
    p: backgammon::Position,
    cube: Cube,
    start: &str,
) -> Vec<(String, Role)> {
    let (w, b) = (backgammon::player(g, Side::White), backgammon::player(g, Side::Black));
    let mut out = vec![(format!("{w} {} – {} {b}", g.score[0], g.score[1]), Role::Strong)];
    let mut about: Vec<String> = ["Event", "Site", "EventDate", "Date"].iter().filter_map(|t| m.tag(t)).map(str::trim).filter(|v| !v.is_empty()).map(String::from).collect();
    about.push(backgammon::length_text(m));
    about.push(format!("{} {}", crate::t!("backgammon.game"), g.number));
    if g.crawford {
        about.push(crate::t!("backgammon.crawford"));
    }
    out.push((about.join(" · "), Role::Dim));
    let now = match action {
        Some(a) => {
            let before = step.checked_sub(2).and_then(|k| g.actions.get(k as usize)).map_or(g.cube, |x| x.cube);
            format!("{}  ({})", backgammon::action_text(g, a, before), crate::t!("backgammon.step_of", "n" => step, "total" => total))
        }
        None => start.to_string(),
    };
    out.push((now, Role::Heading));
    let cube = if !cube.in_play() {
        crate::t!("backgammon.no_cube")
    } else {
        match cube.owner() {
            Some(s) => crate::t!("backgammon.cube_held", "value" => cube.value(), "player" => backgammon::player(g, s)),
            None => crate::t!("backgammon.cube_centre", "value" => cube.value()),
        }
    };
    out.push((cube, Role::Plain));
    out.push((crate::t!("backgammon.pips", "white" => p.pip_count(Side::White), "black" => p.pip_count(Side::Black)), Role::Plain));
    out.push((crate::t!("backgammon.bar", "white" => p.bar(Side::White), "black" => p.bar(Side::Black)), Role::Plain));
    out.push((crate::t!("backgammon.off", "white" => p.off(Side::White), "black" => p.off(Side::Black)), Role::Plain));
    if step as usize == total {
        let end = backgammon::outcome_text(g);
        if !end.is_empty() {
            out.push((end, Role::Strong));
        }
        if let Some(e) = &g.error {
            out.push((error_text(e), Role::Warning));
        }
    }
    out.push((crate::t!("backgammon.numbered"), Role::Dim));
    out
}

impl Preview for Backgammon {
    fn open(files: Files, _kind: &str, offer: &Offer, state: Option<&[u8]>) -> Result<(Self, Kind), Error> {
        let path = match files.source(0) {
            Some(Source::Path(p)) => p,
            _ => return Err(Error::Failed("no file".into())),
        };
        let mut work = Work::default();
        // A locked archive is said, and asked about (`locked`); anything else fails the open.
        let (matched, capped, error) = match backgammon::read(&path) {
            Ok(r) => {
                work = Work { reads: 1, bytes: r.bytes };
                (Some(r.matched), r.capped, None)
            }
            Err(e) if e.to_string().contains(crate::archive::LOCKED) => (None, false, Some(e.to_string())),
            Err(e) => return Err(Error::Failed(e.to_string())),
        };
        let mut s = Backgammon { path, matched, error, capped, shown: None, cursor: 0, line_rev: 0, fetched: Fetched::None, work, texts: Texts::new() };
        // A state: the game and the step it was at; or `hit:` and a Find hit's snippet.
        let state = state.and_then(|s| std::str::from_utf8(s).ok());
        let at = state.and_then(|s| {
            let (n, step) = s.split_once(' ')?;
            Some((n.parse::<usize>().ok()?, step.parse::<u32>().ok()?))
        });
        let hit = state.and_then(|t| t.strip_prefix("hit:")).and_then(|snippet| {
            let m = s.matched.as_ref()?;
            let mut hit = crate::chess::games::Hit::new(snippet)?;
            for g in &m.games {
                if !hit.feed(&backgammon::line(m, g)) {
                    break;
                }
            }
            hit.found()
        });
        match (at, hit) {
            (Some((n, step)), _) => s.open_game(n, step),
            (None, Some(n)) => s.open_game(n as usize, 0),
            (None, None) if s.count() == 1 => s.open_game(0, 0),
            _ => {}
        }
        Ok((s, offer.choose(&[Kind::Blocks]).unwrap_or(Kind::Blocks)))
    }

    fn open_text(_files: Files, _kind: &str) -> Result<Self, Error> {
        // Search keeps its own reader (`backgammon::search_text`).
        Err(Error::Failed("backgammon matches are read for search by their own reader".into()))
    }

    fn event(&mut self, event: Event<'_>) -> Result<Next, Error> {
        let step = self.shown.map_or(0, |s| s.1) as i64;
        Ok(match event {
            Event::Pick(TABLE, Target::Row(r)) => {
                if r >= self.count() {
                    return Ok(Next::Same);
                }
                self.open_game(r as usize, 0);
                Next::View
            }
            Event::Pick(MOVES, Target::Item(to)) => self.go(to.min(i64::MAX as u64) as i64),
            Event::Step(MOVES | BOARD, s) => match s {
                Step::By(n) => self.go(step.saturating_add(n)),
                Step::First => self.go(0),
                Step::Last => self.go(i64::MAX),
                Step::Aside(_) => Next::Same,
            },
            Event::Press("back", _) if self.shown.is_some() => {
                self.shown = None;
                Next::View
            }
            Event::Press(which @ ("prev" | "next"), _) => {
                let Some((at, _)) = self.shown else { return Ok(Next::Same) };
                let to = if which == "next" { at + 1 } else { at.wrapping_sub(1) };
                if (to as u64) >= self.count() {
                    return Ok(Next::Same);
                }
                self.open_game(to, 0);
                Next::View
            }
            _ => Next::Same,
        })
    }

    fn view<'s>(&'s self, out: &mut Arena<'s>) {
        match self.shown {
            Some((i, step)) => self.game_view(i, step, out),
            None => self.table_view(out),
        }
    }

    fn fetch(&mut self, block: u32, revision: u32, want: Want) -> Result<(), Error> {
        self.fetched = Fetched::None;
        match (block, want) {
            (TABLE, Want::Rows(r)) => {
                let end = r.end.min(r.start.saturating_add(MAX_ROWS)).min(self.count());
                self.fetched = Fetched::Rows(r.start.min(end) as usize..end as usize);
            }
            (MOVES, Want::Lines(r)) => {
                if revision != self.line_rev {
                    return Err(Error::Stale);
                }
                let steps = self.shown.map_or(0, |(i, _)| self.games()[i].actions.len() as u64 + 1);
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
            Fetched::Rows(r) => {
                out.got = super::Got::Rows;
                for g in &self.games()[r.clone()] {
                    let first = out.lines.len() as u32;
                    let n = out.make(format_args!("{}", g.number));
                    let w = out.make(format_args!("{}", backgammon::player(g, Side::White)));
                    let b = out.make(format_args!("{}", backgammon::player(g, Side::Black)));
                    let score = out.make(format_args!("{}–{}", g.score[0], g.score[1]));
                    let points = match g.outcome {
                        Some(o) => out.make(format_args!("{}", o.points)),
                        None => Text::Borrowed(""),
                    };
                    let moves = out.make(format_args!("{}", g.actions.len()));
                    for text in [n, w, b, score, Text::Borrowed(g.result()), points, moves] {
                        out.line([Span { text, ..Span::default() }]);
                    }
                    out.rows.push(first..out.lines.len() as u32);
                }
            }
            Fetched::Labels(r) => {
                out.got = super::Got::Lines;
                let Some((i, _)) = self.shown else { return };
                let g = &self.games()[i];
                for step in r.clone() {
                    let text = match step {
                        0 => Text::Borrowed(self.texts.start.as_str()),
                        k => {
                            let k = k as usize - 1;
                            let before = k.checked_sub(1).map_or(g.cube, |j| g.actions[j].cube);
                            out.make(format_args!("{}", backgammon::action_text(g, &g.actions[k], before)))
                        }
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
