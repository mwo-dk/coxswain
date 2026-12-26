use super::*;
use crate::preview::Offer;

const MAT: &str = crate::backgammon::tests::MAT;

struct Dir(PathBuf);
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn file(name: &str, text: &str) -> (Dir, PathBuf) {
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let d = std::env::temp_dir().join(format!("coxswain-preview-bg-{}-{n}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    let p = d.join(name);
    std::fs::write(&p, text).unwrap();
    (Dir(d), p)
}

fn open(p: &Path, state: Option<&[u8]>) -> Backgammon {
    let (b, kind) = Backgammon::open(Files::path(p), "backgammon", &Offer::terminal("en-GB", 120, 40), state).unwrap();
    assert_eq!(kind, Kind::Blocks);
    b
}

fn with_view<R>(b: &Backgammon, f: impl FnOnce(&Arena<'_>) -> R) -> R {
    let mut a = Arena::default();
    b.view(&mut a);
    f(&a)
}

/// The board's cell at a column and row: its symbol and marks.
fn cell(b: &Backgammon, c: u32, r: u32) -> (String, Marks) {
    with_view(b, |a| {
        let Some(Block::Grid { cells, columns, rows, .. }) = a.blocks.iter().find(|x| x.id == BOARD).map(|x| &x.block) else { panic!("no board") };
        assert_eq!((*columns, *rows), (COLUMNS, ROWS));
        let x = &a.cells[(cells.start + r * columns + c) as usize];
        (a.str(&x.symbol).to_string(), x.marks)
    })
}

fn note(b: &Backgammon) -> String {
    with_view(b, |a| match a.blocks.iter().find(|x| x.id == HEADING).map(|x| &x.block) {
        Some(Block::Note { lines }) => a.lines[lines.start as usize..lines.end as usize].iter().map(|l| a.spans[l.start as usize..l.end as usize].iter().map(|s| a.str(&s.text)).collect::<String>()).collect::<Vec<_>>().join("\n"),
        _ => String::new(),
    })
}

/// The checkers drawn on White's point `n`: their symbol and how many cells they take.
fn stack(b: &Backgammon, n: u8) -> (String, usize) {
    let (c, top) = column_of(n);
    let cells: Vec<String> = (0..STACK).map(|k| cell(b, c, row_of(k, top)).0).filter(|s| !s.is_empty()).collect();
    (cells.first().cloned().unwrap_or_default(), cells.len())
}

#[test]
fn the_points_are_where_white_counts_them() {
    assert_eq!(column_of(1), (12, false));
    assert_eq!(column_of(6), (7, false));
    assert_eq!(column_of(7), (5, false));
    assert_eq!(column_of(12), (0, false));
    assert_eq!(column_of(13), (0, true));
    assert_eq!(column_of(18), (5, true));
    assert_eq!(column_of(19), (7, true));
    assert_eq!(column_of(24), (12, true));
}

#[test]
fn a_match_listed_then_a_game_stepped_through() {
    let (_d, p) = file("club.mat", MAT);
    let mut b = open(&p, None);
    // Two games: the table first.
    assert!(b.shown.is_none());
    b.fetch(TABLE, 0, Want::Rows(0..10)).unwrap();
    let rows = {
        let mut a = Arena::default();
        b.chunk(&mut a);
        a.rows.iter().map(|r| a.lines[r.start as usize..r.end as usize].iter().map(|l| a.spans[l.start as usize..l.end as usize].iter().map(|s| a.str(&s.text)).collect::<String>()).collect::<Vec<_>>()).collect::<Vec<_>>()
    };
    assert_eq!(rows[0], ["1", "Anna", "Bram", "0–0", "1-0", "2", "10"]);
    assert_eq!(rows[1][3], "2–0");
    assert_eq!(b.event(Event::Pick(TABLE, Target::Row(0))).unwrap(), Next::View);
    // The opening array: White's 15 checkers, 2 on the 24-point, 5 on the 6-point.
    assert_eq!(stack(&b, 24), ("backgammon:w".into(), 2));
    assert_eq!(stack(&b, 6), ("backgammon:w".into(), 5));
    assert_eq!(stack(&b, 1), ("backgammon:b".into(), 2));
    assert_eq!(cell(&b, 12, ROWS - 1).0, "text:1");
    assert!(note(&b).contains("Before the first move"), "{}", note(&b));
    // 31: 8/5 6/5: the 5-point made, the dice on White's side, the 5-point marked.
    b.event(Event::Step(BOARD, Step::By(1))).unwrap();
    assert_eq!(stack(&b, 5), ("backgammon:w".into(), 2));
    assert_eq!(cell(&b, 9, MIDDLE).0, "text:3");
    assert_eq!(cell(&b, 10, MIDDLE).0, "text:1");
    let (c, top) = column_of(5);
    assert!(cell(&b, c, row_of(1, top)).1.contains(Marks::LAST));
    assert!(note(&b).contains("Anna 3-1: 8/5 6/5  (1 of 10)"), "{}", note(&b));
    // Bram's 42: 8/4 6/4 in Black's numbering is White's 17 and 19 to 21.
    b.event(Event::Step(BOARD, Step::By(1))).unwrap();
    assert_eq!(stack(&b, 21), ("backgammon:b".into(), 2));
    assert_eq!(cell(&b, 2, MIDDLE).0, "text:4");
    // To the end: doubled to 4 and dropped; the cube on the bar, the outcome said.
    b.event(Event::Step(BOARD, Step::Last)).unwrap();
    let n = note(&b);
    assert!(n.contains("Winner: Anna · points: 2"), "{n}");
    assert!(n.contains("Cube: 2, held by Anna"), "{n}");
    // Past the end and before the start change nothing.
    assert_eq!(b.event(Event::Step(BOARD, Step::By(1))).unwrap(), Next::Same);
    b.event(Event::Step(BOARD, Step::First)).unwrap();
    assert_eq!(b.event(Event::Step(BOARD, Step::By(-1))).unwrap(), Next::Same);
    // The next game, and back to the table.
    assert_eq!(b.event(Event::Press("next", None)).unwrap(), Next::View);
    assert_eq!(b.shown, Some((1, 0)));
    assert_eq!(b.event(Event::Press("next", None)).unwrap(), Next::Same);
    b.event(Event::Press("back", None)).unwrap();
    assert!(b.shown.is_none());
    // The file was read once, however far the user stepped.
    assert_eq!(b.work(), Work { reads: 1, bytes: MAT.len() as u64 });
}

#[test]
fn a_state_and_a_find_hit_open_their_game() {
    let (_d, p) = file("club.mat", MAT);
    let b = open(&p, Some(b"1 2"));
    assert_eq!(b.shown, Some((1, 2)));
    with_view(&b, |a| assert_eq!(a.state, b"1 2"));
    let (o, c) = crate::store::MARK;
    let b = open(&p, Some(format!("hit:{o}Game{c} 2").as_bytes()));
    assert_eq!(b.shown, Some((1, 0)));
}

#[test]
fn a_file_of_one_game_opens_on_its_board() {
    let (_d, p) = file("one.sgf", "(;FF[4]GM[6]PW[Anna]PB[Bram];W[31hefe];B[42qusu])");
    let mut b = open(&p, None);
    assert_eq!(b.shown, Some((0, 0)));
    b.event(Event::Step(BOARD, Step::Last)).unwrap();
    assert_eq!(b.shown, Some((0, 2)));
    // No table to go back to: no Games button.
    with_view(&b, |a| assert!(a.buttons.iter().all(|x| a.str(&x.id) != "back")));
}

#[test]
fn matlab_and_go_files_are_not_taken() {
    let (_d, p) = file("data.mat", "MATLAB 5.0 MAT-file\0\0");
    assert!(!Backgammon::reads(&p));
    let (_e, g) = file("go.sgf", "(;GM[1]SZ[9];B[ee])");
    assert!(!Backgammon::reads(&g));
}

#[test]
fn the_session_routes_a_match_by_its_bytes() {
    use crate::preview::Session;
    let (_d, p) = file("club.mat", MAT);
    for kind in ["backgammon", "text"] {
        let (s, _) = Session::open(Files::path(&p), kind, &Offer::terminal("en-GB", 120, 40), None).unwrap();
        assert!(matches!(s, Session::Backgammon(_)), "{kind}");
    }
    let (_e, g) = file("bg.sgf", "(;FF[4]GM[6]PW[Anna]PB[Bram];W[31hefe])");
    let (s, _) = Session::open(Files::path(&g), "go", &Offer::terminal("en-GB", 120, 40), None).unwrap();
    assert!(matches!(s, Session::Backgammon(_)));
}
