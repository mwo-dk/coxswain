//! Find this position: the games in the search store, in any file, that reach the position
//! shown (by its Polyglot key, the search helper's `games_at`), asked on a thread, as before. A
//! game of this file opens on its board; one of another file opens that file's preview at it
//! (`Next::Open`). The apps hand the session their search helper ([`Games::set_finder`]).

use std::path::PathBuf;
use std::sync::{Arc, mpsc};

use super::{Games, Listing};
use crate::chess;
use crate::helper::Client;
use crate::preview::{Arena, Block, Count, Error, Next, Span, Text};

/// The found games' table.
pub(super) const FOUND: u32 = 27;
const FOUND_NOTE: u32 = 28;

/// What Find this position found, or is still looking for.
#[derive(Default)]
pub(super) struct Finder {
    client: Option<Arc<Client>>,
    pub(super) looking: Option<mpsc::Receiver<Option<Vec<(PathBuf, u32)>>>>,
    /// The games found: their file and number in it.
    pub(super) found: Option<Vec<(PathBuf, u32)>>,
    pub(super) rev: u32,
}

impl Finder {
    pub(super) fn busy(&self) -> bool {
        self.looking.is_some()
    }
}

impl Games {
    /// The search helper Find this position asks; without it the button says the search store
    /// is off.
    pub fn set_finder(&mut self, client: Arc<Client>) {
        self.finder.client = Some(client);
    }

    /// Find this position (P): asked on a thread, at most 500 games.
    pub(super) fn find_position(&mut self) -> Next {
        let Some(client) = self.finder.client.clone() else {
            self.said = Some(crate::t!("chess.position_off"));
            return Next::View;
        };
        let Some(b) = self.position().and_then(|f| chess::pgn::board(&chess::pgn::full_fen(&f))) else { return Next::Same };
        let key = chess::polyglot::key(&b);
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(client.games_at(key, 500));
        });
        self.finder.looking = Some(rx);
        self.finder.found = None;
        self.said = Some(crate::t!("chess.position_searching"));
        Next::View
    }

    /// Takes what the search helper found since; true when the view changed.
    pub(super) fn find_tick(&mut self) -> bool {
        let Some(rx) = &self.finder.looking else { return false };
        let Ok(r) = rx.try_recv() else { return false };
        self.finder.looking = None;
        self.finder.rev = self.finder.rev.wrapping_add(1);
        match r {
            None => self.said = Some(crate::t!("chess.position_off")),
            Some(v) if v.is_empty() => self.said = Some(crate::t!("chess.position_none")),
            Some(v) => {
                self.said = None;
                self.finder.found = Some(v);
            }
        }
        true
    }

    /// The games found, as a table under the game: file and game, and for a game of this file
    /// its players, result and date.
    /// Its table, which takes the keys, as the found list did.
    pub(super) fn found_blocks<'s>(&'s self, out: &mut Arena<'s>, kids: &mut Vec<u32>, shares: &mut Vec<u8>) -> Option<u32> {
        let found = self.finder.found.as_ref()?;
        let title = out.make(format_args!("{}", crate::t!("chess.position_title", "n" => found.len())));
        let line = out.line([Span { text: title, ..Span::default() }]);
        kids.push(out.block(FOUND_NOTE, 0, Block::Note { lines: line..line + 1 }));
        let columns = out.texts([Text::Borrowed(""), Text::Borrowed("")]);
        let table = out.block(FOUND, self.finder.rev, Block::Table { columns, rows: Count::Exact(found.len() as u64), sorted: None, query: None });
        kids.push(table);
        shares.extend([3, 15]);
        Some(table)
    }

    pub(super) fn found_rows(&self, rows: std::ops::Range<u64>) -> std::ops::Range<u64> {
        let n = self.finder.found.as_ref().map_or(0, Vec::len) as u64;
        let end = rows.end.min(n);
        rows.start.min(end)..end
    }

    pub(super) fn found_chunk<'s>(&'s self, out: &mut Arena<'s>, rows: std::ops::Range<u64>) {
        let Some(found) = &self.finder.found else { return };
        let here = match &self.listing {
            Listing::Games(l) => Some(l),
            _ => None,
        };
        for i in rows {
            let Some((path, n)) = found.get(i as usize) else { break };
            let first = out.lines.len() as u32;
            let name = path.file_name().map(|n| n.to_string_lossy()).unwrap_or_default();
            let t = out.make(format_args!("{}", crate::t!("chess.position_game", "file" => name, "n" => n + 1)));
            out.line([Span { text: t, ..Span::default() }]);
            let about = here.filter(|_| *path == self.path).and_then(|l| l.row(*n));
            let t = match about {
                Some(r) => out.make(format_args!("{} – {} {} {}", r.white, r.black, r.result, r.date)),
                None => Text::Borrowed(""),
            };
            out.line([Span { text: t, ..Span::default() }]);
            out.rows.push(first..out.lines.len() as u32);
        }
    }

    /// A game found picked: this file's on its board; another file's in that file's preview.
    pub(super) fn found_pick(&mut self, i: u64) -> Result<Next, Error> {
        let Some((path, n)) = self.finder.found.as_ref().and_then(|f| f.get(i as usize)).cloned() else { return Ok(Next::Same) };
        if path != self.path {
            return Ok(Next::Open(path, format!("{n} 0").into_bytes()));
        }
        let row = match &self.order {
            Some(o) => o.iter().position(|&g| g == n).unwrap_or(0) as u64,
            None => n as u64,
        };
        self.open_game(row, n, 0)?;
        Ok(Next::View)
    }
}
