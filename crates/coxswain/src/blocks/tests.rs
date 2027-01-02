//! The renderer against previews of its own: every block drawn, focus and Tab, the grid's
//! cursor, pick and ask, buttons by key, fetching only what is on screen, and views that break
//! the rules (ranges out of bounds, cycles, huge counts) drawn without a panic.

#![allow(clippy::reversed_empty_ranges)]

use super::*;
use coxswain_core::preview::{Arena, Ask, Block as B, Button as PB, Cell, Count, Error, Event, Files, GridKeys, Got, GridOn, Head, Kind, Arrow, Tint, Next, Node as PN, Offer, PictureSource, Preview, Region as PR, Role, Span, Want};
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
    /// The last proposal was the large one.
    big: bool,
}

fn sp(t: &str) -> Span<'_> {
    Span { text: t.into(), ..Span::default() }
}

impl Preview for Demo {
    fn open(files: Files, kind: &str, offer: &Offer, _: Option<&[u8]>) -> Result<(Self, Kind), Error> {
        let d = Demo { kind: kind.into(), selected: None, step: 0, sorted: None, asking: false, revision: 0, want: None, files, big: false };
        Ok((d, offer.choose(&[Kind::Blocks]).unwrap()))
    }
    fn open_text(files: Files, kind: &str) -> Result<Self, Error> {
        Ok(Demo { kind: kind.into(), selected: None, step: 0, sorted: None, asking: false, revision: 0, want: None, files, big: false })
    }
    fn built_in(&self) -> bool {
        self.kind == "back"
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
            Event::Press("splice", _) => {
                self.big = true;
                return Ok(Next::Propose(coxswain_core::preview::Proposal { summary: "Put it in".into(), change: coxswain_core::preview::Change::Splice(4 << 20..4 << 20, BIG) }));
            }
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
                out.block(101, 0, B::Fields { pairs: p..p + 1, roles: 0..0 });
                let b = out.buttons.len() as u32;
                out.buttons.push(PB { id: "flip".into(), label: "Flip".into(), key: "f".into(), enabled: true, prompt: "".into(), ..PB::default() });
                out.buttons.push(PB { id: "goto".into(), label: "Go to".into(), key: "n".into(), enabled: true, prompt: "Move:".into(), value: "e2".into(), ..PB::default() });
                out.buttons.push(PB { id: "cap".into(), label: "Burn".into(), key: "".into(), enabled: true, prompt: "".into(), ..PB::default() });
                out.block(102, 0, B::Buttons { buttons: b..b + 3 });
                let kids = out.children.len() as u32;
                out.children.extend([4, 5]);
                out.block(103, 0, B::Split { across: true, children: kids..kids + 2, shares: 0..0 });
                let cols = out.texts(["Name", "Fuel"]);
                let q = out.text("Ben");
                out.block(104, self.revision, B::Table { columns: cols, rows: Count::Exact(1_000_000), sorted: self.sorted, query: Some(q) });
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
                out.block(105, 0, B::Grid { on: GridOn::Cells, keys: GridKeys::Cursor, columns: 3, rows: 3, cells: c..c + 9, column_labels: cl, row_labels: rl, arrows: 0..1 });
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
            // A picture the session draws into one tile, as a plugin's SVG (#1634).
            "tile" => {
                let alt = out.text("a red drawing");
                out.children.extend([1, 2]);
                out.block(3, 0, B::Split { across: false, children: 0..2, shares: 0..0 });
                out.regions.push(PR { x: 0, y: 0, width: 4, height: 4, tip: "top left".into() });
                out.block(1, 0, B::Picture { width: 8, height: 8, source: PictureSource::Tiles(None), alt, regions: 0..1 });
                out.block(2, 0, B::Pager { pages: Count::AtLeast(10), current: self.step });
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
                out.block(2, 0, B::Table { columns: cols, rows: Count::Exact(3), sorted: None, query: None });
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
                out.block(2, 0, B::Media { file: 0, range: 0..2048, mime, alt, poster: None });
                let entry = out.text("index.html");
                out.block(3, 0, B::Web { entry, serves: 0..0 });
                let l = out.line([Span { text: "Go".into(), role: Role::Heading, link: None }, sp(" "), Span { text: "docs".into(), role: Role::Link, link: Some("https://example.org/a".into()) }]);
                out.block(4, 0, B::Note { lines: l..l + 1 });
            }
            // A game as the built-in games preview has it: a board, its moves, and buttons with
            // keys a table or a text block would take, and Esc to go back.
            "back" | "back plugin" => {
                let kids = out.children.len() as u32;
                out.children.extend([1, 2, 3]);
                out.block(1, 0, B::Split { across: false, children: kids..kids + 3, shares: 0..0 });
                out.block(2, 0, B::Grid { on: GridOn::Cells, keys: GridKeys::Step, columns: 2, rows: 2, cells: 0..0, column_labels: 0..0, row_labels: 0..0, arrows: 0..0 });
                out.block(3, 0, B::Timeline { steps: Count::Exact(10), current: self.step });
                let b = out.buttons.len() as u32;
                for (id, key) in [("back", "esc"), ("save", "s"), ("next", "pagedown")] {
                    out.buttons.push(PB { id: id.into(), label: id.into(), key: key.into(), enabled: true, prompt: "".into(), ..PB::default() });
                }
                out.block(4, 0, B::Buttons { buttons: b..b + 3 });
            }
            // A document as the built-in ones have it: Rendered and Source tabs above the text.
            "tabbed" => {
                let kids = out.children.len() as u32;
                out.children.extend([1, 2]);
                let labels = out.texts(["Rendered", "Source"]);
                out.block(1, 0, B::Tabs { labels, children: kids..kids + 2, shown: 0 });
                let lang = out.text("");
                out.block(2, 0, B::Text { lines: Count::Exact(100), language: lang, wrap: true, header: None });
                out.block(3, 0, B::Text { lines: Count::Exact(100), language: lang, wrap: false, header: None });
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
                out.block(3, 0, B::Table { columns: 0..u32::MAX, rows: Count::Exact(u64::MAX), sorted: Some((u32::MAX, true)), query: Some(u32::MAX) });
                out.block(4, 0, B::Grid { on: GridOn::Points, keys: GridKeys::Cursor, columns: u32::MAX, rows: u32::MAX, cells: 9..1, column_labels: 0..99, row_labels: 5..6, arrows: 0..9 });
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
            Some(Want::Tile(..)) if self.kind == "tile" => out.got = Got::Tile(&RED),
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
        if self.big {
            out.resize((BIG - offset).min(coxswain_core::preview::MAX_CHUNK as u64) as usize, b'b');
            return Ok(());
        }
        out.extend_from_slice(&PROPOSED[(offset as usize).min(PROPOSED.len())..]);
        Ok(())
    }
    fn decided(&mut self, saved: bool) -> Result<Next, Error> {
        log(format!("decided({saved})"));
        Ok(Next::Same)
    }
}

/// The tile of the demo's "tile" picture: 8 × 8 red pixels.
static RED: std::sync::LazyLock<Vec<u8>> = std::sync::LazyLock::new(|| {
    let mut png = vec![];
    image::RgbaImage::from_pixel(8, 8, image::Rgba([255, 0, 0, 255])).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
    png
});

/// What the demo proposes.
const PROPOSED: &[u8] = b"HELLO\n";
/// The length of its large proposal: this many `b`s.
const BIG: u64 = 4 << 20;

fn viewer(kind: &str, files: Files) -> Viewer {
    viewer_by(kind, files, Some("Rocket"))
}

/// A viewer of a plugin's preview (`plugin`), or of a built-in one.
fn viewer_by(kind: &str, files: Files, plugin: Option<&str>) -> Viewer {
    // Proposed changes kept in the temporary folder, never in the user's cache.
    coxswain_core::preview::propose::keep_in(std::env::temp_dir().join(format!("coxswain-blocks-proposed-{}", std::process::id())));
    heard();
    let host: Host<Demo> = Host::open(files.clone(), kind, Offer::terminal("en-GB", 100, 30), Instant::now()).unwrap();
    Viewer::new(Box::new(host), "rocket.demo".into(), plugin.map(str::to_string))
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
    assert!(s.contains("[n] Go to"), "n is the table's only while it has the focus: {s}");
    assert!(s.contains("Name") && s.contains("Tern 0"), "table: {s}");
    assert!(s.contains("♞") && s.contains("♚") && s.contains(" a "), "grid with labels: {s}");
    // The games' art writes it as the games view did, the plain grid as from→to.
    let arrow = if cfg!(feature = "games") { "→ a3–b1" } else { "a3→b1" };
    assert!(s.contains(arrow), "the arrow by its labels: {s}");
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

/// A ready-made line is selected: typing replaces it, an arrow keeps it; the user's own is never
/// replaced by a key.
#[test]
fn a_ready_made_line_is_replaced_by_typing_and_kept_by_an_arrow() {
    let mut v = viewer("mixed", Files::default());
    for b in Rc::make_mut(&mut v.view).blocks.iter_mut().flatten() {
        if let pv::view::Block::Buttons { buttons } = &mut b.block {
            buttons.iter_mut().for_each(|b| b.ready = true);
        }
    }
    let mut line = |ready: bool, keys: &[Key]| {
        v.press("goto");
        if let Some(Typing::Prompt { ready: r, .. }) = &mut v.typing {
            *r &= ready;
        }
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 30)).unwrap();
        term.draw(|f| v.draw(f, &Theme::default())).unwrap();
        let selected: String = term.backend().buffer().content.iter().filter(|c| c.modifier.contains(Modifier::REVERSED)).map(|c| c.symbol()).collect();
        assert_eq!(selected.contains("e2"), ready, "{selected}");
        for k in keys {
            v.key(*k, None);
        }
        let Some(Typing::Prompt { value, .. }) = v.typing.take() else { panic!("no line") };
        value
    };
    assert_eq!(line(true, &[ch('d'), ch('4')]), "d4");
    assert_eq!(line(true, &[key(KeyCode::Right), ch('!')]), "e2!");
    assert_eq!(line(true, &[key(KeyCode::Backspace)]), "");
    assert_eq!(line(true, &[key(KeyCode::Delete)]), "");
    assert_eq!(line(false, &[ch('!')]), "e2!");
}

/// On a narrow screen the prompt is cut first, then the line's start: the cursor and what is
/// before it stay, and the whole value seen is selected, wide letters and control characters too.
#[test]
fn a_line_too_long_shows_its_cursor() {
    let mut v = viewer("mixed", Files::default());
    let mut row = |prompt: &str, value: &str| {
        v.typing = Some(Typing::Prompt { button: "goto".into(), prompt: prompt.into(), value: value.into(), ready: true });
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(40, 30)).unwrap();
        term.draw(|f| v.draw(f, &Theme::default())).unwrap();
        let b = term.backend().buffer();
        let y = (0..30).find(|&y| (0..40).any(|x| b[(x, y)].symbol() == "▏")).expect("the cursor is in sight");
        let cells: Vec<_> = (1..39).map(|x| &b[(x, y)]).collect();
        let end = cells.iter().position(|c| c.symbol() == "▏").unwrap();
        let first = cells.iter().position(|c| c.modifier.contains(Modifier::REVERSED)).unwrap();
        // The second cell of a wide letter is not sent to the terminal.
        let on = |i: usize| cells[i].modifier.contains(Modifier::REVERSED) || i > first && cells[i - 1].symbol().width() == 2;
        assert!((first..end).all(on) && !cells[end].modifier.contains(Modifier::REVERSED));
        (cells.iter().map(|c| c.symbol()).collect::<String>(), end - first)
    };
    let (shown, selected) = row("A prompt far too long for this screen:", "SELECT 'Århus', n");
    assert!(shown.contains("this screen: SELECT 'Århus', n▏"), "{shown}");
    assert_eq!(selected, 17);
    // Two columns a letter, and a control character drawn as `?`.
    assert_eq!(row("P:", "東京\t!").1, 6);
    let (shown, selected) = row("P:", &"東京".repeat(20));
    assert!(shown.starts_with('…') && !shown.contains("P:"), "{shown}");
    assert!(selected >= 36, "{selected}");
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
    // The line starts with the button's value now, to change.
    assert!(screen(&mut v, 100, 30).contains("Move: e2"));
    v.key(key(KeyCode::Backspace), None);
    v.key(key(KeyCode::Backspace), None);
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
    assert_eq!(b[1].0, "n", "a key a block takes is shown all the same");
    v.press("flip");
    assert_eq!(events(), vec!["Press(\"flip\", None)"]);
}

#[test]
fn a_key_a_block_takes_is_the_blocks_only_while_it_has_the_focus() {
    let mut v = viewer("mixed", Files::default());
    screen(&mut v, 100, 30);
    // The table searches: n is its next hit, not the button's.
    v.focus = Some(104);
    v.key(ch('n'), None);
    assert!(heard().iter().any(|l| l.starts_with("fetch 104 Hits")));
    assert!(!screen(&mut v, 100, 30).contains("Move:"));
    // Its query box starts with the query the session has now.
    v.key(ch('/'), None);
    assert!(screen(&mut v, 100, 30).contains("Ben"));
    v.key(key(KeyCode::Enter), None);
    assert!(heard().contains(&"Query(Some(104), \"Ben\")".to_string()), "{:?}", heard());
    // The grid has no n: the button's, which asks for its line.
    v.focus = Some(105);
    v.key(ch('n'), None);
    assert!(screen(&mut v, 100, 30).contains("Move:"));
}

#[test]
fn esc_presses_a_built_in_previews_back_button_and_a_plugins_never() {
    let mut v = viewer_by("back", Files::default(), None);
    screen(&mut v, 100, 30);
    v.focus = Some(2);
    // F1's key lines run a key only where the block uses it (`takes`): S Sort on the board is
    // not Save.
    assert!(!v.takes(ch('s')) && !v.takes(key(KeyCode::PageDown)) && v.takes(key(KeyCode::Left)));
    // A board that steps: the arrows walk the game, ↑ ↓ to another variation.
    for (k, e) in [(KeyCode::Left, "Step(2, By(-1))"), (KeyCode::Down, "Step(2, Aside(1))"), (KeyCode::End, "Step(2, Last)")] {
        v.key(key(k), None);
        assert_eq!(events(), vec![e.to_string()]);
    }
    // The board leaves s and Page Down to the buttons.
    v.key(ch('s'), None);
    v.key(key(KeyCode::PageDown), None);
    assert_eq!(events(), vec!["Press(\"save\", None)", "Press(\"next\", None)"]);
    // The moves step a page with Page Down.
    v.focus = Some(3);
    assert!(v.takes(key(KeyCode::PageDown)));
    v.key(key(KeyCode::PageDown), None);
    let e = events();
    assert!(!e.is_empty() && e.iter().all(|e| e.starts_with("Step(3")), "{e:?}");
    // Esc is the back button's, shown with it.
    assert_eq!(v.buttons()[0].0, "Esc");
    assert_eq!(v.key(key(KeyCode::Esc), None), Outcome::Stay);
    assert_eq!(events(), vec!["Press(\"back\", None)"]);
    // A plugin's view: Esc closes, and its button shows no key.
    let mut v = viewer_by("back plugin", Files::default(), Some("Rocket"));
    screen(&mut v, 100, 30);
    assert_eq!(v.buttons()[0].0, "");
    assert!(!screen(&mut v, 100, 30).contains("[Esc]"));
    assert_eq!(v.key(key(KeyCode::Esc), None), Outcome::Close);
    assert!(events().is_empty());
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

/// A chain of open nodes deeper than a tree draws: what is counted is what can be reached,
/// no blank rows at the end (#1573).
#[test]
fn a_tree_counts_only_the_levels_it_draws() {
    let mut s = State::default();
    s.open.insert(0, (None, 0, 1));
    for id in 1..(TREE_DEEPEST as u64 + 10) {
        s.open.insert(id, (Some(id - 1), 0, 1));
    }
    let n = tree_rows(&s, 1);
    assert_eq!(flatten(&s, 1, 0, usize::MAX).len() as u64, n, "every counted row is drawn");
    assert_eq!(n, TREE_DEEPEST as u64 + 1);
    assert!(flatten(&s, 1, n - 1, 5).len() == 1, "the last row is reachable");
    assert_eq!(row_of(&s, Some(5), 0), 6, "a node's row, its ancestors counted");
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
    screen(&mut v, 20, 10);
    settle(&mut v);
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
    screen(&mut v, 60, 10);
    settle(&mut v);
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

/// An instant a link's question has waited for.
fn waited() -> Instant {
    Instant::now().checked_sub(crate::LINK_WAIT).expect("the clock is older than the wait")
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
    // The Enter that asked, held, repeats at once: nothing opens until the wait is over.
    v.link_at = Instant::now() + Duration::from_secs(3600);
    assert_eq!(v.key(key(KeyCode::Enter), None), Outcome::Stay);
    assert!(v.link.is_some() && v.said.as_deref() == Some(&t!("preview.link_wait")[..]), "still asking");
    v.link_at = waited();
    assert_eq!(v.key(ch('y'), None), Outcome::Browse("https://example.org/a".into()));
    v.follow("chapter-2".into());
    assert_eq!(events(), vec!["Follow(\"chapter-2\")"]);
    // A plugin's tabs are not remembered: the next one opens on its first.
    let mut v = viewer("mime", Files::default());
    let s = screen(&mut v, 80, 10);
    assert!(s.contains("Launch countdown"), "{s}");
}

/// The next file's tabs with the same labels open where the user left them, in Coxswain's own
/// previews (a BOM's Tree or Sunburst, #1445).
#[test]
fn a_built_in_previews_tabs_open_where_they_were_left() {
    let mut v = viewer_by("mime", Files::default(), None);
    screen(&mut v, 80, 10);
    v.key(key(KeyCode::Right), None);
    v.key(key(KeyCode::Right), None);
    let mut v = viewer_by("mime", Files::default(), None);
    let s = screen(&mut v, 80, 10);
    assert!(s.contains("Go docs") && !s.contains("Launch countdown"), "{s}");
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
    // Enter goes to the first hit, as in the built-in viewer.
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
    settle(&mut v);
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

#[cfg(feature = "games")]
#[test]
fn a_tinted_square_and_arrow_are_drawn_in_their_colours() {
    let mut v = viewer("mixed", Files::default());
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 30)).unwrap();
    term.draw(|f| v.draw(f, &Theme::default())).unwrap();
    let b = term.backend().buffer();
    // The arrow under the board in the games view's green, the red square b2 halfway to red.
    let arrow = b.content.iter().find(|c| c.symbol() == "–").expect("an arrow");
    assert_eq!(Some(arrow.fg), tint_color(Tint::Green).map(|t| reads(t, Pen::new(&Theme::default()).base.bg)));
    let red = mix(Color::Rgb(220, 30, 30), boards::light_square(&boards::Boards::plain()));
    assert!(b.content.iter().any(|c| c.bg == red), "no red square");
}

/// #2098: on Classic blue an error was dark red on blue, and a blue arrow's text blue on blue.
#[test]
fn alerts_and_arrow_texts_read_in_every_theme() {
    // A theme of one's own may name its colours; the built-in ones do not.
    let named = ["blue", "cyan", "gray", "white", "lightyellow", "dark-gray"].map(|bg| {
        let mut theme = Theme::default();
        (theme.panel.bg, theme.cursor.bg) = (bg.into(), bg.into());
        (bg, theme)
    });
    for (name, theme) in Theme::builtin().into_iter().chain(named) {
        let pen = Pen::new(&theme);
        assert!(pen.base.bg.is_some(), "{name}: no background");
        let (r, g, b) = coxswain_core::config::color_to_rgb(&theme.panel.bg).unwrap();
        let on = |c: Color| if let Color::Rgb(x, y, z) = c { contrast([x, y, z], [r, g, b]) } else { 0.0 };
        assert!(on(pen.alert) >= 4.5 && on(pen.role(Role::Error).fg.unwrap()) >= 4.5, "{name}: an error");
        for t in [Tint::Green, Tint::Red, Tint::Yellow, Tint::Blue] {
            assert!(on(reads(tint_color(t).unwrap(), pen.base.bg)) >= 4.5, "{name}: {t:?}");
        }
        let area = Rect::new(0, 0, 1, 1);
        let mut buf = Buffer::empty(area);
        put(&mut buf, 0, 0, &[('x', pen.role(Role::Error))], 1, pen.cursor);
        let c = &buf.content[0];
        assert_eq!((c.fg, Some(c.bg)), (reads(ALERT, pen.cursor.bg), pen.cursor.bg), "{name}: an error under the cursor");
    }
    assert_eq!(reads(ALERT, Some(Color::Rgb(255, 255, 255))), ALERT, "no lighter or darker than it needs");
}

/// A plain grid's king in check keeps its side's colour; its square is tinted.
#[test]
fn a_king_in_check_has_a_red_square_on_a_plain_grid() {
    let pen = Pen::new(&Theme::default());
    let cells = [("chess:wK".to_string(), Marks::ALERT, Tint::None)];
    let g = GridView { points: false, w: 1, h: 1, cells: &cells, columns: &[], rows: &[], arrows: &[] };
    let area = Rect::new(0, 0, 8, 1);
    let mut buf = Buffer::empty(area);
    draw_grid(&mut buf, &pen, &g, (0, 0), false, area);
    assert!(buf.content.iter().any(|c| c.symbol() != " " && c.bg == mix(ALERT, pen.light)));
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
    let bytes: usize = v.view.shown().filter_map(|p| if let pv::view::Block::Note { lines } = &p.block { Some(lines) } else { None }).flatten().flatten().map(|r| r.text.len() + std::mem::size_of::<Run>()).sum();
    // The texts' budget and the lists', and a run is somewhat larger than the span it is counted as.
    assert!(bytes <= 3 * pv::BUDGET, "{bytes}");
}

#[test]
fn a_long_or_foreign_address_is_opened_only_as_shown_whole() {
    let mut v = viewer("mime", Files::default());
    // Letters that are not ASCII in the path: percent-encoded; the host shown on its own line.
    v.follow("HTTPS://Example.org/\u{f8}".into());
    assert_eq!(v.link.as_deref(), Some("https://example.org/%C3%B8"));
    let shown = screen(&mut v, 80, 24);
    assert!(shown.contains("example.org\n") || shown.lines().any(|l| l.contains("example.org") && !l.contains("https")), "{shown}");
    v.link_at = waited();
    assert_eq!(v.key(key(KeyCode::Enter), None), Outcome::Browse("https://example.org/%C3%B8".into()));
    // Too small to show it whole: Enter opens nothing, keeps the question and says why.
    v.follow("https://example.org/a".into());
    v.link_at = waited();
    screen(&mut v, 80, 3);
    assert_eq!(v.key(key(KeyCode::Enter), None), Outcome::Stay);
    assert!(v.link.is_some() && v.said.as_deref() == Some(&t!("preview.link_enlarge")[..]), "{:?}", v.said);
    v.key(key(KeyCode::Esc), None);
    // A host that hides where it goes is refused, and the status line says so.
    for l in ["https://bank.example@evil.example/", "https://exa\u{202e}mple.org/"] {
        v.said = None;
        v.follow(l.into());
        assert!(v.link.is_none() && v.said.is_some(), "{l}");
    }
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
    #[cfg(feature = "games")]
    {
        assert_eq!(symbol("shogi:+R"), "龍");
        assert_eq!(symbol("xiangqi:rK"), "帥");
    }
    assert_eq!(symbol("tafl:x"), "x");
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

/// A grid drawn by the games' art alone into a terminal of `w` × `h`, with `pieces`: the
/// screen's text and its buffer.
#[cfg(feature = "games")]
fn board(cells: &[(String, Marks, Tint)], (cols, rows): (u32, u32), points: bool, labels: (&[&str], &[&str]), arrows: &[Arrow], pieces: coxswain_core::mosaic::Pieces, (w, h): (u16, u16)) -> (String, Buffer) {
    let mut b = boards::Boards::of(["#f0d9b5".into(), "#b58863".into()], pieces, None);
    let (columns, ranks): (Vec<String>, Vec<String>) = (labels.0.iter().map(|s| s.to_string()).collect(), labels.1.iter().map(|s| s.to_string()).collect());
    let g = GridView { points, w: cols, h: rows, cells, columns: &columns, rows: &ranks, arrows };
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(w, h)).unwrap();
    term.draw(|f| {
        let area = f.area();
        assert!(b.draw(f.buffer_mut(), &Pen::new(&Theme::default()), &g, (0, 0), false, area));
    })
    .unwrap();
    let buf = term.backend().buffer().clone();
    // As the terminal shows it: the cell under a wide character's second half left out.
    let row = |y: u16| {
        let mut x = 0;
        let mut line = String::new();
        while x < w {
            let sym = buf[(x, y)].symbol();
            line.push_str(sym);
            x += (sym.width() as u16).max(1);
        }
        line
    };
    let s = (0..h).map(row).collect::<Vec<_>>().join("\n");
    (s, buf)
}

/// `n` empty cells with the pieces `at` (index, symbol) on them.
#[cfg(feature = "games")]
fn cells_with(n: usize, at: &[(usize, &str)]) -> Vec<(String, Marks, Tint)> {
    let mut c = vec![(String::new(), Marks::NONE, Tint::None); n];
    for &(i, s) in at {
        c[i].0 = s.to_string();
    }
    c
}

#[cfg(feature = "games")]
fn find(b: &Buffer, sym: &str) -> ratatui::buffer::Cell {
    b.content.iter().find(|c| c.symbol() == sym).unwrap_or_else(|| panic!("no {sym}")).clone()
}

#[cfg(feature = "games")]
const FILES: [&str; 8] = ["a", "b", "c", "d", "e", "f", "g", "h"];
#[cfg(feature = "games")]
const RANKS: [&str; 8] = ["8", "7", "6", "5", "4", "3", "2", "1"];

#[cfg(feature = "games")]
#[test]
fn a_chess_grid_is_drawn_as_the_games_view_drew_its_board() {
    use coxswain_core::mosaic::{Glyphs, Pieces};
    // Black's queen on d8, White's king on e1 after e2-e4, a red square on a1, an arrow d2-d4.
    let mut cells = cells_with(64, &[(3, "chess:bQ"), (60, "chess:wK"), (36, "chess:wP")]);
    cells[52].1 = Marks::LAST;
    cells[36].1 = Marks::LAST;
    cells[56].2 = Tint::Red;
    let arrows = [Arrow { from: (3, 6), to: (3, 4), tint: Tint::Green }];
    let (s, b) = board(&cells, (8, 8), false, (&FILES, &RANKS), &arrows, Pieces::Figurines, (40, 12));
    assert!(s.contains("♛") && s.contains("♚") && s.contains("♟"), "{s}");
    assert!(s.starts_with("8 ") && s.contains("1 "), "ranks beside: {s}");
    assert!(s.contains(" a  b  c "), "files below, one a square: {s}");
    assert!(s.contains("→ d2–d4"), "the arrow below: {s}");
    assert_eq!(find(&b, "–").fg, reads(Color::Rgb(21, 160, 27), Pen::new(&Theme::default()).base.bg));
    assert_eq!(find(&b, "♚").fg, Color::Rgb(255, 255, 255));
    assert_eq!(find(&b, "♛").fg, Color::Rgb(0, 0, 0));
    // Figurines on the light squares mixed towards the dark; the last move's halfway to yellow.
    let light = boards::light_square(&boards::Boards::plain());
    assert_eq!(light, Color::Rgb(216, 184, 148));
    assert_eq!(find(&b, "♟").bg, mix(Color::Rgb(0xf6, 0xe0, 0x5a), light));
    assert!(b.content.iter().any(|c| c.bg == mix(Color::Rgb(220, 30, 30), Color::Rgb(0xb5, 0x88, 0x63))), "a1 red: {s}");
    // With room, drawn pieces on the board's own colours, and no figurine.
    let (s, b) = board(&cells, (8, 8), false, (&FILES, &RANKS), &arrows, Pieces::Mosaic(Glyphs::Halves), (120, 50));
    assert!(!s.contains("♚") && s.contains("▀"), "{s}");
    assert!(b.content.iter().any(|c| c.bg == Color::Rgb(0xf0, 0xd9, 0xb5)), "{s}");
}

#[cfg(feature = "games")]
#[test]
fn a_xiangqi_grid_has_its_river_palaces_and_characters() {
    use coxswain_core::mosaic::{Glyphs, Pieces};
    let files = ["a", "b", "c", "d", "e", "f", "g", "h", "i"];
    let ranks = ["9", "8", "7", "6", "5", "4", "3", "2", "1", "0"];
    let cells = cells_with(90, &[(4, "xiangqi:bK"), (85, "xiangqi:rK"), (19, "xiangqi:bC")]);
    let (s, b) = board(&cells, (9, 10), true, (&files, &ranks), &[], Pieces::Figurines, (30, 16));
    assert!(s.contains("將") && s.contains("帥") && s.contains("砲"), "{s}");
    assert!(s.contains("楚 河  漢 界"), "the river: {s}");
    assert!(s.contains("╳") && s.contains("┌─┬"), "palaces and lines: {s}");
    assert!(s.starts_with("1 2 3") && s.contains("九八七"), "Black's numbers above, Red's below: {s}");
    assert_eq!(find(&b, "帥").fg, Color::Rgb(200, 20, 30));
    assert_eq!(find(&b, "將").fg, Color::Rgb(0, 0, 0));
    // With room, discs with the characters on them, the river the gap in the lines.
    let (s, _) = board(&cells, (9, 10), true, (&files, &ranks), &[], Pieces::Mosaic(Glyphs::Halves), (120, 60));
    assert!(s.contains("帥") && s.contains("╳") && !s.contains("楚"), "{s}");
}

#[cfg(feature = "games")]
#[test]
fn a_shogi_grid_shows_kanji_gotes_marked_v_and_tiles_with_room() {
    use coxswain_core::mosaic::{Glyphs, Pieces};
    let files = ["9", "8", "7", "6", "5", "4", "3", "2", "1"];
    let ranks = ["一", "二", "三", "四", "五", "六", "七", "八", "九"];
    let cells = cells_with(81, &[(4, "shogi:k"), (76, "shogi:K"), (10, "shogi:+r")]);
    let (s, b) = board(&cells, (9, 9), false, (&files, &ranks), &[], Pieces::Figurines, (40, 12));
    assert!(s.contains(" ９ ８") && s.contains(" 一"), "files above, ranks beside: {s}");
    assert!(s.contains("v王") && s.contains(" 玉") && s.contains("v龍") && s.contains(" ・"), "{s}");
    assert_eq!(find(&b, "v").fg, Color::Rgb(160, 20, 30));
    // Flipped, Sente's pieces are the ones at the top.
    let flipped: Vec<&str> = files.iter().rev().copied().collect();
    let (s, _) = board(&cells, (9, 9), false, (&flipped, &ranks), &[], Pieces::Figurines, (40, 12));
    assert!(s.contains("v玉") && s.contains(" 王"), "{s}");
    let (s, _) = board(&cells, (9, 9), false, (&files, &ranks), &[], Pieces::Mosaic(Glyphs::Halves), (120, 60));
    assert!(s.contains("王") && !s.contains("・") && !s.contains("v王"), "tiles: {s}");
}

#[cfg(feature = "games")]
#[test]
fn a_go_grid_is_drawn_as_the_go_view_drew_its_board() {
    use coxswain_core::mosaic::{Glyphs, Pieces};
    let files = ["A", "B", "C", "D", "E", "F", "G", "H", "J"];
    let ranks = ["9", "8", "7", "6", "5", "4", "3", "2", "1"];
    // E5 black, E7 white (the last stone), C7 a star point, G7 the move B that goes on.
    let mut cells = cells_with(81, &[(40, "go:b"), (22, "go:w"), (20, "go:+"), (24, "text:B"), (60, "go:+")]);
    cells[22].1 = Marks::LAST;
    cells[24].2 = Tint::Red;
    let (s, b) = board(&cells, (9, 9), true, (&files, &ranks), &[], Pieces::Figurines, (40, 14));
    assert!(s.contains("A B C D E F G H J"), "the columns: {s}");
    assert!(s.contains("  9 ┌─┬") && s.contains("┘  1"), "rows at both sides, the corners: {s}");
    assert!(s.contains("╋") && s.contains("●") && s.contains("◉") && s.contains('B'), "{s}");
    assert_eq!(find(&b, "◉").fg, Color::Rgb(255, 255, 255));
    assert_eq!(find(&b, "●").fg, Color::Rgb(0, 0, 0));
    assert!(b.content.iter().any(|c| c.symbol() == "B" && c.fg == Color::Rgb(180, 0, 0)), "the letter in red: {s}");
    // An empty board on points, with no stone yet, is a Go board too.
    let (s, _) = board(&cells_with(25, &[]), (5, 5), true, (&files[..5], &ranks[4..]), &[], Pieces::Figurines, (30, 9));
    assert!(s.contains("┌─┬") && s.contains("┼"), "{s}");
    // With room: discs of block characters on the lines, the last with a red dot.
    let (s, b) = board(&cells, (9, 9), true, (&files, &ranks), &[], Pieces::Mosaic(Glyphs::Sextants), (160, 40));
    assert!(s.contains("╋") && s.contains("─┼─") && s.chars().any(|c| ('\u{1FB00}'..='\u{1FB3B}').contains(&c)), "{s}");
    assert_eq!(find(&b, "●").fg, Color::Rgb(200, 30, 30));
}

#[test]
fn text_cells_are_as_wide_as_they_need_and_hearts_are_red() {
    let cells = vec![("text:♠AKQ ♥T98 ♦765 ♣432".to_string(), Marks::NONE, Tint::None), ("1NT".to_string(), Marks::NONE, Tint::None)];
    let g = GridView { points: false, w: 2, h: 1, cells: &cells, columns: &[], rows: &[], arrows: &[] };
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(60, 4)).unwrap();
    term.draw(|f| {
        let area = f.area();
        draw_grid(f.buffer_mut(), &Pen::new(&Theme::default()), &g, (0, 0), false, area);
    })
    .unwrap();
    let b = term.backend().buffer();
    let s: String = (0..60).map(|x| b[(x, 0)].symbol()).collect();
    assert!(s.contains("♠AKQ ♥T98 ♦765 ♣432") && s.contains("1NT"), "{s}");
    assert_eq!(b.content.iter().find(|c| c.symbol() == "♥").unwrap().fg, Color::Rgb(190, 20, 30));
    assert_ne!(b.content.iter().find(|c| c.symbol() == "♠").unwrap().fg, Color::Rgb(190, 20, 30));
}

#[test]
fn buttons_go_on_as_many_lines_as_they_need() {
    let labels: Vec<String> = ["[f] Flip", "[n] Notation", "[m] Play a move", "[s] Save"].map(String::from).to_vec();
    // 8 + 2 + 12 = 22 fit in 25; the third (15) starts the next line; the fourth follows it.
    assert_eq!(lay_out(&labels, 25), vec![(0, 0), (0, 10), (1, 0), (1, 17)]);
    // A label wider than the line has a line of its own.
    assert_eq!(lay_out(&labels, 5), vec![(0, 0), (1, 0), (2, 0), (3, 0)]);
    assert!(lay_out(&[], 10).is_empty());
}

/// A real games session in an 80 x 24 terminal: the game's heading (who is to move), its moves
/// and every button stay on screen, the buttons on as many lines as they need.
#[cfg(feature = "games")]
#[test]
fn a_game_on_80_by_24_keeps_its_heading_moves_and_buttons() {
    use coxswain_core::preview::{Host, Session};
    let d = scratch("game80");
    let p = d.join("one.pgn");
    let moves = "1. e4 e5 2. Nf3 Nc6 3. Bb5 a6 4. Ba4 Nf6 5. O-O Be7 6. Re1 b5 7. Bb3 d6 8. c3 O-O 9. h3 Nb8 10. d4 Nbd7 1-0";
    std::fs::write(&p, format!("[Event \"Club\"]\n[White \"Ann\"]\n[Black \"Bob\"]\n[Result \"1-0\"]\n\n{moves}\n")).unwrap();
    let host: Host<Session> = Host::open(Files::path(&p), "chess", Offer::terminal("en-GB", 80, 24), Instant::now()).unwrap();
    let mut v = Viewer::new(Box::new(host), "one.pgn".into(), None);
    let limit = Instant::now() + coxswain_core::test_limit(std::time::Duration::from_secs(10));
    let mut s = screen(&mut v, 80, 24);
    // A file of one game opens on its board once it is read.
    while !s.contains("to move") {
        assert!(Instant::now() < limit, "the board never came: {s}");
        v.send(Event::Tick);
        s = screen(&mut v, 80, 24);
    }
    assert!(s.contains("White to move"), "{s}");
    assert!(s.contains("Nf3") || s.contains("e4"), "the moves: {s}");
    // Every button with its key, none cut at the edge: Flip and the last one, Save.
    assert!(s.contains("[f] ") && s.contains("[s] "), "{s}");
    std::fs::remove_dir_all(&d).ok();
}

/// #1458: a game's move text, taller than its block, follows the move shown while the board
/// has the keys: End shows the last move in it, not the text's first rows.
#[cfg(feature = "games")]
#[test]
fn the_move_text_follows_the_move_shown() {
    use coxswain_core::preview::{Host, Session};
    let d = scratch("game-follow");
    let p = d.join("long.pgn");
    let moves: String = (1..=60).map(|i| format!("{}. {} ", i, if i % 2 == 1 { "Nf3 Nf6" } else { "Ng1 Ng8" })).collect();
    std::fs::write(&p, format!("[White \"Ann\"]\n[Black \"Bob\"]\n\n{moves}61. e4 e5 *\n")).unwrap();
    let host: Host<Session> = Host::open(Files::path(&p), "chess", Offer::terminal("en-GB", 80, 24), Instant::now()).unwrap();
    let mut v = Viewer::new(Box::new(host), "long.pgn".into(), None);
    let limit = Instant::now() + coxswain_core::test_limit(std::time::Duration::from_secs(10));
    let mut s = screen(&mut v, 80, 24);
    while !s.contains("to move") {
        assert!(Instant::now() < limit, "the board never came: {s}");
        v.send(Event::Tick);
        s = screen(&mut v, 80, 24);
    }
    assert!(s.contains("1.") && !s.contains("61."), "the start, the end out of sight: {s}");
    v.key(key(KeyCode::End), None);
    let limit = Instant::now() + coxswain_core::test_limit(std::time::Duration::from_secs(10));
    loop {
        v.poll();
        s = screen(&mut v, 80, 24);
        if s.contains("61.") {
            break;
        }
        assert!(Instant::now() < limit, "the move shown is out of sight: {s}");
        std::thread::yield_now();
    }
    std::fs::remove_dir_all(&d).ok();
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
    /// Its fetches of hits wait for the word too.
    slow_hits: bool,
    /// And each part of its proposals.
    slow_bytes: bool,
    /// And its tiles: a plugin's SVG being drawn.
    slow_tiles: bool,
    /// Set once a part of a proposal is asked for: file 0's bytes before the change are copied by then.
    asked: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl Asked for Slow {
    fn picked(&mut self, source: Option<Source>, now: Instant) -> Result<Next, Error> {
        Asked::picked(&mut self.host, source, now)
    }
    fn decided(&mut self, saved: bool, now: Instant) -> Result<Next, Error> {
        Asked::decided(&mut self.host, saved, now)
    }
    fn proposed(&mut self, offset: u64, out: &mut Vec<u8>) -> Result<(), Error> {
        self.asked.store(true, std::sync::atomic::Ordering::Relaxed);
        if self.slow_bytes {
            let _ = self.gate.recv();
        }
        Asked::proposed(&mut self.host, offset, out)
    }
    fn files(&self) -> Files {
        Asked::files(&self.host)
    }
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
        if (self.slow_hits && matches!(want, Want::Hits(_))) || (self.slow_tiles && matches!(want, Want::Tile(..))) {
            let _ = self.gate.recv();
        }
        Driver::fetch(&mut self.host, block, revision, want, now)
    }
    fn refetch(&mut self, block: u32, revision: u32, want: Want) -> Result<Chunk, Error> {
        if self.slow_tiles && matches!(want, Want::Tile(..)) {
            let _ = self.gate.recv();
        }
        Driver::refetch(&mut self.host, block, revision, want)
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

/// What came of `s`; the limit only guards against a hang.
fn ended(s: &Saving) -> Result<propose::Saved, String> {
    let start = Instant::now();
    loop {
        if let Some(r) = s.ended() {
            return r;
        }
        assert!(start.elapsed() < coxswain_core::test_limit(Duration::from_secs(60)), "the save never ended");
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// The save just asked for waited for, as the app does: its record, when it was saved.
fn wait_saved(v: &mut Viewer) -> Option<coxswain_core::undo::Record> {
    let s = v.take_saving().expect("a save at work");
    assert!(v.modal() && screen(v, 130, 30).contains("Esc stops"), "its line says so");
    let r = ended(&s);
    v.saved(r)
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
    let mut v = Viewer::new(Box::new(Worker::new(Box::new(Slow { host, gate, slow_hits: false, slow_bytes: false, slow_tiles: false, asked: Default::default() }))), "rocket.demo".into(), Some("Rocket".into()));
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
    let cells = |v: &Viewer| v.view.shown().find_map(|p| if let pv::view::Block::Grid { cells, .. } = &p.block { Some(cells.clone()) } else { None }).unwrap();
    assert!(cells(&v).iter().all(|c| !c.1.contains(Marks::SELECTED)));
    go.send(()).unwrap();
    settle(&mut v);
    assert!(cells(&v)[0].1.contains(Marks::SELECTED), "the answer came in: the new view");
    let s = screen(&mut v, 100, 30);
    assert!(!s.contains("Working on"), "{s}");
}

/// A plugin's SVG drawn on the session's thread, however long it takes (its child may take
/// 2 seconds): the UI loop turns meanwhile, keys are answered, and the picture's alt text stands
/// in its place until it comes (#1634).
#[test]
fn the_ui_loop_turns_while_a_picture_is_drawn() {
    let host: Host<Demo> = Host::open(Files::default(), "tile", Offer::terminal("en-GB", 40, 12), Instant::now()).unwrap();
    let (go, gate) = std::sync::mpsc::channel();
    let mut v = Viewer::new(Box::new(Worker::new(Box::new(Slow { host, gate, slow_hits: false, slow_bytes: false, slow_tiles: true, asked: Default::default() }))), "drawing.svg".into(), Some("Rocket".into()));
    settle(&mut v);
    // The draw asks for the tile; the session's thread holds it until the word.
    let s = screen(&mut v, 40, 12);
    assert!(s.contains("a red drawing") && !s.contains('▀') && v.busy(), "its alt text while it is drawn: {s}");
    let focus = v.focus;
    for turn in 0..50 {
        v.poll();
        let s = screen(&mut v, 40, 12);
        assert!(s.contains("a red drawing") && !s.contains('▀'), "turn {turn}: {s}");
        // Tab moves the focus between the picture and the pager, here, at once.
        v.key(key(KeyCode::Tab), None);
        assert_ne!(v.focus, focus, "turn {turn}: the key was answered");
        v.key(key(KeyCode::Tab), None);
        assert_eq!(v.focus, focus, "turn {turn}");
    }
    assert!(v.busy(), "still drawn after 50 turns of the loop");
    go.send(()).unwrap();
    settle(&mut v);
    screen(&mut v, 40, 12);
    settle(&mut v);
    let s = screen(&mut v, 40, 12);
    assert!(s.contains('▀') && !s.contains("a red drawing"), "the picture came: {s}");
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
    while !s.contains("HELLO") {
        assert!(Instant::now() < end, "the compare never came: {s}");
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
    assert_eq!(v.key(key(KeyCode::F(2)), None), Outcome::Save);
    let r = wait_saved(&mut v).unwrap();
    assert_eq!(std::fs::read(&p).unwrap(), PROPOSED);
    assert!(events().contains(&"decided(true)".to_string()));
    assert_eq!(r.undo(|_| {}).done, 1);
    assert_eq!(std::fs::read(&p).unwrap(), b"hello\n");
    // A new file: beside the file, read only in the compare (> takes nothing over).
    v.send(Event::Press("line", None));
    assert_eq!(v.key(ch('>'), None), Outcome::Stay);
    // By Ctrl+S, as everywhere else.
    assert_eq!(v.key(Key { ctrl: true, ..key(KeyCode::Char('s')) }, None), Outcome::Save);
    assert!(wait_saved(&mut v).is_some());
    assert_eq!(std::fs::read(d.join("line.txt")).unwrap(), PROPOSED);
    assert_eq!(std::fs::read(&p).unwrap(), b"hello\n");
    // Changed under the open difference: refused, said, the session hears it was not saved.
    v.send(Event::Press("edit", None));
    std::fs::write(&p, "hello again\n").unwrap();
    assert_eq!(v.key(key(KeyCode::F(2)), None), Outcome::Save);
    assert!(wait_saved(&mut v).is_none());
    assert_eq!(v.said().as_deref(), Some(coxswain_core::t!("propose.changed").as_str()));
    assert!(events().contains(&"decided(false)".to_string()));
    assert_eq!(std::fs::read(&p).unwrap(), b"hello again\n");
    let _ = std::fs::remove_dir_all(d);
}

/// #1528: F2 or Ctrl+S held down comes as new presses from most terminals: one held since
/// before a change was shown, or since the last was saved, saves nothing.
#[test]
fn a_held_save_key_never_saves_a_proposed_change() {
    let d = scratch("propose-held");
    let p = d.join("a.txt");
    std::fs::write(&p, "hello\n").unwrap();
    let mut v = viewer("mixed", Files::path(&p));
    v.key(key(KeyCode::F(2)), None);
    v.send(Event::Press("edit", None));
    assert!(v.modal());
    assert_eq!(v.key(key(KeyCode::F(2)), None), Outcome::Stay, "held since before");
    assert_eq!(v.key(key(KeyCode::F(2)), None), Outcome::Stay, "still held");
    assert!(screen(&mut v, 130, 30).contains(&coxswain_core::t!("propose.held")), "the line says how to save");
    // Another key between: let go, so the next press is meant.
    v.key(key(KeyCode::Down), None);
    assert_eq!(v.key(key(KeyCode::F(2)), None), Outcome::Save);
    wait_saved(&mut v).unwrap();
    // Held on after that save: the next change is not saved by it either.
    v.send(Event::Press("line", None));
    let ctrl_s = Key { ctrl: true, ..key(KeyCode::Char('s')) };
    v.key(ctrl_s, None);
    assert!(wait_saved(&mut v).is_some());
    v.send(Event::Press("line", None));
    assert_eq!(v.key(ctrl_s, None), Outcome::Stay);
    assert!(v.modal());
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
    assert_eq!(v.key(ch('b'), None), Outcome::Save);
    wait_saved(&mut v).unwrap();
    assert_eq!(std::fs::read(d.join("line.txt")).unwrap(), PROPOSED);
    // A folder typed.
    v.send(Event::Press("line", None));
    v.key(key(KeyCode::F(2)), None);
    v.key(ch('f'), None);
    for c in d.join("out").to_string_lossy().chars() {
        v.key(ch(c), None);
    }
    assert_eq!(v.key(key(KeyCode::Enter), None), Outcome::Save);
    wait_saved(&mut v).unwrap();
    assert_eq!(std::fs::read(d.join("out/line.txt")).unwrap(), PROPOSED);
    // Inside the archive.
    v.send(Event::Press("line", None));
    v.key(key(KeyCode::F(2)), None);
    v.key(ch('i'), None);
    wait_saved(&mut v).unwrap();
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
    assert_eq!(v.key(key(KeyCode::F(2)), None), Outcome::Save);
    wait_saved(&mut v).unwrap();
    settle(&mut v);
    assert_eq!(std::fs::read(&p).unwrap(), PROPOSED);
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn esc_leaves_a_proposal_while_its_bytes_come() {
    let d = scratch("propose-esc");
    let p = d.join("a.txt");
    std::fs::write(&p, "hello\n").unwrap();
    coxswain_core::preview::propose::keep_in(std::env::temp_dir().join(format!("coxswain-blocks-proposed-{}", std::process::id())));
    let host: Host<Demo> = Host::open(Files::path(&p), "mixed", Offer::terminal("en-GB", 100, 30), Instant::now()).unwrap();
    let mut v = Viewer::new(Box::new(Worker::new(Box::new(host))), "a.txt".into(), None);
    v.send(Event::Press("edit", None));
    // The change is there, staged yet or not (on a slow machine the press is answered late).
    let limit = coxswain_core::test_limit(Duration::from_secs(10));
    let start = Instant::now();
    while !v.modal() {
        assert!(start.elapsed() < limit, "the change never came");
        std::thread::sleep(Duration::from_millis(1));
        v.poll();
    }
    // Esc leaves it, and nothing is written.
    v.key(key(KeyCode::Esc), None);
    settle(&mut v);
    assert!(!v.modal());
    assert_eq!(std::fs::read(&p).unwrap(), b"hello\n");
    let _ = std::fs::remove_dir_all(d);
}

/// A plugin that does not hand over its bytes: the app draws and answers keys meanwhile, Esc leaves
/// the change at once, and the copies made so far go; so they do when the preview is closed (#1427).
#[test]
fn esc_leaves_a_proposal_whose_session_does_not_answer_and_its_copies_go() {
    let d = scratch("propose-hangs");
    let p = d.join("a.txt");
    std::fs::write(&p, vec![b'z'; 8 << 20]).unwrap();
    let kept = std::env::temp_dir().join(format!("coxswain-blocks-proposed-{}", std::process::id()));
    coxswain_core::preview::propose::keep_in(kept.clone());
    // This test's copies, known by their first byte (other tests keep theirs there too).
    let copies = || {
        use std::io::Read;
        let ours = |e: std::fs::DirEntry| {
            let mut first = [0];
            std::fs::File::open(e.path().join("new")).is_ok_and(|mut f| f.read_exact(&mut first).is_ok()) && first == [b'z']
        };
        std::fs::read_dir(&kept).into_iter().flatten().flatten().any(ours)
    };
    let wait = |until: bool| {
        let start = Instant::now();
        while copies() != until {
            assert!(start.elapsed() < coxswain_core::test_limit(Duration::from_secs(10)), "copies there: {}", !until);
            std::thread::sleep(Duration::from_millis(1));
        }
    };
    for esc in [true, false] {
        let host: Host<Demo> = Host::open(Files::path(&p), "mixed", Offer::terminal("en-GB", 100, 30), Instant::now()).unwrap();
        let (go, gate) = std::sync::mpsc::channel();
        let asked = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let mut v = Viewer::new(Box::new(Worker::new(Box::new(Slow { host, gate, slow_hits: false, slow_bytes: true, slow_tiles: false, asked: asked.clone() }))), "a.txt".into(), Some("Rocket".into()));
        settle(&mut v);
        go.send(()).unwrap();
        v.send(Event::Press("splice", None));
        let start = Instant::now();
        while !v.control.staging() {
            assert!(start.elapsed() < coxswain_core::test_limit(Duration::from_secs(10)), "never staged");
            std::thread::sleep(Duration::from_millis(1));
            v.poll();
        }
        // The 4 MiB before the change are copied before the session is asked for a byte: until
        // then a close stops the copy and its folder goes at once (#1595). Wait for the session.
        while !asked.load(std::sync::atomic::Ordering::Relaxed) {
            assert!(start.elapsed() < coxswain_core::test_limit(Duration::from_secs(10)), "the session was never asked");
            std::thread::sleep(Duration::from_millis(1));
        }
        wait(true);
        assert!(v.modal() && v.busy());
        assert!(screen(&mut v, 100, 30).contains("Esc: stop"));
        if esc {
            v.key(key(KeyCode::Esc), None);
            assert!(!v.modal(), "left while the session still does not answer");
            go.send(()).unwrap();
            settle(&mut v);
            assert!(!v.modal() && v.proposal.is_none());
            assert!(!copies(), "gone once the session has answered");
        } else {
            // The session still does not answer: closing does not wait for it.
            drop(v);
            assert!(copies());
            go.send(()).unwrap();
            wait(false);
        }
    }
    assert!(std::fs::read(&p).unwrap() == vec![b'z'; 8 << 20]);
    let _ = std::fs::remove_dir_all(d);
}

/// What this thread has read and written so far, in bytes (Linux counts them per thread).
#[cfg(target_os = "linux")]
fn thread_bytes() -> Option<u64> {
    let io = std::fs::read_to_string("/proc/thread-self/io").ok()?;
    Some(io.lines().filter_map(|l| l.strip_prefix("rchar: ").or_else(|| l.strip_prefix("wchar: "))).filter_map(|n| n.parse::<u64>().ok()).sum())
}

/// The copies of a proposal (file 0's bytes around the change, the new bytes) are made on the
/// session's thread, and Save's (file 0 for Undo, the new file) on one of its own, never on the one
/// that draws (#1472, #1427, #1524): that one reads and writes next to nothing while 8 MiB are
/// copied and 4 MiB fetched, and while 20 MiB are written.
#[cfg(target_os = "linux")]
#[test]
fn a_proposal_and_its_save_copy_nothing_on_the_drawing_thread() {
    let d = scratch("propose-thread");
    let p = d.join("big.txt");
    std::fs::write(&p, vec![b'a'; 8 << 20]).unwrap();
    coxswain_core::preview::propose::keep_in(std::env::temp_dir().join(format!("coxswain-blocks-proposed-{}", std::process::id())));
    let host: Host<Demo> = Host::open(Files::path(&p), "mixed", Offer::terminal("en-GB", 100, 30), Instant::now()).unwrap();
    let mut v = Viewer::new(Box::new(Worker::new(Box::new(host))), "big.txt".into(), None);
    settle(&mut v);
    // Where the system does not count them, only that it is staged is looked at.
    let before = thread_bytes();
    v.send(Event::Press("splice", None));
    settle(&mut v);
    if let (Some(before), Some(after)) = (before, thread_bytes()) {
        assert!(after - before < 1 << 20, "{} bytes", after - before);
    }
    let s = v.control.proposal().expect("the difference is shown");
    let new = std::fs::read(&s.new).unwrap();
    assert!(new.len() == 12 << 20 && new[4 << 20] == b'b' && new[8 << 20] == b'a');
    let before = thread_bytes();
    assert_eq!(v.key(key(KeyCode::F(2)), None), Outcome::Save);
    assert!(wait_saved(&mut v).is_some());
    if let (Some(before), Some(after)) = (before, thread_bytes()) {
        assert!(after - before < 1 << 20, "{} bytes", after - before);
    }
    assert!(std::fs::read(&p).unwrap() == new);
    let _ = std::fs::remove_dir_all(d);
}

/// The app with the demo's preview of `p` open, its change shown and F2 pressed. The save's own
/// end is held back: what came of it, and where the test says it has ended.
#[allow(clippy::type_complexity)]
fn app_saving(p: &std::path::Path) -> (crate::App, Arc<AtomicBool>, mpsc::Sender<Result<propose::Saved, String>>, Result<propose::Saved, String>) {
    propose::keep_in(std::env::temp_dir().join(format!("coxswain-blocks-proposed-{}", std::process::id())));
    let cfg = coxswain_core::config::Config { check_updates: false, ..Default::default() };
    let dir = p.parent().unwrap().to_path_buf();
    let mut app = crate::App::with_index(cfg.clone(), dir.clone(), dir, crate::test_index(&cfg)).unwrap();
    let host: Host<Demo> = Host::open(Files::path(p), "mixed", Offer::terminal("en-GB", 100, 30), Instant::now()).unwrap();
    app.open_blocks(Box::new(host), "a.txt".into(), None);
    let v = shown(&mut app);
    settle(v);
    v.send(Event::Press("edit", None));
    settle(v);
    app.key_typed(key(KeyCode::F(2)));
    let r = ended(app.saving.as_ref().expect("a save at work"));
    let (tx, rx) = mpsc::channel();
    let stop = Arc::new(AtomicBool::new(false));
    app.saving = Some(Saving::fake(stop.clone(), rx));
    (app, stop, tx, r)
}

fn shown(app: &mut crate::App) -> &mut Viewer {
    let Some(crate::Dialog::Preview(v)) = &mut app.dialog else { panic!("no preview: {:?}", app.status) };
    v
}

/// The app goes on turning and drawing while a change is saved. The keys typed meanwhile wait, also
/// a second Save and Quit, and reach the preview in order once the save has ended; a box a job opens
/// in the meantime does not take its place, nor get them.
#[test]
fn keys_typed_during_a_save_wait_for_it_and_go_to_the_preview() {
    let d = scratch("save-keys");
    let p = d.join("a.txt");
    std::fs::write(&p, "hello\n").unwrap();
    let (mut app, stop, tx, r) = app_saving(&p);
    let mut state = app.index.state();
    screen(shown(&mut app), 100, 30);
    let focus = shown(&mut app).focus;
    for k in [KeyCode::Tab, KeyCode::F(2), KeyCode::Tab, KeyCode::F(10)] {
        app.key_typed(key(k));
    }
    // A job whose thread died: its box waits.
    let (gone, rx) = mpsc::channel();
    drop(gone);
    app.job = Some(crate::Job { op: None, src: vec![], dst: d.clone(), password: None, select: None, line: "busy".into(), rx, stop: None, bytes: Arc::default(), way: None });
    for _ in 0..5 {
        app.tick(&mut state);
        assert!(screen(shown(&mut app), 100, 30).contains("Working on a.txt… · Esc stops"));
    }
    assert!(app.job.is_none() && app.held.len() == 4 && !stop.load(Ordering::Relaxed));
    assert!(shown(&mut app).focus == focus && app.undo.next().is_none());
    tx.send(r).unwrap();
    app.tick(&mut state);
    assert!(app.saving.is_none() && app.undo.next().is_some());
    let one = shown(&mut app).focus;
    assert_ne!(one, focus, "the first Tab");
    app.tick(&mut state);
    app.tick(&mut state);
    assert_ne!(shown(&mut app).focus, one, "the second, F2 before it");
    app.tick(&mut state);
    assert!(app.held.is_empty() && !app.quit, "Quit closed the preview alone");
    assert!(matches!(app.dialog, Some(crate::Dialog::Message { .. })), "now the job's box");
    assert_eq!(app.undo.pop().unwrap().undo(|_| {}).done, 1);
    assert_eq!(std::fs::read(&p).unwrap(), b"hello\n");
    let _ = std::fs::remove_dir_all(d);
}

/// Keys typed during a save do not answer a question that came after them: a second change is saved
/// only by a press made while it is shown.
#[test]
fn a_key_typed_during_a_save_confirms_no_later_change() {
    let d = scratch("save-next");
    let p = d.join("a.txt");
    std::fs::write(&p, "hello\n").unwrap();
    let (mut app, _, tx, r) = app_saving(&p);
    let mut state = app.index.state();
    for k in [KeyCode::Tab, KeyCode::F(2), KeyCode::F(2)] {
        app.key_typed(key(k));
    }
    tx.send(r).unwrap();
    app.tick(&mut state);
    assert_eq!(app.held.len(), 2);
    // What a held key may do: the preview proposes another change.
    shown(&mut app).send(Event::Press("line", None));
    // The session answers on a thread of its own: the question is waited for with the app's
    // turns held back, so both held keys are still there when it shows (a turn spends one held
    // key while nothing is asked); the limit only guards against a hang.
    let limit = Instant::now() + coxswain_core::test_limit(Duration::from_secs(10));
    while !shown(&mut app).asking() {
        assert!(Instant::now() < limit, "the change was never asked");
        std::thread::sleep(Duration::from_millis(1));
        shown(&mut app).poll();
    }
    assert_eq!(app.held.len(), 2, "the held keys wait for the question");
    app.tick(&mut state);
    assert!(app.held.is_empty() && app.saving.is_none() && shown(&mut app).modal(), "still asked");
    assert!(!d.join("line.txt").exists());
    // Nor a button's own question: held keys are not typed into its answer.
    let (mut app, _, tx, r) = app_saving(&p);
    for k in [KeyCode::Tab, KeyCode::Char('9'), KeyCode::Char('9')] {
        app.key_typed(key(k));
    }
    tx.send(r).unwrap();
    app.tick(&mut state);
    let v = shown(&mut app);
    v.focus = Some(102);
    v.key(key(KeyCode::Right), None);
    v.key(key(KeyCode::Enter), None);
    assert!(screen(v, 100, 30).contains("Move: e2"));
    app.tick(&mut state);
    app.tick(&mut state);
    let s = screen(shown(&mut app), 100, 30);
    assert!(app.held.is_empty() && s.contains("Move: e2") && !s.contains("Move: e29"), "{s}");
    let _ = std::fs::remove_dir_all(d);
}

/// Esc stops the save, and the second one waits and closes the preview. Quit waits for the save:
/// the first closes the preview then, the second the app, and only a third leaves at once.
#[test]
fn esc_stops_a_save_and_only_the_third_quit_leaves_it() {
    let d = scratch("save-esc");
    let p = d.join("a.txt");
    std::fs::write(&p, "hello\n").unwrap();
    let (mut app, stop, tx, _) = app_saving(&p);
    let mut state = app.index.state();
    app.key_typed(key(KeyCode::Esc));
    assert!(stop.load(Ordering::Relaxed) && app.saving.is_some() && app.held.is_empty());
    assert!(screen(shown(&mut app), 100, 30).contains(&t!("searchable.stopping")));
    app.key_typed(key(KeyCode::Esc));
    app.tick(&mut state);
    assert!(app.saving.is_some() && app.held.len() == 1);
    tx.send(Err(t!("propose.discarded"))).unwrap();
    app.tick(&mut state);
    assert!(app.saving.is_none() && app.dialog.is_none() && app.undo.next().is_none());

    for quits in [2, 3] {
        std::fs::write(&p, "hello\n").unwrap();
        let (mut app, stop, tx, r) = app_saving(&p);
        for _ in 0..quits {
            assert!(!app.quit && app.saving.is_some());
            app.key_typed(key(KeyCode::F(10)));
        }
        assert_eq!((app.quit, app.saving.is_none(), stop.load(Ordering::Relaxed)), (quits == 3, quits == 3, quits == 3), "the third stops it");
        if quits == 2 {
            assert!(screen(shown(&mut app), 200, 30).contains(&t!("status.quit_save", "key" => "F10")));
            tx.send(r).unwrap();
            app.tick(&mut state);
            assert!(app.dialog.is_none() && !app.quit);
            app.tick(&mut state);
            assert!(app.quit);
        }
    }
    let _ = std::fs::remove_dir_all(d);
}

/// The games preview end to end in the terminal app (#1350 with G's #1378): Save as new PGN and
/// Save as annotated PGN propose a new file, the difference is shown, F2 writes it beside the
/// games file, Esc writes nothing; through the session's thread, as the app runs it.
#[cfg(feature = "games")]
#[test]
fn a_games_line_and_its_review_are_saved_as_new_files() {
    use coxswain_core::preview::Session;
    use coxswain_core::chess::review::{Ply, Review};
    let d = scratch("games-save");
    let p = d.join("one.pgn");
    std::fs::write(&p, "[White \"A\"]\n[Black \"B\"]\n[Result \"*\"]\n\n1. e4 e5 2. Nf3 *\n").unwrap();
    coxswain_core::preview::propose::keep_in(std::env::temp_dir().join(format!("coxswain-blocks-proposed-{}", std::process::id())));
    let kind = coxswain_core::viewers::detect_any(&p);
    let mut host: Host<Session> = Host::open(Files::path(&p), kind, Offer::terminal("en-GB", 120, 40), Instant::now()).unwrap();
    // A file of one game opens on its board once it is read.
    let limit = Instant::now() + coxswain_core::test_limit(Duration::from_secs(10));
    while host.view(|a| a.head.busy || !a.blocks.iter().any(|b| matches!(b.block, pv::Block::Grid { .. }))).unwrap_or(true) {
        assert!(Instant::now() < limit, "the game never showed");
        host.event(Event::Tick, Instant::now()).unwrap();
        std::thread::sleep(Duration::from_millis(2));
    }
    // Two moves on, then a review of the first, as the reviewer hands it in.
    host.event(Event::Step(2, coxswain_core::preview::Step::By(2)), Instant::now()).unwrap();
    let Some(Session::Games(g)) = host.session_mut() else { panic!("a games session") };
    let node = g.review_game().unwrap().main_line()[0];
    g.set_review(Some(Review { engine: "Fish".into(), plies: vec![Ply { node, cp: 30, eval: "+0.30".into(), mark: Some(6), best: vec![] }], total: 3, done: true, ..Default::default() }));
    let mut v = Viewer::new(Box::new(Worker::new(Box::new(host))), "one.pgn".into(), None);
    settle(&mut v);
    screen(&mut v, 120, 40);
    // Save as new PGN (s): the new file shown, Esc writes nothing.
    v.press("save");
    settle(&mut v);
    assert!(v.modal(), "the new file is shown");
    assert_eq!(v.key(key(KeyCode::Esc), None), Outcome::Stay);
    settle(&mut v);
    assert!(!d.join("one line.pgn").exists());
    // Again, and F2: written beside the games file, the games file as it was.
    v.press("save");
    settle(&mut v);
    assert_eq!(v.key(key(KeyCode::F(2)), None), Outcome::Save);
    wait_saved(&mut v).unwrap();
    settle(&mut v);
    let line = std::fs::read_to_string(d.join("one line.pgn")).unwrap();
    assert!(line.contains("1. e4 e5") && !line.contains("Nf3"), "{line}");
    // Saved again: a free name, never over the first.
    v.press("save");
    settle(&mut v);
    v.key(key(KeyCode::F(2)), None);
    wait_saved(&mut v).unwrap();
    settle(&mut v);
    assert!(d.join("one line (2).pgn").exists());
    // Save as annotated PGN (w): the game with the review's evaluation.
    v.press("annotated");
    settle(&mut v);
    assert_eq!(v.key(key(KeyCode::F(2)), None), Outcome::Save);
    wait_saved(&mut v).unwrap();
    settle(&mut v);
    let annotated = std::fs::read_to_string(d.join("one annotated.pgn")).unwrap();
    assert!(annotated.contains("[%eval 0.3") && annotated.contains("Fish"), "{annotated}");
    assert_eq!(std::fs::read_to_string(&p).unwrap(), "[White \"A\"]\n[Black \"B\"]\n[Result \"*\"]\n\n1. e4 e5 2. Nf3 *\n");
    let _ = std::fs::remove_dir_all(d);
}

/// A game read out of a zip: its line goes where the user says, beside the archive here.
#[cfg(feature = "games")]
#[test]
fn a_line_of_a_game_in_an_archive_asks_where_it_goes() {
    let _peeking = crate::tests::peeking();
    use coxswain_core::preview::Session;
    let d = scratch("games-zip");
    let p = d.join("one.pgn");
    std::fs::write(&p, "[White \"A\"]\n[Black \"B\"]\n\n1. e4 e5 *\n").unwrap();
    let zip = d.join("games.zip");
    coxswain_core::archive::create(&zip, std::slice::from_ref(&p)).unwrap();
    std::fs::remove_file(&p).unwrap();
    coxswain_core::preview::propose::keep_in(std::env::temp_dir().join(format!("coxswain-blocks-proposed-{}", std::process::id())));
    let copy = coxswain_core::archive::peek(&zip.join("one.pgn")).unwrap();
    let kind = coxswain_core::viewers::detect_any(&copy);
    let host: Host<Session> = Host::open(Files::path(&copy), kind, Offer::terminal("en-GB", 120, 40), Instant::now()).unwrap();
    let mut v = Viewer::new(Box::new(Worker::new(Box::new(host))), "one.pgn".into(), None);
    let limit = Instant::now() + coxswain_core::test_limit(Duration::from_secs(10));
    loop {
        settle(&mut v);
        screen(&mut v, 120, 40);
        if v.view.shown().any(|b| matches!(b.block, pv::view::Block::Grid { .. })) && !v.view.busy {
            break;
        }
        assert!(Instant::now() < limit, "the game never showed");
        std::thread::sleep(Duration::from_millis(2));
    }
    v.send(Event::Step(2, coxswain_core::preview::Step::By(1)));
    settle(&mut v);
    v.press("save");
    settle(&mut v);
    assert_eq!(v.key(key(KeyCode::F(2)), None), Outcome::Stay);
    assert!(screen(&mut v, 130, 30).contains("Save where?"));
    assert_eq!(v.key(ch('b'), None), Outcome::Save);
    wait_saved(&mut v).unwrap();
    settle(&mut v);
    assert!(std::fs::read_to_string(d.join("one line.pgn")).unwrap().contains("e4"));
    let _ = std::fs::remove_dir_all(d);
}

/// A picture is read and decoded on a thread of its own: a draw while it decodes returns with
/// the view busy, and a later draw shows it (#1466).
#[test]
fn a_picture_is_decoded_off_the_draw() {
    let d = scratch("picture-thread");
    let p = d.join("red.png");
    image::RgbaImage::from_pixel(8, 8, image::Rgba([255, 0, 0, 255])).save(&p).unwrap();
    let mut v = viewer("picture", Files::path(&p));
    let gate = decoder::GATE.lock().unwrap_or_else(|e| e.into_inner());
    let s = screen(&mut v, 20, 10);
    assert!(!s.contains('▀') && v.busy(), "drawn without the picture, still decoding: {s}");
    v.poll();
    assert!(v.busy(), "still decoding after a turn of the loop");
    drop(gate);
    settle(&mut v);
    assert!(screen(&mut v, 20, 10).contains('▀'));
    std::fs::remove_dir_all(&d).unwrap();
}

/// #1559: Esc behind a session already 8 calls behind is not sent, and the status line says so;
/// once the session has caught up, Esc goes back again.
#[test]
fn esc_on_a_session_far_behind_says_why_it_was_not_sent() {
    let host: Host<Demo> = Host::open(Files::default(), "back", Offer::terminal("en-GB", 100, 30), Instant::now()).unwrap();
    let (go, gate) = std::sync::mpsc::channel();
    let mut v = Viewer::new(Box::new(Worker::new(Box::new(Slow { host, gate, slow_hits: false, slow_bytes: false, slow_tiles: false, asked: Default::default() }))), "rocket.demo".into(), None);
    settle(&mut v);
    screen(&mut v, 100, 30);
    settle(&mut v);
    // Eight presses of Save, none answered: the most the session may have out.
    for _ in 0..8 {
        v.key(ch('s'), None);
    }
    assert_eq!(v.said(), None, "all eight were sent");
    assert_eq!(v.key(key(KeyCode::Esc), None), Outcome::Stay);
    assert!(v.said().is_some_and(|s| s.contains("still busy")), "{:?}", v.said());
    for _ in 0..8 {
        go.send(()).unwrap();
    }
    settle(&mut v);
    v.key(key(KeyCode::Esc), None);
    assert!(v.busy() && v.said().is_none(), "sent this time: its call is out, nothing said");
    go.send(()).unwrap();
    settle(&mut v);
}

/// #1559: a file picked (or the picker left) and a change decided go to the session however far
/// behind it is: the viewer has acted on them already, so none is refused or said to press again.
#[test]
fn a_pick_and_a_decision_reach_a_session_far_behind() {
    let host: Host<Demo> = Host::open(Files::default(), "back", Offer::terminal("en-GB", 100, 30), Instant::now()).unwrap();
    let (go, gate) = std::sync::mpsc::channel();
    let mut w = Worker::new(Box::new(Slow { host, gate, slow_hits: false, slow_bytes: false, slow_tiles: false, asked: Default::default() }));
    let limit = coxswain_core::test_limit(Duration::from_secs(10));
    let start = Instant::now();
    while w.waiting() {
        assert!(start.elapsed() < limit, "the first view never came");
        let _ = Driver::view(&mut w);
        while Driver::late(&mut w).is_some() {}
        std::thread::sleep(Duration::from_millis(1));
    }
    for _ in 0..8 {
        assert!(Driver::event(&mut w, Event::Press("save", None), Instant::now()).is_ok());
    }
    assert!(Driver::event(&mut w, Event::Press("save", None), Instant::now()).is_err(), "a ninth key is refused, and said");
    assert!(Asked::decided(&mut w, false, Instant::now()).is_ok(), "a decision is not refused");
    assert!(Asked::picked(&mut w, None, Instant::now()).is_ok(), "nor a pick left");
    assert_eq!(Asked::owed(&w), 2);
    for _ in 0..8 {
        go.send(()).unwrap();
    }
    // Every call sent is answered: the eight presses, the decision and the pick, and it is known
    // which are the answers to those two.
    let mut answers = vec![];
    let start = Instant::now();
    while w.waiting() {
        assert!(start.elapsed() < limit, "the session's answers never came");
        if let Some((told, _)) = Driver::late(&mut w) {
            answers.push(told);
            assert_eq!(Asked::owed(&w), 10 - answers.len().max(8));
        } else {
            std::thread::sleep(Duration::from_millis(1));
        }
    }
    assert_eq!(answers, [[false; 8].as_slice(), &[true; 2]].concat());
}

/// N whose hits come after the frame is not lost: the cursor goes to the hit when they come.
#[test]
fn n_goes_to_a_hit_that_comes_late() {
    let host: Host<Demo> = Host::open(Files::default(), "text", Offer::terminal("en-GB", 80, 12), Instant::now()).unwrap();
    let (go, gate) = std::sync::mpsc::channel();
    let mut v = Viewer::new(Box::new(Worker::new(Box::new(Slow { host, gate, slow_hits: true, slow_bytes: false, slow_tiles: false, asked: Default::default() }))), "rocket.demo".into(), None);
    settle(&mut v);
    screen(&mut v, 80, 12);
    settle(&mut v);
    screen(&mut v, 80, 12);
    v.key(ch('n'), None);
    assert!(v.busy(), "the hits are still on their way");
    assert_eq!(v.states[&1].cursor, 0);
    go.send(()).unwrap();
    settle(&mut v);
    assert_eq!(v.states[&1].cursor, 5, "gone to when they came");
}

/// N whose hits come in at the drain that ends a poll, after it looked for them (#1719): the
/// view stays busy until the cursor has gone there, so the app polls again.
#[test]
fn n_whose_hits_come_at_the_end_of_a_poll_is_not_lost() {
    let host: Host<Demo> = Host::open(Files::default(), "text", Offer::terminal("en-GB", 80, 12), Instant::now()).unwrap();
    let (go, gate) = std::sync::mpsc::channel();
    let mut v = Viewer::new(Box::new(Worker::new(Box::new(Slow { host, gate, slow_hits: true, slow_bytes: false, slow_tiles: false, asked: Default::default() }))), "rocket.demo".into(), None);
    settle(&mut v);
    screen(&mut v, 80, 12);
    settle(&mut v);
    screen(&mut v, 80, 12);
    v.key(ch('n'), None);
    assert!(v.busy(), "the hits are still on their way");
    go.send(()).unwrap();
    // The hits come in at the drain that ends a poll, as on a slow machine.
    let limit = coxswain_core::test_limit(Duration::from_secs(10));
    let start = Instant::now();
    while v.driver.waiting() {
        assert!(start.elapsed() < limit, "the hits never came");
        std::thread::sleep(Duration::from_millis(1));
        v.driver.idle(Instant::now());
    }
    assert_eq!(v.states[&1].cursor, 0, "not gone yet");
    // The app polls only while the view is busy.
    let start = Instant::now();
    while v.busy() {
        assert!(start.elapsed() < limit, "busy for ever");
        v.poll();
    }
    assert_eq!(v.states[&1].cursor, 5, "gone to when they came");
}

/// A search whose hits come after the frame still goes to the first one (#2017).
#[test]
fn a_search_goes_to_a_first_hit_that_comes_late() {
    let host: Host<Demo> = Host::open(Files::default(), "text", Offer::terminal("en-GB", 80, 12), Instant::now()).unwrap();
    let (go, gate) = std::sync::mpsc::channel();
    let mut v = Viewer::new(Box::new(Worker::new(Box::new(Slow { host, gate, slow_hits: true, slow_bytes: false, slow_tiles: false, asked: Default::default() }))), "rocket.demo".into(), None);
    settle(&mut v);
    screen(&mut v, 80, 12);
    settle(&mut v);
    screen(&mut v, 80, 12);
    for k in [ch('/'), ch('b'), key(KeyCode::Enter)] {
        v.key(k, None);
    }
    assert!(v.busy(), "the query is still on its way");
    // The word for the query, then for its hits.
    go.send(()).unwrap();
    go.send(()).unwrap();
    settle(&mut v);
    assert_eq!(v.states[&1].cursor, 5, "gone to when they came");
}

/// Enter on a tree's node whose answer comes after the frame still opens it, once the session
/// says it does nothing with it.
#[test]
fn enter_on_a_tree_node_answered_late_opens_it() {
    let host: Host<Demo> = Host::open(Files::default(), "tree", Offer::terminal("en-GB", 60, 12), Instant::now()).unwrap();
    let (go, gate) = std::sync::mpsc::channel();
    let mut v = Viewer::new(Box::new(Worker::new(Box::new(Slow { host, gate, slow_hits: false, slow_bytes: false, slow_tiles: false, asked: Default::default() }))), "rocket.demo".into(), None);
    settle(&mut v);
    screen(&mut v, 60, 12);
    settle(&mut v);
    assert!(screen(&mut v, 60, 12).contains("▸ node 0"));
    v.key(key(KeyCode::Enter), None);
    assert!(v.busy() && screen(&mut v, 60, 12).contains("▸ node 0"), "not open yet");
    go.send(()).unwrap();
    settle(&mut v);
    screen(&mut v, 60, 12);
    settle(&mut v);
    assert!(screen(&mut v, 60, 12).contains("▾ node 0"), "opened when the answer came");
}

/// A second file a built-in preview asks for is the one under the other panel's cursor, taken at
/// once (a BOM's compare, as the views had it); a plugin is always asked (#1445).
#[test]
fn a_built_in_preview_takes_the_other_panels_file_at_once_and_a_plugin_asks() {
    let other = scratch("pick-other").join("older.cdx.json");
    std::fs::write(&other, "{}").unwrap();
    let mut v = viewer_by("mixed", Files::default(), None);
    v.pick_from(other.clone());
    v.answered(Ok(Next::PickFile("older".into())));
    assert!(v.typing.is_none());
    assert_eq!(events(), vec!["Picked(Some(0))"]);
    let mut v = viewer("mixed", Files::default());
    v.pick_from(other.clone());
    v.answered(Ok(Next::PickFile("older".into())));
    assert!(matches!(&v.typing, Some(Typing::File { value, .. }) if *value == other.display().to_string()));
    // Asked again (its button pressed twice): the line stays, and what it has can be handed over.
    v.answered(Ok(Next::PickFile("older".into())));
    assert!(matches!(&v.typing, Some(Typing::File { .. })) && v.control.picking());
    assert!(events().is_empty());
}

/// Why a file was refused stands alone on the line, its path and its reason both in sight at 80
/// columns; the next key brings the line back, with what was typed.
#[test]
fn a_refused_file_says_why_and_the_next_key_brings_the_line_back() {
    let mut v = viewer("mixed", Files::default());
    v.answered(Ok(Next::PickFile("older".into())));
    let typed = format!("/nowhere/{}/last.json", "a/long/way/down/".repeat(6));
    for c in typed.chars() {
        v.key(ch(c), None);
    }
    assert!(screen(&mut v, 80, 30).contains("last.json▏"));
    v.key(key(KeyCode::Enter), None);
    let s = screen(&mut v, 80, 30);
    let why = coxswain_core::t!("preview.no_file", "path" => typed);
    assert!(v.said().as_deref() == Some(why.as_str()) && s.contains(&why[..20]) && s.contains("last.json") && !s.contains('▏'), "{s}");
    v.key(ch('x'), None);
    assert!(v.said().is_none() && screen(&mut v, 80, 30).contains("last.jsonx▏"));
}

/// A plugin's words on the Save line are words: a cursor's character in them hides neither the
/// plugin's name nor anything else before it.
#[test]
fn a_summary_with_a_cursor_in_it_keeps_the_plugins_name() {
    let d = scratch("propose-cursor");
    let p = d.join("a.txt");
    std::fs::write(&p, "hello\n").unwrap();
    let mut v = viewer("mixed", Files::path(&p));
    v.send(Event::Press("edit", None));
    let ask = v.proposal_ask(&format!("{}▏", "x".repeat(100)));
    v.proposal.as_mut().unwrap().set_ask(ask, false);
    let s = screen(&mut v, 80, 30);
    assert!(s.contains("Rocket: xxx"), "{s}");
    // And a line not typed here, the session's own status.
    let mut view = (*v.view).clone();
    view.status = format!("Rocket says {}▏", "x".repeat(100));
    v.key(key(KeyCode::Esc), None);
    v.said = None;
    v.view = view.into();
    assert!(screen(&mut v, 80, 30).contains("Rocket says xxx"));
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn a_table_of_a_hundred_columns_keeps_them_readable_and_scrolls_to_the_last_by_arrows() {
    use coxswain_core::preview::Session;
    let d = scratch("wide-table");
    let p = d.join("wide.csv");
    let head: Vec<String> = (0..100).map(|c| format!("column_{c}")).collect();
    let row: Vec<String> = (0..100).map(|c| format!("value {c}")).collect();
    std::fs::write(&p, format!("{}\n{}\n{}\n", head.join(","), row.join(","), row.join(","))).unwrap();
    let mut host: Host<Session> = Host::open(Files::path(&p), "sheet", Offer::terminal("en-GB", 100, 30), Instant::now()).unwrap();
    let limit = Instant::now() + coxswain_core::test_limit(std::time::Duration::from_secs(10));
    while host.view(|a| a.head.busy).unwrap_or(false) {
        assert!(Instant::now() < limit, "never settled");
        let _ = host.event(Event::Tick, Instant::now());
        std::thread::yield_now();
    }
    let mut v = Viewer::new(Box::new(host), "wide.csv".into(), None);
    let limit = Instant::now() + coxswain_core::test_limit(std::time::Duration::from_secs(10));
    let mut s = screen(&mut v, 100, 20);
    while !s.contains("value 0") {
        assert!(Instant::now() < limit, "no rows:\n{s}");
        v.poll();
        s = screen(&mut v, 100, 20);
    }
    // Each column as wide as its name: whole, not cut to a few characters.
    assert!(s.contains("column_0") && s.contains("column_1") && !s.contains("column_99"), "{s}");
    while !v.focused().is_some_and(|p| matches!(p.block, pv::view::Block::Table { .. })) {
        v.key(key(KeyCode::Tab), None);
    }
    let s = screen(&mut v, 100, 20);
    assert!(s.contains(&t!("preview.key.columns")), "the key line says what ← → do here:\n{s}");
    for _ in 0..120 {
        v.key(key(KeyCode::Right), None);
    }
    let s = screen(&mut v, 100, 20);
    assert!(s.contains("column_99") && s.contains("value 99") && !s.contains("column_98"), "the last column, at the left:\n{s}");
    v.key(key(KeyCode::Left), None);
    let s = screen(&mut v, 100, 20);
    assert!(s.contains("column_98") && s.contains("column_99"), "one back:\n{s}");
    std::fs::remove_dir_all(&d).ok();
}

/// #2092: a tab in a mail's text goes to the next stop of four columns, over its parts; it is no `?`.
#[test]
fn a_tab_in_a_text_goes_to_the_next_stop() {
    use coxswain_core::preview::Session;
    let run = |t: &str| Run { text: t.into(), ..Run::default() };
    let line = untabbed(vec![run("\ta"), run("b\tc"), run("\t"), run("日本\t|")]);
    assert_eq!(line.iter().map(|r| r.text.as_str()).collect::<Vec<_>>(), ["    a", "b  c", "   ", "日本    |"]);
    // A family of three, joined, is drawn as its three emoji: six columns, then two to the stop.
    assert_eq!(untabbed(vec![run("\u{1f468}\u{200d}\u{1f469}\u{200d}\u{1f467}\t|")])[0].text, "\u{1f468}\u{200d}\u{1f469}\u{200d}\u{1f467}  |");

    let d = scratch("tabs");
    let p = d.join("note.eml");
    std::fs::write(&p, "From: a@example.com\nSubject: Fuel\n\nhello\n\ttabbed\n").unwrap();
    let host: Host<Session> = Host::open(Files::path(&p), coxswain_core::viewers::detect_any(&p), Offer::terminal("en-GB", 100, 30), Instant::now()).unwrap();
    let mut v = Viewer::new(Box::new(host), "note.eml".into(), None);
    let limit = Instant::now() + coxswain_core::test_limit(std::time::Duration::from_secs(10));
    let mut s = screen(&mut v, 80, 20);
    while !s.contains("tabbed") {
        assert!(Instant::now() < limit, "no lines:\n{s}");
        v.poll();
        s = screen(&mut v, 80, 20);
    }
    assert!(s.contains("     tabbed") && !s.contains("?tabbed"), "{s}");
    std::fs::remove_dir_all(&d).unwrap();
}

#[test]
fn a_long_line_is_scrolled_sideways_by_arrows_said_on_the_key_line_and_wrapped_by_w() {
    use coxswain_core::preview::Session;
    let d = scratch("long-line");
    let p = d.join("long.txt");
    let long: String = (0..40).map(|k| format!("word{k:02} ")).collect();
    std::fs::write(&p, format!("{long}END\nshort\n")).unwrap();
    let kind = coxswain_core::viewers::detect_any(&p);
    let mut host: Host<Session> = Host::open(Files::path(&p), kind, Offer::terminal("en-GB", 100, 30), Instant::now()).unwrap();
    let limit = Instant::now() + coxswain_core::test_limit(std::time::Duration::from_secs(10));
    while host.view(|a| a.head.busy).unwrap_or(false) {
        assert!(Instant::now() < limit, "never settled");
        let _ = host.event(Event::Tick, Instant::now());
        std::thread::yield_now();
    }
    let mut v = Viewer::new(Box::new(host), "long.txt".into(), None);
    let limit = Instant::now() + coxswain_core::test_limit(std::time::Duration::from_secs(10));
    let mut s = screen(&mut v, 80, 20);
    while !s.contains("word00") {
        assert!(Instant::now() < limit, "no lines:\n{s}");
        v.poll();
        s = screen(&mut v, 80, 20);
    }
    let limit = Instant::now() + coxswain_core::test_limit(std::time::Duration::from_secs(10));
    while !v.text_focused() {
        assert!(Instant::now() < limit, "no text to focus");
        v.key(key(KeyCode::Tab), None);
    }
    let s = screen(&mut v, 80, 20);
    assert!(!s.contains("END"), "cut at the edge:\n{s}");
    assert!(s.contains(&t!("preview.key.sideways")), "the key line says what ← → do here:\n{s}");
    for _ in 0..40 {
        v.key(key(KeyCode::Right), None);
    }
    let s = screen(&mut v, 80, 20);
    assert!(s.contains("END") && !s.contains("word00"), "scrolled to the line's end:\n{s}");
    v.key(ch('w'), None);
    let s = screen(&mut v, 80, 20);
    assert!(s.contains("word00") && s.contains("END") && s.contains("short"), "wrapped, from the line's start:\n{s}");
    assert!(!s.contains(&t!("preview.key.sideways")), "nothing to scroll sideways:\n{s}");
    std::fs::remove_dir_all(&d).ok();
}

#[test]
fn a_hex_view_narrower_than_its_rows_scrolls_sideways_to_the_characters() {
    use coxswain_core::preview::Session;
    let d = scratch("hex-sideways");
    let p = d.join("blob.bin");
    let mut bytes: Vec<u8> = (0u8..=255).collect();
    bytes[..16].copy_from_slice(b"\0ABCDEFGHIJKLMNO");
    std::fs::write(&p, &bytes).unwrap();
    let kind = coxswain_core::viewers::detect_any(&p);
    let mut host: Host<Session> = Host::open(Files::path(&p), kind, Offer::terminal("en-GB", 60, 30), Instant::now()).unwrap();
    let limit = Instant::now() + coxswain_core::test_limit(std::time::Duration::from_secs(10));
    while host.view(|a| a.head.busy).unwrap_or(false) {
        assert!(Instant::now() < limit, "never settled");
        let _ = host.event(Event::Tick, Instant::now());
        std::thread::yield_now();
    }
    let mut v = Viewer::new(Box::new(host), "blob.bin".into(), None);
    let limit = Instant::now() + coxswain_core::test_limit(std::time::Duration::from_secs(10));
    while !v.focused().is_some_and(|p| matches!(p.block, pv::view::Block::Bytes { .. })) {
        let s = screen(&mut v, 60, 20);
        assert!(Instant::now() < limit, "no hex view:\n{s}");
        v.poll();
        v.key(key(KeyCode::Tab), None);
    }
    let s = screen(&mut v, 60, 20);
    assert!(s.contains("00000000") && !s.contains(".ABCDEFGHIJKLMNO"), "cut at the edge:\n{s}");
    assert!(s.contains(&t!("preview.key.sideways")), "the key line says what ← → do here:\n{s}");
    for _ in 0..20 {
        v.key(key(KeyCode::Right), None);
    }
    let s = screen(&mut v, 60, 20);
    assert!(s.contains(".ABCDEFGHIJKLMNO") && !s.contains("00000000"), "scrolled to the characters:\n{s}");
    std::fs::remove_dir_all(&d).ok();
}

#[test]
fn wide_characters_and_combining_marks_scroll_sideways_by_columns_to_the_lines_end() {
    use coxswain_core::preview::Session;
    let d = scratch("wide-sideways");
    // 100 wide characters are 200 columns; 150 letters with a combining accent are 150.
    for (name, text) in [("wide.txt", format!("{}END\n", "東".repeat(100))), ("marks.txt", format!("{}TAIL\n", "e\u{301}".repeat(150)))] {
        let p = d.join(name);
        std::fs::write(&p, &text).unwrap();
        let kind = coxswain_core::viewers::detect_any(&p);
        let mut host: Host<Session> = Host::open(Files::path(&p), kind, Offer::terminal("en-GB", 100, 30), Instant::now()).unwrap();
        let limit = Instant::now() + coxswain_core::test_limit(std::time::Duration::from_secs(10));
        while host.view(|a| a.head.busy).unwrap_or(false) {
            assert!(Instant::now() < limit, "never settled");
            let _ = host.event(Event::Tick, Instant::now());
            std::thread::yield_now();
        }
        let mut v = Viewer::new(Box::new(host), name.into(), None);
        let limit = Instant::now() + coxswain_core::test_limit(std::time::Duration::from_secs(10));
        let mut s = screen(&mut v, 80, 20);
        while !v.text_focused() || !s.contains(&t!("preview.key.sideways")) {
            assert!(Instant::now() < limit, "no text, or not cut:\n{s}");
            v.poll();
            v.key(key(KeyCode::Tab), None);
            s = screen(&mut v, 80, 20);
        }
        for _ in 0..60 {
            v.key(key(KeyCode::Right), None);
        }
        let s = screen(&mut v, 80, 20);
        let end = if name == "wide.txt" { "END" } else { "TAIL" };
        let row = s.lines().find(|l| l.contains(end)).unwrap_or_else(|| panic!("{name}: the end in view, not a blank line:\n{s}"));
        // The test screen shows a wide character's second cell as a space, and no combining marks.
        assert!(row.replace(' ', "").contains(if name == "wide.txt" { "東東東" } else { "eeee" }), "{name}: the line up to its end:\n{s}");
        assert!(row.trim_end_matches(['│', '║', ' ']).ends_with(end), "{name}: the end at the right edge:\n{s}");
    }
    std::fs::remove_dir_all(&d).ok();
}

/// Below a row of tabs, the focus starts on the text, so the arrows scroll at once; Shift+Tab
/// goes to the tabs, whose ← → still switch (#1572).
#[test]
fn the_focus_starts_below_a_row_of_tabs_and_the_tabs_still_switch() {
    let mut v = viewer("tabbed", Files::default());
    screen(&mut v, 60, 12);
    assert_eq!(v.order, vec![1, 2]);
    assert_eq!(v.focus, Some(2));
    v.key(key(KeyCode::Down), None);
    assert_eq!(v.states[&2].cursor, 1, "↓ moves in the text at once");
    v.key(Key::new(KeyCode::Tab, false, false, true), None);
    assert_eq!(v.focus, Some(1));
    v.key(key(KeyCode::Right), None);
    assert_eq!(v.states[&1].tab, Some(1));
    screen(&mut v, 60, 12);
    assert_eq!(v.order, vec![1, 3], "the Source tab shown");
    assert_eq!(v.focus, Some(1), "the focus stays on the tabs while they switch");
    v.key(key(KeyCode::Tab), None);
    assert_eq!(v.focus, Some(3));
}

/// In a narrow text that wraps, each line takes several rows: ↓ still keeps the cursor's line on
/// screen (#1572).
#[test]
fn the_cursor_stays_on_screen_in_wrapped_text() {
    let mut v = viewer("tabbed", Files::default());
    screen(&mut v, 18, 12);
    for _ in 0..8 {
        v.key(key(KeyCode::Down), None);
        screen(&mut v, 18, 12);
    }
    let s = screen(&mut v, 18, 12);
    assert_eq!(v.states[&2].cursor, 8);
    assert!(s.contains("burn_8()"), "{s}");
    // PgDn and End: the cursor's line on screen too.
    v.key(key(KeyCode::PageDown), None);
    let at = v.states[&2].cursor;
    assert!(at > 8);
    assert!(screen(&mut v, 18, 12).contains(&format!("burn_{at}()")));
    v.key(key(KeyCode::End), None);
    screen(&mut v, 18, 12);
    assert!(screen(&mut v, 18, 12).contains("burn_99()"));
}

/// A wrapped line taller than the block starts at the top, the cursor's line first (#1572);
/// ↓ goes through its rows before the next line (#2020).
#[test]
fn a_wrapped_line_taller_than_the_block_starts_at_the_top() {
    let mut v = viewer("tabbed", Files::default());
    screen(&mut v, 8, 7);
    let mut presses = 0;
    while v.states[&2].cursor < 3 {
        v.key(key(KeyCode::Down), None);
        screen(&mut v, 8, 7);
        presses += 1;
    }
    let s = screen(&mut v, 8, 7);
    assert!(presses > 3, "{presses}");
    assert_eq!(v.states[&2].top, 3, "{s}");
}

/// Wrapped text breaks at spaces, and a word only when it is wider than the row; wide letters
/// count as two columns and may end a row (#1572).
#[test]
fn wrapping_breaks_at_words() {
    let rows = |t: &str, w: usize| -> Vec<String> {
        let cells: Vec<(char, Style)> = t.chars().map(|c| (c, Style::default())).collect();
        by_columns(&cells, w).iter().map(|r| r.iter().map(|c| c.0).collect()).collect()
    };
    assert_eq!(rows("Lorem ipsum dolor", 8), ["Lorem ", "ipsum ", "dolor"]);
    assert_eq!(rows("Lorem ipsum", 5), ["Lorem ", "ipsum"], "the space past the row stays on it");
    assert_eq!(rows("abcdefghij kl", 4), ["abcd", "efgh", "ij ", "kl"], "a word wider than the row is cut");
    assert_eq!(rows("中文字符", 5), ["中文", "字符"]);
    assert_eq!(rows("ab 中文", 5), ["ab 中", "文"]);
    assert_eq!(rows("中文 abc", 5), ["中文 ", "abc"]);
    assert_eq!(rows("", 5), [""]);
    // A combining mark and a joined emoji stay whole; closing punctuation never starts a row.
    assert_eq!(rows("e\u{301}e\u{301}e\u{301}", 2), ["e\u{301}e\u{301}", "e\u{301}"]);
    assert_eq!(rows("中\u{301}文字", 3), ["中\u{301}", "文", "字"]);
    assert_eq!(rows("ab👨\u{200d}👩\u{200d}👧", 6), ["ab", "👨\u{200d}👩\u{200d}👧"]);
    assert_eq!(rows("中文字。", 6), ["中文", "字。"]);
    assert_eq!(rows("中文」字", 6), ["中文」", "字"]);
    // A word after nothing but spaces is cut where it is, not moved to a row of its own.
    assert_eq!(rows("    abcdefgh", 5), ["    a", "bcdef", "gh"]);
}

/// #1566: a pickable piece's square is magenta over its tint (a comment's colour still shows),
/// with a ▸ in its free corner, so the mark does not rest on colour alone.
#[cfg(feature = "games")]
#[test]
fn a_pickable_square_is_magenta_over_its_tint_with_a_shape() {
    use coxswain_core::mosaic::Pieces;
    let mut cells = cells_with(64, &[(36, "draughts:wM"), (44, "draughts:wM")]);
    cells[36].1 = Marks::PICKABLE;
    cells[44].1 = Marks::PICKABLE;
    cells[44].2 = Tint::Red;
    let (s, b) = board(&cells, (8, 8), false, (&FILES, &RANKS), &[], Pieces::Figurines, (40, 12));
    assert_eq!(s.matches('▸').count(), 2, "one ▸ a pickable square: {s}");
    let row = |r: usize| b.content.chunks(b.area.width as usize).nth(r).unwrap().to_vec();
    let (plain, tinted) = (row(4), row(5));
    let mark = |cells: &[ratatui::buffer::Cell]| cells.iter().find(|c| c.symbol() == "▸").map(|c| c.bg).unwrap();
    assert_ne!(mark(&plain), mark(&tinted), "the tint still shows under the magenta");
}

#[test]
fn a_chart_fills_its_area_and_a_photo_keeps_its_proportions() {
    let bar = image::RgbaImage::new(16, 400);
    let whole = Region { x: 0, y: 0, width: 16, height: 400, tip: String::new() };
    assert!(is_chart((16, 400), std::slice::from_ref(&whole)));
    assert_eq!(fit_pixels(&bar, 1, 64, true).dimensions(), (1, 64));
    assert_eq!(fit_pixels(&bar, 1, 64, false).dimensions(), (1, 25));
    let columns: Vec<Region> = (0..31).map(|i| Region { x: i * 6, y: 0, width: 6, height: 100, tip: String::new() }).collect();
    assert!(is_chart((186, 100), &columns));
    assert_eq!(fit_pixels(&image::RgbaImage::new(186, 100), 60, 20, true).dimensions(), (60, 20));
    // A photo, and a map whose parts are not columns.
    assert!(!is_chart((400, 300), &[]));
    assert!(!is_chart((400, 300), &[Region { x: 10, y: 10, width: 50, height: 50, tip: String::new() }]));
    assert!(!is_chart((800, 600), &[Region { x: 0, y: 0, width: 800, height: 600, tip: String::new() }]), "a photo with one part over all of it");
    assert!(!is_chart((186, 100), &columns[..1]), "one column is no graph");
}

#[test]
fn a_cell_cut_at_its_column_ends_in_an_ellipsis_at_a_word() {
    // The cell's columns as drawn; a wide character's second column reads as a space.
    let cut = |s: &str, w: u16| -> String {
        let mut buf = Buffer::empty(Rect::new(0, 0, w, 1));
        let cells: Vec<(char, Style)> = s.chars().map(|c| (c, Style::default())).collect();
        put_cell(&mut buf, 0, 0, &cells, w as usize, Style::default());
        (0..w).map(|x| buf[(x, 0)].symbol().to_string()).collect()
    };
    assert_eq!(cut("e4 e5 Nf3 Nc6 Bb5", 12), "e4 e5 Nf3…  ");
    assert_eq!(cut("Qxd7+ Kxd7", 12), "Qxd7+ Kxd7  ");
    assert_eq!(cut("abcdefghijklmnop", 12), "abcdefghijk…");
    assert_eq!(cut("a bcdefghijklmnop", 12), "a bcdefghij…");
    // No space before the `…`, however many there were.
    assert_eq!(cut("abcdefg  hijklmnop", 12), "abcdefg…    ");
    assert_eq!(cut("a  b", 3), "a… ");
    // One and two columns.
    assert_eq!(cut("abc", 1), "…");
    assert_eq!(cut("abc", 2), "a…");
    // Wide characters and emoji take two columns: one never straddles the `…`.
    assert_eq!(cut("漢字", 2), "… ");
    assert_eq!(cut("漢字", 3), "漢 …");
    assert_eq!(cut("🙂🙂🙂", 5), "🙂 🙂 …");
    assert_eq!(cut("🙂🙂🙂", 6), "🙂 🙂 🙂 ");
}

/// `/` on a rendered document marks what matches and goes to it, down a paragraph longer than
/// the screen too; N and the Source tab the same (#2017).
#[test]
fn a_markdown_file_is_searched_as_drawn_and_as_typed() {
    use coxswain_core::preview::Session;
    let d = scratch("md-search");
    let p = d.join("notes.md");
    let para: String = (0..150).map(|i| format!("line {i} of the notes\n")).collect();
    std::fs::write(&p, format!("# Rowing\n\n{para}selftest**zebra** marks this line: OARLOCK\n{para}\nthe SelftestZebra again\n")).unwrap();
    let host: Host<Session> = Host::open(Files::path(&p), "markdown", Offer::terminal("en-GB", 80, 24), Instant::now()).unwrap();
    let mut v = Viewer::new(Box::new(host), "notes.md".into(), None);
    let s = screen(&mut v, 80, 24);
    assert!(s.contains("Rowing") && !s.contains("OARLOCK"), "{s}");
    let search = |v: &mut Viewer| {
        v.key(ch('/'), None);
        for c in "selftestzebra".chars() {
            v.key(ch(c), None);
        }
        v.key(key(KeyCode::Enter), None);
        screen(v, 80, 24)
    };
    let s = search(&mut v);
    assert!(s.contains("OARLOCK"), "{s}");
    v.key(ch('n'), None);
    let s = screen(&mut v, 80, 24);
    assert!(s.contains("SelftestZebra again"), "{s}");
    // Leaving the text keeps the place, and so does coming back (#2020).
    for k in [KeyCode::Tab, KeyCode::Tab] {
        v.key(key(k), None);
        let s = screen(&mut v, 80, 24);
        assert!(s.contains("SelftestZebra again"), "{s}");
    }
    v.key(Key::new(KeyCode::Tab, false, false, true), None);
    v.key(Key::new(KeyCode::Tab, false, false, true), None);
    // To the tabs, to Source, to its text.
    v.key(key(KeyCode::Tab), None);
    v.key(key(KeyCode::Right), None);
    screen(&mut v, 80, 24);
    v.key(key(KeyCode::Tab), None);
    let s = screen(&mut v, 80, 24);
    assert!(s.contains("# Rowing") && !s.contains("OARLOCK"), "{s}");
    // As typed, the stars part the word: only the later one matches.
    let s = search(&mut v);
    assert!(s.contains("SelftestZebra again"), "{s}");
    std::fs::remove_dir_all(d).unwrap();
}

/// A paragraph taller than the block is scrolled a row at a time by the arrows, and left when its
/// end shows (#2020).
#[test]
fn a_paragraph_taller_than_the_screen_scrolls_row_by_row() {
    use coxswain_core::preview::Session;
    let d = scratch("md-tall");
    let p = d.join("tall.md");
    let para: String = (100..300).map(|i| format!("word{i} is here\n")).collect();
    std::fs::write(&p, format!("{para}\nafter it\n")).unwrap();
    let host: Host<Session> = Host::open(Files::path(&p), "markdown", Offer::terminal("en-GB", 80, 12), Instant::now()).unwrap();
    let mut v = Viewer::new(Box::new(host), "tall.md".into(), None);
    screen(&mut v, 80, 12);
    let press = |v: &mut Viewer, code| {
        v.key(key(code), None);
        screen(v, 80, 12)
    };
    let first = screen(&mut v, 80, 12);
    assert!(first.contains("word100 ") && !first.contains("word299 "), "{first}");
    // One row: the top row goes, the next comes.
    let s = press(&mut v, KeyCode::Down);
    assert!(!s.contains("word100 ") && s != first, "{s}");
    assert_eq!(press(&mut v, KeyCode::Up), first);
    // Every word comes by, and then the line after.
    let mut all = first.clone();
    for _ in 0..80 {
        all += &press(&mut v, KeyCode::Down);
    }
    let rows: String = all.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!((100..300).all(|i| rows.contains(&format!("word{i}"))) && all.contains("after it"), "{rows}");
    // Up into it from below shows its end.
    let mut s = String::new();
    for _ in 0..3 {
        s = press(&mut v, KeyCode::Up);
        if s.contains("word299") {
            break;
        }
    }
    assert!(s.contains("word299") && !s.contains("word100 "), "{s}");
    // Page Up goes up the paragraph, not past it.
    let s = press(&mut v, KeyCode::PageUp);
    assert!(s.contains("word2") && !s.contains("word100 ") && !s.contains("word299"), "{s}");
    std::fs::remove_dir_all(d).unwrap();
}

/// `/` in a PDF's text goes to the first hit, though the text is a page inside a pager (#2020).
#[test]
fn a_search_in_a_pdf_page_goes_to_the_hit() {
    use coxswain_core::preview::Session;
    let d = scratch("pdf-search");
    let p = d.join("a.pdf");
    let text: String = (0..60).map(|i| format!("BT /F1 8 Tf 72 {} Td (row {i}{}) Tj ET\n", 760 - i * 12, if i == 55 { " OARLOCK" } else { "" })).collect();
    let objs = [
        "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
        "<< /Type /Pages /Kids [4 0 R] /Count 1 >>".into(),
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".into(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 3 0 R >> >> /Contents 5 0 R >>".into(),
        format!("<< /Length {} >>\nstream\n{text}\nendstream", text.len()),
    ];
    let mut out = String::from("%PDF-1.7\n");
    let mut at = vec![];
    for (i, o) in objs.iter().enumerate() {
        at.push(out.len());
        out += &format!("{} 0 obj\n{o}\nendobj\n", i + 1);
    }
    let start = out.len();
    out += &format!("xref\n0 6\n0000000000 65535 f \n{}trailer\n<< /Size 6 /Root 1 0 R >>\nstartxref\n{start}\n%%EOF\n", at.iter().map(|a| format!("{a:010} 00000 n \n")).collect::<String>());
    std::fs::write(&p, out).unwrap();
    let host: Host<Session> = Host::open(Files::path(&p), "pdf", Offer::terminal("en-GB", 80, 16), Instant::now()).unwrap();
    let mut v = Viewer::new(Box::new(host), "a.pdf".into(), None);
    let mut s;
    screen(&mut v, 80, 16);
    // Past the buttons to the tabs, to Text, to its pager and the page's text.
    for k in [KeyCode::Tab, KeyCode::Tab, KeyCode::Right, KeyCode::Tab, KeyCode::Tab] {
        v.key(key(k), None);
        screen(&mut v, 80, 16);
    }
    s = screen(&mut v, 80, 16);
    assert!(s.contains("row 0") && !s.contains("OARLOCK"), "{s}");
    v.key(ch('/'), None);
    for c in "oarlock".chars() {
        v.key(ch(c), None);
    }
    v.key(key(KeyCode::Enter), None);
    s = screen(&mut v, 80, 16);
    assert!(s.contains("OARLOCK"), "{s}");
    std::fs::remove_dir_all(d).unwrap();
}

/// A game's move text with a line taller than its block: a search shows its hit there, leaving
/// keeps the place, and a move picked in it stays in sight (#2020).
#[cfg(feature = "games")]
#[test]
fn a_tall_line_of_moves_is_searched_and_picked_in_place() {
    use coxswain_core::preview::Session;
    let d = scratch("game-tall");
    let p = d.join("tall.pgn");
    let comment: String = (0..120).map(|i| format!("word{i} ")).collect();
    std::fs::write(&p, format!("[White \"Ann\"]\n[Black \"Bob\"]\n\n1. e4 {{{comment}}} e5 {{needle}} 2. Nf3 *\n")).unwrap();
    let host: Host<Session> = Host::open(Files::path(&p), "chess", Offer::terminal("en-GB", 80, 16), Instant::now()).unwrap();
    let mut v = Viewer::new(Box::new(host), "tall.pgn".into(), None);
    let limit = Instant::now() + coxswain_core::test_limit(std::time::Duration::from_secs(10));
    while !screen(&mut v, 80, 16).contains("to move") {
        assert!(Instant::now() < limit, "the board never came");
        v.send(Event::Tick);
    }
    // To the move text.
    for _ in 0..12 {
        if v.focused().is_some_and(|p| matches!(p.block, pv::view::Block::Text { .. })) {
            break;
        }
        v.key(key(KeyCode::Tab), None);
        screen(&mut v, 80, 16);
    }
    let id = v.focused().map(|p| p.id).expect("the move text");
    let first = screen(&mut v, 80, 16);
    assert!(first.contains("word0 ") && !first.contains("needle"), "{first}");
    v.key(ch('/'), None);
    for c in "needle".chars() {
        v.key(ch(c), None);
    }
    v.key(key(KeyCode::Enter), None);
    let s = screen(&mut v, 80, 16);
    assert!(s.contains("needle"), "the hit, far down the line: {s}");
    v.key(key(KeyCode::Tab), None);
    let s = screen(&mut v, 80, 16);
    assert!(s.contains("needle") && !s.contains("word0 "), "left, the place stays: {s}");
    v.key(Key::new(KeyCode::Tab, false, false, true), None);
    let s = screen(&mut v, 80, 16);
    assert!(s.contains("needle") && v.focused().is_some_and(|p| p.id == id), "{s}");
    // Up to the top of the line, then the last move chosen and picked: the text goes to it.
    v.key(key(KeyCode::Home), None);
    let s = screen(&mut v, 80, 16);
    assert!(s.contains("word0 "), "{s}");
    for k in [KeyCode::Enter, KeyCode::Left, KeyCode::Enter] {
        v.key(key(k), None);
        screen(&mut v, 80, 16);
    }
    let s = screen(&mut v, 80, 16);
    assert!(s.contains("Nf3") || s.contains("\u{2658}f3"), "the move picked stays in sight: {s}");
    assert!(!s.contains("word0 "), "{s}");
    std::fs::remove_dir_all(d).ok();
}

/// A search for a block that is not there is dropped once drawn: the view is not busy for ever.
#[test]
fn a_search_for_a_vanished_block_does_not_stay_busy() {
    let mut v = viewer("tabbed", Files::default());
    screen(&mut v, 80, 12);
    v.search_wanted = Some(999);
    screen(&mut v, 80, 12);
    assert!(!v.busy());
}
