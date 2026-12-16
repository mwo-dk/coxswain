//! A bridge deal (PBN) on the blocks: the four hands round the table in a `grid` (North at the
//! top), the trick on the table in its centre, the tricks as a `timeline`, the tags as `fields`
//! and the tricks won as a `note`. Reading only, as before: bragd-boards has no bridge, so the
//! deal is the games table's (`chess::games::Library::game`, `bragd_gamefiles::bridge`).

use super::{BUTTONS, Games, HEADER, MOVES, ROOT};
use crate::bridge::{Card, State};
use crate::chess;
use crate::preview::{Arena, Block, Button, Cell, Count, Error, Event, GridKeys, GridOn, Marks, Next, Span, Step, Target, Text};

pub(super) const TABLE_GRID: u32 = 40;
const TRICKS: u32 = 21;
const AUCTION: u32 = 22;

pub(super) struct Texts {
    seats: [String; 4],
}

impl Texts {
    pub(super) fn new() -> Texts {
        let t = |k: &str| crate::t!(k);
        Texts {
            seats: [t("bridge.north"), t("bridge.east"), t("bridge.south"), t("bridge.west")],
        }
    }
}

/// The deal shown.
pub(super) struct Deal {
    pub(super) number: u32,
    pub(super) row: u64,
    game: chess::Game,
    /// The main line's tricks, in order.
    tricks: Vec<u32>,
    /// 0: the deal before its first trick; n after the n-th.
    step: u32,
    /// The table now, from the trick's node (`State::text`), and as the cells show it.
    state: State,
    hands: [String; 4],
    won: String,
    /// The auction's calls as cells (`text:1♣`), from West's column, the seats before the
    /// first call left empty; and the contract and facts line.
    calls: Vec<String>,
    about: String,
}

impl Deal {
    pub(super) fn open(number: u32, row: u64, game: chess::Game) -> Deal {
        let tricks = game.main_line();
        let tag = |k: &str| game.tag(k).unwrap_or("").to_string();
        // `Auction`: the first seat's letter, then the calls.
        let auction = tag("Auction");
        let mut words = auction.split_whitespace();
        let first = words.next().and_then(|w| "NESW".find(w)).unwrap_or(0);
        // Columns West, North, East, South, as bridge players write them; calls as written.
        let mut calls: Vec<String> = vec![String::new(); (first + 1) % 4];
        calls.extend(words.take(crate::bridge::MAX_BIDS).map(|c| format!("text:{c}")));
        let (contract, _, level) = crate::bridge::contract(&tag("Contract"));
        let mut about = crate::t!("bridge.facts", "dealer" => tag("Dealer"), "vulnerable" => tag("Vulnerable"));
        if level > 0 {
            about = format!("{} · {about}", crate::t!("bridge.contract", "contract" => contract, "declarer" => tag("Declarer")));
        }
        let mut d = Deal { number, row, game, tricks, step: 0, state: State::default(), hands: Default::default(), won: String::new(), calls, about };
        d.go(0);
        d
    }

    pub(super) fn label(&self, step: u64) -> &str {
        match step.checked_sub(1).and_then(|i| self.tricks.get(i as usize)) {
            Some(&n) => self.game.nodes.get(n as usize).map_or("", |n| n.san.as_str()),
            None => "",
        }
    }

    pub(super) fn steps(&self) -> u64 {
        self.tricks.len() as u64 + 1
    }

    /// The main line's tricks, in order.
    pub(super) fn tricks(&self) -> &[u32] {
        &self.tricks
    }

    /// The table after trick `step` (0: the deal).
    pub(super) fn go(&mut self, step: u32) -> bool {
        let step = step.min(self.tricks.len() as u32);
        if step == self.step && !self.hands[0].is_empty() {
            return false;
        }
        self.step = step;
        let text = match step.checked_sub(1).and_then(|i| self.tricks.get(i as usize)) {
            Some(&n) => self.game.nodes.get(n as usize).and_then(|n| n.fen.as_deref()).unwrap_or(""),
            None => self.game.start.as_str(),
        };
        self.state = State::from_text(text);
        for (seat, hand) in self.hands.iter_mut().enumerate() {
            *hand = shown_hand(&self.state.hands[seat]);
        }
        self.won = crate::t!("bridge.tricks", "ns" => self.state.won[0], "ew" => self.state.won[1]);
        true
    }
}

/// A hand as `text:♠AKQ5 ♥T98 ♦765 ♣432`, the suits from spades down, a void as `–`.
fn shown_hand(cards: &[Card]) -> String {
    let mut out = String::from("text:");
    for suit in 0..4u8 {
        let mut ranks: Vec<u8> = cards.iter().filter(|c| c.suit == suit).map(|c| c.rank).collect();
        ranks.sort_unstable_by(|a, b| b.cmp(a));
        if suit > 0 {
            out.push(' ');
        }
        out.push(['♠', '♥', '♦', '♣'][suit as usize]);
        if ranks.is_empty() {
            out.push('–');
        }
        for r in ranks {
            out.push_str(["2", "3", "4", "5", "6", "7", "8", "9", "10", "J", "Q", "K", "A"][r as usize]);
        }
    }
    out
}

impl Games {
    pub(super) fn deal_view<'s>(&'s self, d: &'s Deal, out: &mut Arena<'s>) {
        let t = &self.bridge;
        let root = out.block(ROOT, 0, Block::Split { across: true, children: 0..0, shares: 0..0 });
        // A 3 x 3 table: North top centre, West and East at the sides, South below, the
        // trick in the middle; the corners empty. The seat to lead next is marked.
        let cells = out.cells.len() as u32;
        // The cells' seats, row by row: North, West, the trick, East, South.
        const SEATS: [Option<usize>; 9] = [None, Some(0), None, Some(3), None, Some(1), None, Some(2), None];
        for (i, seat) in SEATS.iter().enumerate() {
            let cell = match seat {
                Some(s) => Cell { symbol: Text::Borrowed(&d.hands[*s]), marks: if d.state.leader == Some(*s) { Marks::LAST } else { Marks::NONE }, ..Cell::default() },
                // Who played which card of the trick, as the old table placed each at its seat.
                None if i == 4 => {
                    let trick = d.state.trick.iter().map(|&(seat, c)| format!("{} {}", t.seats[seat % 4], c.shown())).collect::<Vec<_>>().join(" · ");
                    Cell { symbol: out.make(format_args!("text:{trick}")), ..Cell::default() }
                }
                None => Cell::default(),
            };
            out.cells.push(cell);
        }
        // Each seat with its player, as before: "North Ben".
        let seat = |out: &mut Arena<'s>, i: usize| {
            let tag = ["North", "East", "South", "West"][i];
            match d.game.tag(tag).map(str::trim).filter(|v| !v.is_empty() && *v != "#" && *v != "?") {
                Some(name) => out.make(format_args!("{} {name}", t.seats[i])),
                None => Text::Borrowed(t.seats[i].as_str()),
            }
        };
        let (west, east, north, south) = (seat(out, 3), seat(out, 1), seat(out, 0), seat(out, 2));
        let column_labels = out.texts([west, Text::Borrowed(""), east]);
        let row_labels = out.texts([north, Text::Borrowed(""), south]);
        let grid = out.block(
            TABLE_GRID,
            0,
            Block::Grid { on: GridOn::Cells, keys: GridKeys::Step, columns: 3, rows: 3, cells: cells..out.cells.len() as u32, column_labels, row_labels, arrows: 0..0 },
        );
        let side = out.block(super::SIDE, 0, Block::Split { across: false, children: 0..0, shares: 0..0 });
        let pairs = out.pairs.len() as u32;
        out.pairs.extend(d.game.tags.iter().map(|(k, v)| (Text::Borrowed(k.as_str()), Text::Borrowed(v.as_str()))));
        let header = out.block(HEADER, 0, Block::Fields { pairs: pairs..out.pairs.len() as u32, roles: 0..0 });
        let moves = out.block(MOVES, self.line_rev, Block::Timeline { steps: Count::Exact(d.steps()), current: d.step as u64 });
        let first = out.line([Span { text: Text::Borrowed(&d.about), ..Span::default() }]);
        out.line([Span { text: Text::Borrowed(&d.won), ..Span::default() }]);
        let won = out.block(TRICKS, 0, Block::Note { lines: first..first + 2 });
        // The auction: West, North, East and South across, the calls row by row.
        let cells = out.cells.len() as u32;
        out.cells.extend(d.calls.iter().map(|c| Cell { symbol: Text::Borrowed(c.as_str()), ..Cell::default() }));
        let rows = (d.calls.len() as u32).div_ceil(4).min(64);
        out.cells.truncate((cells + rows * 4) as usize);
        while out.cells.len() < (cells + rows * 4) as usize {
            out.cells.push(Cell::default());
        }
        let column_labels = out.texts([3, 0, 1, 2].map(|i| t.seats[i].as_str()));
        let auction = out.block(AUCTION, 0, Block::Grid { on: GridOn::Cells, keys: GridKeys::Cursor, columns: 4, rows, cells: cells..out.cells.len() as u32, column_labels, row_labels: 0..0, arrows: 0..0 });
        let start = out.buttons.len() as u32;
        let many = self.count().get() > 1;
        // As a game's: Esc back to the table, Page Up and Down the deal before and after.
        for (id, label, key, on) in [("back", &self.texts.back, "esc", true), ("prev", &self.texts.prev, "pageup", d.row > 0), ("next", &self.texts.next, "pagedown", d.row + 1 < self.count().get())] {
            if many {
                out.buttons.push(Button { id: id.into(), label: label.as_str().into(), key: key.into(), enabled: on, ..Button::default() });
            }
        }
        self.tips(out, start);
        let buttons = out.block(BUTTONS, 0, Block::Buttons { buttons: start..out.buttons.len() as u32 });
        let k = out.children.len() as u32;
        out.children.extend([header, won, auction, moves, buttons]);
        let sh = out.shares.len() as u32;
        out.shares.extend([25, 10, 20, 35, 10]);
        out.blocks[side as usize].block = Block::Split { across: false, children: k..k + 5, shares: sh..sh + 5 };
        let k = out.children.len() as u32;
        out.children.extend([grid, side]);
        let sh = out.shares.len() as u32;
        out.shares.extend([55, 45]);
        out.blocks[root as usize].block = Block::Split { across: true, children: k..k + 2, shares: sh..sh + 2 };
        // The table has the keys, so → plays the next trick at once.
        out.head.focus = Some((grid, Target::Cell(0, 0)));
        out.head.title = out.make(format_args!("{}", crate::t!("bridge.board_n", "n" => d.game.tag("Board").unwrap_or("?"))));
        out.head.busy = self.busy_now();
        self.drawn_busy.set(out.head.busy);
        // Which deal of how many, as before.
        let n = d.row.saturating_add(1);
        out.head.status = match &self.said {
            Some(said) => out.make(format_args!("{said} · {}", crate::t!("chess.game_of", "n" => n, "total" => self.count().get()))),
            None => out.make(format_args!("{}", crate::t!("chess.game_of", "n" => n, "total" => self.count().get()))),
        };
        out.state.extend_from_slice(format!("{} {}", d.number, d.step).as_bytes());
    }

    /// A deal's events: stepping through its tricks.
    pub(super) fn deal_event(&mut self, event: &Event<'_>) -> Option<Result<Next, Error>> {
        let d = self.deal.as_mut()?;
        let to = match *event {
            Event::Step(MOVES | TABLE_GRID, Step::By(n)) => (d.step as i64).saturating_add(n).clamp(0, u32::MAX as i64) as u32,
            Event::Step(MOVES | TABLE_GRID, Step::First) => 0,
            Event::Step(MOVES | TABLE_GRID, Step::Last) => u32::MAX,
            Event::Pick(MOVES, Target::Item(s)) => s.min(u32::MAX as u64) as u32,
            _ => return None,
        };
        Some(Ok(if d.go(to) { Next::View } else { Next::Same }))
    }
}
