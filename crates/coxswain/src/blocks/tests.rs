//! The renderer against previews of its own: every block drawn, focus and Tab, the grid's
//! cursor, pick and ask, buttons by key, fetching only what is on screen, and views that break
//! the rules (ranges out of bounds, cycles, huge counts) drawn without a panic.

#![allow(clippy::reversed_empty_ranges)]

use super::*;
use coxswain_core::preview::{Arena, Ask, Block as B, Button as PB, Cell, Count, Error, Event, Files, GridOn, Head, Kind, Arrow, Tint, Next, Node as PN, Offer, Preview, Region as PR, Role, Span, Want};
use std::cell::RefCell;

thread_local! {
    /// What the previews heard: events and fetches, in order.
    static LOG: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

fn log(s: String) {
    LOG.with(|l| l.borrow_mut().push(s));
}

fn heard() -> Vec<String> {
    LOG.with(|l| std::mem::take(&mut *l.borrow_mut()))
}

/// What the previews heard but fetches.
fn events() -> Vec<String> {
    heard().into_iter().filter(|l| !l.starts_with("fetch")).collect()
}

/// A preview drawing one of a few views by its kind, which answers events as a game would.
struct Demo {
    kind: String,
    selected: Option<(u32, u32)>,
    step: u64,
    sorted: Option<(u32, bool)>,
    asking: bool,
    revision: u32,
    want: Option<Want>,
    files: Files,
}

fn sp(t: &str) -> Span<'_> {
    Span { text: t.into(), ..Span::default() }
}

impl Preview for Demo {
    fn open(files: Files, kind: &str, offer: &Offer, _: Option<&[u8]>) -> Result<(Self, Kind), Error> {
        let d = Demo { kind: kind.into(), selected: None, step: 0, sorted: None, asking: false, revision: 0, want: None, files };
        Ok((d, offer.choose(&[Kind::Blocks]).unwrap()))
    }
    fn open_text(files: Files, kind: &str) -> Result<Self, Error> {
        Ok(Demo { kind: kind.into(), selected: None, step: 0, sorted: None, asking: false, revision: 0, want: None, files })
    }
    fn event(&mut self, e: Event<'_>) -> Result<Next, Error> {
        log(format!("{e:?}"));
        match e {
            Event::Pick(_, Target::Cell(c, r)) if self.selected.is_some() => {
                self.selected = None;
                self.asking = (c, r) == (0, 0);
            }
            Event::Pick(_, Target::Cell(c, r)) => self.selected = Some((c, r)),
            Event::Answer(_) => self.asking = false,
            Event::Step(_, Step::By(n)) => self.step = self.step.saturating_add_signed(n).min(9),
            Event::Step(_, Step::Last) => self.step = 9,
            Event::Step(_, Step::First) => self.step = 0,
            Event::Sort(_, c, d) => {
                self.sorted = Some((c, d));
                self.revision += 1;
            }
            Event::Query(..) => self.revision += 1,
            Event::Press("cap", _) => return Err(Error::Capped("out of fuel".into())),
            Event::Press("edit", _) => return Ok(Next::Propose(coxswain_core::preview::Proposal { summary: "Shout it".into(), change: coxswain_core::preview::Change::Whole(PROPOSED.len() as u64) })),
            Event::Press("line", _) => return Ok(Next::Propose(coxswain_core::preview::Proposal { summary: "A line".into(), change: coxswain_core::preview::Change::NewFile("line.txt".into(), PROPOSED.len() as u64) })),
            _ => return Ok(Next::Same),
        }
        Ok(Next::View)
    }
    fn view<'s>(&'s self, out: &mut Arena<'s>) {
        out.head = Head { title: "demo".into(), ..Head::default() };
        match self.kind.as_str() {
            "mixed" => {
                let kids = out.children.len() as u32;
                out.children.extend([1, 2, 3]);
                out.shares.extend([20, 10, 70]);
                out.block(100, 0, B::Split { across: false, children: kids..kids + 3, shares: 0..3 });
                let p = out.pairs.len() as u32;
                out.pairs.push(("Event".into(), "Rocket Open".into()));
                out.block(101, 0, B::Fields { pairs: p..p + 1 });
                let b = out.buttons.len() as u32;
                out.buttons.push(PB { id: "flip".into(), label: "Flip".into(), key: "f".into(), enabled: true, prompt: "".into(), tip: "".into() });
                out.buttons.push(PB { id: "goto".into(), label: "Go to".into(), key: "n".into(), enabled: true, prompt: "Move:".into(), tip: "".into() });
                out.buttons.push(PB { id: "cap".into(), label: "Burn".into(), key: "".into(), enabled: true, prompt: "".into(), tip: "".into() });
                out.block(102, 0, B::Buttons { buttons: b..b + 3 });
                let kids = out.children.len() as u32;
                out.children.extend([4, 5]);
                out.block(103, 0, B::Split { across: true, children: kids..kids + 2, shares: 0..0 });
                let cols = out.texts(["Name", "Fuel"]);
                out.block(104, self.revision, B::Table { columns: cols, rows: Count::Exact(1_000_000), sorted: self.sorted, query: true });
                let c = out.cells.len() as u32;
                for r in 0..3u32 {
                    for col in 0..3u32 {
                        let symbol = match (col, r) {
                            (0, 0) => "chess:wN",
                            (2, 2) => "chess:bK",
                            _ => "",
                        };
                        let mut marks = Marks::NONE;
                        if self.selected == Some((col, r)) {
                            marks |= Marks::SELECTED;
                        }
                        let tint = if (col, r) == (1, 1) { Tint::Red } else { Tint::None };
                        out.cells.push(Cell { symbol: symbol.into(), marks, tint });
                    }
                }
                let cl = out.texts(["a", "b", "c"]);
                let rl = out.texts(["3", "2", "1"]);
                out.arrows.push(Arrow { from: (0, 0), to: (1, 2), tint: Tint::Green });
                out.block(105, 0, B::Grid { on: GridOn::Cells, columns: 3, rows: 3, cells: c..c + 9, column_labels: cl, row_labels: rl, arrows: 0..1 });
                if self.asking {
                    let o = out.texts(["chess:wQ", "chess:wN"]);
                    out.head.ask = Some(Ask { question: "Promote to?".into(), options: o });
                }
            }
            "tree" => {
                let cols = out.texts(["Size"]);
                out.block(1, 0, B::Tree { columns: cols, roots: Count::Exact(3), sorted: None });
            }
            "timeline" => {
                let kids = out.children.len() as u32;
                out.children.extend([1, 2]);
                out.block(1, 0, B::Split { across: true, children: kids..kids + 2, shares: 0..0 });
                out.block(2, 0, B::Timeline { steps: Count::Exact(10), current: self.step });
                let o = out.texts(["Moves", "Comments"]);
                let id = out.text("level");
                let label = out.text("Show");
                out.block(3, 0, B::Choice { id, label, options: o, chosen: 0 });
            }
            "pager" => {
                out.block(1, 0, B::Pager { pages: Count::AtLeast(10), current: self.step });
            }
            "picture" => {
                let mime = out.text("image/png");
                let alt = out.text("a red square");
                let r = out.regions.len() as u32;
                out.regions.push(PR { x: 0, y: 0, width: 4, height: 4, tip: "top left".into() });
                out.block(1, 0, B::Picture { width: 8, height: 8, source: PictureSource::File { file: 0, range: 0..u64::MAX, mime }, alt, regions: r..r + 1 });
            }
            // A picture of tiles that says it is as large as can be.
            "huge" => {
                let alt = out.text("a huge map");
                out.block(1, 0, B::Picture { width: u32::MAX, height: u32::MAX, source: PictureSource::Tiles(Some(16)), alt, regions: 0..0 });
                out.head.focus = Some((0, Target::Region(u32::MAX)));
            }
            // A text as long as can be, the focus near its end, and every fetch failing.
            "hang" => {
                let lang = out.text("rust");
                out.block(1, 0, B::Text { lines: Count::Exact(u64::MAX), language: lang, wrap: false, header: None });
                out.head.focus = Some((0, Target::Row(1 << 62)));
            }
            // A split of a hundred thousand children, all the same table.
            "wide" => {
                out.children.extend(std::iter::repeat_n(1, 100_000));
                out.block(1, 0, B::Split { across: false, children: 0..100_000, shares: 0..0 });
                let cols = out.texts(["Name"]);
                out.block(2, 0, B::Table { columns: cols, rows: Count::Exact(3), sorted: None, query: false });
            }
            // Lines whose ranges all name the same many spans: a small arena, copied out large.
            "alias" => {
                for _ in 0..200_000 {
                    out.spans.push(sp("0123456789abcdef0123456789abcdef"));
                }
                for _ in 0..50_000 {
                    out.lines.push(0..200_000);
                }
                out.block(1, 0, B::Note { lines: 0..50_000 });
            }
            "bytes" => {
                out.block(1, 0, B::Bytes { file: 0, range: 0..u64::MAX });
            }
            "mime" => {
                let kids = out.children.len() as u32;
                out.children.extend([1, 2, 3]);
                let labels = out.texts(["Sound", "Web", "Note"]);
                out.block(1, 0, B::Tabs { labels, children: kids..kids + 3, shown: 0 });
                let (mime, alt) = (out.text("audio/ogg"), out.text("Launch countdown"));
                out.block(2, 0, B::Media { file: 0, range: 0..2048, mime, alt });
                let entry = out.text("index.html");
                out.block(3, 0, B::Web { entry, serves: 0..0 });
                let l = out.line([Span { text: "Go".into(), role: Role::Heading, link: None }, sp(" "), Span { text: "docs".into(), role: Role::Link, link: Some("https://example.org/a".into()) }]);
                out.block(4, 0, B::Note { lines: l..l + 1 });
            }
            "text" => {
                let lang = out.text("rust");
                out.block(1, self.revision, B::Text { lines: Count::AtLeast(50_000), language: lang, wrap: false, header: None });
            }
            // Every rule broken: ranges past the ends, a child before its container, a cycle,
            // counts at the top of u64, a grid larger than 64 x 64, a made text out of range.
            "evil" => {
                out.children.extend([0, 0, 7, 1]);
                out.block(1, 0, B::Split { across: false, children: 0..4, shares: 3..999 });
                out.block(2, 0, B::Tabs { labels: 50..2, children: 0..4, shown: u32::MAX });
                out.block(3, 0, B::Table { columns: 0..u32::MAX, rows: Count::Exact(u64::MAX), sorted: Some((u32::MAX, true)), query: true });
                out.block(4, 0, B::Grid { on: GridOn::Points, columns: u32::MAX, rows: u32::MAX, cells: 9..1, column_labels: 0..99, row_labels: 5..6, arrows: 0..9 });
                out.block(5, 0, B::Tree { columns: 0..0, roots: Count::Exact(u64::MAX), sorted: None });
                out.block(6, 0, B::Note { lines: 0..u32::MAX });
                out.block(7, 0, B::Text { lines: Count::Exact(u64::MAX), language: 9999, wrap: true, header: Some(9999) });
                out.head.title = pv::Text::Made(10..u32::MAX);
                out.head.focus = Some((u32::MAX, Target::Row(u64::MAX)));
                out.head.ask = Some(Ask { question: "?".into(), options: 7..3 });
            }
            _ => {}
        }
    }
    fn fetch(&mut self, block: u32, revision: u32, want: Want) -> Result<(), Error> {
        log(format!("fetch {block} {want:?}"));
        if self.kind == "hang" {
            return Err(Error::Failed("no lines".into()));
        }
        if self.kind != "evil" && block == 104 && revision != self.revision {
            return Err(Error::Stale);
        }
        self.want = Some(want);
        Ok(())
    }
    fn chunk<'s>(&'s self, out: &mut Arena<'s>) {
        match self.want.clone() {
            Some(Want::Rows(r)) => {
                out.got = Got::Rows;
                for i in r {
                    let t = out.make(format_args!("Tern {i}"));
                    let a = out.line([Span { text: t, ..Span::default() }]);
                    let b = out.line([sp("full")]);
                    out.rows.push(a..b + 1);
                }
                out.marks.push((Target::Row(2), Marks::HIT));
            }
            Some(Want::Lines(r)) => {
                out.got = Got::Lines;
                for i in r {
                    let t = out.make(format_args!("fn burn_{i}() {{}}"));
                    out.line([Span { text: t, ..Span::default() }]);
                }
            }
            Some(Want::Children(parent, r)) => {
                out.got = Got::Nodes;
                for i in r {
                    let id = parent.map_or(i, |p| p * 10 + i + 10);
                    let t = out.make(format_args!("node {id}"));
                    let l = out.line([Span { text: t, ..Span::default() }]);
                    let c = out.text("4 KB");
                    out.nodes.push(PN { id, label: out.lines[l as usize].clone(), cells: c..c + 1, children: Count::Exact(if parent.is_none() { 2 } else { 0 }) });
                }
            }
            Some(Want::Page(n)) => {
                out.got = Got::Page;
                let l = out.line([sp(if n == 0 { "first page" } else { "another page" })]);
                out.block(50, 0, B::Note { lines: l..l + 1 });
            }
            Some(Want::Hits(_)) => {
                out.got = Got::Hits;
                out.hits.extend([5, 40, 900]);
            }
            _ => {}
        }
        if self.kind == "evil" {
            // Every range wrong again.
            out.got = Got::Rows;
            out.rows.push(5..2);
            out.rows.push(0..u32::MAX);
            out.lines.push(3..1);
        }
        let _ = &self.files;
    }
    fn text(&mut self, _: u64, _: &mut String) -> Result<Option<u64>, Error> {
        Ok(None)
    }
    fn proposed(&mut self, offset: u64, out: &mut Vec<u8>) -> Result<(), Error> {
        out.extend_from_slice(&PROPOSED[(offset as usize).min(PROPOSED.len())..]);
        Ok(())
    }
    fn decided(&mut self, saved: bool) -> Result<Next, Error> {
        log(format!("decided({saved})"));
        Ok(Next::Same)
    }
}

/// What the demo proposes.
const PROPOSED: &[u8] = b"HELLO\n";

fn viewer(kind: &str, files: Files) -> Viewer {
    // Proposed changes kept in the temporary folder, never in the user's cache.
    coxswain_core::preview::propose::keep_in(std::env::temp_dir().join(format!("coxswain-blocks-proposed-{}", std::process::id())));
    heard();
    let host: Host<Demo> = Host::open(files.clone(), kind, Offer::terminal("en-GB", 100, 30), Instant::now()).unwrap();
    Viewer::new(Box::new(host), "rocket.demo".into(), Some("Rocket".into()))
}

fn screen(v: &mut Viewer, w: u16, h: u16) -> String {
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(w, h)).unwrap();
    term.draw(|f| v.draw(f, &Theme::default())).unwrap();
    let b = term.backend().buffer();
    (0..h).map(|y| (0..w).map(|x| b[(x, y)].symbol()).collect::<String>()).collect::<Vec<_>>().join("\n")
}

fn key(code: KeyCode) -> Key {
    Key { code, ctrl: false, alt: false, shift: false }
}

fn ch(c: char) -> Key {
    Key::new(KeyCode::Char(c), false, false, false)
}

#[test]
fn every_block_of_a_view_is_drawn_and_tab_moves_the_focus() {
    let mut v = viewer("mixed", Files::default());
    let s = screen(&mut v, 100, 30);
    assert!(s.contains("rocket.demo · demo"), "{s}");
    assert!(s.contains("Event") && s.contains("Rocket Open"), "fields: {s}");
    assert!(s.contains("[f] Flip") && s.contains("[Burn]"), "buttons, a free key shown: {s}");
    assert!(!s.contains("[n] Go to"), "n is the preview's own key, not the button's: {s}");
    assert!(s.contains("Name") && s.contains("Tern 0"), "table: {s}");
    assert!(s.contains("♞") && s.contains("♚") && s.contains(" a "), "grid with labels: {s}");
    assert!(s.contains("a3→b1"), "the arrow by its labels: {s}");
    // The table, the grid and the buttons can have the focus; fields cannot.
    assert_eq!(v.order, vec![102, 104, 105]);
    assert_eq!(v.focus, Some(102));
    v.key(key(KeyCode::Tab), None);
    assert_eq!(v.focus, Some(104));
    v.key(Key::new(KeyCode::Tab, false, false, true), None);
    v.key(Key::new(KeyCode::Tab, false, false, true), None);
    assert_eq!(v.focus, Some(105), "Shift+Tab goes round");
}

#[test]
fn only_the_rows_on_screen_are_fetched_and_a_sort_drops_them() {
    let mut v = viewer("mixed", Files::default());
    screen(&mut v, 100, 30);
    let fetches: Vec<String> = heard().into_iter().filter(|l| l.starts_with("fetch 104")).collect();
    assert_eq!(fetches.len(), 1, "{fetches:?}");
    let Some(range) = fetches[0].strip_prefix("fetch 104 Rows(").and_then(|r| r.strip_suffix(')')) else { panic!("{fetches:?}") };
    let (a, b) = range.split_once("..").unwrap();
    let (a, b): (u64, u64) = (a.parse().unwrap(), b.parse().unwrap());
    assert!(a == 0 && b < 100, "a screen and a margin of a million rows: {a}..{b}");
    // Drawn again: nothing fetched.
    screen(&mut v, 100, 30);
    assert!(heard().iter().all(|l| !l.starts_with("fetch")));
    // Down a page and further: the window moves only when the cursor leaves it.
    v.focus = Some(104);
    for _ in 0..40 {
        v.key(key(KeyCode::PageDown), None);
    }
    screen(&mut v, 100, 30);
    assert!(heard().iter().any(|l| l.starts_with("fetch 104")));
    // s sorts by the first column; the new revision drops the rows and fetches anew.
    v.key(ch('s'), None);
    assert!(heard().contains(&"Sort(104, 0, false)".to_string()));
    let s = screen(&mut v, 100, 30);
    assert!(s.contains("Name ▲"), "{s}");
    assert!(heard().iter().any(|l| l.starts_with("fetch 104")), "fetched again for the new revision");
    v.key(ch('s'), None);
    assert!(heard().contains(&"Sort(104, 0, true)".to_string()));
}

#[test]
fn the_grid_has_a_cursor_enter_picks_and_a_question_is_asked() {
    let mut v = viewer("mixed", Files::default());
    screen(&mut v, 100, 30);
    v.focus = Some(105);
    v.key(key(KeyCode::Enter), None);
    assert_eq!(events(), vec!["Pick(105, Cell(0, 0))"]);
    v.key(key(KeyCode::Right), None);
    v.key(key(KeyCode::Down), None);
    v.key(key(KeyCode::Left), None);
    v.key(key(KeyCode::Up), None);
    // Back on a8's knight's square: picked again, the view asks.
    v.key(key(KeyCode::Enter), None);
    assert_eq!(events(), vec!["Pick(105, Cell(0, 0))"]);
    assert!(v.asks());
    let s = screen(&mut v, 100, 30);
    assert!(s.contains("Promote to?") && s.contains("♛ chess:wQ"), "{s}");
    v.key(key(KeyCode::Down), None);
    v.key(key(KeyCode::Enter), None);
    assert_eq!(events(), vec!["Answer(Some(1))"]);
    assert!(!v.asks());
}

#[test]
fn esc_on_a_question_answers_none_and_keeps_the_preview() {
    let mut v = viewer("mixed", Files::default());
    screen(&mut v, 100, 30);
    v.focus = Some(105);
    v.key(key(KeyCode::Enter), None);
    v.key(key(KeyCode::Enter), None);
    assert!(v.asks());
    heard();
    assert_eq!(v.key(key(KeyCode::Esc), None), Outcome::Stay);
    assert_eq!(events(), vec!["Answer(None)"]);
    assert_eq!(v.key(key(KeyCode::Esc), None), Outcome::Close);
}

#[test]
fn buttons_by_key_by_enter_and_with_a_prompt_and_menus_list_them() {
    let mut v = viewer("mixed", Files::default());
    screen(&mut v, 100, 30);
    v.key(ch('f'), None);
    assert_eq!(events(), vec!["Press(\"flip\", None)"]);
    // The focused buttons: Right to "Go to", Enter asks for its line.
    v.focus = Some(102);
    v.key(key(KeyCode::Right), None);
    v.key(key(KeyCode::Enter), None);
    for c in "e4".chars() {
        v.key(ch(c), None);
    }
    let s = screen(&mut v, 100, 30);
    assert!(s.contains("Move: e4"), "{s}");
    v.key(key(KeyCode::Enter), None);
    assert_eq!(events(), vec!["Press(\"goto\", Some(\"e4\"))"]);
    // Shift+F10 and F9 go to the app; its menus list every button with the plugin's name.
    assert_eq!(v.key(key(KeyCode::F(10)), Some(Action::ActionMenu)), Outcome::Menu);
    assert_eq!(v.key(key(KeyCode::F(9)), Some(Action::Menu)), Outcome::Commands);
    let b = v.buttons();
    assert_eq!(b.len(), 3);
    assert!(b[0].1.contains("Rocket") && b[0].1.contains("Flip") && b[0].0 == "f", "{b:?}");
    assert_eq!(b[1].0, "", "a reserved key is not shown");
    v.press("flip");
    assert_eq!(events(), vec!["Press(\"flip\", None)"]);
}

#[test]
fn a_cap_stops_the_session_until_open_again() {
    let mut v = viewer("mixed", Files::default());
    screen(&mut v, 100, 30);
    v.press("cap");
    assert!(v.capped().is_some());
    let s = screen(&mut v, 100, 30);
    assert!(s.contains("out of fuel") && s.contains("Open again"), "{s}");
    v.key(key(KeyCode::Enter), None);
    assert!(v.capped().is_none());
    let s = screen(&mut v, 100, 30);
    assert!(s.contains("Flip"), "{s}");
}

#[test]
fn a_tree_opens_its_nodes_and_fetches_children_by_parent() {
    let mut v = viewer("tree", Files::default());
    let s = screen(&mut v, 60, 12);
    assert!(s.contains("▸ node 0") && s.contains("4 KB"), "{s}");
    assert_eq!(heard(), vec!["fetch 1 Children(None, 0..3)"]);
    v.key(key(KeyCode::Right), None);
    let s = screen(&mut v, 60, 12);
    assert!(s.contains("▾ node 0") && s.contains("    node 10") && s.contains("node 11"), "{s}");
    assert_eq!(heard(), vec!["fetch 1 Children(Some(0), 0..2)"]);
    // Down to the second root, below the open one's two children.
    for _ in 0..3 {
        v.key(key(KeyCode::Down), None);
    }
    v.key(key(KeyCode::Enter), None);
    assert_eq!(events(), vec!["Pick(1, Node(1))"]);
    // Up to a child, Left: to its parent; Left again closes it.
    v.key(key(KeyCode::Up), None);
    v.key(key(KeyCode::Left), None);
    v.key(key(KeyCode::Left), None);
    let s = screen(&mut v, 60, 12);
    assert!(s.contains("▸ node 0") && !s.contains("node 10"), "{s}");
}

#[test]
fn a_tree_skips_the_rows_above_without_reading_them() {
    let mut s = State::default();
    s.open.insert(7, (None, 3, 1_000_000_000));
    s.open.insert(70, (Some(7), 5, 4));
    assert_eq!(tree_rows(&s, 10), 10 + 1_000_000_000 + 4);
    let rows = flatten(&s, 10, 4 + 6, 3);
    assert_eq!(rows, vec![(Some(70), 0, 2), (Some(70), 1, 2), (Some(70), 2, 2)]);
    let rows = flatten(&s, 10, 4 + 1_000_000_004, 2);
    assert_eq!(rows, vec![(None, 4, 0), (None, 5, 0)]);
}

#[test]
fn a_timeline_steps_and_a_choice_chooses() {
    let mut v = viewer("timeline", Files::default());
    let s = screen(&mut v, 80, 14);
    assert!(s.contains("1 fn burn_0") && s.contains("Show:") && s.contains("Moves"), "{s}");
    v.key(key(KeyCode::Down), None);
    v.key(key(KeyCode::End), None);
    assert_eq!(heard().into_iter().filter(|l| !l.starts_with("fetch")).collect::<Vec<_>>(), vec!["Step(2, By(1))", "Step(2, Last)"]);
    v.key(key(KeyCode::Tab), None);
    v.key(key(KeyCode::Right), None);
    assert_eq!(events(), vec!["Choose(\"level\", 1)"]);
}

#[test]
fn a_pager_shows_its_page_as_a_view_and_steps() {
    let mut v = viewer("pager", Files::default());
    let s = screen(&mut v, 60, 10);
    assert!(s.contains("Page 1 of at least 10") && s.contains("first page"), "{s}");
    v.key(key(KeyCode::Right), None);
    let s = screen(&mut v, 60, 10);
    assert!(s.contains("Page 2") && s.contains("another page"), "{s}");
    assert!(heard().contains(&"fetch 1 Page(1)".to_string()));
}

fn scratch(name: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("coxswain-blocks-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

#[test]
fn a_picture_is_drawn_in_half_blocks_and_its_region_picked() {
    let d = scratch("picture");
    let p = d.join("red.png");
    image::RgbaImage::from_pixel(8, 8, image::Rgba([255, 0, 0, 255])).save(&p).unwrap();
    let mut v = viewer("picture", Files::path(&p));
    let s = screen(&mut v, 20, 10);
    assert!(s.contains('▀'), "{s}");
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(20, 10)).unwrap();
    term.draw(|f| v.draw(f, &Theme::default())).unwrap();
    let red = term.backend().buffer().content.iter().filter(|c| c.symbol() == "▀" && c.fg == Color::Rgb(255, 0, 0) && c.bg == Color::Rgb(255, 0, 0)).count();
    assert!(red > 4, "red cells: {red}");
    assert!(s.contains("top left"), "the focused region's tip: {s}");
    v.key(key(KeyCode::Enter), None);
    assert_eq!(events(), vec!["Pick(1, Region(0))"]);
    // A file that is no picture: its alt text.
    std::fs::write(&p, b"no picture").unwrap();
    let mut v = viewer("picture", Files::path(&p));
    let s = screen(&mut v, 60, 10);
    assert!(s.contains("a red square"), "{s}");
    std::fs::remove_dir_all(&d).unwrap();
}

#[test]
fn bytes_are_read_from_the_file_by_the_rows_on_screen() {
    let d = scratch("bytes");
    let p = d.join("blob.bin");
    std::fs::write(&p, (0..=255u8).cycle().take(1 << 20).collect::<Vec<u8>>()).unwrap();
    let mut v = viewer("bytes", Files::path(&p));
    let s = screen(&mut v, 90, 10);
    assert!(s.contains("00000000  00 01 02"), "{s}");
    v.key(key(KeyCode::End), None);
    let s = screen(&mut v, 90, 10);
    assert!(s.contains("000ffff0  f0 f1"), "the last row of a megabyte: {s}");
    assert!(v.states[&1].bytes.items.len() <= 3 * 8 * 16, "a screen and its margin read, not the file");
    std::fs::remove_dir_all(&d).unwrap();
}

#[test]
fn media_web_and_notes_in_tabs_and_a_link_asks_first() {
    let mut v = viewer("mime", Files::default());
    let s = screen(&mut v, 80, 10);
    assert!(s.contains("Launch countdown") && s.contains("audio/ogg"), "{s}");
    v.key(key(KeyCode::Right), None);
    let s = screen(&mut v, 80, 10);
    assert!(s.contains("Desktop app only"), "{s}");
    v.key(key(KeyCode::Right), None);
    let s = screen(&mut v, 80, 10);
    assert!(s.contains("Go docs"), "{s}");
    v.follow("https://example.org/a".into());
    let s = screen(&mut v, 80, 14);
    assert!(s.contains("https://example.org/a") && s.contains("Rocket"), "{s}");
    assert_eq!(v.key(ch('y'), None), Outcome::Browse("https://example.org/a".into()));
    v.follow("chapter-2".into());
    assert_eq!(events(), vec!["Follow(\"chapter-2\")"]);
}

#[test]
fn text_is_numbered_highlighted_filtered_and_its_hits_gone_to() {
    let mut v = viewer("text", Files::default());
    let s = screen(&mut v, 80, 12);
    assert!(s.contains("1 fn burn_0() {}"), "{s}");
    v.key(ch('/'), None);
    for c in "burn".chars() {
        v.key(ch(c), None);
    }
    v.key(key(KeyCode::Enter), None);
    assert!(heard().contains(&"Query(Some(1), \"burn\")".to_string()));
    v.key(ch('n'), None);
    assert_eq!(v.states[&1].cursor, 5);
    v.key(ch('n'), None);
    assert_eq!(v.states[&1].cursor, 40);
    v.key(Key::new(KeyCode::Char('n'), false, false, true), None);
    assert_eq!(v.states[&1].cursor, 5);
}

#[test]
fn a_view_that_breaks_every_rule_is_drawn_without_a_panic() {
    let mut v = viewer("evil", Files::default());
    for (w, h) in [(80, 24), (3, 3), (1, 1), (200, 60)] {
        screen(&mut v, w, h);
    }
    for k in [KeyCode::Tab, KeyCode::Down, KeyCode::End, KeyCode::Enter, KeyCode::Right, KeyCode::PageDown, KeyCode::Esc] {
        for _ in 0..3 {
            v.key(key(k), None);
            v.key(ch('s'), None);
            screen(&mut v, 80, 24);
        }
    }
}

#[test]
fn a_narrow_terminal_draws_questions_and_links_without_a_panic() {
    let mut v = viewer("mixed", Files::default());
    screen(&mut v, 100, 30);
    v.focus = Some(105);
    v.key(key(KeyCode::Enter), None);
    v.key(key(KeyCode::Enter), None);
    assert!(v.asks());
    for w in 1..24 {
        screen(&mut v, w, 6);
    }
    v.key(key(KeyCode::Esc), None);
    v.follow("https://example.org/a".into());
    for w in 1..24 {
        screen(&mut v, w, 4);
    }
}

#[test]
fn a_picture_of_tiles_is_put_together_no_larger_than_a_terminal_shows() {
    let mut v = viewer("huge", Files::default());
    screen(&mut v, 80, 24);
    // Every tile asked for is at a level that keeps the canvas within its bounds.
    let tiles: Vec<String> = heard().into_iter().filter(|l| l.starts_with("fetch 1 Tile")).collect();
    assert!(!tiles.is_empty() && tiles.len() as u32 <= MOST_TILES, "{tiles:?}");
    let pic = v.states[&1].picture.as_ref().unwrap();
    if let Some(img) = &pic.image {
        assert!(img.width() <= CANVAS && img.height() <= CANVAS, "{:?}", img.dimensions());
    }
    for k in [KeyCode::Right, KeyCode::Left, KeyCode::Enter] {
        v.focus = Some(1);
        v.key(key(k), None);
    }
}

#[test]
fn row_of_counts_the_open_nodes_above() {
    let mut s = State::default();
    s.open.insert(7, (None, 3, 100));
    s.open.insert(70, (Some(7), 5, 4));
    assert_eq!(row_of(&s, None, 2), 2);
    assert_eq!(row_of(&s, None, 4), 4 + 104);
    assert_eq!(row_of(&s, Some(7), 0), 4);
    assert_eq!(row_of(&s, Some(70), 1), 4 + 6 + 1);
    assert_eq!(flatten(&s, 10, row_of(&s, Some(70), 1), 1), vec![(Some(70), 1, 2)]);
}

#[test]
fn a_tinted_square_and_arrow_are_drawn_in_their_colours() {
    let mut v = viewer("mixed", Files::default());
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 30)).unwrap();
    term.draw(|f| v.draw(f, &Theme::default())).unwrap();
    let b = term.backend().buffer();
    let green = sty(&Theme::default().git_added).fg.unwrap();
    let arrow = b.content.iter().find(|c| c.symbol() == "→").expect("an arrow");
    assert_eq!(arrow.fg, green);
    // The red square b2: its background is neither square colour of the board.
    let a = (0..30).flat_map(|y| (0..100).map(move |x| (x, y))).find(|&(x, y)| b[(x, y)].symbol() == "♞").unwrap();
    let (x, y) = (a.0 + 3, a.1 + 1);
    let bg = b[(x, y)].bg;
    assert!(bg != Color::Rgb(0xf0, 0xd9, 0xb5) && bg != Color::Rgb(0xb5, 0x88, 0x63) && bg != Color::Reset, "{bg:?}");
}

#[test]
fn a_failing_fetch_far_down_a_text_does_not_walk_the_lines_above() {
    let mut v = viewer("hang", Files::default());
    // Before the fix this walked 2^62 lines; now the draw is one screen's work.
    screen(&mut v, 80, 24);
    assert!(v.states[&1].top > 1 << 61);
}

#[test]
fn a_split_of_many_children_draws_no_more_than_fit_and_tab_does_not_stick() {
    let mut v = viewer("wide", Files::default());
    screen(&mut v, 80, 24);
    assert_eq!(v.order, vec![2], "one table, however often it is drawn");
    v.key(key(KeyCode::Tab), None);
    assert_eq!(v.focus, Some(2));
}

#[test]
fn a_view_of_aliased_ranges_is_copied_out_within_its_budget() {
    let v = viewer("alias", Files::default());
    let bytes: usize = v.view.lines.iter().flatten().map(|r| r.text.len() + std::mem::size_of::<Run>()).sum();
    assert!(bytes <= BUDGET, "{bytes}");
}

#[test]
fn a_long_or_foreign_address_is_opened_only_as_shown_whole() {
    let mut v = viewer("mime", Files::default());
    // Letters that are not ASCII, and a mark that turns text round: percent-encoded.
    v.follow("https://exa\u{202e}mple.org/\u{f8}".into());
    assert_eq!(v.link.as_deref(), Some("https://exa%E2%80%AEmple.org/%C3%B8"));
    screen(&mut v, 80, 24);
    assert_eq!(v.key(key(KeyCode::Enter), None), Outcome::Browse("https://exa%E2%80%AEmple.org/%C3%B8".into()));
    // An address longer than the screen shows: Enter does not open it.
    v.follow(format!("https://example.org/{}", "a".repeat(2000)));
    screen(&mut v, 80, 24);
    assert_eq!(v.key(key(KeyCode::Enter), None), Outcome::Stay);
    // Nor before it was drawn at all.
    v.follow("https://example.org/".into());
    assert_eq!(v.key(key(KeyCode::Enter), None), Outcome::Stay);
}

#[test]
fn a_cap_during_a_question_leaves_open_again_reachable() {
    let mut v = viewer("mixed", Files::default());
    screen(&mut v, 100, 30);
    v.focus = Some(105);
    v.key(key(KeyCode::Enter), None);
    v.key(key(KeyCode::Enter), None);
    assert!(v.asks() && v.modal());
    v.send(Event::Press("cap", None));
    assert!(v.capped().is_some() && !v.modal());
    let s = screen(&mut v, 100, 30);
    assert!(!s.contains("Promote to?"), "{s}");
    assert_eq!(v.key(key(KeyCode::F(10)), Some(Action::ActionMenu)), Outcome::Menu);
    v.key(key(KeyCode::Enter), None);
    assert!(v.capped().is_none());
}

#[test]
fn a_page_block_with_a_new_revision_drops_what_was_fetched_for_it() {
    let mut v = viewer("pager", Files::default());
    screen(&mut v, 60, 10);
    v.state(50, 0).lines = Window::new(0..1, vec![vec![Run { text: "old".into(), ..Run::default() }]]);
    assert!(v.state(50, 1).lines.items.is_empty());
}

#[test]
fn symbols_of_known_families_are_drawn_and_others_as_their_code() {
    assert_eq!(symbol("chess:wN"), "♞");
    assert_eq!(symbol("go:b"), "●");
    assert_eq!(symbol("draughts:bK"), "⛃");
    assert_eq!(symbol("text:17"), "17");
    assert_eq!(symbol("shogi:+R"), "+R");
    assert_eq!(symbol("plain\u{1b}[2J"), "plain?[2J");
}

#[test]
fn text_has_the_viewers_keys_go_to_line_numbers_wrap_pager_and_edit() {
    let mut v = viewer("text", Files::default());
    screen(&mut v, 80, 12);
    for k in "g40".chars() {
        v.key(ch(k), None);
    }
    let s = screen(&mut v, 80, 12);
    assert!(s.contains("Go to line: 40"), "{s}");
    v.key(key(KeyCode::Enter), None);
    assert_eq!(v.states[&1].cursor, 39);
    let s = screen(&mut v, 80, 12);
    assert!(s.contains("40 fn burn_39"), "{s}");
    v.key(ch('l'), None);
    let s = screen(&mut v, 80, 12);
    assert!(s.contains("║fn burn_") && !s.contains("40 fn burn_39"), "numbers off: {s}");
    v.key(ch('w'), None);
    assert_eq!(v.states[&1].wrap, Some(true));
    // No file on disk behind this one: said, nothing run.
    assert_eq!(v.key(ch('p'), None), Outcome::Stay);
    assert!(v.said.is_some());

    let d = scratch("text-keys");
    let p = d.join("notes.txt");
    std::fs::write(&p, "fuel\n").unwrap();
    let mut v = viewer("text", Files::path(&p));
    screen(&mut v, 80, 12);
    assert!(v.text_focused());
    assert_eq!(v.key(ch('p'), None), Outcome::Pager(p.clone()));
    assert_eq!(v.key(key(KeyCode::F(4)), Some(Action::Edit)), Outcome::Edit(p.clone(), Action::Edit));
    std::fs::remove_dir_all(&d).unwrap();
}

#[test]
fn a_text_blocks_header_and_its_lines_own_numbers_are_drawn() {
    use coxswain_core::preview::Session;
    let d = scratch("numbers");
    let p = d.join("app.jsonl");
    std::fs::write(&p, "{\"level\":\"info\",\"msg\":\"start\",\"user\":\"ada\"}\n{\"level\":\"error\",\"msg\":\"boom\",\"user\":\"bob\"}\nnot json, a trace\n{\"level\":\"warn\",\"msg\":\"slow\",\"user\":\"ada\"}\n").unwrap();
    let mut host: Host<Session> = Host::open(Files::path(&p), "jsonl", Offer::terminal("en-GB", 100, 30), Instant::now()).unwrap();
    let limit = Instant::now() + coxswain_core::test_limit(std::time::Duration::from_secs(10));
    while host.view(|a| a.head.busy).unwrap_or(false) {
        assert!(Instant::now() < limit, "never settled");
        let _ = host.event(Event::Tick, Instant::now());
        std::thread::yield_now();
    }
    let mut v = Viewer::new(Box::new(host), "app.jsonl".into(), None);
    let s = screen(&mut v, 100, 20);
    assert!(s.contains("level") && s.contains("user"), "the column names above the lines:\n{s}");
    // The trace is folded under line 2: the next row is line 4, numbered so.
    assert!(s.contains("│4 warn"), "the file's own numbers:\n{s}");
    assert!(s.contains("│  level"), "the header past the numbers:\n{s}");
    // Enter on a line with parts to pick chooses the first, ← goes round to the fold's marker,
    // Enter again picks it: the traces unfold.
    v.key(key(KeyCode::Tab), None);
    v.key(key(KeyCode::Down), None);
    let s = screen(&mut v, 100, 20);
    assert!(s.contains(&t!("preview.key.span")), "the key line says what Enter does here:\n{s}");
    v.key(key(KeyCode::Enter), None);
    v.key(key(KeyCode::Left), None);
    v.key(key(KeyCode::Enter), None);
    let limit = Instant::now() + coxswain_core::test_limit(std::time::Duration::from_secs(10));
    loop {
        v.poll();
        let s = screen(&mut v, 100, 20);
        if s.contains("│3 not json") {
            break;
        }
        assert!(Instant::now() < limit, "never unfolded:\n{s}");
        std::thread::yield_now();
    }
    std::fs::remove_dir_all(&d).ok();
}

/// A session whose events wait for the test's word: a slow plugin.
struct Slow {
    host: Host<Demo>,
    gate: std::sync::mpsc::Receiver<()>,
}

impl Driver for Slow {
    fn view(&mut self) -> Option<View> {
        Driver::view(&mut self.host)
    }
    fn event(&mut self, e: Event<'_>, now: Instant) -> Result<Next, Error> {
        let _ = self.gate.recv();
        Driver::event(&mut self.host, e, now)
    }
    fn fetch(&mut self, block: u32, revision: u32, want: Want, now: Instant) -> Result<Chunk, Error> {
        Driver::fetch(&mut self.host, block, revision, want, now)
    }
    fn refetch(&mut self, block: u32, revision: u32, want: Want) -> Result<Chunk, Error> {
        Driver::refetch(&mut self.host, block, revision, want)
    }
    fn picked(&mut self, source: Option<Source>, now: Instant) -> Result<Next, Error> {
        Driver::picked(&mut self.host, source, now)
    }
    fn decided(&mut self, saved: bool, now: Instant) -> Result<Next, Error> {
        Driver::decided(&mut self.host, saved, now)
    }
    fn proposed(&mut self, offset: u64, out: &mut Vec<u8>) -> Result<(), Error> {
        Driver::proposed(&mut self.host, offset, out)
    }
    fn files(&self) -> Files {
        Driver::files(&self.host)
    }
    fn idle(&mut self, now: Instant) -> bool {
        Driver::idle(&mut self.host, now)
    }
    fn stopped(&self) -> Option<Stop> {
        Driver::stopped(&self.host)
    }
    fn open_again(&mut self, now: Instant) -> Result<(), Error> {
        Driver::open_again(&mut self.host, now)
    }
    fn generation(&self) -> u32 {
        Driver::generation(&self.host)
    }
}

/// Polls until nothing is out; the limit only guards against a hang.
fn settle(v: &mut Viewer) {
    let limit = coxswain_core::test_limit(Duration::from_secs(10));
    let start = Instant::now();
    v.poll();
    while v.busy() {
        assert!(start.elapsed() < limit, "the session's answer never came");
        std::thread::sleep(Duration::from_millis(1));
        v.poll();
    }
}

#[test]
fn a_slow_session_never_holds_the_keys() {
    let host: Host<Demo> = Host::open(Files::default(), "mixed", Offer::terminal("en-GB", 100, 30), Instant::now()).unwrap();
    let (go, gate) = std::sync::mpsc::channel();
    let mut v = Viewer::new(Box::new(Worker::new(Box::new(Slow { host, gate }))), "rocket.demo".into(), Some("Rocket".into()));
    settle(&mut v);
    screen(&mut v, 100, 30);
    settle(&mut v);
    let s = screen(&mut v, 100, 30);
    assert!(s.contains("Rocket Open") && s.contains("Tern 0"), "{s}");
    // Enter on the grid's first cell: the session does not answer.
    v.key(key(KeyCode::Tab), None);
    v.key(key(KeyCode::Tab), None);
    assert_eq!(v.focus, Some(105));
    v.key(key(KeyCode::Enter), None);
    assert!(v.busy(), "the call is still out");
    let s = screen(&mut v, 100, 30);
    assert!(s.contains("Rocket Open") && s.contains("Working on Rocket"), "the view as it was, marked busy: {s}");
    // Keys are answered meanwhile, and a tick does not queue behind the call.
    v.key(key(KeyCode::Tab), None);
    assert_eq!(v.focus, Some(102));
    assert!(v.view.cells.iter().all(|c| !c.1.contains(Marks::SELECTED)));
    go.send(()).unwrap();
    settle(&mut v);
    assert!(v.view.cells[0].1.contains(Marks::SELECTED), "the answer came in: the new view");
    let s = screen(&mut v, 100, 30);
    assert!(!s.contains("Working on"), "{s}");
}

#[test]
fn the_apps_session_can_go_to_a_thread() {
    fn send<T: Send>() {}
    send::<Host<coxswain_core::preview::Session>>();
}

#[test]
fn a_proposed_change_is_shown_with_compare_and_saved_or_discarded() {
    let d = scratch("propose");
    let p = d.join("a.txt");
    std::fs::write(&p, "hello\n").unwrap();
    let mut v = viewer("mixed", Files::path(&p));
    // Discard: the difference shown, Esc, nothing written, the session told.
    v.send(Event::Press("edit", None));
    assert!(v.modal());
    // The compare reads on a thread of its own: drawn until it has.
    let end = Instant::now() + coxswain_core::test_limit(std::time::Duration::from_secs(10));
    let mut s = screen(&mut v, 130, 30);
    while !s.contains("HELLO") && Instant::now() < end {
        std::thread::sleep(std::time::Duration::from_millis(10));
        s = screen(&mut v, 130, 30);
    }
    assert!(s.contains("Rocket: Shout it") && s.contains("HELLO") && s.contains("F2 save"), "{s}");
    // A second proposal while the first is shown never reaches the screen or the file.
    v.send(Event::Press("line", None));
    assert!(screen(&mut v, 130, 30).contains("Rocket: Shout it"));
    assert!(!d.join("line.txt").exists());
    assert_eq!(v.key(key(KeyCode::Esc), None), Outcome::Stay);
    assert!(!v.modal() && v.said().is_some());
    assert_eq!(std::fs::read(&p).unwrap(), b"hello\n");
    assert!(events().contains(&"decided(false)".to_string()));
    // Save: written, the session told, a record for Undo.
    v.send(Event::Press("edit", None));
    assert_eq!(v.key(key(KeyCode::F(2)), None), Outcome::Saved);
    assert_eq!(std::fs::read(&p).unwrap(), PROPOSED);
    assert!(events().contains(&"decided(true)".to_string()));
    let r = v.take_saved().unwrap();
    assert_eq!(r.undo(|_| {}).done, 1);
    assert_eq!(std::fs::read(&p).unwrap(), b"hello\n");
    // A new file: beside the file, read only in the compare (> takes nothing over).
    v.send(Event::Press("line", None));
    assert_eq!(v.key(ch('>'), None), Outcome::Stay);
    assert_eq!(v.key(key(KeyCode::F(2)), None), Outcome::Saved);
    assert_eq!(std::fs::read(d.join("line.txt")).unwrap(), PROPOSED);
    assert_eq!(std::fs::read(&p).unwrap(), b"hello\n");
    // Changed under the open difference: refused, said, the session hears it was not saved.
    v.send(Event::Press("edit", None));
    std::fs::write(&p, "hello again\n").unwrap();
    assert_eq!(v.key(key(KeyCode::F(2)), None), Outcome::Stay);
    assert_eq!(v.said().as_deref(), Some(coxswain_core::t!("propose.changed").as_str()));
    assert!(events().contains(&"decided(false)".to_string()));
    assert_eq!(std::fs::read(&p).unwrap(), b"hello again\n");
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn a_new_file_from_a_file_inside_an_archive_asks_where_it_goes() {
    let d = scratch("propose-zip");
    let a = d.join("a.txt");
    std::fs::write(&a, "hello\n").unwrap();
    let zip = d.join("a.zip");
    coxswain_core::archive::create(&zip, std::slice::from_ref(&a)).unwrap();
    std::fs::remove_file(&a).unwrap();
    std::fs::create_dir_all(d.join("out")).unwrap();
    let mut v = viewer("mixed", Files::path(zip.join("a.txt")));
    // Beside the archive.
    v.send(Event::Press("line", None));
    assert_eq!(v.key(key(KeyCode::F(2)), None), Outcome::Stay);
    assert!(screen(&mut v, 130, 30).contains("Save where?"));
    assert_eq!(v.key(ch('b'), None), Outcome::Saved);
    assert_eq!(std::fs::read(d.join("line.txt")).unwrap(), PROPOSED);
    // A folder typed.
    v.send(Event::Press("line", None));
    v.key(key(KeyCode::F(2)), None);
    v.key(ch('f'), None);
    for c in d.join("out").to_string_lossy().chars() {
        v.key(ch(c), None);
    }
    assert_eq!(v.key(key(KeyCode::Enter), None), Outcome::Saved);
    assert_eq!(std::fs::read(d.join("out/line.txt")).unwrap(), PROPOSED);
    // Inside the archive.
    v.send(Event::Press("line", None));
    v.key(key(KeyCode::F(2)), None);
    v.key(ch('i'), None);
    assert_eq!(coxswain_core::archive::head(&zip.join("line.txt"), 100).unwrap().0, PROPOSED);
    // Esc while asking goes back to the difference, nothing written.
    v.send(Event::Press("line", None));
    v.key(key(KeyCode::F(2)), None);
    v.key(key(KeyCode::Esc), None);
    assert!(v.modal());
    v.key(key(KeyCode::Esc), None);
    assert!(!v.modal());
    assert!(!d.join("line (2).txt").exists());
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn a_proposal_comes_through_the_sessions_thread() {
    let d = scratch("propose-worker");
    let p = d.join("a.txt");
    std::fs::write(&p, "hello\n").unwrap();
    coxswain_core::preview::propose::keep_in(std::env::temp_dir().join(format!("coxswain-blocks-proposed-{}", std::process::id())));
    let host: Host<Demo> = Host::open(Files::path(&p), "mixed", Offer::terminal("en-GB", 100, 30), Instant::now()).unwrap();
    let mut v = Viewer::new(Box::new(Worker::new(Box::new(host))), "a.txt".into(), None);
    v.send(Event::Press("edit", None));
    settle(&mut v);
    assert!(v.modal(), "the difference is shown");
    assert_eq!(v.key(key(KeyCode::F(2)), None), Outcome::Saved);
    settle(&mut v);
    assert_eq!(std::fs::read(&p).unwrap(), PROPOSED);
    let _ = std::fs::remove_dir_all(d);
}
