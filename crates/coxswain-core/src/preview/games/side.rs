//! Beside the board: the opening tree and the book of the position shown, an engine's lines and
//! a game review, each a `table` the user picks a move from, and the games that reach the
//! position as the games table cut to them. The engines run outside the contract (the host's
//! runner, `chess::play` and `chess::review`): the host hands their answers in with
//! [`Games::set_analysis`] and [`Games::set_review`], and the next view shows them.

use std::ops::Range;
use std::path::PathBuf;
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use super::{Games, Listing, Shown};
use crate::chess::play::Analysis;
use crate::chess::polyglot::BookMove;
use crate::chess::positions::{self, Tree};
use crate::chess::review::Review;
use crate::chess::{self, Format};
use crate::preview::{Arena, Block, Button, Change, Count, Error, Next, Proposal, Span, Target, Text};

/// Block ids of the side tables.
pub(super) const TREE: u32 = 11;
pub(super) const BOOK: u32 = 12;
pub(super) const ENGINE: u32 = 13;
pub(super) const REVIEW: u32 = 14;
const SIDE_NOTE: u32 = 15;
const REVIEW_NOTE: u32 = 16;
const TREE_NOTE: u32 = 20;
const TREE_TITLE: u32 = 31;
const BOOK_LINE: u32 = 25;
const ENGINE_NOTE: u32 = 26;
pub(super) const GRAPH: u32 = 19;
pub(super) const EVAL_BAR: u32 = 24;
/// The evaluation bar's size in pixels.
pub(super) const BAR_WIDTH: u32 = 16;
pub(super) const BAR_HEIGHT: u32 = 400;

/// The review's graph: pixels a point (the start, then each move), and its height.
const GRAPH_STEP: u32 = 6;
const GRAPH_HEIGHT: u32 = 100;
/// The widest graph; a longer game gets fewer pixels a move.
const GRAPH_WIDTH: u32 = 1200;

/// The pane the user opened beside the moves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Pane {
    Tree,
    Book,
}

pub(super) struct Texts {
    tree: String,
    book: String,
    list: String,
    index: String,
    annotated: String,
    graph: String,
    tree_columns: [String; 6],
    book_columns: [String; 4],
    review_columns: [String; 3],
    tree_none: String,
    browse_play: String,
    lines: [String; 5],
    thinking: String,
    from_review: String,
    engine: String,
    best: String,
    no_best: String,
    review: String,
    review_stop: String,
    index_stop: String,
    index_remove: String,
    browse_back: String,
    tree_no_moves: String,
    book_none: String,
}

impl Texts {
    pub(super) fn new() -> Texts {
        let t = |k: &str| crate::t!(k);
        Texts {
            tree: t("chess.tree_btn"),
            book: t("chess.book_btn"),
            list: t("chess.tree_games"),
            index: t("chess.index_build"),
            annotated: t("chess.review_save"),
            graph: t("chess.review_graph"),
            tree_columns: [t("chess.tree_move"), t("chess.tree_games_col"), t("chess.tree_score"), t("chess.col_elo"), t("chess.tree_years"), t("chess.tree_best")],
            book_columns: [t("chess.tree_move"), "%".into(), String::new(), String::new()],
            review_columns: [t("chess.tree_move"), t("chess.review_eval"), String::new()],
            tree_none: t("chess.tree_none"),
            browse_play: t("chess.engine_browse_play"),
            lines: [1, 2, 3, 4, 5].map(|n| crate::t!("chess.engine_line", "n" => n)),
            thinking: t("chess.engine_thinking"),
            from_review: t("chess.engine_from_review"),
            engine: t("chess.engine_btn"),
            best: t("chess.best_btn"),
            no_best: t("chess.engine_no_best"),
            review: t("chess.review_btn"),
            review_stop: t("chess.review_stop"),
            index_stop: t("chess.index_stop"),
            index_remove: t("chess.index_remove"),
            browse_back: t("chess.engine_browse_back"),
            tree_no_moves: t("chess.tree_no_moves"),
            book_none: t("chess.book_none"),
        }
    }
}

/// An engine's line stepped through on the board, the game's own position left as it was.
struct Browse {
    /// The line's number among the engine's lines.
    line: usize,
    /// The position shown, then the line's moves.
    game: bragd_boards::Game,
    /// The moves of the line, in UCI, to play when asked.
    ucis: Vec<String>,
}

/// What is beside the board, made again when the position changes.
pub(super) struct Side {
    pub(super) pane: Option<Pane>,
    /// The side tables' revision: a new one at each position.
    pub(super) rev: u32,
    tree: Option<Tree>,
    /// The opening book for this file (the file itself when it is one), and its moves here.
    pub(super) book: Option<PathBuf>,
    /// The book's entries, read when its pane first opens.
    book_entries: Option<u64>,
    book_moves: Vec<BookMove>,
    analysis: Option<Analysis>,
    review: Option<Review>,
    /// An engine line shown on the board without being played.
    browse: Option<Browse>,
    /// The engine and the review (`engine`).
    pub(super) engines: super::engine::Engines,
    /// The graph's PNG, made at its fetch.
    graph: Vec<u8>,
    /// The depth of a position index built from here (`[chess] position_depth`).
    depth: u32,
    /// `[chess]`: whether every games table gets a position index (`positions::keep_up`).
    pub(super) chess: crate::config::ChessConfig,
    /// The position index as last asked (`positions::status` reads thousands of rows the first
    /// time): asked on a thread at most once a second, as before, never while the view draws.
    pub(super) index: Option<positions::Status>,
    /// The ask under way: none when the table is of the file before it changed, else the state
    /// and `positions::generation`.
    pub(super) index_asking: Option<mpsc::Receiver<Option<(positions::Status, u64)>>>,
    pub(super) index_asked: Option<Instant>,
    /// `positions::generation` at the last answer: a new index makes the tree and a list cut to
    /// a position again.
    pub(super) generation: u64,
    pub(super) texts: Texts,
}

impl Side {
    /// Settings were saved: the book beside `path`, the depth of an index built from here and
    /// whether every games table gets one follow them.
    pub(super) fn set_config(&mut self, path: &std::path::Path, format: Format, cfg: &crate::config::Config) {
        self.book = if matches!(format, Format::Pgn | Format::Epd | Format::Book) { chess::polyglot::find(path, &cfg.chess.book) } else { None };
        self.book_entries = None;
        self.book_moves.clear();
        self.depth = positions::depth_of(&cfg.chess.position_depth);
        self.chess = cfg.chess.clone();
    }

    pub(super) fn new(book: Option<PathBuf>, depth: u32, cfg: crate::config::Config) -> Side {
        let chess = cfg.chess.clone();
        let engines = super::engine::Engines::new(cfg);
        Side {
            pane: None,
            rev: 0,
            tree: None,
            book,
            book_entries: None,
            book_moves: vec![],
            analysis: None,
            review: None,
            browse: None,
            engines,
            graph: vec![],
            depth,
            chess,
            index: None,
            index_asking: None,
            index_asked: None,
            generation: 0,
            texts: Texts::new(),
        }
    }

    /// The board of the engine line stepped through, instead of the game's.
    pub(super) fn browsed(&self) -> Option<&bragd_boards::View> {
        self.browse.as_ref().map(|b| b.game.view())
    }

    /// The review's evaluations as White's share, the start first.
    fn shares(&self) -> Vec<f64> {
        let Some(r) = &self.review else { return vec![] };
        r.start.into_iter().chain(r.plies.iter().map(|p| p.cp)).map(chess::review::share).collect()
    }

    /// The evaluation over the game as a PNG: White's share below the line, Black's above, the
    /// middle marked, and the position shown (`at`) as a line across.
    fn graph_png(&self, at: u32) -> Vec<u8> {
        let shares = self.shares();
        let n = shares.len().max(2) as u32;
        let step = (GRAPH_WIDTH / n).clamp(1, GRAPH_STEP);
        let (w, h) = (n * step, GRAPH_HEIGHT);
        // Each point's mark (the start has none), for a tick in the old views' colours.
        let marks: Vec<Option<u8>> = self.review.iter().flat_map(|r| r.start.map(|_| None).into_iter().chain(r.plies.iter().map(|p| p.mark))).collect();
        let tick = |m: u8| match m {
            4 => Some([0xe0, 0x40, 0x40]),
            2 => Some([0xe0, 0x80, 0x30]),
            6 => Some([0xe0, 0xc0, 0x40]),
            1 | 3 => Some([0x40, 0xa0, 0x60]),
            _ => None,
        };
        let mut img = image::RgbImage::from_pixel(w, h, image::Rgb([0x30, 0x30, 0x38]));
        for x in 0..w {
            let i = (x / step) as usize;
            let share = shares.get(i).copied().unwrap_or(0.5);
            let top = ((1.0 - share) * h as f64).round() as u32;
            for y in top.min(h)..h {
                img.put_pixel(x, y, image::Rgb([0xee, 0xee, 0xe8]));
            }
            img.put_pixel(x, h / 2, image::Rgb([0x90, 0x90, 0x90]));
            if x / step == at {
                for y in 0..h {
                    img.put_pixel(x, y, image::Rgb([0x50, 0x90, 0xe0]));
                }
            }
            // The marked moves as ticks at the bottom, over the line of the move shown, as
            // before: ?? red, ? orange, ?! yellow.
            if let Some(c) = marks.get(i).copied().flatten().and_then(tick) {
                for y in h - h / 5..h {
                    img.put_pixel(x, y, image::Rgb(c));
                }
            }
        }
        let mut png = vec![];
        let _ = img.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png);
        png
    }

    /// The status line while an engine line is stepped through: which line, which move.
    pub(super) fn browsing(&self) -> Option<String> {
        let b = self.browse.as_ref()?;
        let v = b.game.view();
        Some(crate::t!("chess.engine_browse", "n" => b.line + 1, "at" => v.step, "total" => v.line.len()))
    }

    /// The status line while a review runs.
    /// The status line of a review: how far it has come, or what it found once done.
    pub(super) fn reviewing(&self) -> Option<String> {
        let r = self.review.as_ref()?;
        if let Some(e) = &r.error {
            return Some(e.clone());
        }
        Some(if r.done {
            let marked = r.plies.iter().filter(|p| p.mark.is_some_and(|m| m != 5)).count();
            crate::t!("chess.review_done", "engine" => r.engine, "marked" => marked)
        } else {
            crate::t!("chess.review_running", "n" => r.plies.len(), "total" => r.total)
        })
    }

    pub(super) fn review(&self) -> Option<&Review> {
        self.review.as_ref()
    }

    fn rows(&self, block: u32) -> u64 {
        (match block {
            TREE => self.tree.as_ref().map_or(0, |t| t.moves.len()),
            BOOK => self.book_moves.len(),
            ENGINE => self.analysis.as_ref().map_or(0, |a| a.lines.len()),
            REVIEW => self.review.as_ref().map_or(0, |r| r.plies.len()),
            _ => 0,
        }) as u64
    }
}

/// Where a games file's position index stands, as the tree's note says it.
fn index_state(i: &positions::Status) -> String {
    let size = crate::settings::human(i.bytes);
    let depth = if i.depth == 0 { crate::t!("settings.chess_depth_all") } else { crate::t!("chess.index_depth", "n" => i.depth) };
    if let Some(b) = i.building {
        let s = crate::t!("chess.index_building", "percent" => (b * 100.0) as u32);
        if i.ready { format!("{s} · {}", crate::t!("chess.index_old_in_use")) } else { s }
    } else if i.ready {
        let s = crate::t!("chess.index_ready", "depth" => depth, "size" => size);
        if i.stale { format!("{s} · {}", crate::t!("chess.index_stale")) } else { s }
    } else {
        let est = crate::t!("chess.index_estimate", "size" => crate::settings::human(i.estimate_bytes), "minutes" => (i.estimate_seconds / 60).max(1));
        let s = format!("{} ({est})", crate::t!("chess.index_build"));
        match &i.error {
            Some(e) => format!("{s} · {e}"),
            None => s,
        }
    }
}

/// The half-moves played before the position `fen`, from its move number and side to move.
fn plies(fen: &str) -> u32 {
    let mut f = fen.split_whitespace().skip(1);
    let black = f.next() == Some("b");
    let number: u32 = f.nth(3).and_then(|n| n.parse().ok()).unwrap_or(1);
    number.saturating_sub(1) * 2 + black as u32
}

impl Games {
    /// An engine's lines for the position shown (none: take them away). The host's runner asks
    /// the engine about [`Games::position`]; a pick on a line plays its first move.
    pub fn set_analysis(&mut self, a: Option<Analysis>) {
        self.side.analysis = a;
        self.side.rev = self.side.rev.wrapping_add(1);
    }

    /// The review of the game shown, as far as it has come (`chess::review::Reviewer::now`).
    pub fn set_review(&mut self, r: Option<Review>) {
        // Begun, grown, finished or gone: the move text's marks change with it, as they come.
        let marks = |r: Option<&Review>| r.map(|r| (r.done, r.plies.len()));
        if marks(self.side.review.as_ref()) != marks(r.as_ref()) {
            self.moves.rev = self.moves.rev.wrapping_add(1);
        }
        self.side.review = r;
        self.side.rev = self.side.rev.wrapping_add(1);
    }

    /// The game shown as the review reads it (`chess::review::Reviewer::start`).
    /// Made from the game's text read when it was shown, so nothing is read again on the
    /// thread that draws (a game far into a packed file unpacks from its start).
    pub fn review_game(&self) -> Option<chess::Game> {
        let s = self.shown.as_ref()?;
        match &self.listing {
            Listing::Games(_) if s.game.family() == bragd_boards::Family::Chess => Some(chess::pgn::parse(&s.text)),
            _ => None,
        }
    }

    /// Flip while an engine line is shown: its board turns with the game's.
    pub(super) fn flip_browse(&mut self) {
        if let Some(b) = &mut self.side.browse {
            b.game.apply(bragd_boards::Event::Flip);
        }
    }

    /// The position shown changed: the tree and the book are read for it, and an engine's lines
    /// for the last one are dropped.
    pub(super) fn position_changed(&mut self) {
        self.xline = None;
        // A typed move's list is of the position it was typed at: gone, so Esc is not spent on it.
        self.picking = None;
        // Find at the last position: its answer is not of this one.
        self.finder.looking = None;
        self.finder.found = None;
        self.moves.sync(self.shown.as_ref());
        self.side.analysis = None;
        self.side.browse = None;
        self.refresh_pane();
        self.think();
    }

    /// The tree or the book of the position shown, read again.
    pub(super) fn refresh_tree(&mut self) {
        self.refresh_pane();
    }

    fn refresh_pane(&mut self) {
        self.side.rev = self.side.rev.wrapping_add(1);
        let Some(fen) = self.position().map(|p| p.into_owned()) else { return };
        match self.side.pane {
            Some(Pane::Tree) => {
                self.side.tree = match &self.listing {
                    Listing::Games(l) => positions::tree(l, &fen),
                    _ => None,
                }
            }
            Some(Pane::Book) if self.side.book_entries.is_none() => {
                self.side.book_entries = self.side.book.as_deref().and_then(|b| chess::polyglot::summary(b).ok()).map(|s| s.entries);
            }
            _ => {}
        }
        // The book's moves here, for its line beside every game and its pane.
        if self.side.book.is_some() && self.shown.as_ref().is_some_and(|s| s.game.family() == bragd_boards::Family::Chess) {
            self.side.book_moves = self.side.book.as_deref().map(|b| chess::polyglot::moves_at(b, &fen)).unwrap_or_default();
        }
    }

    fn chess_games(&self) -> Option<&Arc<chess::Library>> {
        match &self.listing {
            Listing::Games(l) if matches!(l.format, Format::Pgn | Format::Xiangqi) => Some(l),
            _ => None,
        }
    }

    /// The side's buttons, after the game's own, with their keys as before: the board and the
    /// buttons leave g, l and w to them (`preview_keys::taken_by`).
    pub(super) fn side_buttons<'s>(&'s self, out: &mut Arena<'s>) {
        let t = &self.side.texts;
        let mut button = |id: &'s str, label: &'s str, key: &'static str, enabled: bool| {
            out.buttons.push(Button { id: id.into(), label: label.into(), key: key.into(), enabled, ..Button::default() });
        };
        if self.chess_games().is_some() {
            button("tree", &t.tree, "t", true);
            // Pressed with no games to list, it says why (`list`), as before.
            if self.side.pane == Some(Pane::Tree) {
                button("list", &t.list, "l", true);
            }
        }
        if self.side.book.is_some() && self.format == Format::Pgn {
            button("book", &t.book, "", true);
        }
        if self.shown.as_ref().is_some_and(|s| s.game.family() == bragd_boards::Family::Chess) {
            button("engine", &t.engine, "a", true);
            // Pressed with no move yet, it says so (`best`), as before.
            button("best", &t.best, "b", true);
            // An engine line stepped through by its number, as before.
            let lines = self.side.analysis.as_ref().map_or(0, |a| a.lines.len()).min(5);
            for (i, (id, key)) in [("line1", "1"), ("line2", "2"), ("line3", "3"), ("line4", "4"), ("line5", "5")].into_iter().enumerate().take(lines) {
                button(id, &t.lines[i], key, true);
            }
            if self.chess_games().is_some() {
                match &self.side.review {
                    Some(r) if !r.done => button("review_stop", &t.review_stop, "g", true),
                    _ => button("review", &t.review, "g", true),
                }
            }
        }
        if self.side.browse.is_some() {
            button("browse_play", &t.browse_play, "", true);
            button("browse_back", &t.browse_back, "", true);
        }
        // Save annotated once a move is reviewed, as before; before that it says to analyse.
        if self.chess_games().is_some() && self.shown.as_ref().is_some_and(|s| s.game.family() == bragd_boards::Family::Chess) {
            button("annotated", &t.annotated, "w", true);
        }
        if self.side.pane == Some(Pane::Tree) {
            self.index_buttons(out);
        }
    }

    /// The position index's buttons, in the games list and beside the tree: Build (again, when
    /// it is out of date), Stop while it is built, Remove.
    /// None in a picker, which changes nothing.
    pub(super) fn index_buttons<'s>(&'s self, out: &mut Arena<'s>) {
        let Some(st) = self.side.index.as_ref().filter(|s| s.can && !self.read_only) else { return };
        let t = &self.side.texts;
        let mut button = |id: &'static str, label: &'s str, key: &'static str, enabled: bool| {
            out.buttons.push(Button { id: id.into(), label: label.into(), key: key.into(), enabled, ..Button::default() });
        };
        if st.building.is_some() {
            button("index_stop", &t.index_stop, "i", true);
        } else {
            button("index", &t.index, "i", !st.ready || st.stale);
        }
        // Removed during a first build too, as before.
        if st.ready || st.building.is_some() {
            button("index_remove", &t.index_remove, "I", true);
        }
    }

    /// Where the position index stands, for the games list's status line; none for a file that
    /// can have none.
    pub(super) fn index_line(&self) -> Option<String> {
        self.side.index.as_ref().filter(|s| s.can).map(index_state)
    }

    /// The side's blocks, each with its share of the side's height.
    pub(super) fn side_blocks<'s>(&'s self, s: &'s Shown, out: &mut Arena<'s>, kids: &mut Vec<u32>, shares: &mut Vec<u8>) {
        let t = &self.side.texts;
        let rev = self.side.rev;
        let note = |out: &mut Arena<'s>, id: u32, text: Text<'s>| {
            let line = out.line([Span { text, ..Span::default() }]);
            out.block(id, 0, Block::Note { lines: line..line + 1 })
        };
        match self.side.pane {
            Some(Pane::Tree) => {
                // Where the index stands, then the tree or why there is none.
                if let Some(st) = self.side.index.as_ref().filter(|s| s.can) {
                    let state = index_state(st);
                    let text = out.make(format_args!("{state}"));
                    kids.push(note(out, SIDE_NOTE, text));
                    shares.push(5);
                }
                // How many games reach the position, and whether the index is out of date.
                if let Some(tree) = &self.side.tree {
                    let stale = if tree.stale { format!(" · {}", crate::t!("chess.index_stale")) } else { String::new() };
                    let text = out.make(format_args!("{}{stale}", crate::t!("chess.tree_title", "n" => tree.games)));
                    kids.push(note(out, TREE_TITLE, text));
                    shares.push(3);
                }
                match &self.side.tree {
                    Some(tree) if !tree.moves.is_empty() => {
                        let columns = out.texts(t.tree_columns.iter().map(String::as_str));
                        kids.push(out.block(TREE, rev, Block::Table { columns, rows: Count::Exact(self.side.rows(TREE)), sorted: Some((1, true)), query: None }));
                        shares.push(25);
                    }
                    Some(tree) => {
                        let past = tree.depth > 0 && self.position().is_some_and(|f| plies(&f) >= tree.depth * 2);
                        let text = if past { out.make(format_args!("{}", crate::t!("chess.tree_past", "depth" => tree.depth))) } else { Text::Borrowed(&t.tree_no_moves) };
                        kids.push(note(out, TREE_NOTE, text));
                        shares.push(5);
                    }
                    None => {
                        kids.push(note(out, TREE_NOTE, Text::Borrowed(&t.tree_none)));
                        shares.push(5);
                    }
                }
            }
            Some(Pane::Book) if self.side.book_moves.is_empty() => {
                self.book_note(out, kids, shares);
                kids.push(note(out, TREE_NOTE, Text::Borrowed(&t.book_none)));
                shares.push(5);
            }
            Some(Pane::Book) => {
                self.book_note(out, kids, shares);
                let columns = out.texts(t.book_columns.iter().map(String::as_str));
                kids.push(out.block(BOOK, rev, Block::Table { columns, rows: Count::Exact(self.side.rows(BOOK)), sorted: None, query: None }));
                shares.push(20);
            }
            None => {}
        }
        // The book's line beside the game, as before: its moves here with their shares, or that
        // the game is out of the book.
        if self.side.pane != Some(Pane::Book)
            && let Some(book) = &self.side.book
            && s.game.family() == bragd_boards::Family::Chess
        {
            let name = book.file_stem().map(|n| n.to_string_lossy()).unwrap_or_default();
            let text = if self.side.book_moves.is_empty() {
                out.make(format_args!("{}", crate::t!("chess.book_out", "name" => name)))
            } else {
                let moves = self.side.book_moves.iter().take(8).map(|m| format!("{} {:.0}%", chess::show_san(&m.san, &self.pieces), m.share)).collect::<Vec<_>>().join(" · ");
                out.make(format_args!("{}", crate::t!("chess.book", "name" => name, "moves" => moves)))
            };
            kids.push(note(out, BOOK_LINE, text));
            shares.push(4);
        }
        // The engine's lines, or that it is thinking.
        if self.side.analysis.is_none() && self.side.engines.on {
            kids.push(note(out, ENGINE_NOTE, Text::Borrowed(&t.thinking)));
            shares.push(4);
        }
        if let Some(a) = &self.side.analysis {
            let tag = if a.review { format!(" · {}", t.from_review) } else { String::new() };
            let head = out.make(format_args!("{}{tag}", crate::t!("chess.engine", "name" => a.engine, "depth" => a.depth)));
            let columns = out.texts([head, Text::Borrowed(&t.tree_columns[0])]);
            kids.push(out.block(ENGINE, rev, Block::Table { columns, rows: Count::Exact(self.side.rows(ENGINE)), sorted: None, query: None }));
            shares.push(15);
        }
        if let Some(r) = &self.side.review {
            // The evaluation of the move shown, and what the engine would have played.
            let v = s.game.view();
            let node = v.step.checked_sub(1).and_then(|i| v.line.get(i as usize));
            if let Some(p) = node.and_then(|&n| r.plies.iter().find(|p| p.node == n)) {
                let mark = p.mark.map(chess::nag).unwrap_or_default();
                let best = p.best.iter().map(|m| chess::show_san(m, &self.pieces)).collect::<Vec<_>>().join(" ");
                let text = out.make(format_args!("{} {mark} {best}", p.eval));
                kids.push(note(out, REVIEW_NOTE, text));
                shares.push(5);
            }
            // The evaluation over the game: a picture, each point a region picked to go there.
            let points = r.start.iter().count() as u32 + r.plies.len() as u32;
            if points > 0 {
                let n = points.max(2);
                let step = (GRAPH_WIDTH / n).clamp(1, GRAPH_STEP);
                let regions = out.regions.len() as u32;
                for i in 0..points {
                    let ply = (i as usize).checked_sub(r.start.iter().count()).and_then(|k| r.plies.get(k));
                    let tip = match ply {
                        Some(p) => {
                            let san = chess::show_san(s.game.label(p.node), &self.pieces);
                            out.make(format_args!("{san} {}", p.eval))
                        }
                        None => out.make(format_args!("{}", chess::review::shown(r.start.unwrap_or(0)))),
                    };
                    out.regions.push(crate::preview::Region { x: i * step, y: 0, width: step, height: GRAPH_HEIGHT, tip });
                }
                let alt = out.text(Text::Borrowed(&t.graph));
                let regions = regions..out.regions.len() as u32;
                kids.push(out.block(GRAPH, rev, Block::Picture { width: n * step, height: GRAPH_HEIGHT, source: crate::preview::PictureSource::Tiles(None), alt, regions }));
                shares.push(10);
            }
            let columns = out.texts(t.review_columns.iter().map(String::as_str));
            let rows = if r.done { Count::Exact(self.side.rows(REVIEW)) } else { Count::AtLeast(self.side.rows(REVIEW)) };
            kids.push(out.block(REVIEW, rev, Block::Table { columns, rows, sorted: None, query: None }));
            shares.push(15);
        }
    }

    /// The book's name and its entries, above its moves.
    fn book_note<'s>(&'s self, out: &mut Arena<'s>, kids: &mut Vec<u32>, shares: &mut Vec<u8>) {
        let Some(n) = self.side.book_entries else { return };
        let name = self.side.book.as_deref().and_then(|b| b.file_name()).map(|n| n.to_string_lossy()).unwrap_or_default();
        let text = out.make(format_args!("{name} · {}", crate::t!("chess.book_entries", "n" => n)));
        let line = out.line([Span { text, ..Span::default() }]);
        kids.push(out.block(SIDE_NOTE, 0, Block::Note { lines: line..line + 1 }));
        shares.push(5);
    }

    /// The side's events; none for one that is not the side's.
    pub(super) fn side_event(&mut self, event: &crate::preview::Event<'_>) -> Option<Result<Next, Error>> {
        use crate::preview::Event::*;
        let pane = |g: &mut Games, p: Pane| {
            g.side.pane = if g.side.pane == Some(p) { None } else { Some(p) };
            g.position_changed();
            Ok(Next::View)
        };
        Some(match *event {
            Press("tree", _) if self.chess_games().is_some() => pane(self, Pane::Tree),
            Press("book", _) if self.side.book.is_some() => pane(self, Pane::Book),
            // Right at the end of the line plays the book's first move, as before.
            Step(super::MOVES | super::BOARD, crate::preview::Step::By(1))
                if self.side.browse.is_none() && self.side.pane == Some(Pane::Book) && !self.side.book_moves.is_empty() && self.shown.as_ref().is_some_and(|s| s.game.view().step as usize == s.game.view().line.len()) =>
            {
                let uci = self.side.book_moves[0].uci.clone();
                Ok(self.play_here(&uci))
            }
            Press("engine", _) => {
                self.engine_toggle();
                Ok(Next::View)
            }
            Press("review" | "review_stop", _) => {
                self.review_toggle();
                Ok(Next::View)
            }
            Press("best", _) => {
                let best = self.side.analysis.as_ref().and_then(|a| a.lines.first()).and_then(|l| l.best.as_ref()).map(|b| b.uci.clone());
                Ok(match best {
                    Some(uci) => self.play_here(&uci),
                    None => {
                        self.said = Some(self.side.texts.no_best.clone());
                        Next::View
                    }
                })
            }
            Press("index_stop", _) => {
                positions::stop(&self.path);
                self.index_ask_now();
                Ok(Next::View)
            }
            Press("index_remove", _) if self.side.index.as_ref().is_some_and(|s| s.ready || s.building.is_some()) => {
                // Out of use now, renames only, so the status asked below and a Build pressed
                // next see it gone; the gigabytes go off the thread that draws, as before.
                let hidden = positions::remove_now(&self.path);
                std::thread::spawn(move || hidden.delete());
                self.said = Some(crate::t!("chess.index_removed"));
                if !self.query.position.is_empty() {
                    self.query.position.clear();
                    self.set_query();
                }
                self.index_ask_now();
                Ok(Next::View)
            }
            Press("index", _) => {
                if let Listing::Games(l) = &self.listing {
                    positions::build(l.clone(), self.side.depth);
                }
                self.index_ask_now();
                Ok(Next::View)
            }
            // The games list cut to the games that reach the position.
            Press("list", _) => {
                // Out of date, its game numbers are of the file before it changed; none, nothing
                // to list: said, as before.
                let why = match &self.side.tree {
                    Some(t) if t.games > 0 && !t.opens => Some(crate::t!("chess.index_stale")),
                    Some(t) if t.games > 0 => None,
                    Some(_) => Some(self.side.texts.tree_no_moves.clone()),
                    None => Some(self.side.texts.tree_none.clone()),
                };
                if let Some(why) = why {
                    self.said = Some(why);
                    return Some(Ok(Next::View));
                }
                let fen = self.position()?.into_owned();
                self.query.position = fen;
                self.set_query();
                self.cursor = 0;
                self.leave_game(false);
                self.shown = None;
                Ok(Next::View)
            }
            Press("annotated", _) => Ok(self.propose_annotated()),
            Pick(TREE, Target::Row(i)) => {
                let uci = self.side.tree.as_ref()?.moves.get(i as usize)?.uci.clone();
                Ok(if self.format == Format::Xiangqi { self.xiangqi_tree_move(&uci) } else { self.play_here(&uci) })
            }
            // In your xiangqi line, Left and Right step through it; Left on its first move, or
            // Back, goes back to the game.
            Step(super::MOVES | super::BOARD, crate::preview::Step::By(n)) if self.xline.is_some() => Ok(self.line_step(n)),
            Press("back", _) if self.xline.is_some() => {
                self.xline = None;
                self.refresh_tree();
                Ok(Next::View)
            }
            Pick(BOOK, Target::Row(i)) => {
                let uci = self.side.book_moves.get(i as usize)?.uci.clone();
                Ok(self.play_here(&uci))
            }
            Press(id, _) if id.len() == 5 && id.starts_with("line") => {
                let i = id[4..].parse::<u64>().ok()?.checked_sub(1)?;
                return self.side_event(&Pick(ENGINE, Target::Row(i)));
            }
            // A line picked is shown on the board, its first move made; Left and Right step
            // through it, and Play this line plays it up to the move shown.
            // A move of an engine line clicked: the line shown on the board up to it.
            Follow(target) if target.starts_with("e:") => {
                let (i, k) = target[2..].split_once(':')?;
                let (i, k) = (i.parse::<u64>().ok()?, k.parse::<u32>().ok()?);
                self.side_event(&Pick(ENGINE, Target::Row(i)))?.ok()?;
                self.side.browse.as_mut()?.game.apply(bragd_boards::Event::Go(k.max(1)));
                Ok(Next::View)
            }
            Pick(ENGINE, Target::Row(i)) => {
                let line = self.side.analysis.as_ref()?.lines.get(i as usize)?;
                let start = self.position()?.into_owned();
                let text = chess::play::line_pgn(&[], &start, &line.moves);
                let mut game = bragd_boards::Game::open(Format::Pgn, text.as_bytes());
                if self.shown.as_ref().is_some_and(|s| s.game.view().flipped) {
                    game.apply(bragd_boards::Event::Flip);
                }
                game.apply(bragd_boards::Event::Go(1));
                let ucis = line.steps.iter().map(|p| p.uci.clone()).collect();
                self.side.browse = Some(Browse { line: i as usize, game, ucis });
                // The evaluation bar shows the line's.
                self.side.rev = self.side.rev.wrapping_add(1);
                Ok(Next::View)
            }
            Step(super::MOVES | super::BOARD, step) if self.side.browse.is_some() => {
                let b = self.side.browse.as_mut()?;
                let len = b.game.view().line.len() as i64;
                let now = b.game.view().step as i64;
                let to = match step {
                    crate::preview::Step::By(n) => now.saturating_add(n),
                    crate::preview::Step::First => 1,
                    crate::preview::Step::Last => len,
                    crate::preview::Step::Aside(_) => return Some(Ok(Next::Same)),
                };
                // ← on its first move goes back to the game, as before.
                if to < 1 {
                    self.side.browse = None;
                    // The evaluation bar shows the game's again.
                    self.side.rev = self.side.rev.wrapping_add(1);
                    return Some(Ok(Next::View));
                }
                Ok(if b.game.apply(bragd_boards::Event::Go(to.clamp(1, len.max(1)) as u32)) { Next::View } else { Next::Same })
            }
            Press("browse_back" | "back", _) if self.side.browse.is_some() => {
                self.side.browse = None;
                self.side.rev = self.side.rev.wrapping_add(1);
                Ok(Next::View)
            }
            Press("browse_play", _) => {
                let b = self.side.browse.take()?;
                let upto = b.game.view().step as usize;
                for uci in b.ucis.iter().take(upto) {
                    if !self.play(uci) {
                        break;
                    }
                }
                Ok(Next::View)
            }
            // shortcut: a review is of the main line, so its row i is step i + 1 of it; a pick
            // while a variation is shown goes to that step of the variation.
            Pick(GRAPH, Target::Region(i)) => {
                // Point 0 is the start when the review has it.
                let from_start = self.side.review.as_ref().is_some_and(|r| r.start.is_some());
                let step = if from_start { i } else { i.saturating_add(1) };
                Ok(self.board(bragd_boards::Event::Go(step)))
            }
            Pick(REVIEW, Target::Row(i)) => Ok(self.board(bragd_boards::Event::Go(i.min(u32::MAX as u64 - 1) as u32 + 1))),
            _ => return None,
        })
    }

    /// Whether the position index keeps the session ticking: its state not known yet or asked,
    /// or the index being built (its progress, then its tree).
    pub(super) fn index_busy(&self) -> bool {
        self.chess_games().is_some() && (self.side.index_asking.is_some() || self.side.index.as_ref().is_none_or(|s| s.building.is_some()))
    }

    /// Takes the position index's state asked on a thread, and asks again once a second has
    /// passed. True when the view changed: the progress, or a new index (the tree and a list cut
    /// to a position made again), or the file changed on disk and its table read again.
    pub(super) fn index_tick(&mut self) -> bool {
        let r = match self.side.index_asking.as_ref().map(|rx| rx.try_recv()) {
            Some(Ok(r)) => r,
            // Its thread ended without an answer (a damaged index): not asked for ever, and the
            // session not busy for ever; asked again in a second.
            Some(Err(mpsc::TryRecvError::Disconnected)) => {
                self.side.index_asking = None;
                self.side.index_asked = Some(Instant::now());
                return false;
            }
            _ => {
                self.index_ask();
                return false;
            }
        };
        self.side.index_asking = None;
        self.side.index_asked = Some(Instant::now());
        let changed = match r {
            // The file changed: its table is read again, and the index kept up from that one.
            None => {
                // A build from the old table would be out of date at once.
                positions::stop(&self.path);
                if let Ok(l) = chess::Library::open(&self.path) {
                    self.listing = Listing::Games(Arc::new(l));
                    // The game shown and its review were of the file before: the review goes,
                    // and the game is read again from the file as it is now.
                    let at = self.shown.as_ref().map(|s| (s.row, s.number, s.game.view().step));
                    self.leave_game(true);
                    self.loading = None;
                    self.set_query();
                    if let Some((row, number, step)) = at {
                        let _ = self.open_game(row, number, step);
                    }
                    self.side.index_asked = None;
                }
                true
            }
            Some((st, generation)) => {
                let new = self.side.index.as_ref().is_none_or(|o| (o.games, o.ready, o.stale) != (st.games, st.ready, st.stale)) || generation != self.side.generation;
                let changed = self.side.index.as_ref() != Some(&st);
                self.side.index = Some(st);
                if new {
                    self.side.generation = generation;
                    if !self.query.position.is_empty() {
                        self.set_query();
                    }
                    if self.side.pane == Some(Pane::Tree) {
                        self.refresh_pane();
                    }
                }
                changed || new
            }
        };
        self.index_ask();
        changed
    }

    /// The position index's state asked again at once (after Build, Stop or Remove): an answer
    /// asked before would show the state before it.
    pub(super) fn index_ask_now(&mut self) {
        self.side.index_asking = None;
        self.side.index_asked = None;
        self.index_ask();
    }

    /// Asks where the position index stands, on a thread, at most once a second, once the table
    /// is read: and builds it when `[chess] position_index` says so or when it is out of date
    /// (`positions::keep_up`), as the views did before. A picker builds none.
    pub(super) fn index_ask(&mut self) {
        let Some(l) = self.chess_games() else { return };
        if !l.progress().done || self.side.index_asking.is_some() || self.side.index_asked.is_some_and(|t| t.elapsed() < Duration::from_secs(1)) {
            return;
        }
        let (l, cfg, depth, read_only) = (l.clone(), self.side.chess.clone(), self.side.depth, self.read_only);
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let r = (!positions::outdated(&l)).then(|| {
                if !read_only {
                    positions::keep_up(&l, &cfg);
                }
                (positions::status(&l, depth), positions::generation())
            });
            let _ = tx.send(r);
        });
        self.side.index_asking = Some(rx);
    }

    fn play_here(&mut self, uci: &str) -> Next {
        if self.play(uci) { Next::View } else { Next::Same }
    }

    /// The game with the review's evaluations and marks, as a new file beside this one.
    fn propose_annotated(&mut self) -> Next {
        let (Some(g), Some(r)) = (self.review_game(), self.side.review.as_ref().filter(|r| !r.plies.is_empty())) else {
            self.said = Some(crate::t!("chess.review_first"));
            return Next::View;
        };
        let text = chess::review::annotated_pgn(&g, r).into_bytes();
        let name = chess::play::save_name(&self.path, "annotated", 1);
        let len = text.len() as u64;
        self.proposal = Some(text);
        Next::Propose(Proposal { summary: self.side.texts.annotated.clone(), change: Change::NewFile(name, len) })
    }

    /// The evaluation of the position shown, from White's side: the engine line stepped
    /// through, else the review's, else the engine's, else the one the game's comment gives.
    pub(super) fn eval_now(&self) -> Option<i32> {
        let cp = |l: &chess::play::EngineLine| match (l.mate, l.cp) {
            (Some(m), _) if m > 0 => Some(chess::review::CAP + 100 - m.min(99)),
            (Some(m), _) if m < 0 => Some(-(chess::review::CAP + 100 + m.max(-99))),
            (_, c) => c,
        };
        let a = self.side.analysis.as_ref();
        if let Some(b) = &self.side.browse {
            return a.and_then(|a| a.lines.get(b.line)).and_then(cp);
        }
        let s = self.shown.as_ref()?;
        let v = s.game.view();
        let node = v.step.checked_sub(1).and_then(|i| v.line.get(i as usize)).copied();
        if let Some(r) = &self.side.review {
            let e = match node {
                None => r.start,
                Some(n) => r.plies.iter().find(|p| p.node == n).map(|p| p.cp),
            };
            if e.is_some() {
                return e;
            }
        }
        a.and_then(|a| a.lines.first()).and_then(cp).or_else(|| s.game.tree()?.nodes.get(node? as usize)?.eval)
    }

    /// The evaluation bar as a PNG: White's share from below, from above when the board is
    /// flipped.
    pub(super) fn bar_png(&self) -> Vec<u8> {
        let share = self.eval_now().map_or(0.5, chess::review::share);
        let flipped = self.shown.as_ref().is_some_and(|s| s.game.view().flipped);
        let white = (share * BAR_HEIGHT as f64).round() as u32;
        let img = image::GrayImage::from_fn(BAR_WIDTH, BAR_HEIGHT, |_, y| {
            let from_white = if flipped { y } else { BAR_HEIGHT - 1 - y };
            image::Luma([if from_white < white { 0xf0 } else { 0x30 }])
        });
        let mut png = vec![];
        let _ = img.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png);
        png
    }

    /// Makes the review's graph for its fetch, the position shown marked.
    pub(super) fn graph_fetch(&mut self, revision: u32) -> Result<(), Error> {
        if revision != self.side.rev {
            return Err(Error::Stale);
        }
        let from_start = self.side.review.as_ref().is_some_and(|r| r.start.is_some());
        let step = self.shown.as_ref().map_or(0, |s| s.game.view().step);
        let at = if from_start { step } else { step.saturating_sub(1) };
        self.side.graph = self.side.graph_png(at);
        Ok(())
    }

    /// Makes the evaluation bar for its fetch.
    pub(super) fn bar_fetch(&mut self, revision: u32) -> Result<(), Error> {
        if revision != self.side.rev {
            return Err(Error::Stale);
        }
        self.side.graph = self.bar_png();
        Ok(())
    }

    pub(super) fn graph(&self) -> &[u8] {
        &self.side.graph
    }

    /// Gets rows of a side table ready; none when `block` is no side table.
    pub(super) fn side_fetch(&mut self, block: u32, revision: u32, rows: Range<u64>) -> Option<Result<Range<u64>, Error>> {
        if !matches!(block, TREE | BOOK | ENGINE | REVIEW) {
            return None;
        }
        if revision != self.side.rev {
            return Some(Err(Error::Stale));
        }
        let end = rows.end.min(self.side.rows(block));
        Some(Ok(rows.start.min(end)..end))
    }

    /// Writes rows of a side table.
    pub(super) fn side_chunk<'s>(&'s self, out: &mut Arena<'s>, block: u32, rows: Range<u64>) {
        let san = |out: &mut Arena<'s>, s: &str| out.make(format_args!("{}", chess::show_san(s, &self.pieces)));
        for i in rows {
            let i = i as usize;
            let first = out.lines.len() as u32;
            let cell = |out: &mut Arena<'s>, text: Text<'s>| {
                out.line([Span { text, ..Span::default() }]);
            };
            match block {
                TREE => {
                    let Some(m) = self.side.tree.as_ref().and_then(|t| t.moves.get(i)) else { break };
                    let t = san(out, &m.san);
                    cell(out, t);
                    let t = out.make(format_args!("{}", m.games));
                    cell(out, t);
                    // White won, drawn, Black won as a bar of ten, then in per cent, as the
                    // old views' bar.
                    let (w, d) = ((m.white as usize + 5) / 10, (m.draws as usize + 5) / 10);
                    let (w, d) = (w.min(10), d.min(10 - w.min(10)));
                    let bar = format!("{}{}{}", "█".repeat(w), "▒".repeat(d), "░".repeat(10 - w - d));
                    let t = out.make(format_args!("{bar} {}·{}·{}", m.white, m.draws, m.black));
                    cell(out, t);
                    let t = m.elo.map_or(Text::Borrowed(""), |e| out.make(format_args!("{e}")));
                    cell(out, t);
                    let t = match (m.first, m.last) {
                        (Some(a), Some(b)) if a != b => out.make(format_args!("{a}–{b}")),
                        (Some(a), _) => out.make(format_args!("{a}")),
                        _ => Text::Borrowed(""),
                    };
                    cell(out, t);
                    let t = m.best.as_ref().map_or(Text::Borrowed(""), |(name, elo)| out.make(format_args!("{name} {elo}")));
                    cell(out, t);
                }
                BOOK => {
                    let Some(m) = self.side.book_moves.get(i) else { break };
                    let t = san(out, &m.san);
                    cell(out, t);
                    let t = out.make(format_args!("{:.1}", m.share));
                    cell(out, t);
                    let t = out.make(format_args!("{}", m.weight));
                    cell(out, t);
                    let t = if m.learn > 0 { out.make(format_args!("{}", crate::t!("chess.book_learn", "n" => m.learn))) } else { Text::Borrowed("") };
                    cell(out, t);
                }
                ENGINE => {
                    let Some(l) = self.side.analysis.as_ref().and_then(|a| a.lines.get(i)) else { break };
                    cell(out, Text::Borrowed(&l.eval));
                    // Each move a link: a click shows the line on the board up to it, as before.
                    let mut spans = vec![];
                    for (k, m) in l.moves.iter().enumerate() {
                        if k > 0 {
                            spans.push(Span { text: Text::Borrowed(" "), ..Span::default() });
                        }
                        let text = out.make(format_args!("{}", chess::show_san(m, &self.pieces)));
                        let link = out.make(format_args!("e:{i}:{}", k + 1));
                        spans.push(Span { text, role: crate::preview::Role::Link, link: Some(link) });
                    }
                    out.line(spans);
                }
                REVIEW => {
                    let Some(p) = self.side.review.as_ref().and_then(|r| r.plies.get(i)) else { break };
                    let label = self.shown.as_ref().map_or("", |s| s.game.label(p.node));
                    let t = san(out, label);
                    cell(out, t);
                    cell(out, Text::Borrowed(&p.eval));
                    let t = p.mark.map_or(Text::Borrowed(""), |m| out.make(format_args!("{}", chess::nag(m))));
                    cell(out, t);
                }
                _ => break,
            }
            out.rows.push(first..out.lines.len() as u32);
        }
    }
}
