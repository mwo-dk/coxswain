//! A step through `preview::Host` allocates nothing once the arena has grown to the view's size
//! (`docs/plugins/interactive.md`, "The Rust trait"). Proven by counting this thread's
//! allocations, not by timing; the allocator of this test binary is the system's, counted.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::time::Instant;

use coxswain_core::preview::{
    Arena, Block, Count, Error, Event, Files, GridKeys, GridOn, Host, Kind, Marks, Next, Offer, Preview,
    Role, Span, Step, Want,
};

struct Counting;

thread_local! {
    static ALLOCATIONS: Cell<u64> = const { Cell::new(0) };
}

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let _ = ALLOCATIONS.try_with(|n| n.set(n.get() + 1));
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        let _ = ALLOCATIONS.try_with(|n| n.set(n.get() + 1));
        unsafe { System.realloc(ptr, layout, size) }
    }
}

#[global_allocator]
static COUNTING: Counting = Counting;

fn allocations() -> u64 {
    ALLOCATIONS.with(Cell::get)
}

const PIECES: [&str; 8] = [
    "chess:wR", "chess:wN", "chess:wB", "chess:wQ", "chess:wK", "chess:wB", "chess:wN", "chess:wR",
];
const FILES: [&str; 8] = ["a", "b", "c", "d", "e", "f", "g", "h"];
const RANKS: [&str; 8] = ["8", "7", "6", "5", "4", "3", "2", "1"];

/// A board that moves a rook along the first rank, with a header, moves and a status line made
/// for each view: the shape of a games session.
struct Board {
    white: String,
    black: String,
    moves: Vec<String>,
    at: u64,
}

impl Preview for Board {
    fn open(_: Files, _: &str, _: &Offer, _: Option<&[u8]>) -> Result<(Self, Kind), Error> {
        let moves = (0..200)
            .map(|i| format!("{}. Ra{}", i / 2 + 1, i % 8 + 1))
            .collect();
        Ok((
            Board {
                white: "White, A.".into(),
                black: "Black, B.".into(),
                moves,
                at: 0,
            },
            Kind::Blocks,
        ))
    }
    fn open_text(_: Files, _: &str) -> Result<Self, Error> {
        unreachable!()
    }
    fn event(&mut self, event: Event<'_>) -> Result<Next, Error> {
        if let Event::Step(_, Step::By(n)) = event {
            self.at = self
                .at
                .saturating_add_signed(n)
                .min(self.moves.len() as u64 - 1);
        }
        Ok(Next::View)
    }
    fn view<'s>(&'s self, out: &mut Arena<'s>) {
        let root = out.block(
            0,
            0,
            Block::Split {
                across: false,
                children: 0..0,
                shares: 0..0,
            },
        );
        out.head.title = self.white.as_str().into();
        out.head.status = out.make(format_args!("move {} of {}", self.at + 1, self.moves.len()));
        let start = out.pairs.len() as u32;
        out.pairs.push(("White".into(), self.white.as_str().into()));
        out.pairs.push(("Black".into(), self.black.as_str().into()));
        let fields = out.block(
            1,
            0,
            Block::Fields {
                pairs: start..out.pairs.len() as u32,
                roles: 0..0,
            },
        );
        let cells = out.cells.len() as u32;
        for row in 0..8u64 {
            for col in 0..8u64 {
                let symbol = match row {
                    0 if col != self.at % 8 => PIECES[col as usize],
                    7 => PIECES[col as usize],
                    _ => "",
                };
                let marks = if row == 0 && col == self.at % 8 {
                    Marks::LAST
                } else {
                    Marks::NONE
                };
                out.cells.push(coxswain_core::preview::Cell {
                    symbol: symbol.into(),
                    marks,
                    ..Default::default()
                });
            }
        }
        let column_labels = out.texts(FILES);
        let row_labels = out.texts(RANKS);
        let grid = out.block(
            2,
            0,
            Block::Grid {
                on: GridOn::Cells,
                keys: GridKeys::Cursor,
                columns: 8,
                rows: 8,
                cells: cells..out.cells.len() as u32,
                column_labels,
                row_labels,
                arrows: 0..0,
            },
        );
        let moves = out.block(
            3,
            0,
            Block::Timeline {
                steps: Count::Exact(self.moves.len() as u64),
                current: self.at,
            },
        );
        let comment = out.line([Span {
            text: "A quiet move.".into(),
            role: Role::Comment,
            link: None,
        }]);
        out.block(
            4,
            0,
            Block::Note {
                lines: comment..comment + 1,
            },
        );
        let start = out.children.len() as u32;
        out.children.extend([fields, grid, moves]);
        out.shares.extend([20, 60, 20]);
        out.blocks[root as usize].block = Block::Split {
            across: false,
            children: start..out.children.len() as u32,
            shares: 0..3,
        };
        out.state.extend_from_slice(&self.at.to_le_bytes());
    }
    fn fetch(&mut self, _: u32, _: u32, _: Want) -> Result<(), Error> {
        Ok(())
    }
    fn chunk<'s>(&'s self, out: &mut Arena<'s>) {
        for m in &self.moves[..20] {
            out.line([Span {
                text: m.as_str().into(),
                role: Role::Plain,
                link: None,
            }]);
        }
    }
    fn text(&mut self, _: u64, _: &mut String) -> Result<Option<u64>, Error> {
        Ok(None)
    }
}

#[test]
fn a_step_allocates_nothing_once_the_arena_has_grown() {
    let t0 = Instant::now();
    let mut host: Host<Board> = Host::open(
        Files::default(),
        "pgn",
        Offer::terminal("en-GB", 80, 24),
        t0,
    )
    .unwrap();
    // The first views grow the arena's vectors to the view's size.
    for _ in 0..3 {
        host.event(Event::Step(3, Step::By(1)), t0).unwrap();
        host.view(|a| a.blocks.len()).unwrap();
        host.fetch(3, 0, Want::Lines(0..20), t0, |a| a.lines.len())
            .unwrap();
    }
    let mut drawn = 0;
    let before = allocations();
    for _ in 0..100 {
        host.event(Event::Step(3, Step::By(1)), t0).unwrap();
        drawn += host
            .view(|a| {
                assert_eq!(a.blocks.len(), 5);
                assert_eq!(a.cells.len(), 64);
                assert!(a.str(&a.head.status).starts_with("move "));
                a.cells
                    .iter()
                    .filter(|c| !a.str(&c.symbol).is_empty())
                    .count()
            })
            .unwrap();
        drawn += host
            .fetch(3, 0, Want::Lines(0..20), t0, |a| a.lines.len())
            .unwrap();
    }
    let made = allocations() - before;
    // The counter sees an allocation on this thread.
    let b = allocations();
    drop(std::hint::black_box(Vec::<u8>::with_capacity(1)));
    assert_eq!(allocations(), b + 1);
    assert_eq!(made, 0, "100 steps allocated {made} times");
    assert_eq!(drawn, 100 * (15 + 20));
    assert_eq!(host.state(), 103u64.to_le_bytes());
}
