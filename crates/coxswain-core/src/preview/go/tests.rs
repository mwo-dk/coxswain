use super::*;
use crate::preview::{Got, Offer, Session};

/// Two games: a 9×9 one with a variation and a comment, and a 13×13 one.
const TWO: &str = "(;SZ[9]PB[Kim]BR[3d]PW[Lee]KM[6.5]RE[B+R]EV[Cup];B[ee];W[ec]C[A comment](;B[cc];W[dc])(;B[gc]N[Other]))(;SZ[13]PB[Two];B[aa])";

struct Dir(PathBuf);
impl Dir {
    fn new(name: &str, text: &str) -> (Dir, PathBuf) {
        static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let d = std::env::temp_dir().join(format!("coxswain-preview-go-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let p = d.join(name);
        std::fs::write(&p, text).unwrap();
        (Dir(d), p)
    }
}
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Opened, and ticked as the app does until the list is read and nothing is waited for.
fn open(p: &Path, state: Option<&[u8]>) -> Go {
    let (mut g, kind) = Go::open(Files::path(p), "go", &Offer::terminal("en-GB", 80, 24), state).unwrap();
    assert_eq!(kind, Kind::Blocks);
    let limit = std::time::Instant::now() + crate::test_limit(std::time::Duration::from_secs(10));
    while !matches!(g.count(), Count::Exact(_)) || g.waiting.is_some() {
        g.event(Event::Tick).unwrap();
        assert!(std::time::Instant::now() < limit, "the list was never read");
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    g
}

fn with_view<R>(g: &Go, f: impl FnOnce(&Arena<'_>) -> R) -> R {
    let mut a = Arena::default();
    g.view(&mut a);
    f(&a)
}

fn block<'a>(a: &'a Arena<'_>, id: u32) -> Option<&'a crate::preview::Placed> {
    a.blocks.iter().find(|b| b.id == id)
}

/// A note's or a choice's text, all of it.
fn note(g: &Go, id: u32) -> String {
    with_view(g, |a| match block(a, id).map(|b| &b.block) {
        Some(Block::Note { lines }) => a.lines[lines.start as usize..lines.end as usize].iter().map(|l| a.spans[l.start as usize..l.end as usize].iter().map(|s| a.str(&s.text)).collect::<String>()).collect::<Vec<_>>().join("\n"),
        Some(Block::Choice { label, options, .. }) => std::iter::once(a.str(&a.texts[*label as usize]).to_string()).chain(a.texts[options.start as usize..options.end as usize].iter().map(|t| a.str(t).to_string())).collect::<Vec<_>>().join(" | "),
        _ => String::new(),
    })
}

/// The board's cell at a point: its symbol, marks and tint; and the board's keys.
fn point(g: &Go, x: u32, y: u32) -> (String, Marks, Tint) {
    with_view(g, |a| {
        let Some(Block::Grid { columns, cells, on: GridOn::Points, .. }) = block(a, BOARD).map(|b| &b.block) else { panic!("no board") };
        let c = &a.cells[(cells.start + y * columns + x) as usize];
        (a.str(&c.symbol).to_string(), c.marks, c.tint)
    })
}

fn keys(g: &Go) -> GridKeys {
    with_view(g, |a| match block(a, BOARD).map(|b| &b.block) {
        Some(Block::Grid { keys, .. }) => *keys,
        _ => panic!("no board"),
    })
}

fn status(g: &Go) -> String {
    with_view(g, |a| a.str(&a.head.status).to_string())
}

fn step(g: &mut Go, s: Step) {
    g.event(Event::Step(BOARD, s)).unwrap();
}

#[test]
fn the_games_as_a_table_then_a_game_on_its_points() {
    let (_d, p) = Dir::new("two.sgf", TWO);
    let mut g = open(&p, None);
    assert!(g.shown.is_none(), "two games: the table first");
    with_view(&g, |a| {
        let Some(Block::Table { columns, rows, .. }) = block(a, TABLE).map(|b| &b.block) else { panic!() };
        assert_eq!((columns.len(), *rows), (12, Count::Exact(2)));
    });
    assert!(status(&g).contains("2"));
    g.fetch(TABLE, 0, Want::Rows(0..10)).unwrap();
    let mut a = Arena::default();
    g.chunk(&mut a);
    assert_eq!((a.got, a.rows.len()), (Got::Rows, 2));
    let row: Vec<String> = a.lines[a.rows[0].start as usize..a.rows[0].end as usize].iter().map(|l| a.spans[l.start as usize..l.end as usize].iter().map(|s| a.str(&s.text)).collect()).collect();
    assert_eq!(row, ["1", "Kim", "3d", "Lee", "", "B+R", "Cup", "", "9", "6.5", "", "4"]);

    g.event(Event::Pick(TABLE, Target::Row(0))).unwrap();
    // Before the first move: the star points, nothing to play but points.
    assert_eq!(keys(&g), GridKeys::Step);
    assert_eq!(point(&g, 4, 4).0, "go:+");
    // Every empty point is a move to try: none is marked pickable, which both apps would draw (#1566).
    assert!(!point(&g, 0, 0).1.contains(Marks::PICKABLE));
    assert!(note(&g, HEADING).contains("Kim 3d – Lee  B+R") && note(&g, HEADING).contains("Komi 6.5"));
    // Two moves on: the stone last played marked, the two ways on lettered in red.
    step(&mut g, Step::By(2));
    assert_eq!(point(&g, 4, 2).0, "go:w");
    assert!(point(&g, 4, 2).1.contains(Marks::LAST));
    assert_eq!(point(&g, 2, 2), ("text:A".into(), Marks::NONE, Tint::Red));
    assert_eq!(point(&g, 6, 2).0, "text:B");
    assert!(note(&g, COMMENT).contains("A comment"));
    assert!(note(&g, BRANCHES).contains("A 3 ● C7") && note(&g, BRANCHES).contains("B 3 ● G7"));
    assert!(note(&g, HEADING).contains("2 ○ E7") && note(&g, HEADING).contains("Black to move"));
    // On, then Down to the other variation of that move, and Up back.
    step(&mut g, Step::By(1));
    assert_eq!(point(&g, 2, 2).0, "go:b");
    step(&mut g, Step::Aside(1));
    assert_eq!((point(&g, 6, 2).0.as_str(), point(&g, 2, 2).0.as_str()), ("go:b", "go:+"));
    assert!(note(&g, VARIATIONS).contains("Variation 2 of 2") && note(&g, COMMENT).contains("Other"));
    step(&mut g, Step::Aside(-1));
    assert_eq!(point(&g, 2, 2).0, "go:b");
    g.event(Event::Choose("variation", 1)).unwrap();
    assert_eq!(point(&g, 6, 2).0, "go:b");
    // Home and End: the start, then the end of the main line, as before.
    step(&mut g, Step::First);
    step(&mut g, Step::Last);
    assert!(note(&g, HEADING).contains("4 ○ D7  (move 4 of 4)"), "{}", note(&g, HEADING));
    // The moves' labels, by range.
    let rev = with_view(&g, |a| block(a, MOVES).unwrap().revision);
    g.fetch(MOVES, rev, Want::Lines(0..10)).unwrap();
    let mut a = Arena::default();
    g.chunk(&mut a);
    let labels: Vec<String> = a.lines.iter().map(|l| a.spans[l.start as usize..l.end as usize].iter().map(|s| a.str(&s.text)).collect()).collect();
    assert_eq!(labels, ["Before the first move", "1 ● E5", "2 ○ E7", "3 ● C7", "4 ○ D7"]);
    // The next game, the one before, the table again at the row left.
    g.event(Event::Press("next", None)).unwrap();
    assert_eq!(g.shown.as_ref().unwrap().index, 1);
    g.event(Event::Press("prev", None)).unwrap();
    g.event(Event::Press("back", None)).unwrap();
    assert!(g.shown.is_none());
    assert_eq!(with_view(&g, |a| a.head.focus.map(|f| f.1)), Some(Target::Row(0)));
}

#[test]
fn a_stone_placed_by_the_rules_and_the_place_mode() {
    let (_d, p) = Dir::new("one.sgf", "(;SZ[5];B[aa];W[ba];B[bb])");
    let mut g = open(&p, None);
    // One game: on its board at once, no table to go back to.
    assert!(g.shown.is_some());
    with_view(&g, |a| {
        let Some(Block::Buttons { buttons }) = block(a, BUTTONS).map(|b| &b.block) else { panic!() };
        let ids: Vec<&str> = a.buttons[buttons.start as usize..buttons.end as usize].iter().map(|b| a.str(&b.id)).collect();
        assert_eq!(ids, ["place"]);
    });
    // Enter on the board, or Place stones: a point cursor, and Done on Esc.
    g.event(Event::Pick(BOARD, Target::Item(0))).unwrap();
    assert_eq!(keys(&g), GridKeys::Cursor);
    assert!(status(&g).contains("Placing"));
    g.event(Event::Press("done", None)).unwrap();
    assert_eq!(keys(&g), GridKeys::Step);
    g.event(Event::Press("place", None)).unwrap();
    assert_eq!(keys(&g), GridKeys::Cursor);
    // At the end: White to play. On a stone: refused, said.
    step(&mut g, Step::Last);
    g.event(Event::Pick(BOARD, Target::Cell(1, 1))).unwrap();
    assert!(status(&g).contains("cannot"), "{}", status(&g));
    // C5: White plays there, and the line goes on with it.
    g.event(Event::Pick(BOARD, Target::Cell(2, 0))).unwrap();
    assert_eq!(point(&g, 2, 0).0, "go:w");
    assert!(note(&g, HEADING).contains("4 ○ C5"));
    assert_eq!(g.line.len(), 4);
}

#[test]
fn a_state_and_a_hit_open_their_game() {
    let (_d, p) = Dir::new("two.sgf", TWO);
    let g = open(&p, Some(b"1 1"));
    assert_eq!(g.shown.as_ref().map(|s| (s.index, s.game.view().step)), Some((1, 1)));
    with_view(&g, |a| assert_eq!(a.state, b"1 1"));
    let (o, c) = crate::store::MARK;
    let g = open(&p, Some(format!("hit:{o}Two{c}").as_bytes()));
    assert_eq!(g.shown.as_ref().map(|s| s.index), Some(1));
    // Through the one door, as the apps open it.
    let (s, _) = Session::open(Files::path(&p), "go", &Offer::terminal("en-GB", 80, 24), None).unwrap();
    assert!(matches!(s, Session::Go(_)));
}

#[test]
fn a_hit_looked_for_is_stopped_and_the_table_stays() {
    let (_d, p) = Dir::new("two.sgf", TWO);
    let (mut g, _) = Go::open(Files::path(&p), "go", &Offer::terminal("en-GB", 80, 24), Some(b"hit:nothing like it")).unwrap();
    g.event(Event::Press("stop", None)).unwrap();
    assert!(g.waiting.is_none() && g.shown.is_none());
}

#[test]
fn another_game_of_the_same_length_has_its_own_labels() {
    let (_d, p) = Dir::new("same.sgf", "(;SZ[9];B[aa];W[bb])(;SZ[9];B[cc];W[dd])");
    let mut g = open(&p, None);
    g.event(Event::Pick(TABLE, Target::Row(0))).unwrap();
    let rev = with_view(&g, |a| block(a, MOVES).unwrap().revision);
    g.event(Event::Press("next", None)).unwrap();
    let now = with_view(&g, |a| block(a, MOVES).unwrap().revision);
    assert_ne!(rev, now, "the old game's labels would stay");
    assert_eq!(g.fetch(MOVES, rev, Want::Lines(0..3)).unwrap_err().to_string(), Error::Stale.to_string());
    // A pick off the board does nothing.
    assert!(matches!(g.event(Event::Pick(BOARD, Target::Cell(9, 0))).unwrap(), Next::Same));
    assert!(matches!(g.event(Event::Step(BOARD, Step::Aside(i64::MAX))).unwrap(), Next::Same));
}

/// #1461: a Find hit whose game is not found takes "Looking…" and Stop away at once.
#[test]
fn a_hit_not_found_ends_the_looking() {
    let (_d, p) = Dir::new("two.sgf", TWO);
    let mut g = open(&p, None);
    let (tx, rx) = std::sync::mpsc::channel();
    g.waiting = Some(Waiting::Hit(rx, Default::default()));
    assert!(with_view(&g, |a| a.head.busy));
    tx.send(None).unwrap();
    assert_eq!(g.event(Event::Tick).unwrap(), Next::View);
    assert!(g.waiting.is_none() && !with_view(&g, |a| a.head.busy));
}
