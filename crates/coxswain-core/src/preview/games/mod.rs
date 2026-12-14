//! The games preview (#1350, `docs/plugins/interactive.md`, "Games"): a games file as blocks. A
//! file of games is a `table` of them by range, read by Coxswain's own games table
//! (`chess::games::Library`: on the disk, kept between openings, packed files and archives); an
//! EPD or FEN file a `table` of its positions. A game picked is a `grid` (the board), a
//! `timeline` (the moves), a `choice` where the line branches, a `note` (the comment), `fields`
//! (the tags) and `buttons`, all from bragd's `bragd_boards::Game`, which holds the rules: a piece
//! picked marks its targets, a target plays the move, a promotion asks which piece.
//!
//! Engines stay outside the contract: [`Games::position`] and [`Games::play`] are for the
//! engine runner. Saving the line is a proposed new file beside this one.

mod bridge;
mod moves;
mod engine;
mod find;
mod side;
mod xiangqi;

use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use bragd_boards::{Event as BoardEvent, Game};

use super::{
    Arena, Arrow, Ask, Tint, Block, Button, Cell, Change, Count, Error, Event, Files, GridKeys, GridOn, Kind, Marks, Next,
    Offer, Preview, Proposal, Source, Span, Step, Target, Text, Want, MAX_CHUNK, MAX_ROWS,
};
use crate::chess::{self, Format, Library, Notation, Query, Row, Sort};

/// Block ids, fixed for the session.
const ROOT: u32 = 0;
const SIDE: u32 = 1;
const BOARD: u32 = 2;
const HEADER: u32 = 3;
const MOVES: u32 = 4;
const BRANCHES: u32 = 5;
const COMMENT: u32 = 6;
const BUTTONS: u32 = 7;
const TABLE: u32 = 8;
const FILTERS: u32 = 9;
const HANDS: u32 = 10;
const RESULT: u32 = 18;
const HEADING: u32 = 23;
const LEFT: u32 = 29;
const HANDS_BOTTOM: u32 = 30;

/// The results the result filter offers, as the table's query takes them.
const RESULTS: [&str; 4] = ["", "1-0", "0-1", "1/2-1/2"];

/// The games table's columns for a file of `format`, each the order it sorts by: chess with
/// ECO and opening; draughts, xiangqi and shogi without; bridge's pairs, contract and tricks,
/// with no ratings.
fn columns(format: Format) -> &'static [Sort] {
    use Sort::*;
    match format {
        Format::Pgn => &[Number, White, WhiteElo, Black, BlackElo, Result, Date, Event, Eco, Opening, Moves],
        Format::Pbn => &[Number, White, Black, Result, Date, Event, Opening, Moves],
        _ => &[Number, White, WhiteElo, Black, BlackElo, Result, Date, Event, Moves],
    }
}

/// A column's heading for a file of `format`.
fn heading_of(sort: Sort, format: Format) -> String {
    let t = |k: &str| crate::t!(k);
    match (sort, format) {
        (Sort::Number, _) => "#".into(),
        (Sort::Eco, _) => "ECO".into(),
        (Sort::White, Format::Xiangqi) => t("xiangqi.col_red"),
        (Sort::White, Format::Kif | Format::Csa) => t("shogi.col_sente"),
        (Sort::White, Format::Pbn) => t("bridge.col_ns"),
        (Sort::White, _) => t("chess.col_white"),
        (Sort::Black, Format::Kif | Format::Csa) => t("shogi.col_gote"),
        (Sort::Black, Format::Pbn) => t("bridge.col_ew"),
        (Sort::Black, _) => t("chess.col_black"),
        (Sort::WhiteElo | Sort::BlackElo, _) => t("chess.col_elo"),
        (Sort::Result, _) => t("chess.col_result"),
        (Sort::Date, _) => t("chess.col_date"),
        (Sort::Event, _) => t("chess.col_event"),
        (Sort::Opening, Format::Pbn) => t("bridge.col_contract"),
        (Sort::Opening, _) => t("chess.col_opening"),
        (Sort::Moves, Format::Pbn) => t("bridge.col_tricks"),
        (Sort::Moves, _) => t("chess.col_moves"),
    }
}

/// The texts of the view, in the user's language, made once at opening so views borrow them.
struct Texts {
    columns: Vec<String>,
    position_columns: [String; 2],
    start: String,
    back: String,
    flip: String,
    prev: String,
    next: String,
    save: String,
    promote: String,
    branch: String,
    opening: String,
    years: String,
    elo: String,
    clear: String,
    results: [String; 4],
    notation: String,
    move_label: String,
    move_prompt: String,
    move_none: String,
    uncut: String,
    find: String,
    contract: String,
}

impl Texts {
    fn new() -> Texts {
        let t = |k: &str| crate::t!(k);
        Texts {
            columns: vec![],
            position_columns: ["#".into(), t("chess.col_position")],
            start: t("chess.line_start"),
            back: t("chess.back"),
            flip: t("chess.flip"),
            prev: t("chess.prev_game"),
            next: t("chess.next_game"),
            save: t("chess.line_save"),
            promote: t("chess.promote"),
            branch: t("chess.variations"),
            opening: t("chess.filter_opening"),
            years: t("chess.filter_years"),
            elo: t("chess.filter_elo"),
            clear: t("chess.filters_clear"),
            results: [t("chess.result_any"), "1-0".into(), "0-1".into(), "½-½".into()],
            notation: t("chess.notation"),
            move_label: t("chess.pick_title"),
            move_prompt: t("chess.pick"),
            move_none: t("chess.pick_none"),
            uncut: t("chess.index_filtered_clear"),
            find: t("chess.position_btn"),
            contract: t("bridge.col_contract"),
        }
    }
}

/// What the file holds.
enum Listing {
    /// A games file, read by the games table on a thread of its own.
    Games(Arc<Library>),
    /// An EPD or FEN file's positions.
    Positions(Vec<chess::Position>),
    /// A Polyglot opening book: a board from the start position, with the book's moves.
    Book,
}

/// The game shown.
struct Shown {
    /// Its number in the file, from 0, and the table's row it was opened from.
    number: u32,
    row: u64,
    game: Game,
    /// The position before its first move, as FEN, for saving the line.
    start: String,
}

/// What the last fetch got ready.
enum Fetched {
    None,
    /// Table rows from this row on, in `rows` (or positions by number).
    Rows(Range<u64>),
    /// Timeline labels.
    Labels(Range<u64>),
    /// Lines of the move tree.
    TreeLines(Range<u64>),
    /// The review's graph (`side`).
    Graph,
    /// Rows of the games Find this position found (`find`).
    Found(Range<u64>),
    /// Rows of a side table (`side`): its block and the rows.
    Side(u32, Range<u64>),
}

/// A games file open in a preview.
pub struct Games {
    path: PathBuf,
    listing: Listing,
    format: Format,
    texts: Texts,
    pieces: [String; 5],
    query: Query,
    /// The games the query lets through, in its order; none: all, in the file's order.
    order: Option<Vec<u32>>,
    /// The table's revision: a new one when the query or the sort changes.
    table_rev: u32,
    /// The games listed at the last view, and whether listing was done then.
    listed: (u64, bool),
    shown: Option<Shown>,
    /// The timeline's revision, and the line it was given for.
    line_rev: u32,
    line: Vec<u32>,
    fetched: Fetched,
    rows: Vec<Row>,
    proposal: Option<Vec<u8>>,
    /// What to show once the games table has listed far enough: the game and step a state
    /// names, or (none) a file of one game on its board. Dropped at the user's first input.
    waiting: Option<Waiting>,
    side: side::Side,
    /// A bridge deal shown, instead of a board (`bridge`).
    deal: Option<bridge::Deal>,
    /// Find this position (`find`).
    finder: find::Finder,
    /// Opened to pick a file for another program: nothing is written, no index built.
    read_only: bool,
    /// Your line of xiangqi tree moves (`xiangqi`).
    xline: Option<xiangqi::Line>,
    /// The whole move tree as text (`moves`).
    moves: moves::MoveText,
    notation: Notation,
    /// A line for the status bar of the next view (a move typed that fits none); gone at the
    /// next input.
    said: Option<String>,
    bridge: bridge::Texts,
}

enum Waiting {
    /// Game `0` at step `1`, once it is listed.
    At(u32, u32),
    /// The board of a file of one game, once the listing is done.
    One,
    /// The game a Find hit's snippet is in, looked for on a thread (it may read far into the
    /// file), then opened.
    Hit(std::sync::mpsc::Receiver<Option<u32>>),
}

fn failed(e: impl std::fmt::Display) -> Error {
    Error::Failed(e.to_string())
}

impl std::fmt::Debug for Games {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Games").field("path", &self.path).field("format", &self.format).finish_non_exhaustive()
    }
}

impl Games {
    /// Whether this preview reads the file at `path`: the chess family, EPD and FEN, books and
    /// bridge (Go is its own preview). Draughts and shogi are stepped through; xiangqi plays its
    /// opening tree's moves by Coxswain's own rules (`xiangqi`) until bragd-boards plays it.
    pub fn reads(path: &Path) -> bool {
        matches!(chess::sniff(path), Some(Format::Pgn | Format::Pdn | Format::Kif | Format::Csa | Format::Epd | Format::Book | Format::Pbn))
    }

    /// The game shown's position in its family's notation (FEN, SFEN), for an engine.
    pub fn position(&self) -> Option<std::borrow::Cow<'_, str>> {
        if let Some(fen) = self.line_fen() {
            return Some(std::borrow::Cow::Borrowed(fen));
        }
        self.shown.as_ref().map(|s| s.game.position())
    }

    /// Plays a move an engine gave (UCI or SAN); false when it is none here.
    pub fn play(&mut self, mv: &str) -> bool {
        let Some(s) = &mut self.shown else { return false };
        if !s.game.play(mv) {
            return false;
        }
        self.follow_line();
        self.position_changed();
        true
    }

    /// Opened to pick a file for another program (`--pick`): saving and building an index are
    /// refused, as before.
    pub fn set_read_only(&mut self, read_only: bool) {
        self.read_only = read_only;
    }

    /// How moves are written: figurines or the language's letters (`chess.notation`).
    pub fn set_notation(&mut self, n: Notation) {
        self.notation = n;
        self.pieces = chess::pieces(n);
        self.line_rev = self.line_rev.wrapping_add(1);
        self.moves.rev = self.moves.rev.wrapping_add(1);
    }

    /// The work done for the game shown, for the speed gate.
    pub fn work(&self) -> bragd_boards::Work {
        self.shown.as_ref().map(|s| s.game.work()).unwrap_or_default()
    }

    /// The games file, for the engine runner and the opening tree.
    pub fn library(&self) -> Option<&Arc<Library>> {
        match &self.listing {
            Listing::Games(l) => Some(l),
            _ => None,
        }
    }

    fn count(&self) -> Count {
        match (&self.listing, &self.order) {
            (Listing::Positions(p), _) => Count::Exact(p.len() as u64),
            (Listing::Book, _) => Count::Exact(1),
            (Listing::Games(l), order) => {
                let p = l.progress();
                let n = order.as_ref().map_or(p.games as u64, |o| o.len() as u64);
                if p.done { Count::Exact(n) } else { Count::AtLeast(n) }
            }
        }
    }

    fn number(&self, row: u64) -> Option<u32> {
        match &self.order {
            Some(o) => o.get(row as usize).copied(),
            None => (row < self.count().get()).then_some(row as u32),
        }
    }

    fn open_game(&mut self, row: u64, number: u32) -> Result<(), Error> {
        self.deal = None;
        if self.format == Format::Pbn {
            self.shown = None;
            return self.open_deal(row, number);
        }
        let (format, text) = match &self.listing {
            Listing::Games(l) => (self.format, l.text(number)?),
            Listing::Book => (Format::Pgn, "*\n".to_string()),
            Listing::Positions(p) => {
                let fen = p.get(number as usize).and_then(|p| p.fen.as_deref()).ok_or_else(|| failed(crate::t!("chess.no_position", "line" => number + 1)))?;
                // The line's operations or comment as the position's comment.
                let about = p.get(number as usize).map_or("", |p| p.about.as_str()).replace(['{', '}'], "");
                let about = if about.trim().is_empty() { String::new() } else { format!("{{{}}} ", about.trim()) };
                (Format::Pgn, format!("[SetUp \"1\"]\n[FEN \"{fen}\"]\n\n{about}*\n"))
            }
        };
        let game = Game::open(format, text.as_bytes());
        let start = game.position().into_owned();
        self.shown = Some(Shown { number, row, game, start });
        self.line_rev = self.line_rev.wrapping_add(1);
        self.follow_line();
        self.position_changed();
        Ok(())
    }

    /// Picks up a new line after an event: the timeline's labels change with it.
    fn follow_line(&mut self) {
        let Some(s) = &self.shown else { return };
        let line = &s.game.view().line;
        if *line != self.line {
            self.line.clear();
            self.line.extend_from_slice(line);
            self.line_rev = self.line_rev.wrapping_add(1);
        }
    }

    fn board(&mut self, e: BoardEvent) -> Next {
        let Some(s) = &mut self.shown else { return Next::Same };
        let (step, nodes) = (s.game.view().step, s.game.view().line.len());
        if !s.game.apply(e) {
            return Next::Same;
        }
        // The position changed: the side follows it. A flip or a pick leaves it (and an engine
        // line stepped through) as it is.
        let v = s.game.view();
        let moved = (v.step, v.line.len()) != (step, nodes) || matches!(e, BoardEvent::Branch(_) | BoardEvent::Answer(Some(_)));
        self.follow_line();
        if moved {
            self.position_changed();
        } else {
            self.moves.sync(self.shown.as_ref());
        }
        Next::View
    }

    /// ↑ ↓ on the board: the move shown swapped for another variation of it, `n` along the
    /// moves played from the position before it (the old views' Up and Down).
    fn aside(&mut self, n: i64) -> Next {
        let Some(s) = &mut self.shown else { return Next::Same };
        let v = s.game.view();
        let Some(&now) = (v.step as usize).checked_sub(1).and_then(|i| v.line.get(i)) else { return Next::Same };
        if !s.game.apply(BoardEvent::Step(-1)) {
            return Next::Same;
        }
        let branches = s.game.view().branches.clone();
        let Some(i) = branches.iter().position(|&b| b == now) else {
            // One move only from there: back where it was.
            s.game.apply(BoardEvent::Step(1));
            return Next::Same;
        };
        let j = (i as i64).saturating_add(n).clamp(0, branches.len() as i64 - 1) as u32;
        if j as usize == i {
            s.game.apply(BoardEvent::Step(1));
            return Next::Same;
        }
        self.board(BoardEvent::Branch(j))
    }

    /// Opens what [`Waiting`] waits for once the table has it; true when it opened a game.
    fn settle(&mut self) -> Result<bool, Error> {
        // A Find hit's game, once found: then opened as a state's game is.
        if let Some(Waiting::Hit(rx)) = &self.waiting {
            match rx.try_recv() {
                Ok(Some(n)) => self.waiting = Some(Waiting::At(n, 0)),
                Ok(None) | Err(std::sync::mpsc::TryRecvError::Disconnected) => self.waiting = Some(Waiting::One),
                Err(std::sync::mpsc::TryRecvError::Empty) => return Ok(false),
            }
        }
        let Some(w) = &self.waiting else { return Ok(false) };
        let (games, done) = match &self.listing {
            Listing::Games(l) => {
                let p = l.progress();
                (p.games as u64, p.done)
            }
            Listing::Positions(p) => (p.len() as u64, true),
            Listing::Book => (1, true),
        };
        let open = match *w {
            Waiting::At(n, step) if (n as u64) < games => Some((n, step)),
            Waiting::One if done && games == 1 => Some((0, 0)),
            _ if done => {
                self.waiting = None;
                None
            }
            _ => None,
        };
        let Some((n, step)) = open else { return Ok(false) };
        self.waiting = None;
        // A state names the game; its row is found again only in the file's order.
        let row = if self.order.is_none() { n as u64 } else { 0 };
        self.open_game(row, n)?;
        self.board(BoardEvent::Go(step));
        self.deal_go(step);
        Ok(true)
    }

    fn set_query(&mut self) {
        let all = self.query == Query::default();
        self.order = match &self.listing {
            Listing::Games(l) if !all => Some(l.query(&self.query)),
            _ => None,
        };
        self.table_rev = self.table_rev.wrapping_add(1);
    }

    /// The played line as a new PGN file: the game up to the position shown, through the
    /// variation it is in, as saving it did before.
    fn propose_line(&mut self) -> Next {
        let Some(s) = &self.shown else { return Next::Same };
        let v = s.game.view();
        let sans: Vec<String> = v.line[..v.step as usize].iter().map(|&n| s.game.label(n).to_string()).collect();
        let text = chess::play::line_pgn(&v.tags, &s.start, &sans).into_bytes();
        let name = chess::play::save_name(&self.path, "line", 1);
        let len = text.len() as u64;
        self.proposal = Some(text);
        Next::Propose(Proposal { summary: self.texts.save.clone(), change: Change::NewFile(name, len) })
    }

    /// The heading's lines: "White (2690) – Black 1-0", "Event · Site · Date · ECO Opening",
    /// a draughts game's variant, and who is to move with the evaluation, as before.
    fn heading(&self, s: &Shown) -> Vec<String> {
        let v = s.game.view();
        let tag = |k: &str| v.tags.iter().find(|(t, _)| t.eq_ignore_ascii_case(k)).map(|(_, v)| v.trim()).filter(|v| !v.is_empty() && !v.chars().all(|c| matches!(c, '?' | '.' | '-'))).unwrap_or("");
        let player = |name: &str, elo: &str| if tag(elo).is_empty() { tag(name).to_string() } else { format!("{} ({})", tag(name), tag(elo)) };
        let white = if self.format == Format::Xiangqi && !tag("Red").is_empty() { player("Red", "RedElo") } else { player("White", "WhiteElo") };
        let black = player("Black", "BlackElo");
        let mut lines = vec![match (white.is_empty(), black.is_empty()) {
            (true, true) => v.result.clone(),
            _ => format!("{white} – {black} {}", v.result),
        }];
        let eco = [tag("ECO"), tag("Opening")].into_iter().filter(|t| !t.is_empty()).collect::<Vec<_>>().join(" ");
        let about = [tag("Event"), tag("Site"), tag("Date"), eco.as_str()].into_iter().filter(|t| !t.is_empty()).collect::<Vec<_>>().join(" · ");
        if !about.is_empty() {
            lines.push(about);
        }
        if self.format == Format::Pdn
            && let Some(tree) = s.game.tree()
        {
            lines.push(crate::draughts::name(&bragd_gamefiles::draughts::variant(tree)));
        }
        // Your xiangqi line: from which move, its moves, the one shown in brackets.
        if let Some(l) = &self.xline {
            let from = v.step.checked_sub(1).and_then(|i| v.line.get(i as usize)).map_or_else(|| self.texts.start.clone(), |&n| s.game.label(n).to_string());
            let moves: Vec<String> = l.moves.iter().enumerate().map(|(i, m)| if i + 1 == l.at { format!("[{}]", m.san) } else { m.san.clone() }).collect();
            lines.push(format!("{} {}", crate::t!("chess.line_from", "move" => from), moves.join(" ")));
        }
        // A game whose moves stop where one cannot be played, as before.
        if let Some(e) = s.game.tree().and_then(|t| t.error.as_ref()) {
            lines.push(crate::t!("chess.cannot_play", "move" => e));
        }
        if let Some(to_move) = self.to_move(s) {
            lines.push(match self.eval_now() {
                Some(cp) => format!("{to_move} · {}", chess::review::shown(cp)),
                None => to_move,
            });
        }
        lines
    }

    /// Who is to move in the position shown, as the family says it.
    fn to_move(&self, s: &Shown) -> Option<String> {
        let fen = s.game.position();
        let mut f = fen.split_whitespace();
        let first = f.next()?;
        let key = match s.game.family() {
            bragd_boards::Family::Chess => if f.next()? == "b" { "chess.black_to_move" } else { "chess.white_to_move" },
            bragd_boards::Family::Xiangqi => if f.next()? == "b" { "chess.black_to_move" } else { "xiangqi.red_to_move" },
            // SFEN: `b` Sente (Black) to move, `w` Gote.
            bragd_boards::Family::Shogi => if f.next()? == "w" { "shogi.gote_to_move" } else { "shogi.sente_to_move" },
            bragd_boards::Family::Draughts => if first.starts_with('B') { "chess.black_to_move" } else { "chess.white_to_move" },
            bragd_boards::Family::Go => return None,
        };
        Some(crate::t!(key))
    }

    fn shown_san<'s>(&self, out: &mut Arena<'s>, san: &str) -> Text<'s> {
        out.make(format_args!("{}", chess::show_san(san, &self.pieces)))
    }

    fn table_view<'s>(&'s self, out: &mut Arena<'s>) {
        let root = out.block(ROOT, 0, Block::Split { across: false, children: 0..0, shares: 0..0 });
        let filters = self.filter_buttons(out);
        let result = matches!(self.listing, Listing::Games(_)).then(|| {
            let id = out.text("result");
            let label = out.text(self.texts.columns[5].as_str());
            let options = out.texts(self.texts.results.iter().map(String::as_str));
            let chosen = RESULTS.iter().position(|r| *r == self.query.result).unwrap_or(0) as u32;
            out.block(RESULT, 0, Block::Choice { id, label, options, chosen })
        });
        let positions = matches!(self.listing, Listing::Positions(_));
        let columns = if positions { out.texts(self.texts.position_columns.iter().map(String::as_str)) } else { out.texts(self.texts.columns.iter().map(String::as_str)) };
        let sorted = (!positions && (self.query.sort != Sort::Number || self.query.desc))
            .then(|| (self::columns(self.format).iter().position(|&c| c == self.query.sort).unwrap_or(0) as u32, self.query.desc));
        let table = out.block(TABLE, self.table_rev, Block::Table { columns, rows: self.count(), sorted, query: !positions });
        let kids = out.children.len() as u32;
        out.children.push(filters);
        out.children.extend(result);
        out.children.push(table);
        let n = out.children.len() as u32 - kids;
        let shares = out.shares.len() as u32;
        out.shares.extend(if n == 3 { &[5u8, 5, 90][..] } else { &[10u8, 90][..] });
        out.blocks[root as usize].block = Block::Split { across: false, children: kids..kids + n, shares: shares..shares + n };
        out.head.title = Text::Borrowed(self.path.file_name().and_then(|n| n.to_str()).unwrap_or_default());
        out.head.busy = !self.count_exact() || self.waiting.is_some() || self.index_busy();
        out.head.focus = Some((table, Target::Row(0)));
        out.head.status = self.table_status(out);
    }

    fn count_exact(&self) -> bool {
        matches!(self.count(), Count::Exact(_))
    }

    /// The table's status line: how far the reading has come, where it stopped, or how many
    /// games show of how many.
    fn table_status<'s>(&self, out: &mut Arena<'s>) -> Text<'s> {
        let Listing::Games(l) = &self.listing else { return Text::Borrowed("") };
        let p = l.progress();
        // How many, how far the reading has come, the filter, the order, the index.
        let mut text = crate::t!("chess.games", "shown" => self.count().get(), "total" => p.games);
        if !p.done {
            text = format!("{text} · {}", crate::t!("chess.reading", "percent" => p.read * 100 / p.size.max(1)));
        }
        if p.capped {
            text = format!("{text} · {}", crate::t!("chess.capped", "n" => p.games));
        }
        if let Some(e) = &p.error {
            text = format!("{text} · {e}");
        }
        let q = &self.query;
        let mut filter = vec![];
        for (label, v) in [(crate::t!("chess.filter_player"), &q.player), (self.texts.opening.clone(), &q.opening), (crate::t!("chess.col_result"), &q.result)] {
            if !v.is_empty() {
                filter.push(format!("{label} {v}"));
            }
        }
        if q.from.is_some() || q.to.is_some() {
            filter.push(format!("{} {}–{}", self.texts.years, q.from.map(|y| y.to_string()).unwrap_or_default(), q.to.map(|y| y.to_string()).unwrap_or_default()));
        }
        if let Some(e) = q.elo {
            filter.push(format!("{} ≥ {e}", self.texts.elo));
        }
        if !q.position.is_empty() {
            filter.push(crate::t!("chess.index_filtered"));
        }
        if !filter.is_empty() {
            text = format!("{text} · {}", filter.join(", "));
        }
        let by = heading_of(q.sort, self.format);
        text = format!("{text} · {} {by}{}", crate::t!("chess.sorted_by"), if q.desc { " ↓" } else { " ↑" });
        if let Some(i) = self.index_line() {
            text = format!("{text} · {i}");
        }
        match &self.said {
            Some(said) => out.make(format_args!("{said} · {text}")),
            None => out.make(format_args!("{text}")),
        }
    }

    fn filter_buttons<'s>(&'s self, out: &mut Arena<'s>) -> u32 {
        let start = out.buttons.len() as u32;
        if matches!(self.listing, Listing::Games(_)) {
            // Bridge's opening is its contract.
            let opening = if self.format == Format::Pbn { &self.texts.contract } else { &self.texts.opening };
            for (id, label, key) in [("opening", opening, "o"), ("years", &self.texts.years, "y"), ("elo", &self.texts.elo, "e")] {
                out.buttons.push(Button { id: id.into(), label: label.as_str().into(), key: key.into(), enabled: true, prompt: label.as_str().into() });
            }
            let any = Query { sort: self.query.sort, desc: self.query.desc, ..Query::default() } != self.query;
            out.buttons.push(Button { id: "clear".into(), label: self.texts.clear.as_str().into(), key: "c".into(), enabled: any, prompt: "".into() });
            if !self.query.position.is_empty() {
                out.buttons.push(Button { id: "uncut".into(), label: self.texts.uncut.as_str().into(), key: "".into(), enabled: true, prompt: "".into() });
            }
            self.index_buttons(out);
        }
        out.block(FILTERS, 0, Block::Buttons { buttons: start..out.buttons.len() as u32 })
    }

    fn game_view<'s>(&'s self, s: &'s Shown, out: &mut Arena<'s>) {
        let v = s.game.view();
        let root = out.block(ROOT, 0, Block::Split { across: true, children: 0..0, shares: 0..0 });
        // The board: the game's, or an engine line's being stepped through.
        let b = self.side.browsed().or_else(|| self.line_board()).unwrap_or(v);
        // Shogi: the pieces in hand above the board (the player at the top's) and below it.
        let hands = v.hands.iter().any(|h| !h.is_empty());
        let left = hands.then(|| out.block(LEFT, 0, Block::Split { across: false, children: 0..0, shares: 0..0 }));
        let top = hands.then(|| hand_grid(out, &v.hands[if v.flipped { 0 } else { 1 }], HANDS));
        let cells = out.cells.len() as u32;
        out.cells.extend(b.cells.iter().map(|c| Cell { symbol: Text::Borrowed(c.piece.unwrap_or("")), marks: marks(c.marks), ..Cell::default() }));
        // Draughts: each empty dark square's number, as the notation counts them from the top
        // left of the board unflipped.
        if s.game.family() == bragd_boards::Family::Draughts {
            let (w, n) = (b.columns as usize, b.cells.len());
            let mut number = vec![0u32; n];
            let mut k = 0;
            for (i, slot) in number.iter_mut().enumerate() {
                if w > 0 && (i / w + i % w) % 2 == 1 {
                    k += 1;
                    *slot = k;
                }
            }
            for (i, c) in b.cells.iter().enumerate() {
                let at = if b.flipped { n - 1 - i } else { i };
                if c.piece.is_none() && number[at] > 0 {
                    let t = out.make(format_args!("text:{}", number[at]));
                    out.cells[cells as usize + i].symbol = t;
                }
            }
        }
        // The squares and arrows the comment at this position draws.
        let arrows = out.arrows.len() as u32;
        let columns = (b.columns as u32).max(1);
        for m in &b.marks_drawn {
            let tint = Tint::of(m.colour);
            if m.from == m.to {
                if let Some(c) = out.cells.get_mut((cells + m.from) as usize) {
                    c.tint = tint;
                }
            } else {
                out.arrows.push(Arrow { from: (m.from % columns, m.from / columns), to: (m.to % columns, m.to / columns), tint });
            }
        }
        let arrows = arrows..out.arrows.len() as u32;
        let column_labels = out.texts(b.files.iter().copied());
        let row_labels = out.texts(b.ranks.iter().copied());
        let on = if b.on == bragd_boards::On::Points { GridOn::Points } else { GridOn::Cells };
        let board = out.block(
            BOARD,
            0,
            Block::Grid { on, keys: GridKeys::Step, columns: b.columns as u32, rows: b.rows as u32, cells: cells..out.cells.len() as u32, column_labels, row_labels, arrows },
        );
        let board = match (left, top) {
            (Some(left), Some(top)) => {
                let bottom = hand_grid(out, &v.hands[if v.flipped { 1 } else { 0 }], HANDS_BOTTOM);
                let k = out.children.len() as u32;
                out.children.extend([top, board, bottom]);
                let sh = out.shares.len() as u32;
                out.shares.extend([8, 84, 8]);
                out.blocks[left as usize].block = Block::Split { across: false, children: k..k + 3, shares: sh..sh + 3 };
                left
            }
            _ => board,
        };
        let side = out.block(SIDE, 0, Block::Split { across: false, children: 0..0, shares: 0..0 });
        let mut kids = vec![];
        let mut shares = vec![];
        // The heading: the players, the event, the variant, who is to move and the evaluation.
        let first = out.lines.len() as u32;
        for line in self.heading(s) {
            let text = out.make(format_args!("{line}"));
            out.line([Span { text, ..Span::default() }]);
        }
        kids.push(out.block(HEADING, self.side.rev, Block::Note { lines: first..out.lines.len() as u32 }));
        shares.push(8);
        // The evaluation as a bar, White's share from below (from above when flipped).
        if let Some(cp) = self.eval_now() {
            let tip = out.make(format_args!("{}", chess::review::shown(cp)));
            let regions = out.regions.len() as u32;
            out.regions.push(crate::preview::Region { x: 0, y: 0, width: side::BAR_WIDTH, height: side::BAR_HEIGHT, tip: tip.clone() });
            let alt = out.text(tip);
            let regions = regions..out.regions.len() as u32;
            kids.push(out.block(side::EVAL_BAR, self.side.rev, Block::Picture { width: side::BAR_WIDTH, height: side::BAR_HEIGHT, source: crate::preview::PictureSource::Tiles(None), alt, regions }));
            shares.push(4);
        }
        // The tags.
        let pairs = out.pairs.len() as u32;
        out.pairs.extend(v.tags.iter().map(|(k, val)| (Text::Borrowed(k.as_str()), Text::Borrowed(val.as_str()))));
        kids.push(out.block(HEADER, 0, Block::Fields { pairs: pairs..out.pairs.len() as u32 }));
        shares.push(20);
        // The moves: step 0 is the start, step n after the line's n-th move.
        kids.push(out.block(MOVES, self.line_rev, Block::Timeline { steps: Count::Exact(v.line.len() as u64 + 1), current: v.step as u64 }));
        shares.push(20);
        if s.game.tree().is_some() {
            let language = out.text("");
            kids.push(out.block(moves::TREE_TEXT, self.moves.rev, Block::Text { lines: self.moves.count(), language, wrap: true }));
            shares.push(20);
        }
        if v.branches.len() > 1 {
            let id = out.text("branch");
            let label = out.text(self.texts.branch.as_str());
            let start = out.texts.len() as u32;
            for &n in &v.branches {
                let t = self.shown_san(out, s.game.label(n));
                out.texts.push(t);
            }
            kids.push(out.block(BRANCHES, 0, Block::Choice { id, label, options: start..out.texts.len() as u32, chosen: 0 }));
            shares.push(10);
        }
        if !v.comment.is_empty() {
            let line = out.line([Span { text: Text::Borrowed(v.comment.as_str()), ..Span::default() }]);
            kids.push(out.block(COMMENT, 0, Block::Note { lines: line..line + 1 }));
            shares.push(15);
        }
        self.side_blocks(s, out, &mut kids, &mut shares);
        self.found_blocks(out, &mut kids, &mut shares);
        let start = out.buttons.len() as u32;
        let list = self.count().get() > 1;
        let mut button = |id: &'static str, label: &'s str, key: &'static str, enabled: bool, prompt: &'s str| {
            out.buttons.push(Button { id: id.into(), label: label.into(), key: key.into(), enabled, prompt: prompt.into() });
        };
        // The keys the games view had: the board and the buttons leave s, n, p and Page Up and
        // Down to them (`preview_keys::taken_by`), and Esc goes back to the table.
        if list {
            button("back", &self.texts.back, "esc", true, "");
            button("prev", &self.texts.prev, "pageup", s.row > 0, "");
            button("next", &self.texts.next, "pagedown", s.row + 1 < self.count().get(), "");
        }
        button("flip", &self.texts.flip, "f", true, "");
        if s.game.family() == bragd_boards::Family::Chess {
            button("notation", &self.texts.notation, "n", true, "");
            button("move", &self.texts.move_label, "m", true, &self.texts.move_prompt);
            button("find", &self.texts.find, "p", true, "");
        }
        if s.game.family() != bragd_boards::Family::Shogi {
            button("save", &self.texts.save, "s", v.step > 0, "");
        }
        self.side_buttons(out);
        kids.push(out.block(BUTTONS, 0, Block::Buttons { buttons: start..out.buttons.len() as u32 }));
        shares.push(10);
        percent(&mut shares);
        let k = out.children.len() as u32;
        out.children.extend(&kids);
        let sh = out.shares.len() as u32;
        out.shares.extend(&shares);
        out.blocks[side as usize].block = Block::Split { across: false, children: k..k + kids.len() as u32, shares: sh..sh + shares.len() as u32 };
        let k = out.children.len() as u32;
        out.children.extend([board, side]);
        let sh = out.shares.len() as u32;
        out.shares.extend([55, 45]);
        out.blocks[root as usize].block = Block::Split { across: true, children: k..k + 2, shares: sh..sh + 2 };
        if !v.options.is_empty() {
            let options = out.texts(v.options.iter().copied());
            out.head.ask = Some(Ask { question: self.texts.promote.as_str().into(), options });
        }
        let tag = |k: &str| v.tags.iter().find(|(t, _)| t.eq_ignore_ascii_case(k)).map_or("", |(_, v)| v.as_str());
        out.head.title = out.make(format_args!("{} – {}", tag("White"), tag("Black")));
        out.head.focus = Some((board, Target::Cell(0, 0)));
        out.head.busy = !self.count_exact() || self.side.engines.busy() || self.finder.busy() || self.index_busy();
        let of = self.side.browsing().or_else(|| self.side.reviewing()).unwrap_or_else(|| crate::t!("chess.game_of", "n" => s.row + 1, "total" => self.count().get()));
        out.head.status = match &self.said {
            Some(said) => out.make(format_args!("{said} · {of}")),
            None => out.make(format_args!("{of}")),
        };
        out.state.extend_from_slice(format!("{} {}", s.number, v.step).as_bytes());
    }
}

/// One player's pieces in hand as a row: each piece, then its count (`text:2`); `–` for none.
fn hand_grid<'s>(out: &mut Arena<'s>, hand: &[(&'static str, u8)], id: u32) -> u32 {
    let cells = out.cells.len() as u32;
    for &(piece, n) in hand {
        out.cells.push(Cell { symbol: Text::Borrowed(piece), ..Cell::default() });
        let n = out.make(format_args!("text:{n}"));
        out.cells.push(Cell { symbol: n, ..Cell::default() });
    }
    if hand.is_empty() {
        out.cells.push(Cell { symbol: Text::Borrowed("text:–"), ..Cell::default() });
    }
    let columns = out.cells.len() as u32 - cells;
    out.block(id, 0, Block::Grid { on: GridOn::Cells, keys: GridKeys::Cursor, columns, rows: 1, cells: cells..out.cells.len() as u32, column_labels: 0..0, row_labels: 0..0, arrows: 0..0 })
}

/// Weights made shares of 100, as a split's are: each at least 1, the last taking what rounding
/// leaves.
fn percent(w: &mut [u8]) {
    let total: u32 = w.iter().map(|&x| x.max(1) as u32).sum::<u32>().max(1);
    let n = w.len();
    let mut used = 0u32;
    for (i, x) in w.iter_mut().enumerate() {
        let left = n as u32 - 1 - i as u32;
        let share = if i + 1 == n { 100 - used } else { (((*x).max(1) as u32 * 100 / total).max(1)).min(100 - used - left) };
        *x = share as u8;
        used += share;
    }
}

/// bragd's marks as the contract's.
fn marks(m: bragd_boards::Marks) -> Marks {
    use bragd_boards::Marks as B;
    let mut out = Marks::NONE;
    for (b, c) in [(B::SELECTED, Marks::SELECTED), (B::TARGET, Marks::TARGET), (B::LAST, Marks::LAST), (B::CHECK, Marks::ALERT), (B::PICKABLE, Marks::PICKABLE)] {
        if m.has(b) {
            out |= c;
        }
    }
    out
}

/// `path` without the archive: the games file's own path on the disk or in an archive.
fn path_of(files: &Files) -> Result<PathBuf, Error> {
    match files.source(0) {
        Some(Source::Path(p)) => Ok(p),
        None => Err(failed("no file")),
    }
}

impl Preview for Games {
    fn open(files: Files, _kind: &str, offer: &Offer, state: Option<&[u8]>) -> Result<(Self, Kind), Error> {
        let path = path_of(&files)?;
        let format = chess::sniff(&path).ok_or_else(|| failed("no games file"))?;
        let listing = match format {
            Format::Epd => Listing::Positions(chess::read_positions(&path)?),
            Format::Book => Listing::Book,
            Format::Pgn | Format::Pdn | Format::Kif | Format::Csa | Format::Xiangqi | Format::Pbn => Listing::Games(Arc::new(Library::open(&path)?)),
            _ => return Err(failed("not a board game")),
        };
        let format = match &listing {
            Listing::Games(l) => l.format,
            _ => format,
        };
        let cfg = crate::config::Config::load().unwrap_or_default();
        let chess_cfg = &cfg.chess;
        let notation = Notation::from_config(&chess_cfg.notation);
        // The book beside the games: the file itself when it is one.
        let book = if matches!(format, Format::Pgn | Format::Epd | Format::Book) { chess::polyglot::find(&path, &chess_cfg.book) } else { None };
        let depth = chess::positions::depth_of(&chess_cfg.position_depth);
        let mut side = side::Side::new(book, depth, cfg.clone());
        if format == Format::Book {
            side.pane = Some(side::Pane::Book);
        }
        let mut g = Games {
            path,
            listing,
            format,
            texts: Texts { columns: columns(format).iter().map(|&c| heading_of(c, format)).collect(), ..Texts::new() },
            pieces: chess::pieces(notation),
            query: Query::default(),
            order: None,
            table_rev: 0,
            listed: (0, false),
            shown: None,
            line_rev: 0,
            line: vec![],
            fetched: Fetched::None,
            rows: vec![],
            proposal: None,
            waiting: None,
            side,
            deal: None,
            moves: moves::MoveText::default(),
            xline: None,
            finder: find::Finder::default(),
            read_only: false,
            notation,
            said: None,
            bridge: bridge::Texts::new(),
        };
        // A state: the game and the step it was at; or `hit:` and a Find hit's snippet.
        let state = state.and_then(|s| std::str::from_utf8(s).ok());
        let at = state.and_then(|s| {
            let (n, step) = s.split_once(' ')?;
            Some((n.parse::<u32>().ok()?, step.parse::<u32>().ok()?))
        });
        // Nothing waits for the listing here (a small packed file can unpack to gigabytes): the
        // table shows, busy, and ticks open the game once it is listed (`settle`).
        g.waiting = Some(match (at, state.and_then(|s| s.strip_prefix("hit:"))) {
            (Some((n, step)), _) => Waiting::At(n, step),
            (None, Some(snippet)) => {
                let (tx, rx) = std::sync::mpsc::channel();
                let (path, snippet) = (g.path.clone(), snippet.to_string());
                std::thread::spawn(move || {
                    let _ = tx.send(chess::games::game_of_hit(&path, &snippet));
                });
                Waiting::Hit(rx)
            }
            (None, None) => Waiting::One,
        });
        g.settle()?;
        let c = g.count();
        g.listed = (c.get(), matches!(c, Count::Exact(_)));
        Ok((g, offer.choose(&[Kind::Blocks]).unwrap_or(Kind::Blocks)))
    }

    fn open_text(_files: Files, _kind: &str) -> Result<Self, Error> {
        // Search keeps its own game readers in 2.41.0 (`docs/plugins/interactive.md`, "Find and Ask").
        Err(failed("games are read for search by their own readers"))
    }

    fn event(&mut self, event: Event<'_>) -> Result<Next, Error> {
        if event.is_input() {
            self.waiting = None;
            self.said = None;
            self.index_ask();
        }
        if self.read_only && matches!(event, Event::Press("save" | "annotated" | "index" | "index_remove" | "index_stop", _)) {
            self.said = Some(crate::t!("pick.refused"));
            return Ok(Next::View);
        }
        if let Some(r) = self.deal_event(&event).or_else(|| self.side_event(&event)) {
            return r;
        }
        Ok(match event {
            Event::Pick(TABLE, Target::Row(r)) => match self.number(r) {
                Some(n) => {
                    self.open_game(r, n)?;
                    Next::View
                }
                None => Next::Same,
            },
            Event::Pick(BOARD, Target::Cell(c, r)) => {
                let columns = self.shown.as_ref().map_or(0, |s| s.game.view().columns as u32);
                self.board(BoardEvent::Pick(r * columns + c))
            }
            Event::Pick(MOVES, Target::Item(step)) => self.board(BoardEvent::Go(step.min(u32::MAX as u64) as u32)),
            Event::Step(MOVES | BOARD, Step::Aside(n)) => self.aside(n),
            Event::Step(MOVES | BOARD, step) => self.board(match step {
                Step::By(n) => BoardEvent::Step(n.clamp(i32::MIN as i64, i32::MAX as i64) as i32),
                Step::First => BoardEvent::First,
                Step::Last | Step::Aside(_) => BoardEvent::Last,
            }),
            Event::Follow(target) => self.follow(target)?,
            Event::Choose("branch", i) => self.board(BoardEvent::Branch(i)),
            Event::Answer(a) => self.board(BoardEvent::Answer(a)),
            Event::Press("flip", _) => {
                // The evaluation bar turns with the board.
                self.side.rev = self.side.rev.wrapping_add(1);
                self.board(BoardEvent::Flip)
            }
            Event::Press("save", _) => self.propose_line(),
            Event::Press("back", _) if (self.shown.is_some() || self.deal.is_some()) && !matches!(self.listing, Listing::Book) => {
                self.shown = None;
                self.deal = None;
                Next::View
            }
            Event::Press(which @ ("prev" | "next"), _) => {
                let Some(at) = self.shown.as_ref().map(|s| s.row).or(self.deal.as_ref().map(|d| d.row)) else { return Ok(Next::Same) };
                let row = if which == "next" { at + 1 } else { at.wrapping_sub(1) };
                let Some(n) = self.number(row) else { return Ok(Next::Same) };
                self.open_game(row, n)?;
                Next::View
            }
            Event::Press("find", _) => self.find_position(),
            Event::Pick(find::FOUND, Target::Row(i)) => self.found_pick(i)?,
            Event::Press("notation", _) => {
                let n = if self.notation == Notation::Figurines { Notation::Letters } else { Notation::Figurines };
                self.set_notation(n);
                Next::View
            }
            Event::Press("move", Some(text)) => {
                if !self.play(text.trim()) {
                    self.said = Some(self.texts.move_none.clone());
                }
                Next::View
            }
            Event::Press("uncut", _) => {
                self.query.position.clear();
                self.set_query();
                Next::View
            }
            Event::Press("clear", _) => {
                self.query = Query { sort: self.query.sort, desc: self.query.desc, ..Query::default() };
                self.set_query();
                Next::View
            }
            Event::Choose("result", i) => {
                self.query.result = RESULTS.get(i as usize).copied().unwrap_or("").to_string();
                self.set_query();
                Next::View
            }
            Event::Press(which @ ("opening" | "years" | "elo"), Some(text)) => {
                if which == "elo" {
                    self.query.elo = text.trim().parse().ok();
                } else if which == "opening" {
                    self.query.opening = text.trim().to_string();
                } else {
                    let mut years = text.split(|c: char| !c.is_ascii_digit()).filter(|s| !s.is_empty()).map(|s| s.parse::<u16>().ok());
                    (self.query.from, self.query.to) = (years.next().flatten(), years.next().flatten());
                }
                self.set_query();
                Next::View
            }
            Event::Query(Some(TABLE) | None, text) => {
                self.query.player = text.trim().to_string();
                self.set_query();
                Next::View
            }
            Event::Sort(TABLE, column, desc) => {
                self.query.sort = columns(self.format).get(column as usize).copied().unwrap_or(Sort::Number);
                self.query.desc = desc;
                self.set_query();
                Next::View
            }
            Event::Tick => {
                let opened = self.settle()? | self.engine_tick() | self.find_tick() | self.index_tick();
                let c = self.count();
                let now = (c.get(), matches!(c, Count::Exact(_)));
                if now == self.listed && !opened {
                    return Ok(Next::Same);
                }
                // Listing done: a query is made again over every game.
                if now.1 && !self.listed.1 && self.order.is_some() {
                    self.set_query();
                }
                let c = self.count();
                self.listed = (c.get(), matches!(c, Count::Exact(_)));
                Next::View
            }
            _ => Next::Same,
        })
    }

    fn view<'s>(&'s self, out: &mut Arena<'s>) {
        match (&self.shown, &self.deal) {
            (Some(s), _) => self.game_view(s, out),
            (None, Some(d)) => self.deal_view(d, out),
            (None, None) => self.table_view(out),
        }
    }

    fn fetch(&mut self, block: u32, revision: u32, want: Want) -> Result<(), Error> {
        self.fetched = Fetched::None;
        if let Want::Rows(r) = &want
            && let Some(got) = self.side_fetch(block, revision, r.clone())
        {
            self.fetched = Fetched::Side(block, got?);
            return Ok(());
        }
        match (block, want) {
            (TABLE, Want::Rows(r)) => {
                if revision != self.table_rev {
                    return Err(Error::Stale);
                }
                let end = r.end.min(r.start.saturating_add(MAX_ROWS)).min(self.count().get());
                let r = r.start.min(end)..end;
                self.rows.clear();
                if let Listing::Games(l) = &self.listing {
                    for i in r.clone() {
                        if let Some(row) = self.number(i).and_then(|n| l.row(n)) {
                            self.rows.push(row);
                        }
                    }
                }
                self.fetched = Fetched::Rows(r);
            }
            (find::FOUND, Want::Rows(r)) => {
                if revision != self.finder.rev {
                    return Err(Error::Stale);
                }
                self.fetched = Fetched::Found(self.found_rows(r));
            }
            (side::EVAL_BAR, Want::Tile(..)) => {
                self.bar_fetch(revision)?;
                self.fetched = Fetched::Graph;
            }
            (side::GRAPH, Want::Tile(..)) => {
                self.graph_fetch(revision)?;
                self.fetched = Fetched::Graph;
            }
            (moves::TREE_TEXT, Want::Lines(r)) => {
                if revision != self.moves.rev {
                    return Err(Error::Stale);
                }
                self.fetched = Fetched::TreeLines(self.moves.range(r.start..r.end.min(r.start.saturating_add(super::MAX_LINES))));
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
            Fetched::Graph => out.got = super::Got::Tile(self.graph()),
            Fetched::Found(r) => {
                out.got = super::Got::Rows;
                self.found_chunk(out, r.clone());
            }
            Fetched::TreeLines(r) => {
                out.got = super::Got::Lines;
                self.tree_chunk(out, r.clone());
            }
            Fetched::Side(block, r) => {
                out.got = super::Got::Rows;
                self.side_chunk(out, *block, r.clone());
            }
            Fetched::Rows(r) => {
                out.got = super::Got::Rows;
                match &self.listing {
                    Listing::Games(_) => {
                        for row in &self.rows {
                            let first = out.lines.len() as u32;
                            for &c in columns(self.format) {
                                let number = |out: &mut Arena<'s>, n: Option<u32>| n.filter(|&n| n > 0).map_or(Text::Borrowed(""), |n| out.make(format_args!("{n}")));
                                let t = match c {
                                    Sort::Number => number(out, Some(row.n)),
                                    Sort::White => Text::Borrowed(row.white.as_str()),
                                    Sort::WhiteElo => number(out, row.white_elo.map(u32::from)),
                                    Sort::Black => Text::Borrowed(row.black.as_str()),
                                    Sort::BlackElo => number(out, row.black_elo.map(u32::from)),
                                    Sort::Result => Text::Borrowed(row.result.as_str()),
                                    Sort::Date => Text::Borrowed(row.date.as_str()),
                                    Sort::Event => Text::Borrowed(row.event.as_str()),
                                    Sort::Eco => Text::Borrowed(row.eco.as_str()),
                                    Sort::Opening => Text::Borrowed(row.opening.as_str()),
                                    Sort::Moves => number(out, Some(row.moves)),
                                };
                                out.line([Span { text: t, ..Span::default() }]);
                            }
                            out.rows.push(first..out.lines.len() as u32);
                        }
                    }
                    Listing::Book => {}
                    Listing::Positions(p) => {
                        for i in r.clone() {
                            let Some(pos) = p.get(i as usize) else { break };
                            let first = out.lines.len() as u32;
                            let n = out.make(format_args!("{}", pos.line));
                            out.line([Span { text: n, ..Span::default() }]);
                            let about = pos.fen.as_deref().map_or(pos.about.as_str(), |f| if pos.about.is_empty() { f } else { pos.about.as_str() });
                            out.line([Span { text: Text::Borrowed(about), ..Span::default() }]);
                            out.rows.push(first..out.lines.len() as u32);
                        }
                    }
                }
            }
            Fetched::Labels(r) => {
                out.got = super::Got::Lines;
                if let Some(d) = &self.deal {
                    for step in r.clone() {
                        let text = if step == 0 { Text::Borrowed(self.texts.start.as_str()) } else { Text::Borrowed(d.label(step)) };
                        out.line([Span { text, ..Span::default() }]);
                    }
                    return;
                }
                let Some(s) = &self.shown else { return };
                for step in r.clone() {
                    let text = match step {
                        0 => Text::Borrowed(self.texts.start.as_str()),
                        k => match self.line.get(k as usize - 1) {
                            Some(&n) => self.shown_san(out, s.game.label(n)),
                            None => Text::Borrowed(""),
                        },
                    };
                    out.line([Span { text, ..Span::default() }]);
                }
            }
        }
    }

    fn locked(&self) -> Option<PathBuf> {
        let Listing::Games(l) = &self.listing else { return None };
        l.progress().error.is_some_and(|e| e.contains(crate::archive::LOCKED)).then(|| self.path.clone())
    }

    fn text(&mut self, _cursor: u64, _out: &mut String) -> Result<Option<u64>, Error> {
        Ok(None)
    }

    fn proposed(&mut self, offset: u64, out: &mut Vec<u8>) -> Result<(), Error> {
        let bytes = self.proposal.as_ref().ok_or(Error::NothingProposed)?;
        let from = (offset as usize).min(bytes.len());
        out.extend_from_slice(&bytes[from..(from + MAX_CHUNK).min(bytes.len())]);
        Ok(())
    }

    fn decided(&mut self, _saved: bool) -> Result<Next, Error> {
        self.proposal = None;
        Ok(Next::Same)
    }
}

#[cfg(test)]
mod tests;
