use super::*;
use crate::preview::{Got, Offer, Session};

const TWO: &str = "[Event \"Paris\"]\n[White \"Morphy, Paul\"]\n[Black \"Duke Karl\"]\n[Result \"1-0\"]\n[Date \"1858.11.02\"]\n\n1.e4 e5 2.Nf3 d6 {Philidor} 3.d4 Bg4 (3...exd4) 4.dxe5 1-0\n\n[Event \"London\"]\n[White \"Anderssen, Adolf\"]\n[Black \"Kieseritzky, Lionel\"]\n[Result \"1-0\"]\n\n1.e4 e5 2.f4 exf4 3.Bc4 1-0\n";

struct Dir(PathBuf);
impl Dir {
    fn new(name: &str, text: &str) -> (Dir, PathBuf) {
        static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let d = std::env::temp_dir().join(format!("coxswain-preview-games-{}-{n}", std::process::id()));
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

/// Opened, and ticked as the app does until the table is listed.
fn open(p: &Path, state: Option<&[u8]>) -> Games {
    let (mut g, kind) = Games::open(Files::path(p), "chess", &Offer::terminal("en-GB", 80, 24), state).unwrap();
    assert_eq!(kind, Kind::Blocks);
    g.set_notation(Notation::Letters);
    // Not the config.toml of whoever runs the tests: no index built by itself.
    g.side.chess = crate::config::ChessConfig::default();
    let limit = std::time::Instant::now() + crate::test_limit(std::time::Duration::from_secs(10));
    while !g.count_exact() || g.waiting.is_some() || g.loading.is_some() || g.index_busy() {
        g.event(Event::Tick).unwrap();
        assert!(std::time::Instant::now() < limit, "the table never listed");
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    g
}

/// Ticked as the app does until the game picked is read and a position's games are listed:
/// both on threads of their own.
fn settle(g: &mut Games) {
    let limit = std::time::Instant::now() + crate::test_limit(std::time::Duration::from_secs(10));
    while g.loading.is_some() || g.querying.is_some() {
        g.event(Event::Tick).unwrap();
        assert!(std::time::Instant::now() < limit, "never read");
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
}

/// The view now, as the host draws it: its blocks by id, and a copy of what the test reads.
fn with_view<R>(g: &Games, f: impl FnOnce(&Arena<'_>) -> R) -> R {
    let mut a = Arena::default();
    g.view(&mut a);
    f(&a)
}

fn block<'a>(a: &'a Arena<'_>, id: u32) -> Option<&'a crate::preview::Placed> {
    a.blocks.iter().find(|b| b.id == id)
}

fn labels(g: &mut Games, from: u64, to: u64) -> Vec<String> {
    let rev = with_view(g, |a| block(a, MOVES).unwrap().revision);
    g.fetch(MOVES, rev, Want::Lines(from..to)).unwrap();
    let mut a = Arena::default();
    g.chunk(&mut a);
    assert_eq!(a.got, Got::Lines);
    a.lines.iter().map(|l| a.spans[l.start as usize..l.end as usize].iter().map(|s| a.str(&s.text)).collect()).collect()
}

fn symbol(a: &Arena<'_>, column: u32, row: u32) -> (String, Marks) {
    let Some(Block::Grid { columns, cells, .. }) = block(a, BOARD).map(|b| &b.block) else { panic!("no board") };
    let c = &a.cells[(cells.start + row * columns + column) as usize];
    (a.str(&c.symbol).to_string(), c.marks)
}

#[test]
fn a_games_file_is_a_table_and_a_game_a_board() {
    let (_d, p) = Dir::new("two.pgn", TWO);
    let mut g = open(&p, None);
    // Two games: the table, not a board; filled by the time a small file shows.
    with_view(&g, |a| {
        let Some(Block::Table { rows, query, .. }) = block(a, TABLE).map(|b| &b.block) else { panic!("{:?}", a.blocks) };
        assert_eq!((*rows, query.is_some()), (Count::Exact(2), true));
        assert!(!a.head.busy);
    });
    g.fetch(TABLE, g.table_rev, Want::Rows(0..50)).unwrap();
    let mut a = Arena::default();
    g.chunk(&mut a);
    assert_eq!((a.got, a.rows.len()), (Got::Rows, 2));
    let cell = |row: usize, col: u32| a.str(&a.spans[a.lines[(a.rows[row].start + col) as usize].start as usize].text).to_string();
    assert_eq!((cell(0, 1), cell(1, 1), cell(1, 0)), ("Morphy, Paul".to_string(), "Anderssen, Adolf".to_string(), "2".to_string()));
    drop(a);
    // A stale revision fails, and the app takes the view again.
    assert!(matches!(g.fetch(TABLE, g.table_rev + 1, Want::Rows(0..50)), Err(Error::Stale)));

    // The first game: a board with its pieces, edge labels, the moves from the start.
    assert_eq!(g.event(Event::Pick(TABLE, Target::Row(0))).unwrap(), Next::View);
    settle(&mut g);
    with_view(&g, |a| {
        assert_eq!(symbol(a, 0, 7).0, "chess:wR");
        assert_eq!(symbol(a, 4, 0).0, "chess:bK");
        assert_eq!(symbol(a, 4, 4).0, "");
        let Some(Block::Grid { column_labels, row_labels, on, .. }) = block(a, BOARD).map(|b| &b.block) else { panic!() };
        assert_eq!((a.str(&a.texts[column_labels.start as usize]), a.str(&a.texts[row_labels.start as usize]), *on), ("a", "8", GridOn::Cells));
        let Some(Block::Timeline { steps, current }) = block(a, MOVES).map(|b| &b.block) else { panic!() };
        assert_eq!((*steps, *current), (Count::Exact(8), 0));
        assert_eq!(a.str(&a.head.title), "Morphy, Paul – Duke Karl");
        let Some(Block::Note { lines }) = block(a, HEADING).map(|b| &b.block) else { panic!("no heading") };
        let heading: Vec<&str> = lines.clone().map(|l| a.str(&a.spans[a.lines[l as usize].start as usize].text)).collect();
        assert_eq!(heading, ["Morphy, Paul – Duke Karl 1-0", "Paris · 1858.11.02", "White to move"]);
        assert!(a.pairs.iter().any(|(k, v)| a.str(k) == "Event" && a.str(v) == "Paris"));
    });
    let l = labels(&mut g, 0, 8);
    assert_eq!(l.len(), 8);
    assert_eq!((l[1].as_str(), l[3].as_str(), l[7].as_str()), ("e4", "Nf3", "dxe5"));

    // Stepping: the pawn has gone to e4, marked as the last move; the comment after d6.
    assert_eq!(g.event(Event::Step(MOVES, Step::By(1))).unwrap(), Next::View);
    with_view(&g, |a| {
        let (s, m) = symbol(a, 4, 4);
        assert_eq!(s, "chess:wP");
        assert!(m.contains(Marks::LAST));
        assert_eq!(a.state, b"0 1");
        // The buttons have the keys the games view had: the board leaves them to the buttons,
        // and Esc goes back to the table.
        let key = |id: &str| a.buttons.iter().find(|b| a.str(&b.id) == id).map(|b| a.str(&b.key).to_string()).unwrap_or_default();
        let board = &block(a, BOARD).unwrap().block;
        for (id, k) in [("prev", "pageup"), ("next", "pagedown"), ("notation", "n"), ("find", "p"), ("save", "s")] {
            assert_eq!(key(id), k, "{id}");
            let k = k.parse().unwrap();
            assert!(crate::preview_keys::usable(&k, false) && !crate::preview_keys::taken_by(board, &k), "{id}");
        }
        assert_eq!(key("back"), "esc");
    });
    g.event(Event::Pick(MOVES, Target::Item(4))).unwrap();
    with_view(&g, |a| {
        let Some(Block::Note { lines }) = block(a, COMMENT).map(|b| &b.block) else { panic!("no comment: {:?}", a.blocks) };
        assert_eq!(a.str(&a.spans[a.lines[lines.start as usize].start as usize].text), "Philidor");
    });
    // At move 3 the line branches: 3.d4 Bg4 or 3...exd4.
    g.event(Event::Step(MOVES, Step::By(1))).unwrap();
    with_view(&g, |a| {
        let Some(Block::Choice { options, .. }) = block(a, BRANCHES).map(|b| &b.block) else { panic!("no branches: {:?}", a.blocks) };
        let o: Vec<&str> = options.clone().map(|i| a.str(&a.texts[i as usize])).collect();
        assert_eq!(o, ["Bg4", "exd4"]);
    });
    let rev = with_view(&g, |a| block(a, MOVES).unwrap().revision);
    assert_eq!(g.event(Event::Choose("branch", 1)).unwrap(), Next::View);
    assert_ne!(with_view(&g, |a| block(a, MOVES).unwrap().revision), rev, "a new line, new labels");
    assert_eq!(labels(&mut g, 6, 7), ["exd4"]);
    // ↑ on the board (`GridKeys::Step`) swaps it for the variation before it, as the old views'
    // Up did; at the first there is none.
    with_view(&g, |a| assert!(matches!(block(a, BOARD).map(|b| &b.block), Some(Block::Grid { keys: crate::preview::GridKeys::Step, .. }))));
    assert_eq!(g.event(Event::Step(BOARD, Step::Aside(-1))).unwrap(), Next::View);
    assert_eq!(labels(&mut g, 6, 7), ["Bg4"]);
    assert_eq!(g.event(Event::Step(BOARD, Step::Aside(-1))).unwrap(), Next::Same);
    assert_eq!(g.event(Event::Step(BOARD, Step::Aside(1))).unwrap(), Next::View);
    assert_eq!(labels(&mut g, 6, 7), ["exd4"]);

    // The next game, and back to the table.
    g.event(Event::Press("next", None)).unwrap();
    settle(&mut g);
    with_view(&g, |a| assert_eq!(a.str(&a.head.title), "Anderssen, Adolf – Kieseritzky, Lionel"));
    g.event(Event::Press("back", None)).unwrap();
    with_view(&g, |a| assert!(block(a, TABLE).is_some()));
}

#[test]
fn a_query_and_a_sort_make_a_new_table() {
    let (_d, p) = Dir::new("two.pgn", TWO);
    let mut g = open(&p, None);
    let rev = g.table_rev;
    g.event(Event::Query(Some(TABLE), "anders")).unwrap();
    assert_ne!(g.table_rev, rev);
    with_view(&g, |a| assert!(matches!(block(a, TABLE).map(|b| &b.block), Some(Block::Table { rows: Count::Exact(1), .. }))));
    g.event(Event::Pick(TABLE, Target::Row(0))).unwrap();
    settle(&mut g);
    with_view(&g, |a| assert_eq!(a.str(&a.head.title), "Anderssen, Adolf – Kieseritzky, Lionel"));
    g.event(Event::Press("back", None)).unwrap();
    g.event(Event::Query(Some(TABLE), "")).unwrap();
    g.event(Event::Sort(TABLE, 1, false)).unwrap();
    g.fetch(TABLE, g.table_rev, Want::Rows(0..2)).unwrap();
    let mut a = Arena::default();
    g.chunk(&mut a);
    assert_eq!(a.str(&a.spans[a.lines[(a.rows[0].start + 1) as usize].start as usize].text), "Anderssen, Adolf");
}

#[test]
fn a_piece_picked_shows_its_moves_and_a_promotion_asks() {
    let (_d, p) = Dir::new("promo.pgn", "[White \"A\"]\n[Black \"B\"]\n[SetUp \"1\"]\n[FEN \"8/P7/8/8/8/8/8/k6K w - - 0 1\"]\n\n*\n");
    let mut g = open(&p, None);
    // One game: its board at once.
    with_view(&g, |a| assert!(block(a, BOARD).is_some() && block(a, TABLE).is_none(), "{:?}", a.blocks));
    assert_eq!(g.event(Event::Pick(BOARD, Target::Cell(0, 1))).unwrap(), Next::View);
    with_view(&g, |a| {
        assert!(symbol(a, 0, 1).1.contains(Marks::SELECTED));
        assert!(!symbol(a, 7, 7).1.contains(Marks::PICKABLE), "a chess board marks no pieces pickable (#1566)");
        assert!(symbol(a, 0, 0).1.contains(Marks::TARGET));
    });
    g.event(Event::Pick(BOARD, Target::Cell(0, 0))).unwrap();
    let options = with_view(&g, |a| {
        let ask = a.head.ask.as_ref().expect("which piece");
        ask.options.clone().map(|i| a.str(&a.texts[i as usize]).to_string()).collect::<Vec<_>>()
    });
    assert!(options.contains(&"chess:wQ".to_string()), "{options:?}");
    // Esc: back to the view before the pick, nothing picked; then a queen.
    g.event(Event::Answer(None)).unwrap();
    with_view(&g, |a| assert!(a.head.ask.is_none() && symbol(a, 0, 1) == ("chess:wP".into(), Marks::NONE)));
    g.event(Event::Pick(BOARD, Target::Cell(0, 1))).unwrap();
    g.event(Event::Pick(BOARD, Target::Cell(0, 0))).unwrap();
    let q = options.iter().position(|o| o == "chess:wQ").unwrap() as u32;
    g.event(Event::Answer(Some(q))).unwrap();
    with_view(&g, |a| assert_eq!(symbol(a, 0, 0).0, "chess:wQ"));
    assert!(g.position().unwrap().starts_with("Q7/"));

    // The line saved: a new file beside this one, proposed, never written by the session.
    let Next::Propose(Proposal { change: Change::NewFile(name, len), .. }) = g.event(Event::Press("save", None)).unwrap() else { panic!() };
    assert_eq!(name, "promo line.pgn");
    let mut bytes = vec![];
    g.proposed(0, &mut bytes).unwrap();
    assert_eq!(bytes.len() as u64, len);
    let text = String::from_utf8(bytes).unwrap();
    assert!(text.contains("a8=Q") && text.contains("[FEN \"8/P7/8/8/8/8/8/k6K w - - 0 1\"]"), "{text}");
    assert!(!p.with_file_name("promo line.pgn").exists());
    assert_eq!(g.decided(false).unwrap(), Next::Same);
    assert!(matches!(g.proposed(0, &mut vec![]), Err(Error::NothingProposed)));

    // An engine's move, in UCI.
    g.event(Event::Step(MOVES, Step::First)).unwrap();
    assert!(g.play("a7a8n") && g.position().unwrap().starts_with("N7/"));
    assert!(!g.play("h1h5"));
}

#[test]
fn a_state_reopens_where_it_was() {
    let (_d, p) = Dir::new("two.pgn", TWO);
    let mut g = open(&p, None);
    g.event(Event::Pick(TABLE, Target::Row(1))).unwrap();
    settle(&mut g);
    g.event(Event::Step(MOVES, Step::Last)).unwrap();
    let state = with_view(&g, |a| a.state.clone());
    assert_eq!(state, b"1 5");
    let g = open(&p, Some(&state));
    with_view(&g, |a| {
        assert_eq!(a.str(&a.head.title), "Anderssen, Adolf – Kieseritzky, Lionel");
        assert!(matches!(block(a, MOVES).map(|b| &b.block), Some(Block::Timeline { current: 5, .. })));
    });
}

#[test]
fn positions_of_an_epd_file() {
    let (_d, p) = Dir::new("two.epd", "rnbqkbnr/pppppppp/8/8/4P3/8/PPPP1PPP/RNBQKBNR b KQkq - bm e5;\n8/8/8/8/8/8/8/K6k w - -\n");
    let mut g = open(&p, None);
    // Opened on its first position, as before, with which of how many.
    let status = |g: &Games| with_view(g, |a| a.str(&a.head.status).to_string());
    with_view(&g, |a| assert_eq!(symbol(a, 4, 4).0, "chess:wP"));
    assert_eq!(status(&g), "Position 1 of 2");
    // → and ← go between the positions, Home and End to the ends.
    assert_eq!(g.event(Event::Step(BOARD, Step::By(1))).unwrap(), Next::View);
    with_view(&g, |a| assert_eq!((symbol(a, 0, 7).0.as_str(), symbol(a, 7, 7).0.as_str()), ("chess:wK", "chess:bK")));
    assert_eq!(status(&g), "Position 2 of 2");
    assert_eq!(g.event(Event::Step(BOARD, Step::By(1))).unwrap(), Next::Same);
    g.event(Event::Step(BOARD, Step::First)).unwrap();
    assert_eq!(status(&g), "Position 1 of 2");
    g.event(Event::Step(MOVES, Step::Last)).unwrap();
    assert_eq!(status(&g), "Position 2 of 2");
    g.event(Event::Step(BOARD, Step::By(-1))).unwrap();
    // A move played: ← → step that line until it is cleared.
    assert!(g.play("e7e5"));
    g.event(Event::Step(BOARD, Step::By(-1))).unwrap();
    assert_eq!(status(&g), "Position 1 of 2");
    with_view(&g, |a| assert!(a.buttons.iter().any(|b| a.str(&b.id) == "clear_line")));
    assert_eq!(g.event(Event::Press("clear_line", None)).unwrap(), Next::View);
    g.event(Event::Step(BOARD, Step::By(1))).unwrap();
    assert_eq!(status(&g), "Position 2 of 2");

    // Esc goes back to the table of them.
    g.event(Event::Press("back", None)).unwrap();
    with_view(&g, |a| assert!(matches!(block(a, TABLE).map(|b| &b.block), Some(Block::Table { rows: Count::Exact(2), query: None, sorted: None, .. }))));
    g.fetch(TABLE, g.table_rev, Want::Rows(0..10)).unwrap();
    let mut a = Arena::default();
    g.chunk(&mut a);
    assert_eq!(a.rows.len(), 2);
    assert_eq!(a.str(&a.spans[a.lines[(a.rows[0].start + 1) as usize].start as usize].text), "bm e5;");
    drop(a);
    g.event(Event::Pick(TABLE, Target::Row(1))).unwrap();
    with_view(&g, |a| assert_eq!((symbol(a, 0, 7).0.as_str(), symbol(a, 7, 7).0.as_str()), ("chess:wK", "chess:bK")));
}

#[test]
fn a_small_packed_file_shows_before_it_is_listed() {
    use std::io::Write;
    // Past every other test's file, so only this one's listing is held there.
    const HELD: usize = 77_777;
    const GAMES: usize = 80_000;
    let (_d, p) = Dir::new("many.pgn.gz", "");
    let mut z = flate2::write::GzEncoder::new(std::fs::File::create(&p).unwrap(), flate2::Compression::fast());
    for _ in 0..GAMES {
        z.write_all(b"[White \"a\"]\n\n1. e4 *\n\n").unwrap();
    }
    z.finish().unwrap();
    assert!(std::fs::metadata(&p).unwrap().len() < 1 << 20, "a small file that unpacks to megabytes");
    // The listing waits at game HELD: a first view that waited for it would never come.
    crate::chess::games::hold::set(HELD);
    let opened = Games::open(Files::path(&p), "chess", &Offer::terminal("en-GB", 80, 24), None);
    let first = opened.as_ref().ok().map(|(g, _)| with_view(g, |a| (block(a, TABLE).map(|b| b.block.clone()), a.head.busy)));
    crate::chess::games::hold::release();
    let (mut g, _) = opened.unwrap();
    let (table, busy) = first.unwrap();
    let Some(Block::Table { rows: Count::AtLeast(n), .. }) = table else { panic!("{table:?}") };
    assert!(busy && (n as usize) < HELD, "{n}");
    // Let go, the ticks list every game.
    let limit = std::time::Instant::now() + crate::test_limit(std::time::Duration::from_secs(10));
    while !g.count_exact() {
        g.event(Event::Tick).unwrap();
        assert!(std::time::Instant::now() < limit, "the table never listed");
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    assert_eq!(g.count(), Count::Exact(GAMES as u64));
}

#[test]
fn steps_reuse_the_arena() {
    let (_d, p) = Dir::new("two.pgn", TWO);
    let mut g = open(&p, None);
    g.event(Event::Pick(TABLE, Target::Row(0))).unwrap();
    settle(&mut g);
    let mut arena: Arena<'static> = Arena::default();
    let mut caps = None;
    for i in 0..14 {
        g.event(Event::Step(MOVES, if i % 2 == 0 { Step::Last } else { Step::First })).unwrap();
        let mut out = arena.recycle();
        g.view(&mut out);
        let now = (out.blocks.capacity(), out.texts.capacity(), out.cells.capacity(), out.pairs.capacity(), out.made.capacity());
        // After the first views the buffers have grown to the view's size, and stay.
        if i >= 2 {
            assert_eq!(Some(now), caps);
        }
        caps = Some(now);
        arena = out.recycle();
    }
}

#[test]
fn the_session_opens_games_files_and_leaves_the_rest() {
    let (_d, p) = Dir::new("two.pgn", TWO);
    let (s, _) = Session::open(Files::path(&p), "chess", &Offer::desktop("en-GB", 800, 600), None).unwrap();
    assert!(matches!(s, Session::Games(_)));
    let (_d2, sgf) = Dir::new("a.sgf", "(;GM[1]SZ[9];B[ee])");
    let (s, _) = Session::open(Files::path(&sgf), "go", &Offer::desktop("en-GB", 800, 600), None).unwrap();
    assert!(matches!(s, Session::Go(_)), "Go is a session of its own (#1351)");
    // Xiangqi too.
    let (_d3, xq) = Dir::new("xq.pgn", "[Game \"Chinese Chess\"]\n[Red \"Hu\"]\n[Black \"Lin\"]\n\n1. h2e2 h9g7 *\n");
    let (s, _) = Session::open(Files::path(&xq), "chess", &Offer::desktop("en-GB", 800, 600), None).unwrap();
    assert!(matches!(s, Session::Games(_)));
    let (_d4, pdn) = Dir::new("d.pdn", "[White \"A\"]\n[Black \"B\"]\n\n1. 32-28 19-23 *\n");
    let (s, _) = Session::open(Files::path(&pdn), "chess", &Offer::desktop("en-GB", 800, 600), None).unwrap();
    assert!(matches!(s, Session::Games(_)));
}

/// Rows of a side table, each its cells' texts.
fn side_rows(g: &mut Games, block: u32) -> Vec<Vec<String>> {
    let rev = with_view(g, |a| block_of(a, block).map(|b| b.revision)).unwrap_or_else(|| panic!("no block {block}"));
    g.fetch(block, rev, Want::Rows(0..50)).unwrap();
    let mut a = Arena::default();
    g.chunk(&mut a);
    a.rows
        .iter()
        .map(|r| r.clone().map(|l| a.spans[a.lines[l as usize].clone().start as usize..a.lines[l as usize].end as usize].iter().map(|s| a.str(&s.text)).collect()).collect())
        .collect()
}

fn block_of<'a>(a: &'a Arena<'_>, id: u32) -> Option<&'a crate::preview::Placed> {
    a.blocks.iter().find(|b| b.id == id)
}

#[test]
fn a_book_shows_its_moves_and_plays_them() {
    let (d, _) = Dir::new("x.txt", "");
    let p = crate::chess::polyglot::tests::book(&d.0);
    let mut g = open(&p, None);
    // The start position, with the book's moves by weight; the one no rule allows left out.
    with_view(&g, |a| assert_eq!(symbol(a, 4, 7).0, "chess:wK"));
    let rows = side_rows(&mut g, side::BOOK);
    assert_eq!(rows.iter().map(|r| r[0].as_str()).collect::<Vec<_>>(), ["e4", "d4", "Nf3"]);
    // The share with its decimal and the weight, as before.
    assert_eq!((rows[0][1].as_str(), rows[2][2].is_empty()), ("60.0", false));
    assert_eq!(g.event(Event::Pick(side::BOOK, Target::Row(0))).unwrap(), Next::View);
    with_view(&g, |a| assert_eq!(symbol(a, 4, 4).0, "chess:wP"));
    assert_eq!(side_rows(&mut g, side::BOOK)[0][0], "c5");
    with_view(&g, |a| assert!(a.lines.iter().any(|l| a.spans[l.start as usize..l.end as usize].iter().any(|s| a.str(&s.text) == "tiny.bin · Polyglot opening book · 5 entries"))));
    // Right at the end of the line plays the book's first move.
    g.event(Event::Step(MOVES, Step::By(1))).unwrap();
    with_view(&g, |a| assert_eq!(symbol(a, 2, 3).0, "chess:bP"));
    // No way back to a table a book has none of.
    assert_eq!(g.event(Event::Press("back", None)).unwrap(), Next::Same);
}

#[test]
fn the_opening_tree_from_the_index_and_its_games() {
    let (_d, p) = Dir::new("tree.pgn", TWO);
    let mut g = open(&p, None);
    g.event(Event::Pick(TABLE, Target::Row(0))).unwrap();
    settle(&mut g);
    g.event(Event::Press("tree", None)).unwrap();
    // No index yet: a note, and a button that builds one in the background.
    with_view(&g, |a| {
        assert!(block_of(a, side::TREE).is_none());
        assert!(a.buttons.iter().any(|b| a.str(&b.id) == "index" && b.enabled));
    });
    g.event(Event::Press("index", None)).unwrap();
    tick_until(&mut g, "the index", |g| g.side.index.as_ref().is_some_and(|i| i.ready && i.building.is_none()) && with_view(g, |a| block_of(a, side::TREE).is_some()));
    // Both games open with 1.e4.
    let rows = side_rows(&mut g, side::TREE);
    assert_eq!((rows.len(), rows[0][0].as_str(), rows[0][1].as_str()), (1, "e4", "2"));
    // The score as a bar, then in per cent: both games 1-0.
    assert_eq!(rows[0][2], "██████████ 100·0·0");
    with_view(&g, |a| {
        assert!(a.lines.iter().any(|l| a.spans[l.start as usize..l.end as usize].iter().any(|s| a.str(&s.text).starts_with("Position index:"))));
        assert!(a.buttons.iter().any(|b| a.str(&b.id) == "index_remove"));
        assert!(a.buttons.iter().any(|b| a.str(&b.id) == "index" && !b.enabled), "built, and not out of date");
    });
    g.event(Event::Pick(side::TREE, Target::Row(0))).unwrap();
    let rows = side_rows(&mut g, side::TREE);
    assert_eq!(rows[0][0], "e5");
    // The games that reach the position: the table cut to them.
    g.event(Event::Press("list", None)).unwrap();
    settle(&mut g);
    with_view(&g, |a| assert!(matches!(block_of(a, TABLE).map(|b| &b.block), Some(Block::Table { rows: Count::Exact(2), .. }))));
    crate::chess::positions::remove(&p);
}

#[test]
fn an_engines_lines_and_a_review_beside_the_board() {
    use crate::chess::play::{Analysis, EngineLine};
    use crate::chess::review::{Ply, Review};
    let (_d, p) = Dir::new("two.pgn", TWO);
    let mut g = open(&p, None);
    g.event(Event::Pick(TABLE, Target::Row(0))).unwrap();
    settle(&mut g);
    // Engine turns the analysis on and off (with no engine installed it says why, and stays
    // off); Best move says when there is none yet.
    g.event(Event::Press("engine", None)).unwrap();
    if g.side.engines.on {
        g.event(Event::Press("engine", None)).unwrap();
    }
    assert!(!g.side.engines.on && !g.side.engines.busy());
    g.event(Event::Press("best", None)).unwrap();
    with_view(&g, |a| assert!(a.str(&a.head.status).starts_with("The engine has no move")));
    let e4 = crate::chess::play::play(crate::chess::pgn::START, "e2e4").unwrap();
    let e5 = crate::chess::play::play(&e4.fen, "e7e5").unwrap();
    let line = EngineLine { eval: "+0.30".into(), cp: Some(30), best: Some(e4.clone()), moves: vec!["e4".into(), "e5".into()], steps: vec![e4, e5], ..Default::default() };
    g.set_analysis(Some(Analysis { engine: "Fish".into(), depth: 12, lines: vec![line], ..Default::default() }));
    let rows = side_rows(&mut g, side::ENGINE);
    assert_eq!(rows, [["+0.30", "e4 e5"]]);
    // A pick shows the line on the board without playing it, and steps through it.
    g.event(Event::Pick(side::ENGINE, Target::Row(0))).unwrap();
    with_view(&g, |a| {
        assert_eq!(symbol(a, 4, 4).0, "chess:wP");
        assert!(a.str(&a.head.status).starts_with("Game 1 of 2 · Line 1, move 1 of 2"), "{}", a.str(&a.head.status));
        assert!(matches!(block(a, MOVES).map(|b| &b.block), Some(Block::Timeline { current: 0, .. })), "the game stays where it was");
    });
    g.event(Event::Step(MOVES, Step::By(1))).unwrap();
    with_view(&g, |a| assert_eq!(symbol(a, 4, 3).0, "chess:bP"));
    // Back to the game; then the line played up to the move shown.
    g.event(Event::Press("browse_back", None)).unwrap();
    with_view(&g, |a| assert_eq!(symbol(a, 4, 4).0, ""));
    g.event(Event::Pick(side::ENGINE, Target::Row(0))).unwrap();
    g.event(Event::Step(MOVES, Step::Last)).unwrap();
    g.event(Event::Press("browse_play", None)).unwrap();
    with_view(&g, |a| {
        assert!(matches!(block(a, MOVES).map(|b| &b.block), Some(Block::Timeline { current: 2, .. })));
        assert!(block(a, side::ENGINE).is_none(), "the lines were for the position before");
    });
    // A review: its table, the note at the move shown, and the annotated game proposed.
    g.event(Event::Pick(MOVES, Target::Item(1))).unwrap();
    let node = g.line[0];
    let review = Review { engine: "Fish".into(), plies: vec![Ply { node, cp: 30, eval: "+0.30".into(), mark: Some(6), best: vec!["d4".into()] }], total: 7, done: true, ..Default::default() };
    g.set_review(Some(Review { total: 7, plies: vec![], ..Default::default() }));
    with_view(&g, |a| {
        assert_eq!(a.str(&a.head.status), "Game 1 of 2 · Analysing the game: 0 of 7 moves");
        assert!(a.buttons.iter().any(|b| a.str(&b.id) == "review_stop"));
    });
    g.set_review(Some(review));
    assert_eq!(side_rows(&mut g, side::REVIEW), [["e4", "+0.30", "⁈"]]);
    with_view(&g, |a| assert!(a.lines.iter().any(|l| a.spans[l.start as usize..l.end as usize].iter().any(|s| a.str(&s.text).contains("⁈ d4")))));
    let Next::Propose(Proposal { change: Change::NewFile(name, _), .. }) = g.event(Event::Press("annotated", None)).unwrap() else { panic!() };
    assert_eq!(name, "two annotated.pgn");
    // The graph: a point for the start and each move, picked to go there.
    let review = Review { engine: "Fish".into(), start: Some(20), plies: vec![Ply { node, cp: 30, eval: "+0.30".into(), mark: Some(4), best: vec![] }], total: 7, done: true, ..Default::default() };
    g.set_review(Some(review));
    let (rev, regions) = with_view(&g, |a| {
        let b = block(a, side::GRAPH).expect("a graph");
        let Block::Picture { regions, .. } = &b.block else { panic!() };
        (b.revision, regions.len())
    });
    assert_eq!(regions, 2);
    g.fetch(side::GRAPH, rev, Want::Tile(0, 0, 0)).unwrap();
    let mut a = Arena::default();
    g.chunk(&mut a);
    assert!(matches!(a.got, Got::Tile(png) if png.starts_with(b"\x89PNG")));
    // In colour, the ?? move's tick red at the bottom, as before.
    let Got::Tile(png) = a.got else { panic!() };
    let img = image::load_from_memory(png).unwrap().to_rgb8();
    assert_eq!(img.get_pixel(img.width() - 1, img.height() - 1).0, [0xe0, 0x40, 0x40]);
    drop(a);
    g.event(Event::Pick(side::GRAPH, Target::Region(0))).unwrap();
    with_view(&g, |a| assert!(matches!(block(a, MOVES).map(|b| &b.block), Some(Block::Timeline { current: 0, .. }))));
}

#[test]
fn a_bridge_deal_round_its_table_trick_by_trick() {
    const DEALS: &str = "% PBN 2.1\n[Event \"Club pairs\"]\n[Board \"1\"]\n[West \"Ada\"]\n[North \"Ben\"]\n[East \"Cy\"]\n[South \"Di\"]\n[Dealer \"N\"]\n[Deal \"N:AKQ5.T98.765.432 JT9.J765.432.AKQ 876.432.AKQJ.JT9 432.AKQ.T98.8765\"]\n[Declarer \"S\"]\n[Contract \"3NT\"]\n[Result \"9\"]\n[Auction \"N\"]\n1C Pass 1D Pass\n3NT AP\n[Play \"W\"]\nHA H8 H5 H2\nC5 C2 CA C9\n*\n\n[Event \"#\"]\n[Board \"2\"]\n[North \"Eve\"]\n[South \"Fay\"]\n[Contract \"4S\"]\n[Declarer \"N\"]\n[Result \"8\"]\n";
    let (_d, p) = Dir::new("club.pbn", DEALS);
    let mut g = open(&p, None);
    with_view(&g, |a| {
        let Some(Block::Table { columns, rows, .. }) = block(a, TABLE).map(|b| &b.block) else { panic!() };
        assert_eq!((a.str(&a.texts[columns.start as usize + 1]), *rows), ("North–South", Count::Exact(2)));
    });
    g.event(Event::Pick(TABLE, Target::Row(0))).unwrap();
    settle(&mut g);
    let cell = |g: &Games, i: usize| with_view(g, |a| {
        let Some(Block::Grid { cells, columns: 3, rows: 3, .. }) = block(a, bridge::TABLE_GRID).map(|b| &b.block) else { panic!("{:?}", a.blocks) };
        a.str(&a.cells[cells.start as usize + i].symbol).to_string()
    });
    // The auction from West's column (North dealt), and the contract.
    with_view(&g, |a| {
        let Some(Block::Grid { cells, columns: 4, .. }) = block(a, 22).map(|b| &b.block) else { panic!("{:?}", a.blocks) };
        let row: Vec<&str> = (0..4).map(|i| a.str(&a.cells[cells.start as usize + i].symbol)).collect();
        assert_eq!(row, ["", "text:1♣", "text:Pass", "text:1♦"]);
        assert!(a.lines.iter().any(|l| a.spans[l.start as usize..l.end as usize].iter().any(|s| a.str(&s.text).starts_with("Contract 3NT by S"))));
    });
    // North at the top, its hand whole before the first trick; each seat with its player,
    // and which deal of how many, as before.
    assert_eq!(cell(&g, 1), "text:♠AKQ5 ♥1098 ♦765 ♣432");
    assert_eq!(cell(&g, 4), "text:");
    with_view(&g, |a| {
        let Some(Block::Grid { column_labels, row_labels, .. }) = block(a, bridge::TABLE_GRID).map(|b| &b.block) else { panic!() };
        let l = |r: &std::ops::Range<u32>| r.clone().map(|i| a.str(&a.texts[i as usize]).to_string()).collect::<Vec<_>>();
        assert_eq!((l(column_labels), l(row_labels)), (vec!["West Ada".to_string(), String::new(), "East Cy".into()], vec!["North Ben".to_string(), String::new(), "South Di".into()]));
        assert_eq!(a.str(&a.head.status), "Game 1 of 2");
        assert!(block(a, RESULT).is_none());
        assert_eq!(a.head.focus.map(|f| a.blocks[f.0 as usize].id), Some(bridge::TABLE_GRID), "→ plays a trick at once");
    });
    g.event(Event::Step(MOVES, Step::Last)).unwrap();
    assert_eq!(cell(&g, 1), "text:♠AKQ5 ♥109 ♦765 ♣43");
    // Who played which card of the trick on the table.
    assert_eq!(cell(&g, 4), "text:West ♣5 · North ♣2 · East ♣A · South ♣9");
    // West's ace of hearts won the first trick, East's ace of clubs the second.
    with_view(&g, |a| assert!(a.lines.iter().any(|l| a.spans[l.start as usize..l.end as usize].iter().any(|s| a.str(&s.text) == "Tricks: North–South 0 · East–West 2")), "{:?}", a.spans));
    assert_eq!(labels(&mut g, 0, 3)[1], "♥A ♥8 ♥5 ♥2");
    // The next deal, and back.
    g.event(Event::Press("next", None)).unwrap();
    settle(&mut g);
    with_view(&g, |a| assert_eq!(a.str(&a.head.title), "Board 2"));
    g.event(Event::Press("back", None)).unwrap();
    with_view(&g, |a| assert!(block(a, TABLE).is_some()));
}

#[test]
fn squares_and_arrows_a_comment_draws() {
    let (_d, p) = Dir::new("marks.pgn", "[White \"A\"]\n[Black \"B\"]\n\n1. e4 { [%csl Ge4,Rd5][%cal Gg1f3] } e5 *\n");
    let mut g = open(&p, None);
    g.event(Event::Step(MOVES, Step::By(1))).unwrap();
    with_view(&g, |a| {
        let Some(Block::Grid { cells, arrows, .. }) = block(a, BOARD).map(|b| &b.block) else { panic!() };
        let tint = |col: u32, row: u32| a.cells[(cells.start + row * 8 + col) as usize].tint;
        assert_eq!((tint(4, 4), tint(3, 3), tint(0, 0)), (Tint::Green, Tint::Red, Tint::None));
        assert_eq!(&a.arrows[arrows.start as usize..arrows.end as usize], [Arrow { from: (6, 7), to: (5, 5), tint: Tint::Green }]);
    });
    // Flipped: the same squares, drawn from Black's side.
    g.event(Event::Press("flip", None)).unwrap();
    with_view(&g, |a| {
        let Some(Block::Grid { cells, .. }) = block(a, BOARD).map(|b| &b.block) else { panic!() };
        assert_eq!(a.cells[(cells.start + 3 * 8 + 3) as usize].tint, Tint::Green);
    });
}

#[test]
fn the_whole_move_tree_as_text_with_links() {
    let (_d, p) = Dir::new("two.pgn", TWO);
    let mut g = open(&p, None);
    g.event(Event::Pick(TABLE, Target::Row(0))).unwrap();
    settle(&mut g);
    let text = |g: &mut Games| {
        let (rev, n) = with_view(g, |a| match block(a, moves::TREE_TEXT).map(|b| (b.revision, b.block.clone())) {
            Some((rev, Block::Text { lines, .. })) => (rev, lines.get()),
            other => panic!("{other:?}"),
        });
        g.fetch(moves::TREE_TEXT, rev, Want::Lines(0..n)).unwrap();
        let mut a = Arena::default();
        g.chunk(&mut a);
        let lines: Vec<String> = a.lines.iter().map(|l| a.spans[l.start as usize..l.end as usize].iter().map(|s| a.str(&s.text)).collect()).collect();
        let links: Vec<(String, String)> = a.spans.iter().filter_map(|s| Some((a.str(&s.text).to_string(), a.str(s.link.as_ref()?).to_string()))).collect();
        let current: Vec<String> = a.spans.iter().filter(|s| s.role == crate::preview::Role::Match).map(|s| a.str(&s.text).to_string()).collect();
        (lines, links, current)
    };
    // The main line, the variation on a line of its own, and the rest.
    let (lines, links, current) = text(&mut g);
    assert_eq!(lines.len(), 3, "{lines:?}");
    assert!(lines[0].contains("Nf3") && lines[0].contains("Philidor") && lines[1].starts_with('(') && lines[1].contains("exd4") && lines[2].contains("dxe5"), "{lines:?}");
    assert!(current.is_empty());
    // A link goes to its move, through the variation.
    let (_, target) = links.iter().find(|(t, _)| t == "exd4").unwrap().clone();
    assert_eq!(g.event(Event::Follow(&target)).unwrap(), Next::View);
    with_view(&g, |a| assert!(matches!(block(a, MOVES).map(|b| &b.block), Some(Block::Timeline { current: 6, .. }))));
    assert_eq!(text(&mut g).2, ["exd4"]);
    // Every move is pickable too: the terminal app's Enter on a line reaches any of its moves.
    let (rev, n) = with_view(&g, |a| match block(a, moves::TREE_TEXT).map(|b| (b.revision, b.block.clone())) {
        Some((rev, Block::Text { lines, .. })) => (rev, lines.get()),
        other => panic!("{other:?}"),
    });
    g.fetch(moves::TREE_TEXT, rev, Want::Lines(0..n)).unwrap();
    let mut a = Arena::default();
    g.chunk(&mut a);
    let picks: Vec<(u64, u32)> = a.marks.iter().filter_map(|(t, m)| match t {
        Target::Span(r, k) if m.contains(Marks::PICKABLE) => Some((*r, *k)),
        _ => None,
    }).collect();
    let nf3 = picks.iter().copied().find(|&(r, k)| a.str(&a.spans[(a.lines[r as usize].start + k) as usize].text) == "Nf3").expect("Nf3 pickable");
    drop(a);
    assert_eq!(g.event(Event::Pick(moves::TREE_TEXT, Target::Span(nf3.0, nf3.1))).unwrap(), Next::View);
    assert_eq!(text(&mut g).2, ["Nf3"]);
    assert_eq!(g.event(Event::Pick(moves::TREE_TEXT, Target::Span(nf3.0, 999))).unwrap(), Next::Same, "no such span");
    // A move played is a variation of its own in the tree.
    g.event(Event::Step(MOVES, Step::First)).unwrap();
    assert!(g.play("d2d4"));
    let (lines, _, current) = text(&mut g);
    assert!(lines.iter().any(|l| l == "(1.d4)"), "{lines:?}");
    assert_eq!(current, ["d4"]);
}

#[test]
fn filters_the_notation_and_a_move_typed() {
    let (_d, p) = Dir::new("two.pgn", TWO);
    let mut g = open(&p, None);
    with_view(&g, |a| {
        assert!(a.str(&a.head.status).starts_with("Games: 2 of 2 · sorted by # ↑"), "{}", a.str(&a.head.status));
        assert!(a.buttons.iter().any(|b| a.str(&b.id) == "clear" && !b.enabled));
        assert!(block(a, RESULT).is_some());
    });
    // A result, a rating, then all games again.
    g.event(Event::Choose("result", 2)).unwrap();
    with_view(&g, |a| assert!(matches!(block(a, TABLE).map(|b| &b.block), Some(Block::Table { rows: Count::Exact(0), .. }))));
    g.event(Event::Choose("result", 0)).unwrap();
    g.event(Event::Press("elo", Some("2600"))).unwrap();
    with_view(&g, |a| assert!(a.str(&a.head.status).contains("Rating at least ≥ 2600"), "{}", a.str(&a.head.status)));
    with_view(&g, |a| assert!(matches!(block(a, TABLE).map(|b| &b.block), Some(Block::Table { rows: Count::Exact(0), .. }))));
    g.event(Event::Press("clear", None)).unwrap();
    with_view(&g, |a| assert!(a.str(&a.head.status).starts_with("Games: 2 of 2 · sorted")));

    g.event(Event::Pick(TABLE, Target::Row(0))).unwrap();
    settle(&mut g);
    with_view(&g, |a| assert_eq!(a.str(&a.head.status), "Game 1 of 2"));
    assert_eq!(labels(&mut g, 3, 4), ["Nf3"]);
    g.event(Event::Press("notation", None)).unwrap();
    assert_eq!(labels(&mut g, 3, 4), ["♘f3"]);
    // A move typed: played when it fits, said when it does not.
    g.event(Event::Press("move", Some("Nh3"))).unwrap();
    with_view(&g, |a| assert_eq!(symbol(a, 7, 5).0, "chess:wN"));
    g.event(Event::Press("move", Some("Ke5"))).unwrap();
    with_view(&g, |a| assert!(a.str(&a.head.status).starts_with("no move fits")));
    // Find this position needs the search helper; without it, it says so.
    g.event(Event::Press("find", None)).unwrap();
    with_view(&g, |a| assert!(a.str(&a.head.status).starts_with("Find this position needs words in files")));
}

#[test]
fn shares_add_up_to_a_hundred() {
    for w in [vec![20u8, 8, 4, 20, 20, 10, 15, 10], vec![1], vec![200, 200, 1]] {
        let mut s = w.clone();
        percent(&mut s);
        assert_eq!(s.iter().map(|&x| x as u32).sum::<u32>(), 100, "{w:?} {s:?}");
        assert!(s.iter().all(|&x| x >= 1));
    }
}

#[test]
fn a_xiangqi_tree_move_is_played_by_the_rules() {
    let g = |moves: &str| format!("[Game \"Chinese Chess\"]\n[Red \"r\"]\n[Black \"b\"]\n[Result \"1-0\"]\n\n{moves} 1-0\n\n");
    // The third game's cannon takes with no screen: read as written, against the rules.
    let (_d, p) = Dir::new("xq.pgn", &[g("1. h2e2 h9g7"), g("1. b2e2 b9c7"), g("1. h2h7")].concat());
    let mut g = open(&p, None);
    g.event(Event::Pick(TABLE, Target::Row(0))).unwrap();
    settle(&mut g);
    g.event(Event::Press("tree", None)).unwrap();
    g.event(Event::Press("index", None)).unwrap();
    let limit = std::time::Instant::now() + crate::test_limit(std::time::Duration::from_secs(30));
    while with_view(&g, |a| block(a, side::TREE).is_none()) {
        g.event(Event::Tick).unwrap();
        assert!(std::time::Instant::now() < limit, "the index never came");
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let rows = side_rows(&mut g, side::TREE);
    let mut names: Vec<&str> = rows.iter().map(|r| r[0].as_str()).collect();
    names.sort_unstable();
    assert_eq!(names, ["b2e2", "h2e2", "h2h7"]);
    let row = |name: &str| rows.iter().position(|r| r[0] == name).unwrap() as u64;
    let (b2e2, h2e2, h2h7) = (row("b2e2"), row("h2e2"), row("h2h7"));
    let before = with_view(&g, |a| (0..90).map(|i| symbol(a, i % 9, i / 9).0).collect::<Vec<_>>());
    let nodes = |g: &Games| g.shown.as_ref().unwrap().game.tree().unwrap().nodes.len();
    let status = |g: &Games| with_view(g, |a| a.str(&a.head.status).to_string());
    // A move against the rules, as a file has it: refused and said, the board as it was.
    let n = nodes(&g);
    g.event(Event::Pick(side::TREE, Target::Row(h2h7))).unwrap();
    assert!(status(&g).starts_with("no move fits"), "{}", status(&g));
    assert_eq!(nodes(&g), n);
    with_view(&g, |a| assert_eq!((0..90).map(|i| symbol(a, i % 9, i / 9).0).collect::<Vec<_>>(), before));
    // The game's own next move: stepped to, no variation added.
    g.event(Event::Pick(side::TREE, Target::Row(h2e2))).unwrap();
    assert_eq!(nodes(&g), n, "the game's own move, not a new one");
    with_view(&g, |a| assert!(matches!(block(a, MOVES).map(|b| &b.block), Some(Block::Timeline { current: 1, .. }))));
    g.event(Event::Step(MOVES, Step::By(-1))).unwrap();
    let rows = side_rows(&mut g, side::TREE);
    let b2e2 = rows.iter().position(|r| r[0] == "b2e2").map_or(b2e2, |i| i as u64);
    // Not this game's move: played as your line, the board after it, and the tree of that position.
    g.event(Event::Pick(side::TREE, Target::Row(b2e2))).unwrap();
    with_view(&g, |a| {
        assert_ne!((0..90).map(|i| symbol(a, i % 9, i / 9).0).collect::<Vec<_>>(), before);
        assert!(matches!(block(a, MOVES).map(|b| &b.block), Some(Block::Timeline { current: 1, .. })));
    });
    assert_eq!(side_rows(&mut g, side::TREE)[0][0], "b9c7");
    // Red's and Black's moves numbered in pairs: Red 1, Black 1, then Red 2.
    let last = |g: &Games| {
        let s = g.shown.as_ref().unwrap();
        let v = s.game.view();
        let n = &s.game.tree().unwrap().nodes[v.line[v.step as usize - 1] as usize];
        (n.white, n.number)
    };
    assert_eq!(last(&g), (true, 1));
    g.event(Event::Pick(side::TREE, Target::Row(0))).unwrap();
    assert_eq!(last(&g), (false, 1));
    assert!(g.play("h0g2"));
    assert_eq!(last(&g), (true, 2));
    g.event(Event::Step(MOVES, Step::By(-2))).unwrap();
    // Left goes back to the game's position.
    g.event(Event::Step(MOVES, Step::By(-1))).unwrap();
    with_view(&g, |a| assert_eq!((0..90).map(|i| symbol(a, i % 9, i / 9).0).collect::<Vec<_>>(), before));
    // #1440: the board turned with Flip stays turned as your moves are played and stepped.
    let flipped = |g: &Games| g.shown.as_ref().unwrap().game.view().flipped;
    g.event(Event::Press("flip", None)).unwrap();
    g.event(Event::Pick(side::TREE, Target::Row(0))).unwrap();
    assert!(flipped(&g), "a tree move played");
    g.event(Event::Step(BOARD, Step::By(-1))).unwrap();
    assert!(flipped(&g), "stepped back");
    crate::chess::positions::remove(&p);
}

/// The engine runs for the session on a thread: a UCI engine of a few lines (a shell script)
/// answers, the lines show beside the board, and a move played asks again.
#[cfg(unix)]
#[test]
fn the_engine_on_answers_at_each_position() {
    use std::os::unix::fs::PermissionsExt;
    let (d, p) = Dir::new("two.pgn", TWO);
    let engine = d.0.join("engine");
    std::fs::write(
        &engine,
        "#!/bin/sh\nwhile read l; do case \"$l\" in uci) echo 'id name Fake 1'; echo uciok;; isready) echo readyok;; go*) echo 'info depth 9 multipv 1 score cp 30 pv e2e4 e7e5'; echo 'bestmove e2e4';; quit) exit 0;; esac; done\n",
    )
    .unwrap();
    std::fs::set_permissions(&engine, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut g = open(&p, None);
    let mut cfg = crate::config::Config::default();
    cfg.chess.engine = engine.display().to_string();
    cfg.chess.engine_time = 100;
    cfg.chess.engine_lines = 1;
    g.side.engines = engine::Engines::new(cfg);
    g.event(Event::Pick(TABLE, Target::Row(0))).unwrap();
    settle(&mut g);
    g.event(Event::Press("engine", None)).unwrap();
    let limit = std::time::Instant::now() + crate::test_limit(std::time::Duration::from_secs(20));
    while with_view(&g, |a| block(a, side::ENGINE).is_none()) {
        g.event(Event::Tick).unwrap();
        assert!(std::time::Instant::now() < limit, "the engine never answered: {:?}", g.said);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert_eq!(side_rows(&mut g, side::ENGINE)[0][1], "e4 e5");
    // Best move plays it; the engine is asked about the next position.
    g.event(Event::Press("best", None)).unwrap();
    with_view(&g, |a| {
        assert_eq!(symbol(a, 4, 4).0, "chess:wP");
        assert!(block(a, side::ENGINE).is_none() && a.head.busy, "asked again");
    });
    g.event(Event::Press("engine", None)).unwrap();
    assert!(!g.side.engines.busy());
}

/// Two games of the same length, the first with a comment and a variation: the second shown
/// after it must show its own.
const SAME_LENGTH: &str = "[White \"A\"]\n[Black \"B\"]\n[Result \"1-0\"]\n\n1.e4 {first} e5 (1...c5) 1-0\n\n[White \"C\"]\n[Black \"D\"]\n[Result \"0-1\"]\n\n1.d4 d5 0-1\n";

fn tree_lines(g: &mut Games) -> Vec<String> {
    let (rev, n) = with_view(g, |a| match block(a, moves::TREE_TEXT).map(|b| (b.revision, b.block.clone())) {
        Some((rev, Block::Text { lines, .. })) => (rev, lines.get()),
        other => panic!("{other:?}"),
    });
    g.fetch(moves::TREE_TEXT, rev, Want::Lines(0..n)).unwrap();
    let mut a = Arena::default();
    g.chunk(&mut a);
    a.lines.iter().map(|l| a.spans[l.start as usize..l.end as usize].iter().map(|s| a.str(&s.text)).collect()).collect()
}

#[test]
fn another_game_takes_nothing_of_the_last_one() {
    use crate::chess::review::{Ply, Review};
    let (_d, p) = Dir::new("same.pgn", SAME_LENGTH);
    let mut g = open(&p, None);
    // The game is read on a thread: the table shows, busy and loading, until a tick takes it.
    g.event(Event::Pick(TABLE, Target::Row(0))).unwrap();
    with_view(&g, |a| {
        assert!(block(a, TABLE).is_some() && a.head.busy);
        assert!(a.str(&a.head.status).starts_with("Loading…"), "{}", a.str(&a.head.status));
    });
    settle(&mut g);
    assert!(tree_lines(&mut g).concat().contains("first"));
    let node = g.line[0];
    g.set_review(Some(Review { engine: "Fish".into(), plies: vec![Ply { node, cp: 30, eval: "+0.30".into(), mark: Some(4), best: vec![] }], total: 3, done: true, ..Default::default() }));
    g.event(Event::Press("next", None)).unwrap();
    settle(&mut g);
    // Its own moves, comments and result; no review of the last game to save or to show.
    let lines = tree_lines(&mut g).concat();
    assert!(lines.contains("d4") && !lines.contains("first") && !lines.contains("c5") && lines.contains("0-1"), "{lines}");
    assert!(g.side.review().is_none());
    assert_eq!(g.event(Event::Press("annotated", None)).unwrap(), Next::View, "nothing proposed");
    with_view(&g, |a| assert_eq!(a.str(&a.head.status), "Analyse the game first (g) · Game 2 of 2"));
    // Back: no game, no review, no engine.
    g.set_review(Some(Review { total: 3, ..Default::default() }));
    g.event(Event::Press("back", None)).unwrap();
    assert!(g.shown.is_none() && g.side.review().is_none() && !g.side.engines.busy());
}

#[test]
fn what_the_app_names_is_checked() {
    let (_d, p) = Dir::new("two.pgn", TWO);
    let mut g = open(&p, None);
    g.event(Event::Pick(TABLE, Target::Row(0))).unwrap();
    settle(&mut g);
    for (c, r) in [(8, 0), (0, 8), (u32::MAX, u32::MAX), (u32::MAX / 8, 1)] {
        assert_eq!(g.event(Event::Pick(BOARD, Target::Cell(c, r))).unwrap(), Next::Same, "{c} {r}");
    }
    // The first game has none before it.
    assert_eq!(g.event(Event::Press("prev", None)).unwrap(), Next::Same);
    assert!(g.loading.is_none());
    assert_eq!(g.event(Event::Step(BOARD, Step::By(i64::MAX))).unwrap(), Next::View);
    assert_eq!(g.event(Event::Step(BOARD, Step::By(i64::MIN))).unwrap(), Next::View);
    // The graph's last point and past it: the last move, no overflow.
    g.event(Event::Pick(side::GRAPH, Target::Region(u32::MAX))).unwrap();
    assert_eq!(g.shown.as_ref().unwrap().game.view().step, 7);
}

#[test]
fn the_games_table_reports_its_order_so_s_goes_on() {
    let (_d, p) = Dir::new("two.pgn", TWO);
    let mut g = open(&p, None);
    let sorted = |g: &Games| with_view(g, |a| match block(a, TABLE).map(|b| &b.block) {
        Some(Block::Table { sorted, .. }) => *sorted,
        _ => panic!(),
    });
    // # up at first, said as it is: the terminal's S sends # down, then the next column up.
    assert_eq!(sorted(&g), Some((0, false)));
    g.event(Event::Sort(TABLE, 0, true)).unwrap();
    assert_eq!(sorted(&g), Some((0, true)));
    g.event(Event::Sort(TABLE, 1, false)).unwrap();
    assert_eq!(sorted(&g), Some((1, false)));
}

#[test]
fn block_ids_are_one_kind_each() {
    use std::collections::HashMap;
    // Each id one kind of block, whatever the view, as an app keeps its state by id.
    let mut kinds: HashMap<u32, std::mem::Discriminant<Block>> = HashMap::new();
    let mut check = |g: &Games| {
        with_view(g, |a| {
            for b in &a.blocks {
                let d = std::mem::discriminant(&b.block);
                assert_eq!(*kinds.entry(b.id).or_insert(d), d, "block {} is two kinds", b.id);
            }
        })
    };
    let (_d, p) = Dir::new("two.pgn", TWO);
    let mut g = open(&p, None);
    check(&g);
    g.event(Event::Pick(TABLE, Target::Row(0))).unwrap();
    settle(&mut g);
    g.event(Event::Press("tree", None)).unwrap();
    g.event(Event::Press("move", Some("N"))).unwrap();
    check(&g);
    let (_d2, pbn) = Dir::new("d.pbn", "[Board \"1\"]\n[Deal \"N:AKQ5.T98.765.432 JT9.J765.432.AKQ 876.432.AKQJ.JT9 432.AKQ.T98.8765\"]\n\n[Board \"2\"]\n[Deal \"N:AKQ5.T98.765.432 JT9.J765.432.AKQ 876.432.AKQJ.JT9 432.AKQ.T98.8765\"]\n");
    let mut b = open(&pbn, None);
    b.event(Event::Pick(TABLE, Target::Row(0))).unwrap();
    settle(&mut b);
    check(&b);
}

#[test]
fn esc_closes_what_is_open_over_the_game_first() {
    let (_d, p) = Dir::new("two.pgn", TWO);
    let mut g = open(&p, None);
    g.event(Event::Pick(TABLE, Target::Row(0))).unwrap();
    settle(&mut g);
    g.event(Event::Press("tree", None)).unwrap();
    g.event(Event::Press("move", Some("N"))).unwrap();
    assert!(g.picking.is_some() && g.side.pane.is_some());
    g.event(Event::Press("back", None)).unwrap();
    assert!(g.picking.is_none() && g.side.pane.is_some() && g.shown.is_some());
    g.event(Event::Press("back", None)).unwrap();
    assert!(g.side.pane.is_none() && g.shown.is_some());
    g.event(Event::Press("back", None)).unwrap();
    assert!(g.shown.is_none());
    // A file of one game: Back only while something is open over it.
    let (_d2, one) = Dir::new("one.pgn", "[White \"A\"]\n[Black \"B\"]\n\n1.e4 *\n");
    let mut g = open(&one, None);
    let back = |g: &Games| with_view(g, |a| a.buttons.iter().any(|b| a.str(&b.id) == "back"));
    assert!(!back(&g));
    g.event(Event::Press("tree", None)).unwrap();
    assert!(back(&g));
    g.event(Event::Press("back", None)).unwrap();
    assert!(!back(&g) && g.shown.is_some());
}

#[test]
fn a_move_typed_narrows_the_legal_moves_with_their_squares_lit() {
    let (_d, p) = Dir::new("two.pgn", TWO);
    let mut g = open(&p, None);
    g.event(Event::Pick(TABLE, Target::Row(0))).unwrap();
    settle(&mut g);
    // Several moves start with N: listed, with the focus, their squares lit.
    assert_eq!(g.event(Event::Press("move", Some("N"))).unwrap(), Next::View);
    with_view(&g, |a| {
        let t = block(a, PICK).expect("the moves listed");
        assert!(matches!(t.block, Block::Table { rows: Count::Exact(4), .. }));
        assert_eq!(a.head.focus.map(|f| f.1), Some(Target::Row(0)));
        // Their squares to go to lit; a chess board marks no pieces pickable (#1566).
        assert!(!symbol(a, 1, 7).1.contains(Marks::PICKABLE) && !symbol(a, 6, 7).1.contains(Marks::PICKABLE));
        assert!(symbol(a, 5, 5).1.contains(Marks::TARGET) && !symbol(a, 4, 4).1.contains(Marks::TARGET));
    });
    let rows = side_rows(&mut g, PICK);
    assert_eq!(rows.iter().map(|r| r[0].as_str()).collect::<Vec<_>>(), ["Na3", "Nc3", "Nf3", "Nh3"]);
    // One picked: played; the list goes.
    assert_eq!(g.event(Event::Pick(PICK, Target::Row(2))).unwrap(), Next::View);
    with_view(&g, |a| assert!(symbol(a, 5, 5).0 == "chess:wN" && block(a, PICK).is_none()));
    // One it starts: played at once; UCI too.
    g.event(Event::Step(BOARD, Step::First)).unwrap();
    g.event(Event::Press("move", Some("Nh"))).unwrap();
    with_view(&g, |a| assert_eq!(symbol(a, 7, 5).0, "chess:wN"));
    g.event(Event::Step(BOARD, Step::First)).unwrap();
    g.event(Event::Press("move", Some("b1a3"))).unwrap();
    with_view(&g, |a| assert_eq!(symbol(a, 0, 5).0, "chess:wN"));
    // A list typed at one position is gone at another.
    g.event(Event::Step(BOARD, Step::First)).unwrap();
    g.event(Event::Press("move", Some("N"))).unwrap();
    g.event(Event::Step(BOARD, Step::By(1))).unwrap();
    with_view(&g, |a| assert!(block(a, PICK).is_none()));
}

#[test]
fn your_line_cleared_and_an_engine_line_left_or_played() {
    use crate::chess::play::{Analysis, EngineLine};
    let (_d, p) = Dir::new("two.pgn", TWO);
    let mut g = open(&p, None);
    g.event(Event::Pick(TABLE, Target::Row(0))).unwrap();
    settle(&mut g);
    let clear = |g: &Games| with_view(g, |a| a.buttons.iter().any(|b| a.str(&b.id) == "clear_line" && a.str(&b.key) == "c"));
    assert!(!clear(&g));
    // Two moves of the game, then two of yours: Clear goes back to the game's last one.
    g.event(Event::Pick(MOVES, Target::Item(2))).unwrap();
    assert!(g.play("b1c3") && g.play("b8c6"));
    assert!(clear(&g));
    let nodes = g.shown.as_ref().unwrap().game.tree().unwrap().nodes.len();
    assert_eq!(g.event(Event::Press("clear_line", None)).unwrap(), Next::View);
    let s = g.shown.as_ref().unwrap();
    assert!(!clear(&g) && s.game.tree().unwrap().nodes.len() < nodes);
    assert_eq!(s.game.view().step, 2);
    let lines = tree_lines(&mut g).concat();
    assert!(!lines.contains("Nc6") && !lines.contains("Nc3"), "{lines}");

    // An engine line: Enter on the board plays it up to the move shown; ← on its first move
    // goes back to the game.
    let e4 = crate::chess::play::play(&g.position().unwrap(), "g1f3").unwrap();
    let line = EngineLine { eval: "+0.30".into(), cp: Some(30), best: Some(e4.clone()), moves: vec!["Nf3".into()], steps: vec![e4], ..Default::default() };
    g.set_analysis(Some(Analysis { engine: "Fish".into(), depth: 12, lines: vec![line], ..Default::default() }));
    g.event(Event::Pick(side::ENGINE, Target::Row(0))).unwrap();
    assert!(g.side.browsed().is_some());
    assert_eq!(g.event(Event::Step(BOARD, Step::By(-1))).unwrap(), Next::View);
    assert!(g.side.browsed().is_none());
    assert_eq!(g.shown.as_ref().unwrap().game.view().step, 2);
    g.event(Event::Pick(side::ENGINE, Target::Row(0))).unwrap();
    assert_eq!(g.event(Event::Pick(BOARD, Target::Item(0))).unwrap(), Next::View);
    assert!(g.side.browsed().is_none());
    with_view(&g, |a| assert_eq!(symbol(a, 5, 5).0, "chess:wN"));
    // Enter with no line stepped through does nothing.
    assert_eq!(g.event(Event::Pick(BOARD, Target::Item(0))).unwrap(), Next::Same);
}

#[test]
fn a_line_saved_as_its_family_writes_it() {
    // Draughts: PDN, named so.
    let (_d, p) = Dir::new("d.pdn", "[White \"Anna\"]\n[Black \"Bram\"]\n[Result \"2-0\"]\n\n1. 32-28 19-23 2. 28x19 14x23 2-0\n");
    let mut g = open(&p, None);
    // Nothing to save at the start: said.
    assert_eq!(g.event(Event::Press("save", None)).unwrap(), Next::View);
    with_view(&g, |a| assert!(a.str(&a.head.status).starts_with("Nothing played yet"), "{}", a.str(&a.head.status)));
    g.event(Event::Step(BOARD, Step::By(2))).unwrap();
    let Next::Propose(Proposal { change: Change::NewFile(name, _), .. }) = g.event(Event::Press("save", None)).unwrap() else { panic!() };
    assert_eq!(name, "d line.pdn");
    let mut bytes = vec![];
    g.proposed(0, &mut bytes).unwrap();
    let text = String::from_utf8(bytes).unwrap();
    assert!(text.contains("32-28") && text.contains("19-23") && !text.contains("28x19") && !text.contains("[FEN \"rnbqkbnr"), "{text}");
}

#[test]
fn draughts_results_as_pdn_writes_them() {
    let (_d, p) = Dir::new("d.pdn", "[White \"A\"]\n[Black \"B\"]\n[Result \"2-0\"]\n\n1. 32-28 *\n\n[White \"C\"]\n[Black \"D\"]\n\n1. 31-27 *\n");
    let g = open(&p, None);
    with_view(&g, |a| {
        let Some(Block::Choice { options, label, .. }) = block(a, RESULT).map(|b| &b.block) else { panic!() };
        assert_eq!(a.str(&a.texts[*label as usize]), "Result");
        assert_eq!(a.str(&a.texts[options.start as usize + 1]), "2-0 · 1-0");
    });
}

/// Ticks until `done`, as the app does; the limit only guards against a hang.
fn tick_until(g: &mut Games, what: &str, done: impl Fn(&Games) -> bool) {
    let limit = std::time::Instant::now() + crate::test_limit(std::time::Duration::from_secs(30));
    while !done(g) {
        g.event(Event::Tick).unwrap();
        assert!(std::time::Instant::now() < limit, "{what} never came");
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

fn button_ids(g: &Games) -> Vec<String> {
    with_view(g, |a| a.buttons.iter().map(|b| a.str(&b.id).to_string()).collect())
}

/// The position index's state is asked on a thread, never while the view draws: after the turn
/// that asks, the view draws busy with the answer pending, and it comes later. While the index
/// is built the session stays busy, so both apps tick and the progress and then the tree show.
/// Remove goes off the thread that draws, says so, and lets the list cut to the position go.
#[test]
fn the_position_index_is_asked_off_the_drawing_thread() {
    let (_d, p) = Dir::new("asked.pgn", TWO);
    let mut g = open(&p, None);
    g.side.index = None;
    g.side.index_asking = None;
    g.side.index_asked = None;
    g.event(Event::Tick).unwrap();
    assert!(g.side.index_asking.is_some() && g.side.index.is_none(), "the state is asked, not waited for");
    with_view(&g, |a| assert!(a.head.busy, "ticked until the answer comes"));
    tick_until(&mut g, "the state", |g| g.side.index.is_some());
    assert!(g.side.index.as_ref().is_some_and(|i| i.can && !i.ready));
    with_view(&g, |a| assert!(!a.head.busy, "nothing more to wait for"));
    // Built: busy while it is, then ready.
    g.event(Event::Pick(TABLE, Target::Row(0))).unwrap();
    g.event(Event::Press("tree", None)).unwrap();
    g.event(Event::Press("index", None)).unwrap();
    with_view(&g, |a| assert!(a.head.busy));
    tick_until(&mut g, "the index", |g| g.side.index.as_ref().is_some_and(|i| i.ready && i.building.is_none()));
    tick_until(&mut g, "the tree", |g| with_view(g, |a| block_of(a, side::TREE).is_some()));
    with_view(&g, |a| assert!(!a.head.busy));
    // A tick with no new answer leaves the side tables as they are.
    let rev = g.side.rev;
    g.side.index_asking = None;
    g.side.index_asked = Some(std::time::Instant::now());
    g.event(Event::Tick).unwrap();
    assert_eq!(g.side.rev, rev, "no new revision without a change");
    // The list cut to the position, then the index removed: the cut goes with it.
    g.event(Event::Press("list", None)).unwrap();
    assert!(!g.query.position.is_empty());
    assert!(button_ids(&g).contains(&"index_remove".to_string()));
    g.event(Event::Press("index_remove", None)).unwrap();
    assert_eq!(g.said, Some(crate::t!("chess.index_removed")));
    assert!(g.query.position.is_empty(), "the list is of every game again");
    tick_until(&mut g, "the removal", |g| g.side.index.as_ref().is_some_and(|i| !i.ready));
}

/// A picker (`--pick`) changes no files: no index buttons, and Build, Stop and Remove refused;
/// nor is an index built by itself there.
#[test]
fn a_picker_neither_builds_nor_removes_an_index() {
    let (_d, p) = Dir::new("pick.pgn", TWO);
    let mut g = open(&p, None);
    g.set_read_only(true);
    g.side.chess.position_index = true;
    g.index_ask_now();
    tick_until(&mut g, "the state", |g| g.side.index_asking.is_none());
    assert!(g.side.index.as_ref().is_some_and(|i| !i.ready && i.building.is_none()), "{:?}", g.side.index);
    // One built elsewhere stays.
    let Listing::Games(l) = &g.listing else { panic!() };
    crate::chess::positions::build(l.clone(), 0);
    g.index_ask_now();
    tick_until(&mut g, "the index", |g| g.side.index.as_ref().is_some_and(|i| i.ready));
    assert!(!button_ids(&g).iter().any(|b| b.starts_with("index")));
    for id in ["index_remove", "index_stop", "index"] {
        g.event(Event::Press(id, None)).unwrap();
        assert_eq!(g.said, Some(crate::t!("pick.refused")), "{id}");
    }
    let Listing::Games(l) = &g.listing else { panic!() };
    assert!(crate::chess::positions::status(l, 0).ready, "still there");
    crate::chess::positions::remove(&p);
}

/// `[chess] position_index`: the index is built by itself; the file changed on disk is read
/// again, and the index, out of date, built again from it.
#[test]
fn the_position_index_is_kept_up_by_itself() {
    let (_d, p) = Dir::new("kept.pgn", TWO);
    let mut g = open(&p, None);
    g.side.chess.position_index = true;
    g.index_ask_now();
    tick_until(&mut g, "the index", |g| g.side.index.as_ref().is_some_and(|i| i.ready && i.building.is_none()));
    assert_eq!(g.side.index.as_ref().unwrap().games, 2);
    let mut more = std::fs::OpenOptions::new().append(true).open(&p).unwrap();
    std::io::Write::write_all(&mut more, b"\n[White \"C\"]\n[Black \"D\"]\n[Result \"*\"]\n\n1.d4 d5 *\n").unwrap();
    drop(more);
    g.index_ask_now();
    tick_until(&mut g, "the index of the file as it is", |g| {
        g.side.index.as_ref().is_some_and(|i| i.ready && !i.stale && i.building.is_none() && i.games == 3) && g.count() == Count::Exact(3)
    });
    crate::chess::positions::remove(&p);
}

/// Find at one position, then a step: its answer is not shown under the next one.
#[test]
fn a_find_under_way_goes_with_its_position() {
    let (_d, p) = Dir::new("find.pgn", TWO);
    let mut g = open(&p, None);
    g.event(Event::Pick(TABLE, Target::Row(0))).unwrap();
    settle(&mut g);
    let (tx, rx) = std::sync::mpsc::channel();
    g.finder.looking = Some(rx);
    g.event(Event::Step(MOVES, Step::By(1))).unwrap();
    assert!(!g.finder.busy(), "dropped at the step");
    assert!(tx.send(Some(vec![(p.clone(), 1)])).is_err(), "nobody takes the old answer");
    g.event(Event::Tick).unwrap();
    assert!(g.finder.found.is_none());
}

/// The blocks that depend on the flip, the engine line picked and the review get a new
/// revision with them: the evaluation bar, and the move text's marks once a review is done.
#[test]
fn the_bar_and_the_marks_follow_flip_line_and_review() {
    use crate::chess::play::{Analysis, EngineLine};
    use crate::chess::review::Review;
    let (_d, p) = Dir::new("bar.pgn", TWO);
    let mut g = open(&p, None);
    g.event(Event::Pick(TABLE, Target::Row(0))).unwrap();
    settle(&mut g);
    let e4 = crate::chess::play::play(crate::chess::pgn::START, "e2e4").unwrap();
    let line = |cp| EngineLine { eval: "+0.30".into(), cp: Some(cp), best: Some(e4.clone()), moves: vec!["e4".into()], steps: vec![e4.clone()], ..Default::default() };
    g.set_analysis(Some(Analysis { engine: "Fish".into(), depth: 12, lines: vec![line(30), line(-90)], ..Default::default() }));
    let bar = |g: &Games| with_view(g, |a| block(a, side::EVAL_BAR).map(|b| b.revision)).expect("a bar");
    let tree = |g: &Games| with_view(g, |a| block(a, moves::TREE_TEXT).map(|b| b.revision)).expect("the move text");
    let before = bar(&g);
    g.event(Event::Press("flip", None)).unwrap();
    let flipped = bar(&g);
    assert_ne!(flipped, before, "flip");
    g.event(Event::Pick(side::ENGINE, Target::Row(1))).unwrap();
    assert_ne!(bar(&g), flipped, "a line picked");
    let picked = bar(&g);
    g.event(Event::Press("browse_back", None)).unwrap();
    assert_ne!(bar(&g), picked, "back to the game");
    let marks = tree(&g);
    g.set_review(Some(Review { engine: "Fish".into(), total: 7, done: true, ..Default::default() }));
    assert_ne!(tree(&g), marks, "a finished review marks the moves");
}

#[test]
fn filters_start_with_their_value_and_the_result_goes_round_with_r() {
    let (_d, p) = Dir::new("two.pgn", TWO);
    let mut g = open(&p, None);
    g.event(Event::Query(Some(TABLE), "Morphy")).unwrap();
    g.event(Event::Press("years", Some("1850-1860"))).unwrap();
    g.event(Event::Press("elo", Some("2000"))).unwrap();
    let value = |g: &Games, id: &str| with_view(g, |a| a.buttons.iter().find(|b| a.str(&b.id) == id).map(|b| a.str(&b.value).to_string()).unwrap());
    assert_eq!((value(&g, "years"), value(&g, "elo"), value(&g, "opening")), ("1850-1860".into(), "2000".into(), String::new()));
    // The table carries its query, for the box (after Back too).
    let query = |g: &Games| with_view(g, |a| match block(a, TABLE).map(|b| &b.block) {
        Some(Block::Table { query: Some(q), .. }) => a.str(&a.texts[*q as usize]).to_string(),
        other => panic!("{other:?}"),
    });
    assert_eq!(query(&g), "Morphy");
    g.event(Event::Press("clear", None)).unwrap();
    assert_eq!(query(&g), "");
    // r: Any result, 1-0, 0-1, ½-½ and round again; the choice follows.
    let chosen = |g: &Games| with_view(g, |a| match block(a, RESULT).map(|b| &b.block) {
        Some(Block::Choice { chosen, .. }) => *chosen,
        _ => panic!(),
    });
    with_view(&g, |a| assert!(a.buttons.iter().any(|b| a.str(&b.id) == "result_next" && a.str(&b.key) == "r")));
    for want in [1, 2, 3, 0] {
        g.event(Event::Press("result_next", None)).unwrap();
        assert_eq!(chosen(&g), want);
    }
}

#[test]
fn a_settings_save_reaches_an_open_game_and_buttons_say_what_they_do() {
    let (_d, p) = Dir::new("two.pgn", TWO);
    let mut g = open(&p, None);
    g.event(Event::Pick(TABLE, Target::Row(0))).unwrap();
    settle(&mut g);
    assert_eq!(labels(&mut g, 3, 4), ["Nf3"]);
    let mut cfg = crate::config::Config::default();
    cfg.chess.notation = "figurines".into();
    g.set_config(&cfg);
    assert_eq!(labels(&mut g, 3, 4), ["♘f3"]);
    with_view(&g, |a| {
        let tip = |id: &str| a.buttons.iter().find(|b| a.str(&b.id) == id).map(|b| a.str(&b.tip).to_string()).unwrap();
        assert_eq!(tip("flip"), "Turn the board round (f)");
        assert!(tip("tree").starts_with("The opening tree"));
    });
    // An evaluation: its bar beside the board, as tall as the view, not in the side column.
    use crate::chess::play::{Analysis, EngineLine};
    g.set_analysis(Some(Analysis { engine: "Fish".into(), depth: 9, lines: vec![EngineLine { eval: "+0.30".into(), cp: Some(30), ..Default::default() }], ..Default::default() }));
    with_view(&g, |a| {
        let Some(Block::Split { across: true, children, .. }) = block(a, ROOT).map(|b| &b.block) else { panic!() };
        let ids: Vec<u32> = children.clone().map(|c| a.blocks[a.children[c as usize] as usize].id).collect();
        assert_eq!(ids, [BOARD, side::EVAL_BAR, SIDE]);
    });
}

/// Round 2 of the review: the order made again under an open game, the file changed under a
/// review, an index ask that died or that an input started, and the review read from memory.
#[test]
fn the_game_shown_keeps_its_place_and_the_index_asks_end() {
    use crate::chess::review::{Ply, Review};
    let (_d, p) = Dir::new("two.pgn", TWO);
    let mut g = open(&p, None);
    // Sorted by White down: Morphy's game first. Opened, then the order made again: its row
    // follows, so Page Up and Down and "Game n of N" are right.
    g.event(Event::Sort(TABLE, 1, true)).unwrap();
    g.event(Event::Pick(TABLE, Target::Row(0))).unwrap();
    settle(&mut g);
    assert_eq!((g.shown.as_ref().unwrap().number, g.shown.as_ref().unwrap().row), (0, 0));
    g.event(Event::Sort(TABLE, 1, false)).unwrap();
    assert_eq!(g.shown.as_ref().unwrap().row, 1);
    with_view(&g, |a| assert_eq!(a.str(&a.head.status), "Game 2 of 2"));

    // The review is made from the game's text in memory: nothing read on the drawing thread.
    let moved = p.with_extension("moved");
    std::fs::rename(&p, &moved).unwrap();
    assert!(g.review_game().is_some_and(|r| !r.nodes.is_empty()));
    std::fs::rename(&moved, &p).unwrap();

    // The file changed (its table read again): the review of the game before goes.
    let node = g.line[0];
    g.set_review(Some(Review { engine: "Fish".into(), plies: vec![Ply { node, cp: 1, eval: "+0.01".into(), mark: None, best: vec![] }], total: 7, done: true, ..Default::default() }));
    let (tx, rx) = std::sync::mpsc::channel();
    tx.send(None).unwrap();
    g.side.index_asking = Some(rx);
    assert!(g.index_tick());
    assert!(g.side.review().is_none(), "no review of the file before");
    settle(&mut g);
    assert_eq!(g.shown.as_ref().unwrap().number, 0, "the game read again");

    // An ask whose thread died: not waited for for ever.
    let (tx, rx) = std::sync::mpsc::channel::<Option<(crate::chess::positions::Status, u64)>>();
    drop(tx);
    g.side.index_asking = Some(rx);
    assert!(!g.index_tick());
    assert!(g.side.index_asking.is_none());

    // An input that changes nothing but starts an ask gets a view, so the app ticks.
    g.side.index_asked = None;
    assert_eq!(g.event(Event::Pick(BOARD, Target::Cell(99, 99))).unwrap(), Next::View);
    assert!(g.side.index_asking.is_some());
}

#[test]
fn notation_flip_and_review_marks_reach_the_side_and_the_move_text() {
    use crate::chess::play::{Analysis, EngineLine};
    use crate::chess::review::{Ply, Review};
    let (_d, p) = Dir::new("two.pgn", TWO);
    let mut g = open(&p, None);
    g.event(Event::Pick(TABLE, Target::Row(0))).unwrap();
    settle(&mut g);
    // Notation: the side tables are made again in it.
    let rev = g.side.rev;
    g.event(Event::Press("notation", None)).unwrap();
    assert_ne!(g.side.rev, rev);
    // A review growing: the move text takes its marks as they come.
    let node = g.line[0];
    let ply = |m| Ply { node, cp: 1, eval: "+0.01".into(), mark: m, best: vec![] };
    g.set_review(Some(Review { total: 7, plies: vec![], ..Default::default() }));
    let rev = g.moves.rev;
    g.set_review(Some(Review { total: 7, plies: vec![ply(Some(4))], ..Default::default() }));
    assert_ne!(g.moves.rev, rev);
    // An engine line: flipped with the board; left by ← on its first move, the bar the game's.
    let e4 = crate::chess::play::play(crate::chess::pgn::START, "e2e4").unwrap();
    let e5 = crate::chess::play::play(&e4.fen, "e7e5").unwrap();
    let line = EngineLine { eval: "+0.30".into(), cp: Some(30), best: Some(e4.clone()), moves: vec!["e4".into(), "e5".into()], steps: vec![e4, e5], ..Default::default() };
    g.set_analysis(Some(Analysis { engine: "Fish".into(), depth: 12, lines: vec![line], ..Default::default() }));
    // A click on its second move: the line shown up to it.
    assert_eq!(g.event(Event::Follow("e:0:2")).unwrap(), Next::View);
    assert_eq!(g.side.browsed().map(|v| v.step), Some(2));
    g.event(Event::Press("flip", None)).unwrap();
    assert!(g.side.browsed().unwrap().flipped);
    g.event(Event::Step(BOARD, Step::First)).unwrap();
    let rev = g.side.rev;
    g.event(Event::Step(BOARD, Step::By(-1))).unwrap();
    assert!(g.side.browsed().is_none() && g.side.rev != rev);
    // A typed move's list goes with its position.
    g.event(Event::Press("move", Some("N"))).unwrap();
    assert!(g.picking.is_some());
    g.event(Event::Step(BOARD, Step::By(1))).unwrap();
    assert!(g.picking.is_none());
}

#[test]
fn a_settings_save_reaches_the_book_and_the_find_hit_scan_stops() {
    let (d, p) = Dir::new("two.pgn", TWO);
    let mut g = open(&p, None);
    let book = crate::chess::polyglot::tests::book(&d.0);
    let mut cfg = crate::config::Config::default();
    cfg.chess.book = book.display().to_string();
    g.set_config(&cfg);
    assert_eq!(g.side.book.as_deref(), Some(book.as_path()));
    // The Find-hit scan stops once nothing waits for it.
    let stop = std::sync::atomic::AtomicBool::new(true);
    assert_eq!(crate::chess::games::game_of_hit_until(&p, "Kieseritzky", &stop), None);
    assert_eq!(crate::chess::games::game_of_hit(&p, "Kieseritzky"), Some(1));
}

/// A game of hundreds of moves with no variation is many lines of the move text, as a book wraps
/// it: the desktop app cuts a line at 2,000 spans, and no move is lost.
#[test]
fn a_long_game_is_many_lines_of_the_move_text() {
    let mut moves = String::new();
    for n in 1..=150 {
        let (w, b) = if n % 2 == 1 { ("Nf3", "Nf6") } else { ("Ng1", "Ng8") };
        moves += &format!("{n}. {w} {b} ");
    }
    let (_d, p) = Dir::new("long.pgn", &format!("[White \"A\"]\n[Black \"B\"]\n\n{moves}*\n"));
    let mut g = open(&p, None);
    let lines = tree_lines(&mut g);
    assert!(lines.len() > 1, "{}", lines.len());
    assert!(lines[1].starts_with(char::is_numeric), "a line starts at a move of White's: {}", lines[1]);
    assert_eq!(lines.concat().matches("Nf3").count(), 75);
}

/// A tick that ends the wait gives a new view even when nothing else changed: the apps take
/// `busy` only from a view, and would otherwise tick and say "Reading…" for ever.
#[test]
fn the_end_of_a_wait_is_a_new_view() {
    let (_d, p) = Dir::new("x.pgn", "[Game \"Chinese Chess\"]\n[Red \"Li\"]\n[Black \"Wang\"]\n[Result \"1-0\"]\n[Format \"ICCS\"]\n\n1. h2e2 h9g7 1-0\n");
    let mut g = open(&p, None);
    with_view(&g, |a| assert!(!a.head.busy && a.str(&a.head.title) == "Li – Wang", "Red is the first player"));
    // The index asked again, its answer the same as before.
    let (tx, rx) = std::sync::mpsc::channel();
    g.side.index_asking = Some(rx);
    with_view(&g, |a| assert!(a.head.busy));
    tx.send(Some((g.side.index.clone().unwrap(), g.side.generation))).unwrap();
    assert_eq!(g.event(Event::Tick).unwrap(), Next::View);
    with_view(&g, |a| assert!(!a.head.busy));
    assert_eq!(g.event(Event::Tick).unwrap(), Next::Same);
}

#[test]
fn a_draughts_move_typed_in_pdn_is_played() {
    let (_d, p) = Dir::new("d.pdn", "[White \"A\"]\n[Black \"B\"]\n\n1. 32-28 *\n");
    let mut g = open(&p, None);
    assert!(button_ids(&g).contains(&"move".to_string()));
    // No such move: said; a legal one: played.
    g.event(Event::Press("move", Some("1-2".into()))).unwrap();
    with_view(&g, |a| assert!(a.str(&a.head.status).starts_with("no move fits")));
    g.event(Event::Press("move", Some("32-28".into()))).unwrap();
    with_view(&g, |a| assert!(matches!(block(a, MOVES).map(|b| &b.block), Some(Block::Timeline { current: 1, .. }))));
    // The prompt names the notation, with an example.
    let prompt = |g: &Games| with_view(g, |a| a.buttons.iter().find(|b| a.str(&b.id) == "move").map(|b| a.str(&b.prompt).to_string()).unwrap());
    assert_eq!(prompt(&g), "Move (PDN: 32-28, 28x19)");
    // Russian draughts is shown, not played: said so, for a move typed and a click.
    let (_d, p) = Dir::new("r.pdn", "[GameType \"25\"]\n[White \"A\"]\n[Black \"B\"]\n\n1. 22-18 *\n");
    let mut g = open(&p, None);
    g.event(Event::Press("move", Some("22-18".into()))).unwrap();
    with_view(&g, |a| assert!(a.str(&a.head.status).starts_with("this variant is not played"), "{}", a.str(&a.head.status)));
    g.said = None;
    g.event(Event::Pick(BOARD, Target::Cell(1, 5))).unwrap();
    with_view(&g, |a| assert!(a.str(&a.head.status).starts_with("this variant is not played"), "{}", a.str(&a.head.status)));
}

/// A shogi piece in hand is picked, and it marks where it can be dropped.
#[test]
fn a_shogi_piece_in_hand_is_picked() {
    let csa = "V2.2\nN+Sente\nN-Gote\nPI\n+\n+7776FU\n-3334FU\n+8822UM\n-3122GI\n";
    let (_d, p) = Dir::new("g.csa", csa);
    let mut g = open(&p, None);
    g.event(Event::Step(BOARD, Step::Last)).unwrap();
    let lit = |g: &Games| with_view(g, |a| {
        let Some(Block::Grid { cells, .. }) = block(a, BOARD).map(|b| &b.block) else { panic!() };
        a.cells[cells.start as usize..cells.end as usize].iter().filter(|c| c.marks.contains(Marks::TARGET)).count()
    });
    assert_eq!(lit(&g), 0);
    // Sente's hand is the bottom one: its first piece, the bishop.
    assert_eq!(g.event(Event::Pick(HANDS_BOTTOM, Target::Cell(0, 0))).unwrap(), Next::View);
    assert!(lit(&g) > 0);
    // Past the hand's pieces: nothing.
    assert_eq!(g.event(Event::Pick(HANDS_BOTTOM, Target::Cell(8, 0))).unwrap(), Next::Same);
}

const THREE: &str = "[White \"A\"]\n[Black \"B\"]\n\n1.e4 e5 *\n\n[White \"C\"]\n[Black \"D\"]\n\n1.d4 d5 *\n\n[White \"E\"]\n[Black \"F\"]\n\n1.c4 c5 *\n";

/// #1460: Flip stays at the next game, as the old views kept it.
#[test]
fn flip_stays_from_game_to_game() {
    let (_d, p) = Dir::new("three.pgn", THREE);
    let mut g = open(&p, None);
    g.event(Event::Pick(TABLE, Target::Row(0))).unwrap();
    settle(&mut g);
    g.event(Event::Press("flip", None)).unwrap();
    g.event(Event::Press("next", None)).unwrap();
    settle(&mut g);
    assert_eq!(g.shown.as_ref().map(|s| (s.number, s.game.view().flipped)), Some((1, true)));
    // Back to the table and another game: still flipped; flipped again, not.
    g.event(Event::Press("back", None)).unwrap();
    g.event(Event::Pick(TABLE, Target::Row(2))).unwrap();
    settle(&mut g);
    assert!(g.shown.as_ref().unwrap().game.view().flipped);
    g.event(Event::Press("flip", None)).unwrap();
    g.event(Event::Press("prev", None)).unwrap();
    settle(&mut g);
    assert!(!g.shown.as_ref().unwrap().game.view().flipped);
}

/// #1442: Page Down pressed again while a game is read goes on from that game and starts no
/// second reader; the one wanted last is shown.
#[test]
fn page_down_while_a_game_is_read_goes_on_from_it() {
    let (_d, p) = Dir::new("three.pgn", THREE);
    let mut g = open(&p, None);
    g.event(Event::Pick(TABLE, Target::Row(0))).unwrap();
    settle(&mut g);
    g.event(Event::Press("next", None)).unwrap();
    let first = g.loading.as_ref().map(|l| (l.reading, l.number));
    g.event(Event::Press("next", None)).unwrap();
    assert_eq!(first, Some((1, 1)));
    assert_eq!(g.loading.as_ref().map(|l| (l.reading, l.number, l.row)), Some((1, 2, 2)), "the same reader, the next game wanted");
    settle(&mut g);
    assert_eq!(g.shown.as_ref().map(|s| (s.number, s.row)), Some((2, 2)));
}

/// #1443: a large step past the last position onto lines with none stops on the last one.
#[test]
fn a_large_step_stops_on_the_last_position() {
    let (_d, p) = Dir::new("tail.epd", "rnbqkbnr/pppppppp/8/8/4P3/8/PPPP1PPP/RNBQKBNR b KQkq - bm e5;\n8/8/8/8/8/8/8/K6k w - -\nno position here\nnor here\n");
    let mut g = open(&p, None);
    let status = |g: &Games| with_view(g, |a| a.str(&a.head.status).to_string());
    assert!(matches!(&g.listing, Listing::Positions(p) if p.len() >= 3), "the lines with no position are listed");
    assert_eq!(g.event(Event::Step(BOARD, Step::By(10))).unwrap(), Next::View);
    assert!(status(&g).starts_with("Position 2 of"), "{}", status(&g));
    assert_eq!(g.event(Event::Step(BOARD, Step::By(10))).unwrap(), Next::Same);
    assert_eq!(g.event(Event::Step(BOARD, Step::Last)).unwrap(), Next::Same);
}

/// #1456: Esc from a game puts the table's cursor back on its row.
#[test]
fn esc_from_a_game_keeps_the_tables_cursor() {
    let (_d, p) = Dir::new("three.pgn", THREE);
    let mut g = open(&p, None);
    g.event(Event::Pick(TABLE, Target::Row(2))).unwrap();
    settle(&mut g);
    g.event(Event::Press("back", None)).unwrap();
    with_view(&g, |a| {
        let (b, target) = a.head.focus.unwrap();
        assert_eq!((a.blocks[b as usize].id, target), (TABLE, Target::Row(2)));
    });
}

/// #1460: Best move and List these games say why when there is nothing; filters only where the
/// games have them; the save buttons have tips; an empty table says so.
#[test]
fn the_games_views_smaller_losses_are_back() {
    let (_d, p) = Dir::new("three.pgn", THREE);
    let mut g = open(&p, None);
    g.event(Event::Pick(TABLE, Target::Row(0))).unwrap();
    settle(&mut g);
    let button = |g: &Games, id: &str| with_view(g, |a| a.buttons.iter().find(|b| a.str(&b.id) == id).map(|b| (b.enabled, a.str(&b.tip).to_string())));
    assert!(button(&g, "best").unwrap().0, "Best move can be pressed");
    g.event(Event::Press("best", None)).unwrap();
    assert!(with_view(&g, |a| a.str(&a.head.status).starts_with(&crate::t!("chess.engine_no_best"))));
    assert!(!button(&g, "save").unwrap().1.is_empty(), "Save has its tip");
    g.event(Event::Press("tree", None)).unwrap();
    assert!(button(&g, "list").unwrap().0, "List these games can be pressed");
    g.event(Event::Press("list", None)).unwrap();
    assert!(g.shown.is_some(), "nothing to list: the game stays");
    assert!(g.said.is_some());
    // A filter that lets none through: said.
    g.event(Event::Press("back", None)).unwrap();
    g.event(Event::Press("back", None)).unwrap();
    g.event(Event::Press("opening", Some("no such opening"))).unwrap();
    assert!(with_view(&g, |a| a.str(&a.head.status).starts_with(&crate::t!("chess.no_games"))));
    // Draughts games name no opening: no opening filter.
    let (_d2, p2) = Dir::new("two.pdn", "[White \"A\"]\n\n1. 32-28 19-23 *\n\n[White \"B\"]\n\n1. 31-27 *\n");
    let g = open(&p2, None);
    assert!(button(&g, "opening").is_none() && button(&g, "elo").is_some());
}

/// #1566: a shogi board keeps its place from the start: both hands are shown before the first
/// capture too, so the board is never moved into a new part (the desktop app lost its keys).
#[test]
fn a_shogi_board_keeps_its_place_at_the_first_capture() {
    let csa = "V2.2\nN+Sente\nN-Gote\nPI\n+\n+7776FU\n-3334FU\n+8822UM\n-3122GI\n";
    let (_d, p) = Dir::new("g.csa", csa);
    let mut g = open(&p, None);
    let place = |g: &Games| with_view(g, |a| (a.blocks.iter().position(|b| b.id == BOARD), block(a, HANDS).is_some(), block(a, HANDS_BOTTOM).is_some()));
    let start = place(&g);
    assert_eq!((start.1, start.2), (true, true), "both hands at the start");
    // The keys go to the board itself, not to the part it shares with the hands.
    let focused = |g: &Games| with_view(g, |a| a.head.focus.as_ref().and_then(|(b, _)| a.blocks.get(*b as usize)).map(|b| b.id));
    assert_eq!(focused(&g), Some(BOARD));
    // The bishop takes on move 3: a piece in hand.
    g.event(Event::Step(BOARD, Step::Last)).unwrap();
    assert_eq!(place(&g), start);
    assert_eq!(focused(&g), Some(BOARD));
}

/// #1566: the draughts heading names the side to move, not White at every step.
#[test]
fn draughts_says_who_is_to_move() {
    let (_d, p) = Dir::new("i.pdn", "[White \"A\"]\n[Black \"B\"]\n\n1. 32-28 18-23 *\n");
    let mut g = open(&p, None);
    let side = |g: &Games| g.to_move(g.shown.as_ref().unwrap());
    let start = side(&g);
    g.event(Event::Step(BOARD, Step::By(1))).unwrap();
    let after = side(&g);
    assert_ne!(start, after, "the side to move changes with a move");
    assert_eq!(after.as_deref(), Some(crate::t!("chess.black_to_move").as_ref()));
}

/// #1566: pieces the side to move can pick are marked on shogi, draughts and xiangqi boards
/// only: a chess board keeps its plain squares (both apps draw a pickable cell).
#[test]
fn only_shogi_draughts_and_xiangqi_mark_the_pieces_that_can_move() {
    let pickable = |name: &str, text: &str| {
        let (_d, p) = Dir::new(name, text);
        let g = open(&p, None);
        with_view(&g, |a| {
            let Some(Block::Grid { cells, .. }) = block(a, BOARD).map(|b| &b.block) else { panic!("{name}: no board") };
            a.cells[cells.start as usize..cells.end as usize].iter().filter(|c| c.marks.contains(Marks::PICKABLE)).count()
        })
    };
    assert_eq!(pickable("c.pgn", "[White \"A\"]\n[Black \"B\"]\n\n1. e4 e5 *\n"), 0, "chess");
    assert!(pickable("d.pdn", "[White \"A\"]\n[Black \"B\"]\n\n1. 32-28 18-23 *\n") > 0, "draughts");
    assert!(pickable("s.csa", "V2.2\nN+Sente\nN-Gote\nPI\n+\n+7776FU\n") > 0, "shogi");
}

/// The moves beside a board are searched like any text (#2020).
#[test]
fn a_games_move_text_is_searched() {
    let (_d, p) = Dir::new("one.pgn", "[White \"Ann\"]\n[Black \"Bob\"]\n\n1. Nf3 Nf6 2. Ng1 Ng8 *\n");
    let mut h = crate::preview::Host::<Session>::open(Files::path(&p), "chess", Offer::terminal("en-GB", 80, 24), std::time::Instant::now()).unwrap();
    let limit = std::time::Instant::now() + crate::test_limit(std::time::Duration::from_secs(10));
    while h.view(|a| a.head.busy || !a.blocks.iter().any(|b| matches!(b.block, Block::Grid { .. }))).unwrap() {
        h.event(Event::Tick, std::time::Instant::now()).unwrap();
        assert!(std::time::Instant::now() < limit, "the board never came");
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    // The parts to pick are found by their place in the line: a search does not cut the line.
    let parts = |h: &mut crate::preview::Host<Session>, rev| {
        h.fetch(moves::TREE_TEXT, rev, Want::Lines(0..1), std::time::Instant::now(), |a| a.spans.iter().map(|s| a.str(&s.text).to_string()).collect::<Vec<_>>()).unwrap()
    };
    let rev = |h: &mut crate::preview::Host<Session>| h.view(|a| a.blocks.iter().find(|b| b.id == moves::TREE_TEXT).unwrap().revision).unwrap();
    let r = rev(&mut h);
    let before = parts(&mut h, r);
    assert!(!crate::preview::host::searched(&mut h).is_empty());
    let r = rev(&mut h);
    assert_eq!(parts(&mut h, r), before);
}

/// A line of the move text without a move (a result after a variation) gets no `Role::Match`:
/// that is the move shown, which the text follows (#2020).
#[test]
fn a_hit_is_not_taken_for_the_move_shown() {
    let (_d, p) = Dir::new("one.pgn", "[White \"Ann\"]\n[Black \"Bob\"]\n[Result \"1-0\"]\n\n1. e4 e5 (1... c5) 1-0\n");
    let now = std::time::Instant::now();
    let mut h = crate::preview::Host::<Session>::open(Files::path(&p), "chess", Offer::terminal("en-GB", 80, 24), now).unwrap();
    let limit = now + crate::test_limit(std::time::Duration::from_secs(10));
    while h.view(|a| a.head.busy || !a.blocks.iter().any(|b| matches!(b.block, Block::Grid { .. }))).unwrap() {
        h.event(Event::Tick, std::time::Instant::now()).unwrap();
        assert!(std::time::Instant::now() < limit, "the board never came");
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    h.event(Event::Query(Some(moves::TREE_TEXT), "1-0"), now).unwrap();
    let r = h.view(|a| a.blocks.iter().find(|b| b.id == moves::TREE_TEXT).unwrap().revision).unwrap();
    let roles = h.fetch(moves::TREE_TEXT, r, Want::Lines(0..10), now, |a| a.spans.iter().map(|s| (a.str(&s.text).to_string(), s.role)).collect::<Vec<_>>()).unwrap();
    assert!(roles.contains(&("1-0".into(), crate::preview::Role::Hit)), "{roles:?}");
    assert!(!roles.iter().any(|r| r.1 == crate::preview::Role::Match), "{roles:?}");
}
