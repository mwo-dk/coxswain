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
/// The legal moves of the position shown, as a move typed narrows them (`pick`).
const PICK: u32 = 41;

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
    /// The move asked for in shogi's, xiangqi's and draughts' notations, with an example.
    move_usi: String,
    move_iccs: String,
    move_pdn: String,
    move_none: String,
    /// A draughts variant bragd's rules do not play (`draughts_played`).
    not_played: String,
    uncut: String,
    find: String,
    contract: String,
    result: String,
    clear_line: String,
    /// What each button does, by its id, as the old views' tooltips said it.
    tips: Vec<(&'static str, String)>,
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
            move_usi: t("chess.pick_usi"),
            move_iccs: t("chess.pick_iccs"),
            move_pdn: t("chess.pick_pdn"),
            move_none: t("chess.pick_none"),
            not_played: t("draughts.not_played"),
            uncut: t("chess.index_filtered_clear"),
            find: t("chess.position_btn"),
            contract: t("bridge.col_contract"),
            result: t("chess.col_result"),
            clear_line: t("chess.line_clear"),
            tips: [
                ("back", "chess.back_tip"),
                ("flip", "chess.flip_tip"),
                ("notation", "chess.notation_tip"),
                ("find", "chess.position_tip"),
                ("clear_line", "chess.line_clear_tip"),
                ("engine", "chess.engine_tip"),
                ("review", "chess.review_tip"),
                ("review_stop", "chess.review_tip"),
                ("save", "chess.line_save_tip"),
                ("annotated", "chess.review_save_tip"),
                ("index", "chess.index_build_tip"),
                ("index_stop", "chess.index_stop_tip"),
                ("index_remove", "chess.index_remove_tip"),
                ("tree", "chess.tree_tip"),
                ("list", "chess.tree_games_tip"),
                ("browse_play", "chess.engine_browse_play_tip"),
                ("browse_back", "chess.engine_browse_back_tip"),
            ]
            .into_iter()
            .map(|(id, k)| (id, t(k)))
            .chain([("line1", 1), ("line2", 2), ("line3", 3), ("line4", 4), ("line5", 5)].map(|(id, n)| (id, crate::t!("chess.engine_line_tip", "n" => n))))
            .collect(),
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
    /// The game as read, and its moves then: the moves played since are your line, which
    /// Clear drops by reading the game again.
    format: Format,
    text: String,
    nodes: usize,
}

impl Shown {
    /// Whether moves were played here (your line), as new nodes of the game's tree.
    fn played(&self) -> bool {
        self.game.tree().is_some_and(|t| t.nodes.len() > self.nodes)
    }
}

/// A game read on a thread, as before: a packed file or one inside an archive is unpacked from
/// its start, which can take a while for a game far into it. Shown once it is read.
struct Loading {
    row: u64,
    number: u32,
    /// The step to go to once shown (a state's).
    step: u32,
    /// The game the thread reads: Page Up and Down while it reads move `number` on and leave
    /// the thread be, so a key held starts no reader per repeat; the one wanted is read next.
    reading: u32,
    rx: std::sync::mpsc::Receiver<Result<Loaded, String>>,
}

enum Loaded {
    Text(String),
    /// A bridge deal, as the games table reads it.
    Deal(chess::Game),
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
    /// Rows of the moves typed narrowed (`picks`).
    Picks(Range<u64>),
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
    /// Whether the view last drawn said busy: a tick that ends it gives a new view, so the apps
    /// stop ticking and drop their "Reading…".
    drawn_busy: std::cell::Cell<bool>,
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
    /// The whole move tree as text (`moves`).
    moves: moves::MoveText,
    notation: Notation,
    /// A line for the status bar of the next view (a move typed that fits none); gone at the
    /// next input.
    said: Option<String>,
    bridge: bridge::Texts,
    /// The game being read (`Loading`).
    loading: Option<Loading>,
    /// The games a position's query keeps, decoded from the index on a thread (thousands at a
    /// common position), as before.
    querying: Option<std::sync::mpsc::Receiver<Vec<u32>>>,
    /// The games listed when the query was last asked (`requery`).
    queried: u64,
    /// The move typed (m) that fits several: the position it was typed at and the text, which
    /// narrows the legal moves to a list to pick from (`pick`).
    picking: Option<(String, String)>,
    pick_rev: u32,
    /// Flip: kept from game to game (Page Down, the table), and by your xiangqi line's board.
    flipped: bool,
    /// The table row the cursor was on, for going back to it (Esc from a game).
    cursor: u64,
}

enum Waiting {
    /// Game `0` at step `1`, once it is listed.
    At(u32, u32),
    /// The board of a file of one game, once the listing is done.
    One,
    /// The game a Find hit's snippet is in, looked for on a thread (it may read far into the
    /// file), then opened.
    Hit(std::sync::mpsc::Receiver<Option<u32>>, StopOnDrop),
}

/// A flag set when it is dropped: the Find-hit scan stops once nothing waits for it (the
/// session closed, or the user's first input dropped the wait).
#[derive(Default)]
struct StopOnDrop(Arc<std::sync::atomic::AtomicBool>);

impl Drop for StopOnDrop {
    fn drop(&mut self) {
        self.0.store(true, std::sync::atomic::Ordering::Relaxed);
    }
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
    /// bridge (Go is its own preview). Chess, shogi, xiangqi and draughts are played by bragd's rules.
    pub fn reads(path: &Path) -> bool {
        matches!(chess::sniff(path), Some(Format::Pgn | Format::Pdn | Format::Kif | Format::Csa | Format::Epd | Format::Book | Format::Pbn))
    }

    /// The game shown's position in its family's notation (FEN, SFEN), for an engine.
    pub fn position(&self) -> Option<std::borrow::Cow<'_, str>> {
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
        // The side tables write their moves in it too.
        self.side.rev = self.side.rev.wrapping_add(1);
    }

    /// Settings were saved: an open session follows them, as the old views did: the notation,
    /// the engine, the book beside the games, the depth of an index built from here and
    /// whether every games table gets one. The desktop app calls it after a save; the terminal
    /// app leaves the preview for Settings, and a session opened after reads them itself.
    pub fn set_config(&mut self, cfg: &crate::config::Config) {
        self.set_notation(Notation::from_config(&cfg.chess.notation));
        self.side.engines.set_config(cfg.clone());
        self.side.set_config(&self.path, self.format, cfg);
        self.set_analysis(None);
        self.refresh_tree();
        self.think();
        self.index_ask_now();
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
            // A position's games still being decoded: none yet, more to come.
            (Listing::Games(_), _) if self.querying.is_some() => Count::AtLeast(0),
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

    /// Opens game `number` (table row `row`) at `step`: a games file's game is read on a thread
    /// (`Loading`), shown at a tick once read; a position or a book at once.
    fn open_game(&mut self, row: u64, number: u32, step: u32) -> Result<(), Error> {
        self.picking = None;
        let text = match &self.listing {
            Listing::Games(l) => {
                let (l, pbn) = (l.clone(), self.format == Format::Pbn);
                let (tx, rx) = std::sync::mpsc::channel();
                std::thread::spawn(move || {
                    let r = if pbn { l.game(number).map(Loaded::Deal) } else { l.text(number).map(Loaded::Text) };
                    let _ = tx.send(r.map_err(|e| e.to_string()));
                });
                self.loading = Some(Loading { row, number, step, reading: number, rx });
                return Ok(());
            }
            Listing::Book => "*\n".to_string(),
            Listing::Positions(p) => {
                let Some(fen) = p.get(number as usize).and_then(|p| p.fen.as_deref()) else {
                    self.said = Some(crate::t!("chess.no_position", "line" => p.get(number as usize).map_or(number as u64 + 1, |p| p.line as u64)));
                    return Ok(());
                };
                // The line's operations or comment as the position's comment.
                let about = p.get(number as usize).map_or("", |p| p.about.as_str()).replace(['{', '}'], "");
                let about = if about.trim().is_empty() { String::new() } else { format!("{{{}}} ", about.trim()) };
                format!("[SetUp \"1\"]\n[FEN \"{fen}\"]\n\n{about}*\n")
            }
        };
        self.loading = None;
        self.show(row, number, Format::Pgn, text, step);
        Ok(())
    }

    /// Takes the game read on its thread and shows it; true when it did (or said why not).
    fn load_tick(&mut self) -> bool {
        let Some(l) = &self.loading else { return false };
        let r = match l.rx.try_recv() {
            Ok(r) => r,
            Err(std::sync::mpsc::TryRecvError::Empty) => return false,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => Err(crate::t!("chess.no_games")),
        };
        let Some(Loading { row, number, step, reading, .. }) = self.loading.take() else { return false };
        if reading != number {
            // Paged on while it read: the game wanted now is read instead.
            if let Err(e) = self.open_game(row, number, step) {
                self.said = Some(e.to_string());
            }
            return false;
        }
        match r {
            Ok(Loaded::Text(text)) => self.show(row, number, self.format, text, step),
            Ok(Loaded::Deal(game)) => {
                self.leave_game(true);
                self.shown = None;
                let mut d = bridge::Deal::open(number, row, game);
                d.go(step);
                self.line.clear();
                self.line.extend_from_slice(d.tricks());
                self.line_rev = self.line_rev.wrapping_add(1);
                self.deal = Some(d);
            }
            Err(e) => self.said = Some(e),
        }
        true
    }

    /// Shows a game read: the last game's review, your line and its move text go with it.
    fn show(&mut self, row: u64, number: u32, format: Format, text: String, step: u32) {
        self.leave_game(true);
        self.deal = None;
        let mut game = Game::open(format, text.as_bytes());
        if self.flipped {
            game.apply(BoardEvent::Flip);
        }
        let start = game.position().into_owned();
        let nodes = game.tree().map_or(0, |t| t.nodes.len());
        self.shown = Some(Shown { number, row, game, start, format, text, nodes });
        self.moves.clear();
        self.line_rev = self.line_rev.wrapping_add(1);
        self.follow_line();
        self.position_changed();
        if step > 0 {
            self.board(BoardEvent::Go(step));
        }
    }

    /// Leaves the game shown, for another (`another`) or for the table: its review stops and is
    /// dropped, so it never pairs with another game; with no game shown the engine stops too.
    fn leave_game(&mut self, another: bool) {
        self.side.engines.leave(another);
        self.set_review(None);
        self.picking = None;
        if !another {
            self.set_analysis(None);
            self.finder.found = None;
        }
    }

    /// Clear (c): your line dropped, as before: the game read again, at the last of its own
    /// moves on the way to the one shown.
    fn clear_line(&mut self) -> Next {
        let Some(s) = &self.shown else { return Next::Same };
        if !s.played() {
            return Next::Same;
        }
        let (v, nodes) = (s.game.view(), s.nodes);
        let back = v.line[..v.step as usize].iter().take_while(|&&n| (n as usize) < nodes).count() as u32;
        let flipped = v.flipped;
        let mut game = Game::open(s.format, s.text.as_bytes());
        // The way to the move shown, through its variations, as the game had it.
        let path: Vec<u32> = v.line[..back as usize].to_vec();
        for n in path {
            let g = game.view();
            let e = match g.branches.iter().position(|&b| b == n) {
                Some(i) => BoardEvent::Branch(i as u32),
                None if g.line.get(g.step as usize) == Some(&n) => BoardEvent::Step(1),
                None => break,
            };
            game.apply(e);
        }
        if flipped {
            game.apply(BoardEvent::Flip);
        }
        if let Some(s) = &mut self.shown {
            s.game = game;
        }
        self.moves.clear();
        self.follow_line();
        self.position_changed();
        Next::View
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

    /// False for a draughts game of a variant bragd's rules do not play: only international,
    /// English and Brazilian are (bragd-boards' `Game::draughts`); true for every other game.
    fn draughts_played(&self) -> bool {
        let Some(s) = &self.shown else { return true };
        if s.game.family() != bragd_boards::Family::Draughts {
            return true;
        }
        s.game.tree().is_none_or(|t| {
            let v = bragd_gamefiles::draughts::variant(t);
            matches!((v.kind, v.width, v.height), (20, 10, 10) | (21, 8, 8) | (26, 8, 8))
        })
    }

    /// The index `Pick` takes for the piece in column `c` of the hand shown at the top (or the
    /// bottom): the board's cells, then the first player's hand and the second's.
    fn hand_index(&self, top: bool, c: u32) -> Option<u32> {
        let v = self.shown.as_ref()?.game.view();
        let second = top != v.flipped;
        let at = c / 2;
        let before = if second { v.hands[0].len() } else { 0 };
        (at < v.hands[usize::from(second)].len() as u32).then(|| (v.cells.len() + before) as u32 + at)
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

    /// The legal moves of the position shown that `typed` starts (in English SAN, as shown, or
    /// in UCI; `x`, `+` and `=` need not be typed), as the old move list narrowed them.
    fn pick_list(&self, typed: &str) -> Vec<chess::play::Played> {
        let Some(fen) = self.position() else { return vec![] };
        let bare = |s: &str| s.chars().filter(|c| !"x+#=-".contains(*c)).collect::<String>().to_lowercase();
        let want = bare(typed);
        chess::play::moves(&fen)
            .into_iter()
            .filter(|m| want.is_empty() || [bare(&m.san), bare(&chess::show_san(&m.san, &self.pieces)), m.uci.clone()].iter().any(|s| s.starts_with(&want)))
            .collect()
    }

    /// The moves typed (m) narrowed, while the position they were typed at is shown.
    fn picks(&self) -> Option<Vec<chess::play::Played>> {
        let (fen, typed) = self.picking.as_ref()?;
        (self.side.browsed().is_none() && self.position().is_some_and(|p| p == fen.as_str())).then(|| self.pick_list(typed))
    }

    /// A move typed (m): played when it is one (or the only one it starts); several it starts
    /// are listed to pick from, their squares lit; none, said.
    fn move_typed(&mut self, typed: &str) -> Next {
        self.picking = None;
        if !typed.is_empty() && self.play(typed) {
            return Next::View;
        }
        // The other families take the move whole (USI, ICCS, PDN), with no list to narrow.
        if self.shown.as_ref().is_some_and(|s| s.game.family() != bragd_boards::Family::Chess) {
            self.said = Some(if self.draughts_played() { self.texts.move_none.clone() } else { self.texts.not_played.clone() });
            return Next::View;
        }
        let list = self.pick_list(typed);
        match list.as_slice() {
            [] if typed.is_empty() => self.said = Some(crate::t!("chess.no_moves")),
            [] => self.said = Some(self.texts.move_none.clone()),
            [one] => {
                let uci = one.uci.clone();
                self.play(&uci);
            }
            _ => {
                let fen = self.position().map(|p| p.into_owned()).unwrap_or_default();
                self.picking = Some((fen, typed.to_string()));
                self.pick_rev = self.pick_rev.wrapping_add(1);
            }
        }
        Next::View
    }

    /// A move of the narrowed list picked: played.
    fn pick_play(&mut self, i: u64) -> Next {
        let Some(m) = self.picks().and_then(|l| l.into_iter().nth(i as usize)) else { return Next::Same };
        self.picking = None;
        self.play(&m.uci);
        Next::View
    }

    /// Whether ← → go between the positions of an EPD or FEN file: no move is played on the one
    /// shown (then they step that line, as before, until Clear).
    fn between_positions(&self) -> bool {
        matches!(self.listing, Listing::Positions(_)) && self.shown.as_ref().is_some_and(|s| s.game.view().line.is_empty())
    }

    /// The position before or after the one shown, or the first or last; one with no position
    /// on its line is passed over.
    fn position_step(&mut self, step: Step) -> Result<Next, Error> {
        let (Listing::Positions(p), Some(s)) = (&self.listing, &self.shown) else { return Ok(Next::Same) };
        let (n, at) = (p.len() as i64, s.row as i64);
        let (mut to, by) = match step {
            Step::By(k) => (at.saturating_add(k), k.signum()),
            Step::First => (0, 1),
            Step::Last => (n - 1, -1),
            Step::Aside(_) => return Ok(Next::Same),
        };
        if by == 0 {
            return Ok(Next::Same);
        }
        to = to.clamp(0, (n - 1).max(0));
        let fen = |i: i64| (0..n).contains(&i) && p[i as usize].fen.is_some();
        let from = to;
        while (0..n).contains(&to) && !fen(to) {
            to += by;
        }
        // None further that way (lines with no position at the end): the last one there is.
        if !fen(to) {
            to = from;
            while to != at && !fen(to) {
                to -= by;
            }
        }
        if !fen(to) || to == at {
            return Ok(Next::Same);
        }
        self.open_game(to as u64, to as u32, 0)?;
        Ok(Next::View)
    }

    /// Opens what [`Waiting`] waits for once the table has it; true when it opened a game.
    fn settle(&mut self) -> Result<bool, Error> {
        // A Find hit's game, once found: then opened as a state's game is.
        if let Some(Waiting::Hit(rx, _)) = &self.waiting {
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
            // A file of one game on its board; an EPD or FEN file on its first position.
            Waiting::One if done && (games == 1 || games > 0 && matches!(self.listing, Listing::Positions(_))) => Some((0, 0)),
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
        self.open_game(row, n, step)?;
        Ok(true)
    }

    /// The table made again for the query: at once, or for a position on a thread (`querying`).
    fn set_query(&mut self) {
        self.querying = None;
        let all = self.query == Query::default();
        self.order = match &self.listing {
            Listing::Games(l) if !all => {
                self.queried = l.progress().games as u64;
                if self.query.position.trim().is_empty() {
                    Some(l.query(&self.query))
                } else {
                    let (l, q) = (l.clone(), self.query.clone());
                    let (tx, rx) = std::sync::mpsc::channel();
                    std::thread::spawn(move || {
                        let _ = tx.send(l.query(&q));
                    });
                    self.querying = Some(rx);
                    Some(vec![])
                }
            }
            _ => None,
        };
        self.table_rev = self.table_rev.wrapping_add(1);
        self.reseat();
    }

    /// The game shown (and one being read) found again in the table's order made anew, so Page
    /// Up and Down go to its neighbours and "Game n of N" counts right.
    fn reseat(&mut self) {
        let order = &self.order;
        let find = |n: u32| match order {
            Some(o) => o.iter().position(|&g| g == n).map(|i| i as u64),
            None => Some(n as u64),
        };
        if let Some(s) = &mut self.shown
            && let Some(r) = find(s.number)
        {
            s.row = r;
        }
        if let Some(d) = &mut self.deal
            && let Some(r) = find(d.number)
        {
            d.row = r;
        }
        if let Some(l) = &mut self.loading
            && let Some(r) = find(l.number)
        {
            l.row = r;
        }
    }

    /// Takes a position's games decoded on their thread; true when it did.
    fn query_tick(&mut self) -> bool {
        let Some(rx) = &self.querying else { return false };
        let order = match rx.try_recv() {
            Ok(order) => order,
            Err(std::sync::mpsc::TryRecvError::Empty) => return false,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => vec![],
        };
        self.querying = None;
        self.order = Some(order);
        self.table_rev = self.table_rev.wrapping_add(1);
        self.reseat();
        true
    }

    /// A filtered table grows with the file as it is read, as before: the query is asked again
    /// each time the file has doubled its games, and once over all of them when it is read.
    fn requery(&mut self) -> bool {
        let Listing::Games(l) = &self.listing else { return false };
        if self.order.is_none() || self.querying.is_some() {
            return false;
        }
        let p = l.progress();
        let games = p.games as u64;
        if games > self.queried && (p.done || games >= self.queried.max(500).saturating_mul(2)) {
            self.set_query();
            return true;
        }
        false
    }

    /// The played line as a new file: the game up to the position shown, through the variation
    /// it is in; a draughts game as PDN.
    fn propose_line(&mut self) -> Next {
        let Some(s) = self.shown.as_ref().filter(|s| s.game.family() != bragd_boards::Family::Shogi) else { return Next::Same };
        let v = s.game.view();
        if v.step == 0 {
            self.said = Some(crate::t!("chess.line_none"));
            return Next::View;
        }
        let (text, name) = if s.game.family() == bragd_boards::Family::Draughts {
            let Some(text) = s.game.line_text() else { return Next::Same };
            let name = chess::play::save_name(&self.path, "line", 1);
            (text, format!("{}.pdn", name.strip_suffix(".pgn").unwrap_or(&name)))
        } else {
            let sans: Vec<String> = v.line[..v.step as usize].iter().map(|&n| s.game.label(n).to_string()).collect();
            (chess::play::line_pgn(&v.tags, &s.start, &sans), chess::play::save_name(&self.path, "line", 1))
        };
        let text = text.into_bytes();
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
        f.next()?;
        let key = match s.game.family() {
            bragd_boards::Family::Chess => if f.next()? == "b" { "chess.black_to_move" } else { "chess.white_to_move" },
            bragd_boards::Family::Xiangqi => if f.next()? == "b" { "chess.black_to_move" } else { "xiangqi.red_to_move" },
            // SFEN: `b` Sente (Black) to move, `w` Gote.
            bragd_boards::Family::Shogi => if f.next()? == "w" { "shogi.gote_to_move" } else { "shogi.sente_to_move" },
            // The FEN's side token, as for chess (#1566): the first token is the placement.
            bragd_boards::Family::Draughts => if f.next()? == "b" { "chess.black_to_move" } else { "chess.white_to_move" },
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
        // The result filter: none for bridge, whose result is tricks; draughts' results as
        // PDN writes them too, as before.
        let result = (matches!(self.listing, Listing::Games(_)) && self.format != Format::Pbn).then(|| {
            let id = out.text("result");
            let label = out.text(self.texts.result.as_str());
            let options = if self.format == Format::Pdn {
                out.texts([self.texts.results[0].as_str(), "2-0 · 1-0", "0-2 · 0-1", "1-1 · ½-½"])
            } else {
                out.texts(self.texts.results.iter().map(String::as_str))
            };
            let chosen = RESULTS.iter().position(|r| *r == self.query.result).unwrap_or(0) as u32;
            out.block(RESULT, 0, Block::Choice { id, label, options, chosen })
        });
        let positions = matches!(self.listing, Listing::Positions(_));
        let columns = if positions { out.texts(self.texts.position_columns.iter().map(String::as_str)) } else { out.texts(self.texts.columns.iter().map(String::as_str)) };
        // The order as it is, # up too, so S goes on from it to the next one, as before.
        let sorted = (!positions).then(|| (self::columns(self.format).iter().position(|&c| c == self.query.sort).unwrap_or(0) as u32, self.query.desc));
        // The player filter now, so the query box shows it (after Back too).
        let query = (!positions).then(|| out.text(self.query.player.as_str()));
        let table = out.block(TABLE, self.table_rev, Block::Table { columns, rows: self.count(), sorted, query });
        let kids = out.children.len() as u32;
        out.children.push(filters);
        out.children.extend(result);
        out.children.push(table);
        let n = out.children.len() as u32 - kids;
        let shares = out.shares.len() as u32;
        out.shares.extend(if n == 3 { &[5u8, 5, 90][..] } else { &[10u8, 90][..] });
        out.blocks[root as usize].block = Block::Split { across: false, children: kids..kids + n, shares: shares..shares + n };
        out.head.title = Text::Borrowed(self.path.file_name().and_then(|n| n.to_str()).unwrap_or_default());
        out.head.busy = self.busy_now();
        self.drawn_busy.set(out.head.busy);
        out.head.focus = Some((table, Target::Row(self.cursor)));
        out.head.status = self.table_status(out);
    }

    fn count_exact(&self) -> bool {
        matches!(self.count(), Count::Exact(_))
    }

    /// The table's status line: how far the reading has come, where it stopped, or how many
    /// games show of how many.
    fn table_status<'s>(&self, out: &mut Arena<'s>) -> Text<'s> {
        let Listing::Games(l) = &self.listing else {
            return match (&self.said, self.loading.is_some()) {
                (Some(said), _) => out.make(format_args!("{said}")),
                (None, true) => out.make(format_args!("{}", crate::t!("common.loading"))),
                (None, false) => Text::Borrowed(""),
            };
        };
        let p = l.progress();
        // How many, how far the reading has come, the filter, the order, the index.
        let mut text = crate::t!("chess.games", "shown" => self.count().get(), "total" => p.games);
        if self.loading.is_some() || self.querying.is_some() {
            text = format!("{} · {text}", crate::t!("common.loading"));
        }
        if !p.done {
            text = format!("{text} · {}", crate::t!("chess.reading", "percent" => p.read * 100 / p.size.max(1)));
        } else if self.count_exact() && self.count().get() == 0 {
            text = format!("{} · {text}", crate::t!("chess.no_games"));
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

    /// The buttons from `start` on get what they do as their tips (`Texts::tips`).
    fn tips<'s>(&'s self, out: &mut Arena<'s>, start: u32) {
        for i in start as usize..out.buttons.len() {
            let tip = self.texts.tips.iter().find(|(t, _)| *t == out.str(&out.buttons[i].id));
            if let Some((_, tip)) = tip {
                out.buttons[i].tip = Text::Borrowed(tip.as_str());
            }
        }
    }

    fn filter_buttons<'s>(&'s self, out: &mut Arena<'s>) -> u32 {
        let start = out.buttons.len() as u32;
        if matches!(self.listing, Listing::Games(_)) {
            // Bridge's opening is its contract.
            let opening = if self.format == Format::Pbn { &self.texts.contract } else { &self.texts.opening };
            // Each prompt starts with the filter now, to change, as before.
            let q = &self.query;
            let years = match (q.from, q.to) {
                (None, None) => String::new(),
                (a, b) => format!("{}-{}", a.map(|y| y.to_string()).unwrap_or_default(), b.map(|y| y.to_string()).unwrap_or_default()),
            };
            let years = out.make(format_args!("{years}"));
            let elo = out.make(format_args!("{}", q.elo.map(|e| e.to_string()).unwrap_or_default()));
            // Draughts, xiangqi and shogi games have no opening named; bridge no ratings: no
            // filter for them, as before.
            let no_opening = matches!(self.format, Format::Pdn | Format::Kif | Format::Csa | Format::Xiangqi);
            let filters = [("opening", opening, "o", Text::Borrowed(q.opening.as_str())), ("years", &self.texts.years, "y", years), ("elo", &self.texts.elo, "e", elo)];
            for (id, label, key, value) in filters.into_iter().filter(|f| !(f.0 == "opening" && no_opening || f.0 == "elo" && self.format == Format::Pbn)) {
                out.buttons.push(Button { id: id.into(), label: label.as_str().into(), key: key.into(), enabled: true, prompt: label.as_str().into(), value, ..Button::default() });
            }
            // The result filter goes round with r, as before; bridge has none.
            if self.format != Format::Pbn {
                out.buttons.push(Button { id: "result_next".into(), label: self.texts.result.as_str().into(), key: "r".into(), enabled: true, ..Button::default() });
            }
            let any = Query { sort: self.query.sort, desc: self.query.desc, ..Query::default() } != self.query;
            out.buttons.push(Button { id: "clear".into(), label: self.texts.clear.as_str().into(), key: "c".into(), enabled: any, ..Button::default() });
            if !self.query.position.is_empty() {
                out.buttons.push(Button { id: "uncut".into(), label: self.texts.uncut.as_str().into(), enabled: true, ..Button::default() });
            }
            self.index_buttons(out);
            self.tips(out, start);
        }
        out.block(FILTERS, 0, Block::Buttons { buttons: start..out.buttons.len() as u32 })
    }

    fn game_view<'s>(&'s self, s: &'s Shown, out: &mut Arena<'s>) {
        let v = s.game.view();
        let root = out.block(ROOT, 0, Block::Split { across: true, children: 0..0, shares: 0..0 });
        // The board: the game's, or an engine line's being stepped through.
        let b = self.side.browsed().unwrap_or(v);
        // Shogi: the pieces in hand above the board (the player at the top's) and below it,
        // from the start, empty or not: the board never moves into a new part at the first
        // capture, which took its keys in the desktop app (#1566).
        let hands = s.game.family() == bragd_boards::Family::Shogi;
        let left = hands.then(|| out.block(LEFT, 0, Block::Split { across: false, children: 0..0, shares: 0..0 }));
        // Each hand named, as before: Gote's at the top, Sente's below (the other way flipped).
        let (sente, gote) = (crate::t!("shogi.in_hand_sente"), crate::t!("shogi.in_hand_gote"));
        let (top_label, bottom_label) = if v.flipped { (sente, gote) } else { (gote, sente) };
        let top = hands.then(|| hand_grid(out, &v.hands[usize::from(!v.flipped)], s.game.hand_marks()[usize::from(!v.flipped)], HANDS, top_label));
        let cells = out.cells.len() as u32;
        let family = s.game.family();
        out.cells.extend(b.cells.iter().map(|c| Cell { symbol: Text::Borrowed(c.piece.unwrap_or("")), marks: board_marks(c.marks, family), ..Cell::default() }));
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
        // The moves typed narrowed (chess): the squares they go to lit, as the old list lit the
        // one chosen.
        let picks = self.picks();
        for m in picks.iter().flatten() {
            let i = (7 - m.to as u32 / 8) * 8 + m.to as u32 % 8;
            let i = if b.flipped { 63 - i } else { i };
            if let Some(c) = out.cells.get_mut((cells + i) as usize) {
                c.marks |= Marks::TARGET;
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
        // The keys go to the board itself, not to the part that holds it and the hands (#1566).
        let grid = board;
        let board = match (left, top) {
            (Some(left), Some(top)) => {
                let bottom = hand_grid(out, &v.hands[usize::from(v.flipped)], s.game.hand_marks()[usize::from(v.flipped)], HANDS_BOTTOM, bottom_label);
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
        // The evaluation as a bar beside the board, as tall as it, White's share from below
        // (from above when flipped), as before.
        let bar = self.eval_now().map(|cp| {
            let tip = out.make(format_args!("{}", chess::review::shown(cp)));
            let regions = out.regions.len() as u32;
            out.regions.push(crate::preview::Region { x: 0, y: 0, width: side::BAR_WIDTH, height: side::BAR_HEIGHT, tip: tip.clone() });
            let alt = out.text(tip);
            let regions = regions..out.regions.len() as u32;
            out.block(side::EVAL_BAR, self.side.rev, Block::Picture { width: side::BAR_WIDTH, height: side::BAR_HEIGHT, source: crate::preview::PictureSource::Tiles(None), alt, regions })
        });
        // The tags.
        let pairs = out.pairs.len() as u32;
        out.pairs.extend(v.tags.iter().map(|(k, val)| (Text::Borrowed(k.as_str()), Text::Borrowed(val.as_str()))));
        kids.push(out.block(HEADER, 0, Block::Fields { pairs: pairs..out.pairs.len() as u32, roles: 0..0 }));
        shares.push(20);
        // The moves: step 0 is the start, step n after the line's n-th move.
        kids.push(out.block(MOVES, self.line_rev, Block::Timeline { steps: Count::Exact(v.line.len() as u64 + 1), current: v.step as u64 }));
        shares.push(20);
        if s.game.tree().is_some() {
            let language = out.text("");
            kids.push(out.block(moves::TREE_TEXT, self.moves.rev, Block::Text { lines: self.moves.count(), language, wrap: true, header: None }));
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
        let pick = picks.as_ref().map(|l| {
            let columns = out.texts([self.texts.move_label.as_str(), "UCI"]);
            let t = out.block(PICK, self.pick_rev, Block::Table { columns, rows: Count::Exact(l.len() as u64), sorted: None, query: None });
            kids.push(t);
            shares.push(20);
            t
        });
        self.side_blocks(s, out, &mut kids, &mut shares);
        let found = self.found_blocks(out, &mut kids, &mut shares);
        let start = out.buttons.len() as u32;
        let list = self.count().get() > 1;
        // Esc closes what is open over the game first; in a file of one game, only that.
        let open = pick.is_some() || self.finder.found.is_some() || self.side.browsed().is_some() || (self.side.pane.is_some() && !matches!(self.listing, Listing::Book));
        let mut button = |id: &'static str, label: &'s str, key: &'static str, enabled: bool, prompt: &'s str| {
            out.buttons.push(Button { id: id.into(), label: label.into(), key: key.into(), enabled, prompt: prompt.into(), ..Button::default() });
        };
        // The keys the games view had: the board and the buttons leave s, n, p and Page Up and
        // Down to them (`preview_keys::taken_by`), and Esc goes back to the table.
        if list || open {
            button("back", &self.texts.back, "esc", true, "");
        }
        if list {
            button("prev", &self.texts.prev, "pageup", s.row > 0, "");
            button("next", &self.texts.next, "pagedown", s.row + 1 < self.count().get(), "");
        }
        button("flip", &self.texts.flip, "f", true, "");
        if s.game.family() == bragd_boards::Family::Chess {
            button("notation", &self.texts.notation, "n", true, "");
        }
        // The prompt names the family's notation, with an example.
        let prompt = match s.game.family() {
            bragd_boards::Family::Shogi => Some(&self.texts.move_usi),
            bragd_boards::Family::Xiangqi => Some(&self.texts.move_iccs),
            bragd_boards::Family::Draughts => Some(&self.texts.move_pdn),
            bragd_boards::Family::Chess => Some(&self.texts.move_prompt),
            bragd_boards::Family::Go => None,
        };
        if let Some(prompt) = prompt {
            button("move", &self.texts.move_label, "m", true, prompt);
        }
        if s.game.family() == bragd_boards::Family::Chess {
            button("find", &self.texts.find, "p", true, "");
        }
        if s.game.family() != bragd_boards::Family::Shogi {
            button("save", &self.texts.save, "s", true, "");
        }
        // Your line dropped, as before.
        if s.played() {
            button("clear_line", &self.texts.clear_line, "c", true, "");
        }
        self.side_buttons(out);
        self.tips(out, start);
        kids.push(out.block(BUTTONS, 0, Block::Buttons { buttons: start..out.buttons.len() as u32 }));
        shares.push(10);
        percent(&mut shares);
        let k = out.children.len() as u32;
        out.children.extend(&kids);
        let sh = out.shares.len() as u32;
        out.shares.extend(&shares);
        out.blocks[side as usize].block = Block::Split { across: false, children: k..k + kids.len() as u32, shares: sh..sh + shares.len() as u32 };
        let k = out.children.len() as u32;
        let sh = out.shares.len() as u32;
        match bar {
            Some(bar) => {
                out.children.extend([board, bar, side]);
                out.shares.extend([53, 2, 45]);
            }
            None => {
                out.children.extend([board, side]);
                out.shares.extend([55, 45]);
            }
        }
        let n = out.children.len() as u32 - k;
        out.blocks[root as usize].block = Block::Split { across: true, children: k..k + n, shares: sh..sh + n };
        if !v.options.is_empty() {
            // A draughts capture with several paths: each path's squares, in PDN, not the
            // piece, which is the same for all of them.
            let draughts = s.game.family() == bragd_boards::Family::Draughts;
            let options = if draughts {
                let paths: Vec<Text> = (0..v.options.len() as u32).map(|i| out.make(format_args!("{}", s.game.option_text(i).unwrap_or_default()))).collect();
                out.texts(paths)
            } else {
                out.texts(v.options.iter().copied())
            };
            let question = if draughts { &self.texts.move_prompt } else { &self.texts.promote };
            out.head.ask = Some(Ask { question: question.as_str().into(), options });
        }
        let tag = |k: &str| v.tags.iter().find(|(t, _)| t.eq_ignore_ascii_case(k)).map_or("", |(_, v)| v.as_str());
        // Xiangqi names its first player Red.
        let first = if tag("White").is_empty() { tag("Red") } else { tag("White") };
        out.head.title = out.make(format_args!("{first} – {}", tag("Black")));
        out.head.focus = Some(match pick.or(found) {
            Some(t) => (t, Target::Row(0)),
            None => (grid, Target::Cell(0, 0)),
        });
        out.head.busy = self.busy_now();
        self.drawn_busy.set(out.head.busy);
        // Which game (or position) of how many, then the engine line stepped through or the
        // review, as before.
        let n = s.row.saturating_add(1);
        let mut of = match self.listing {
            Listing::Positions(_) => crate::t!("chess.position_of", "n" => n, "total" => self.count().get()),
            _ => crate::t!("chess.game_of", "n" => n, "total" => self.count().get()),
        };
        if let Some(more) = self.side.browsing().or_else(|| self.side.reviewing()) {
            of = format!("{of} · {more}");
        }
        if self.loading.is_some() {
            of = format!("{} · {of}", crate::t!("common.loading"));
        }
        out.head.status = match &self.said {
            Some(said) => out.make(format_args!("{said} · {of}")),
            None => out.make(format_args!("{of}")),
        };
        out.state.extend_from_slice(format!("{} {}", s.number, v.step).as_bytes());
    }
}

/// One player's pieces in hand as a row: each piece, then its count (`text:2`), both marked as
/// bragd marks the piece (droppable, picked); `–` for none.
fn hand_grid<'s>(out: &mut Arena<'s>, hand: &[(&'static str, u8)], marked: &[bragd_boards::Marks], id: u32, label: String) -> u32 {
    let cells = out.cells.len() as u32;
    for (i, &(piece, n)) in hand.iter().enumerate() {
        let m = marked.get(i).map_or(Marks::NONE, |&m| marks(m));
        out.cells.push(Cell { symbol: Text::Borrowed(piece), marks: m, ..Cell::default() });
        let n = out.make(format_args!("text:{n}"));
        // The count is not marked pickable: one mark per piece.
        out.cells.push(Cell { symbol: n, marks: Marks(m.0 & !Marks::PICKABLE.0), ..Cell::default() });
    }
    if hand.is_empty() {
        out.cells.push(Cell { symbol: Text::Borrowed("text:–"), ..Cell::default() });
    }
    let columns = out.cells.len() as u32 - cells;
    let label = out.make(format_args!("{label}"));
    let row_labels = out.texts([label]);
    out.block(id, 0, Block::Grid { on: GridOn::Cells, keys: GridKeys::Cursor, columns, rows: 1, cells: cells..out.cells.len() as u32, column_labels: 0..0, row_labels, arrows: 0..0 })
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

/// A board square's marks: bragd's, the pieces the side to move can pick only where the docs
/// promise them (shogi, draughts, xiangqi; their pieces in hand too). Both apps draw a pickable
/// cell, so chess keeps its plain board (#1566).
fn board_marks(m: bragd_boards::Marks, family: bragd_boards::Family) -> Marks {
    use bragd_boards::Family as F;
    let out = marks(m);
    if matches!(family, F::Shogi | F::Draughts | F::Xiangqi) { out } else { Marks(out.0 & !Marks::PICKABLE.0) }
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
        Some(Source::Memory(_)) | None => Err(failed(crate::t!("chess.no_games"))),
    }
}

impl Games {
    /// Whether the view shown is still waiting for something: the apps tick while it is.
    fn busy_now(&self) -> bool {
        let base = !self.count_exact() || self.loading.is_some();
        if self.deal.is_some() {
            base
        } else if self.shown.is_some() {
            base || self.side.engines.busy() || self.finder.busy() || self.index_busy()
        } else {
            base || self.waiting.is_some() || self.index_busy()
        }
    }
}

impl Preview for Games {
    fn open(files: Files, _kind: &str, offer: &Offer, state: Option<&[u8]>) -> Result<(Self, Kind), Error> {
        let path = path_of(&files)?;
        let format = chess::sniff(&path).ok_or_else(|| failed(crate::t!("chess.no_games")))?;
        let listing = match format {
            Format::Epd => Listing::Positions(chess::read_positions(&path)?),
            Format::Book => Listing::Book,
            Format::Pgn | Format::Pdn | Format::Kif | Format::Csa | Format::Xiangqi | Format::Pbn => Listing::Games(Arc::new(Library::open(&path)?)),
            _ => return Err(failed(crate::t!("chess.no_games"))),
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
            drawn_busy: std::cell::Cell::new(false),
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
            finder: find::Finder::default(),
            read_only: false,
            notation,
            said: None,
            bridge: bridge::Texts::new(),
            loading: None,
            querying: None,
            queried: 0,
            picking: None,
            pick_rev: 0,
            flipped: false,
            cursor: 0,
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
                let stop = StopOnDrop::default();
                let flag = stop.0.clone();
                std::thread::spawn(move || {
                    let _ = tx.send(chess::games::game_of_hit_until(&path, &snippet, &flag));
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
        // Search keeps its own game readers in 2.41.0 (`docs/plugins/interactive.md`, "Find and Ask").
        Err(failed("games are read for search by their own readers"))
    }

    fn event(&mut self, event: Event<'_>) -> Result<Next, Error> {
        // An ask of the index started from idle by this event needs ticks: a view says busy.
        let idle = self.side.index_asking.is_none();
        let next = self.handle(event)?;
        Ok(if next == Next::Same && idle && self.side.index_asking.is_some() { Next::View } else { next })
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
            (PICK, Want::Rows(r)) => {
                if revision != self.pick_rev {
                    return Err(Error::Stale);
                }
                let n = self.picks().map_or(0, |l| l.len()) as u64;
                let end = r.end.min(n);
                self.fetched = Fetched::Picks(r.start.min(end)..end);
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
            Fetched::Picks(r) => {
                out.got = super::Got::Rows;
                let picks = self.picks().unwrap_or_default();
                for m in picks.get(r.start as usize..r.end as usize).unwrap_or_default() {
                    let first = out.lines.len() as u32;
                    let t = self.shown_san(out, &m.san);
                    out.line([Span { text: t, ..Span::default() }]);
                    let t = out.make(format_args!("{}", m.uci));
                    out.line([Span { text: t, role: crate::preview::Role::Dim, link: None }]);
                    out.rows.push(first..out.lines.len() as u32);
                }
            }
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

impl Games {
    /// An event, as `Preview::event` takes it.
    fn handle(&mut self, event: Event<'_>) -> Result<Next, Error> {
        if event.is_input() {
            self.waiting = None;
            self.said = None;
            self.index_ask();
        }
        if self.read_only && matches!(event, Event::Press("save" | "annotated" | "index" | "index_remove" | "index_stop", _)) {
            self.said = Some(crate::t!("pick.refused"));
            return Ok(Next::View);
        }
        // Esc closes what is open over the game first, as before: the moves typed narrowed, the
        // games found; then (the side's) an engine line; then the tree.
        if let Event::Press("back", _) = event {
            if self.picking.take().is_some() {
                return Ok(Next::View);
            }
            if self.finder.found.take().is_some() {
                return Ok(Next::View);
            }
        }
        if let Some(r) = self.deal_event(&event).or_else(|| self.side_event(&event)) {
            return r;
        }
        Ok(match event {
            Event::Pick(TABLE, Target::Row(r)) => match self.number(r) {
                Some(n) => {
                    self.open_game(r, n, 0)?;
                    Next::View
                }
                None => Next::Same,
            },
            // A cell the app names is checked against the board, never taken on trust.
            Event::Pick(BOARD, Target::Cell(c, r)) => {
                let (columns, rows) = self.shown.as_ref().map_or((0, 0), |s| (s.game.view().columns as u32, s.game.view().rows as u32));
                match r.checked_mul(columns).and_then(|i| i.checked_add(c)) {
                    // A draughts variant that is not played: said, as nothing can be picked.
                    Some(_) if c < columns && r < rows && !self.draughts_played() => {
                        self.said = Some(self.texts.not_played.clone());
                        Next::View
                    }
                    Some(i) if c < columns && r < rows => self.board(BoardEvent::Pick(i)),
                    _ => Next::Same,
                }
            }
            // A piece in hand (shogi) picked: past the board's cells, the first player's hand
            // first, a piece being two cells (it and its count).
            Event::Pick(h @ (HANDS | HANDS_BOTTOM), Target::Cell(c, _)) => match self.hand_index(h == HANDS, c) {
                Some(i) => self.board(BoardEvent::Pick(i)),
                None => Next::Same,
            },
            // Enter on the board: an engine line stepped through is played up to the move shown.
            Event::Pick(BOARD, Target::Item(_)) => match self.side_event(&Event::Press("browse_play", None)) {
                Some(r) => r?,
                None => Next::Same,
            },
            Event::Pick(PICK, Target::Row(i)) => self.pick_play(i),
            // An EPD or FEN file: ← → Home End go from position to position while no move is
            // played on it, as before.
            Event::Step(MOVES | BOARD, step) if self.between_positions() => self.position_step(step)?,
            Event::Pick(MOVES, Target::Item(step)) => self.board(BoardEvent::Go(step.min(u32::MAX as u64) as u32)),
            Event::Step(MOVES | BOARD, Step::Aside(n)) => self.aside(n),
            Event::Step(MOVES | BOARD, step) => self.board(match step {
                Step::By(n) => BoardEvent::Step(n.clamp(i32::MIN as i64, i32::MAX as i64) as i32),
                Step::First => BoardEvent::First,
                Step::Last | Step::Aside(_) => BoardEvent::Last,
            }),
            Event::Follow(target) => self.follow(target)?,
            Event::Pick(moves::TREE_TEXT, Target::Span(row, span)) => self.pick_span(row, span)?,
            Event::Choose("branch", i) => self.board(BoardEvent::Branch(i)),
            Event::Answer(a) => self.board(BoardEvent::Answer(a)),
            Event::Press("flip", _) => {
                // The evaluation bar turns with the board, and an engine line shown with them.
                self.side.rev = self.side.rev.wrapping_add(1);
                self.flip_browse();
                let next = self.board(BoardEvent::Flip);
                // Kept as the board now is.
                if let Some(s) = &self.shown {
                    self.flipped = s.game.view().flipped;
                }
                next
            }
            Event::Press("save", _) => self.propose_line(),
            Event::Press("clear_line", _) => self.clear_line(),
            // The tree or the book beside the game closes before the game does.
            Event::Press("back", _) if self.shown.is_some() && self.side.pane.is_some() && !matches!(self.listing, Listing::Book) => {
                self.side.pane = None;
                self.refresh_tree();
                Next::View
            }
            Event::Press("back", _) if (self.shown.is_some() || self.deal.is_some()) && !matches!(self.listing, Listing::Book) && self.count().get() > 1 => {
                // The cursor back on the game's row, as the table is now ordered.
                self.cursor = self.loading.as_ref().map(|l| l.row).or(self.shown.as_ref().map(|s| s.row)).or(self.deal.as_ref().map(|d| d.row)).unwrap_or(0);
                self.leave_game(false);
                self.shown = None;
                self.deal = None;
                self.loading = None;
                Next::View
            }
            Event::Press(which @ ("prev" | "next"), _) => {
                // From the game being read, when one is: Page Down held goes on from there.
                let at = self.loading.as_ref().map(|l| l.row).or(self.shown.as_ref().map(|s| s.row)).or(self.deal.as_ref().map(|d| d.row));
                let Some(at) = at else { return Ok(Next::Same) };
                let Some(row) = (if which == "next" { at.checked_add(1) } else { at.checked_sub(1) }) else { return Ok(Next::Same) };
                let Some(n) = self.number(row) else { return Ok(Next::Same) };
                match &mut self.loading {
                    Some(l) => (l.row, l.number, l.step) = (row, n, 0),
                    None => self.open_game(row, n, 0)?,
                }
                Next::View
            }
            Event::Press("find", _) => self.find_position(),
            Event::Pick(find::FOUND, Target::Row(i)) => self.found_pick(i)?,
            Event::Press("notation", _) => {
                let n = if self.notation == Notation::Figurines { Notation::Letters } else { Notation::Figurines };
                self.set_notation(n);
                Next::View
            }
            Event::Press("move", Some(text)) => self.move_typed(text.trim()),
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
            Event::Press("result_next", _) => {
                let at = RESULTS.iter().position(|r| *r == self.query.result).unwrap_or(0);
                self.query.result = RESULTS[(at + 1) % RESULTS.len()].to_string();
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
                let opened = self.settle()? | self.load_tick() | self.query_tick() | self.requery() | self.engine_tick() | self.find_tick() | self.index_tick();
                let c = self.count();
                let now = (c.get(), matches!(c, Count::Exact(_)));
                if now == self.listed && !opened && self.busy_now() == self.drawn_busy.get() {
                    return Ok(Next::Same);
                }
                let c = self.count();
                self.listed = (c.get(), matches!(c, Count::Exact(_)));
                Next::View
            }
            _ => Next::Same,
        })
    }
}

#[cfg(test)]
mod tests;
