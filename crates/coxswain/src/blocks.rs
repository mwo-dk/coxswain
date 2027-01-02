//! A preview drawn in blocks (`coxswain_core::preview`, `docs/plugins/interactive.md`), full
//! screen: one renderer for every block, whoever made the view (a built-in preview, bragd, a
//! plugin). Tab moves the focus between blocks; the arrows, Page Up and Down, Home and End move
//! in the one focused; Enter picks; a question the view asks is a small dialog. Only what is on
//! screen is fetched, with a margin, and kept until its block's revision changes. Pictures are
//! drawn in half blocks: two pixels a cell, the upper the cell's colour, the lower its background.
//!
//! What a session sends is not trusted: every index and range is checked against what is there,
//! counts are clamped, and nothing a session writes can stop the app.

use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom};
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

thread_local! {
    /// The tab last chosen in tabs with these labels, for this run: the next file's tabs open
    /// there (Tree or Sunburst sticks, as the views had it).
    static CHOSEN_TABS: std::cell::RefCell<HashMap<String, u32>> = std::cell::RefCell::new(HashMap::new());
}

/// What tabs with `labels` are known by in [`CHOSEN_TABS`].
fn tabs_key(view: &View, labels: &Range<u32>) -> String {
    view.texts(labels).join("\u{1}")
}

/// The tab shown: the one chosen in this view, else, in Coxswain's own previews (`remembered`),
/// the one last chosen in tabs like these when the view shows its first, else the view's.
fn tab_shown(chosen: Option<u32>, shown: u32, key: &str, remembered: bool) -> u32 {
    chosen.or_else(|| if remembered && shown == 0 { CHOSEN_TABS.with_borrow(|c| c.get(key).copied()) } else { None }).unwrap_or(shown)
}

use coxswain_core::config::{Action, Key, KeyCode, Theme};
use coxswain_core::preview::{
    self as pv, Arena, Block as B, Count, Error, Event, Files, Got, GridKeys, GridOn, Host, Marks, Next, PictureSource, Preview, Proposal, Role, Source, Step, Stop, Target, Tint, Want, Arrow,
};
use coxswain_core::preview::{place, propose, weblink};
use coxswain_core::preview_keys;
use coxswain_core::t;
use ratatui::Frame;
use ratatui::buffer::Buffer;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Clear, Paragraph, Wrap};

use crate::ui::{Cols, faint, fit, sty};

#[cfg(feature = "games")]
mod boards;
/// The games module left out of the build: every grid is the plain one.
#[cfg(not(feature = "games"))]
mod boards {
    pub(super) struct Boards;
    impl Boards {
        pub(super) fn plain() -> Boards {
            Boards
        }
        pub(super) fn new(_: &coxswain_core::config::Config, _: &coxswain_core::config::Theme) -> Boards {
            Boards
        }
        pub(super) fn draw(&mut self, _: &mut super::Buffer, _: &super::Pen, _: &super::GridView<'_>, _: (u32, u32), _: bool, _: super::Rect) -> bool {
            false
        }
        pub(super) fn finish(&mut self, _: &mut super::Buffer, _: super::Rect) {}
        pub(super) fn pictures_unshown(&mut self) -> bool {
            false
        }
    }
}

use pv::{Budget, LONGEST, LONGEST_LINK};
/// How deep containers may nest.
const DEEPEST: usize = 16;
/// The most bytes of a picture file read to decode it.
const PICTURE_BYTES: u64 = 64 * 1024 * 1024;
/// The largest picture decoded: 16,384 pixels a side, 64 megapixels.
const PICTURE_SIDE: u32 = 16_384;
const PICTURE_PIXELS: u64 = 64 * 1024 * 1024;
/// The most pixels a side of a picture put together from tiles: more than any terminal shows.
const CANVAS: u32 = 2048;
/// The most pixels a side of a picture kept once decoded.
const KEEP: u32 = 1024;
/// How long a draw waits for a picture it starts to decode: about a frame, so a small one is
/// drawn at once; a larger one comes with a later draw.
const DECODE_WAIT: Duration = Duration::from_millis(40);
/// The most tiles of one picture fetched at once.
const MOST_TILES: u32 = 64;
/// The most tree nodes one view opens.
const MOST_OPENS: usize = 5000;
/// The longest text that wraps whose move shown is followed, fetched whole: the desktop app's
/// `WRAP_MOST`.
const WRAP_MOST: u64 = 2000;
/// How long a tree's, table's or text's cursor rests before the session is told (`Event::Point`).
const POINT_PAUSE: Duration = Duration::from_millis(150);
/// How often a busy view is ticked.
const TICK: Duration = Duration::from_millis(250);

// ---------------------------------------------------------------- the view, owned

/// A run of text in one role.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Run {
    pub text: String,
    pub role: Role,
    pub link: Option<String>,
}

/// A line of runs.
pub type Styled = Vec<Run>;

#[derive(Clone, Debug, Default)]
pub struct Button {
    pub id: String,
    pub label: String,
    pub key: Option<Key>,
    pub enabled: bool,
    pub prompt: String,
    /// The line its prompt starts with: the value now.
    pub value: String,
    /// What it does, shown when it has the focus and in F1's list (#1358).
    pub tip: String,
}

#[derive(Clone, Debug, Default)]
struct Region {
    rect: (u32, u32, u32, u32),
    tip: String,
}

#[derive(Clone, Debug)]
struct Node {
    id: u64,
    label: Styled,
    cells: Vec<String>,
    children: u64,
}

/// A view copied out of the arena, so it outlives the call that wrote it. Ranges in the blocks
/// still index these vectors, and are checked whenever they are read.
#[derive(Clone, Debug, Default)]
pub struct View {
    blocks: Vec<pv::Placed>,
    texts: Vec<String>,
    pairs: Vec<(String, String)>,
    /// Fields' values' roles.
    roles: Vec<Role>,
    lines: Vec<Styled>,
    cells: Vec<(String, Marks, Tint)>,
    regions: Vec<Region>,
    buttons: Vec<Button>,
    arrows: Vec<Arrow>,
    children: Vec<u32>,
    shares: Vec<u8>,
    title: String,
    focus: Option<(u32, Target)>,
    busy: bool,
    ask: Option<(String, Vec<String>)>,
    status: String,
    /// Tree nodes to open and a tree's cursor, applied when `reveal` changes (#1358).
    opens: Vec<pv::Open>,
    reveal: u32,
    cursor: Option<(u32, Option<u64>, u64)>,
    /// The session wants `Event::Point` when a tree's, table's or text's cursor moves.
    follow: bool,
}

/// What a fetch brought.
#[derive(Default)]
pub struct Chunk {
    lines: Vec<Styled>,
    rows: Vec<Vec<Styled>>,
    nodes: Vec<Node>,
    /// Shared: the worker keeps a picture's tiles for the draws that ask for them again.
    tile: std::sync::Arc<[u8]>,
    page: Option<View>,
    hits: Vec<u64>,
    marks: Vec<(Target, Marks)>,
    /// The lines' own numbers (from 1), one per line; empty: numbered by row.
    numbers: Vec<u64>,
}

/// `v[r]`, or nothing when the range is not in `v`.
fn part<'a, T>(v: &'a [T], r: &Range<u32>) -> &'a [T] {
    v.get(r.start as usize..r.end as usize).unwrap_or(&[])
}

/// The most items of each kind one view or chunk takes (the bytes: `pv::Budget`).
const MOST_ITEMS: usize = 100_000;

/// A text of the arena, cut to `most` bytes on a character's edge, within the budget.
fn text(a: &Arena<'_>, t: &pv::Text<'_>, most: usize, b: &Budget) -> String {
    b.text(whole(a, t), most)
}

/// A text of the arena; empty when its range is wrong.
fn whole<'t>(a: &'t Arena<'_>, t: &'t pv::Text<'_>) -> &'t str {
    match t {
        pv::Text::Borrowed(s) => s,
        pv::Text::Made(r) => a.made.get(r.start as usize..r.end as usize).unwrap_or(""),
    }
}

/// Where a span goes; a link longer than a link may be, or past the budget, is left out, not cut.
fn link(a: &Arena<'_>, s: &pv::Span<'_>, b: &Budget) -> Option<String> {
    let l = whole(a, s.link.as_ref()?);
    (l.len() <= LONGEST_LINK && b.take(l.len())).then(|| l.to_string())
}

fn styled(a: &Arena<'_>, r: &Range<u32>, b: &Budget) -> Styled {
    part(&a.spans, r)
        .iter()
        .take_while(|_| b.take(std::mem::size_of::<Run>()))
        .map(|s| Run { text: text(a, &s.text, LONGEST, b), role: s.role, link: link(a, s, b) })
        .collect()
}

fn lines(a: &Arena<'_>, b: &Budget) -> Vec<Styled> {
    a.lines.iter().take(MOST_ITEMS).map(|r| styled(a, r, b)).collect()
}

impl View {
    fn of(a: &Arena<'_>) -> View {
        let b = Budget::new();
        let s = |t: &pv::Text<'_>| text(a, t, LONGEST, &b);
        View {
            blocks: a.blocks.iter().take(MOST_ITEMS).cloned().collect(),
            texts: a.texts.iter().take(MOST_ITEMS).map(s).collect(),
            pairs: a.pairs.iter().take(MOST_ITEMS).map(|(n, v)| (s(n), s(v))).collect(),
            roles: a.roles.iter().take(MOST_ITEMS).copied().collect(),
            lines: lines(a, &b),
            cells: a.cells.iter().take(MOST_ITEMS).map(|c| (s(&c.symbol), c.marks, c.tint)).collect(),
            regions: a.regions.iter().take(MOST_ITEMS).map(|r| Region { rect: (r.x, r.y, r.width, r.height), tip: s(&r.tip) }).collect(),
            buttons: a
                .buttons
                .iter()
                .take(MOST_ITEMS)
                .map(|b| Button {
                    id: s(&b.id),
                    label: s(&b.label),
                    key: s(&b.key).parse().ok().filter(|k| preview_keys::usable(k, true)),
                    enabled: b.enabled,
                    prompt: s(&b.prompt),
                    value: s(&b.value),
                    tip: s(&b.tip),
                })
                .collect(),
            arrows: a.arrows.iter().take(MOST_ITEMS).copied().collect(),
            children: a.children.iter().take(MOST_ITEMS).copied().collect(),
            shares: a.shares.iter().take(MOST_ITEMS).copied().collect(),
            title: s(&a.head.title),
            focus: a.head.focus,
            busy: a.head.busy,
            ask: a.head.ask.as_ref().map(|q| (s(&q.question), part(&a.texts, &q.options).iter().take(MOST_ITEMS).map(s).collect())),
            status: s(&a.head.status),
            opens: a.opens.iter().take(MOST_ITEMS).copied().collect(),
            reveal: a.head.reveal,
            cursor: a.head.cursor,
            follow: a.head.follow,
        }
    }

    fn text(&self, i: u32) -> &str {
        self.texts.get(i as usize).map_or("", String::as_str)
    }

    fn texts(&self, r: &Range<u32>) -> &[String] {
        part(&self.texts, r)
    }

    /// The view's blocks that are buttons, with the buttons themselves.
    fn all_buttons(&self) -> impl Iterator<Item = &Button> {
        self.blocks.iter().flat_map(|p| match &p.block {
            B::Buttons { buttons } => part(&self.buttons, buttons),
            _ => &[],
        })
    }
}

impl Chunk {
    fn of(a: &Arena<'_>) -> Chunk {
        let b = Budget::new();
        let mut c = Chunk { marks: a.marks.iter().take(MOST_ITEMS).copied().collect(), ..Chunk::default() };
        match a.got {
            Got::None => {}
            Got::Lines => {
                c.lines = lines(a, &b);
                // One per line, or none at all.
                if a.numbers.len() == a.lines.len() {
                    c.numbers = a.numbers.iter().take(c.lines.len()).copied().collect();
                }
            }
            Got::Rows => c.rows = a.rows.iter().take(MOST_ITEMS).map(|r| part(&a.lines, r).iter().take(MOST_ITEMS).map(|l| styled(a, l, &b)).collect()).collect(),
            Got::Nodes => {
                c.nodes = a
                    .nodes
                    .iter()
                    .take(MOST_ITEMS)
                    .map(|n| Node { id: n.id, label: styled(a, &n.label, &b), cells: part(&a.texts, &n.cells).iter().take(64).map(|t| text(a, t, LONGEST, &b)).collect(), children: n.children.get() })
                    .collect()
            }
            // A tile is at most 32 MiB.
            Got::Tile(png) if png.len() <= 32 * 1024 * 1024 => c.tile = std::sync::Arc::from(png),
            Got::Tile(_) => {}
            Got::Page => c.page = Some(View::of(a)),
            Got::Hits => c.hits = a.hits.iter().take(pv::MAX_HITS as usize).copied().collect(),
        }
        c
    }
}

// ---------------------------------------------------------------- the session behind it

/// What the viewer needs of a host, whatever preview it holds: [`Host`] for any [`Preview`],
/// so the app holds `Host<Session>` and the tests a preview of their own.
pub trait Driver {
    fn view(&mut self) -> Option<View>;
    fn event(&mut self, e: Event<'_>, now: Instant) -> Result<Next, Error>;
    /// A fetch the user asked for by scrolling: it keeps the session alive, and wakes it.
    fn fetch(&mut self, block: u32, revision: u32, want: Want, now: Instant) -> Result<Chunk, Error>;
    /// A fetch for a redraw: neither.
    fn refetch(&mut self, block: u32, revision: u32, want: Want) -> Result<Chunk, Error>;
    /// The file the user picked when the session asked for one.
    fn picked(&mut self, source: Option<Source>, now: Instant) -> Result<Next, Error>;
    /// What the user decided about a proposed change.
    fn decided(&mut self, saved: bool, now: Instant) -> Result<Next, Error>;
    /// The new bytes of the last proposal from `offset`.
    fn proposed(&mut self, offset: u64, out: &mut Vec<u8>) -> Result<(), Error>;
    /// A proposal's bytes fetched and kept aside with file 0's around them ([`propose::stage`]):
    /// given at once, or none and it comes to [`stage_late`](Self::stage_late) while the app draws.
    fn stage(&mut self, seen: &propose::Seen, p: &Proposal) -> Option<Result<propose::Staged, String>> {
        Some(propose::stage(seen, p, &Default::default(), |at, out| self.proposed(at, out)))
    }
    fn stage_late(&mut self) -> Option<Result<propose::Staged, String>> {
        None
    }
    /// The user left the staging: it ends, and what it kept aside goes.
    fn stage_stop(&mut self) {}
    fn files(&self) -> Files;
    fn idle(&mut self, now: Instant) -> bool;
    fn stopped(&self) -> Option<Stop>;
    fn open_again(&mut self, now: Instant) -> Result<(), Error>;
    fn generation(&self) -> u32;
    /// The archive file 0 is read out of, when it wants a password.
    fn locked(&self) -> Option<std::path::PathBuf> {
        None
    }
    /// The answer to an event that came after its call returned ([`Worker`]).
    fn late(&mut self) -> Option<Result<Next, Error>> {
        None
    }
    /// A call is still out, or its answer not taken yet: the view is marked busy.
    fn waiting(&self) -> bool {
        false
    }
}

impl<P: Preview> Driver for Host<P> {
    fn view(&mut self) -> Option<View> {
        Host::view(self, View::of)
    }
    fn event(&mut self, e: Event<'_>, now: Instant) -> Result<Next, Error> {
        Host::event(self, e, now)
    }
    fn fetch(&mut self, block: u32, revision: u32, want: Want, now: Instant) -> Result<Chunk, Error> {
        Host::fetch(self, block, revision, want, now, Chunk::of)
    }
    fn refetch(&mut self, block: u32, revision: u32, want: Want) -> Result<Chunk, Error> {
        Host::refetch(self, block, revision, want, Chunk::of)
    }
    fn picked(&mut self, source: Option<Source>, now: Instant) -> Result<Next, Error> {
        Host::picked(self, source, now)
    }
    fn files(&self) -> Files {
        Host::files(self).clone()
    }
    fn decided(&mut self, saved: bool, now: Instant) -> Result<Next, Error> {
        Host::decided(self, saved, now)
    }
    fn proposed(&mut self, offset: u64, out: &mut Vec<u8>) -> Result<(), Error> {
        Host::proposed(self, offset, out)
    }
    fn idle(&mut self, now: Instant) -> bool {
        Host::idle(self, now)
    }
    fn stopped(&self) -> Option<Stop> {
        Host::stopped(self).cloned()
    }
    fn open_again(&mut self, now: Instant) -> Result<(), Error> {
        Host::open_again(self, now)
    }
    fn generation(&self) -> u32 {
        Host::generation(self)
    }
    fn locked(&self) -> Option<std::path::PathBuf> {
        Host::locked(self)
    }
}

// ---------------------------------------------------------------- what each block holds

/// Items of a large block fetched, `asked` the range asked for (fewer may have come).
#[derive(Default)]
struct Window<T> {
    asked: Range<u64>,
    items: Vec<T>,
}

impl<T> Window<T> {
    /// What came for `asked`: no more items than asked for.
    fn new(asked: Range<u64>, mut items: Vec<T>) -> Window<T> {
        items.truncate(usize::try_from(asked.end - asked.start).unwrap_or(usize::MAX));
        Window { asked, items }
    }
    fn covers(&self, r: &Range<u64>) -> bool {
        r.is_empty() || (self.asked.start <= r.start && r.end <= self.asked.end)
    }
    fn get(&self, i: u64) -> Option<&T> {
        i.checked_sub(self.asked.start).and_then(|k| usize::try_from(k).ok()).and_then(|k| self.items.get(k))
    }
}

/// A picture decoded, and drawn last at a size.
struct Picture {
    image: Option<image::RgbaImage>,
    drawn: Option<((u16, u16), image::RgbaImage)>,
}

/// The app's state of one block, by its id: where it is scrolled to, its cursor, what was fetched.
#[derive(Default)]
struct State {
    revision: u32,
    top: u64,
    cursor: u64,
    left: usize,
    /// Rows on screen when last drawn: what Page Up and Down move.
    page: u64,
    lines: Window<Styled>,
    /// The fetched lines' own numbers, as `lines` (empty: numbered by row).
    numbers: Vec<u64>,
    /// The widest number shown so far: the gutter does not grow and shrink as the window moves.
    widest: u64,
    /// A wrapped line taller than the block: the rows of it scrolled past (`within`), of at
    /// most `tall` as last drawn, and the line that is so scrolled (another starts at its top).
    within: usize,
    tall: usize,
    within_of: u64,
    /// A search went to the cursor's line: the next draw shows the row the match is in.
    to_match: bool,
    /// The size a wrapped text was drawn at when its move shown (`Role::Match`) was last gone
    /// to (#1458); none for a new revision, so it is gone to again, and a scroll or a focus
    /// change leaves the user's place.
    followed: Option<(u16, u64)>,
    /// The part of the cursor's line chosen to pick (Enter, then ← →, then Enter): its span.
    span: Option<u32>,
    rows: Window<Vec<Styled>>,
    /// A tree's children by parent (none: the roots), and the nodes open: id to (parent, index).
    kids: HashMap<Option<u64>, Window<Node>>,
    open: HashMap<u64, (Option<u64>, u64, u64)>,
    bytes: Window<u8>,
    hits: Option<Vec<u64>>,
    marks: HashMap<Target, Marks>,
    picture: Option<Picture>,
    /// The picture being read and decoded on its thread: its pixels come here.
    decoding: Option<decoder::Decoding>,
    /// A grid's cursor, a picture's region, a tab, a button.
    x: u32,
    y: u32,
    /// The tab shown, when the user chose another, and the revision it was chosen in.
    tab: Option<u32>,
    tab_at: u32,
    /// A text block's wrapping, when the user switched it (**w**).
    wrap: Option<bool>,
    /// A text's or hex view's lines were cut at the edge, or scrolled sideways, when last drawn:
    /// the key line then says what ← → do.
    cut: bool,
    page_shown: Option<(u64, Rc<View>)>,
}

impl State {
    /// The picture its thread decoded, when it is done within `wait`: whether it came. A thread
    /// that is gone (a panic) gives no picture.
    fn decoded(&mut self, wait: Duration) -> bool {
        let Some(d) = &self.decoding else { return false };
        let image = match d.wait(wait) {
            Ok(image) => image,
            // Skipped (never, while it is wanted): asked for again by the next draw.
            Err(true) => {
                self.decoding = None;
                return false;
            }
            Err(false) => return false,
        };
        self.decoding = None;
        self.picture = Some(Picture { image, drawn: None });
        true
    }

    /// Where the user is, without what was fetched: for a new revision.
    fn place(&self, revision: u32) -> State {
        State { revision, top: self.top, cursor: self.cursor, left: self.left, x: self.x, y: self.y, tab: self.tab, tab_at: self.tab_at, wrap: self.wrap, ..State::default() }
    }
}

/// A line typed at the bottom: a button's prompt, a block's filter, or the path of a file the
/// session asked for.
enum Typing {
    Prompt { button: String, prompt: String, value: String },
    Query { block: u32, value: String },
    File { prompt: String, value: String },
    /// A line number to go to in a text block (**g**).
    Line { block: u32, value: String },
}

/// What the app does after a key.
#[derive(Debug, PartialEq)]
pub enum Outcome {
    Stay,
    Close,
    /// The action menu (Shift+F10): the preview's buttons.
    Menu,
    /// F9: the command list, the preview's buttons first.
    Commands,
    /// A web address the user agreed to open in the browser.
    Browse(String),
    /// The file previewed, in the user's pager (**p**), as the built-in viewer hands it over.
    Pager(std::path::PathBuf),
    /// The file previewed, in the editor of this action (Edit or EditHere), as the viewer does.
    Edit(std::path::PathBuf, Action),
    /// A file or folder the session asked to show in the panel (`Next::Show`).
    Show(std::path::PathBuf),
    /// Save of a proposed change, at work on a thread: `Viewer::take_saving`.
    Save,
}

/// A proposed change being saved on a thread of its own (#1524): the copy kept for Undo and the new
/// file are as large as the file is. The app holds it, so it also outlives its preview.
pub struct Saving {
    name: String,
    stop: Arc<AtomicBool>,
    done: mpsc::Receiver<Result<propose::Saved, String>>,
}

impl Saving {
    fn start(s: propose::Staged, to: place::Place) -> Saving {
        let (tx, done) = mpsc::channel();
        let (name, stop) = (s.name(), Arc::new(AtomicBool::new(false)));
        let flag = stop.clone();
        std::thread::spawn(move || drop(tx.send(s.save_to(&to, &flag))));
        Saving { name, stop, done }
    }

    /// Esc: before the new file takes its name everything stays as it was; later it is saved.
    /// Whether this is the first.
    pub fn stop(&self) -> bool {
        !self.stop.swap(true, Ordering::Relaxed)
    }

    pub fn line(&self) -> String {
        let how = if self.stop.load(Ordering::Relaxed) { t!("searchable.stopping") } else { t!("searchable.stop_key", "key" => "Esc") };
        format!("{} · {how}", t!("status.busy", "what" => self.name))
    }

    /// What came of it, once it has ended.
    pub fn ended(&self) -> Option<Result<propose::Saved, String>> {
        match self.done.try_recv() {
            Err(mpsc::TryRecvError::Empty) => None,
            // Its thread ended without a word (it panicked).
            r => Some(r.unwrap_or_else(|_| Err(t!("error.job_stopped", "what" => self.name)))),
        }
    }

    /// One at work until `tx` says what came of it.
    #[cfg(test)]
    pub(crate) fn fake(stop: Arc<AtomicBool>, done: mpsc::Receiver<Result<propose::Saved, String>>) -> Saving {
        Saving { name: "a.txt".into(), stop, done }
    }
}

pub struct Viewer {
    driver: Box<dyn Driver>,
    files: Files,
    title: String,
    /// The plugin's name, put before its buttons; none for a built-in preview.
    plugin: Option<String>,
    view: Rc<View>,
    generation: u32,
    /// The focused block's id.
    focus: Option<u32>,
    /// The focusable blocks in the order drawn last.
    order: Vec<u32>,
    states: HashMap<u32, State>,
    asking: usize,
    typing: Option<Typing>,
    /// A web address waiting for the user's yes.
    link: Option<String>,
    /// Whether the link's whole address fitted on screen when last drawn.
    link_fits: bool,
    /// When the link's question was asked (`crate::LINK_WAIT`).
    link_at: Instant,
    /// The ASCII host of `link`, on a line of its own in the question.
    link_host: String,
    /// A button that asks the app itself (Settings, copy a line): the app takes it (`take_app`).
    app: Option<coxswain_core::preview::AppAction>,
    /// The app's F1 key, as the key line names it.
    help_key: String,
    /// A file or folder the session asked to show in the panel, until the app takes it.
    show: Option<std::path::PathBuf>,
    /// What a file the session asks for starts as: the file under the other panel's cursor.
    pick_from: String,
    said: Option<String>,
    ticked: Instant,
    /// A key moved something since the last draw: the draw's fetches are the user's.
    moved: bool,
    /// Line numbers in text blocks (**l**).
    numbers: bool,
    /// Another file's preview the session asked to open, at its state (`Next::Open`).
    open: Option<(std::path::PathBuf, Vec<u8>)>,
    /// The games' boards in the app's piece art (`[chess] pieces` and `board`).
    boards: boards::Boards,
    /// A tree's, table's or text's cursor moved (its block id, when): told to the session after a pause.
    pointed: Option<(u32, Instant)>,
    /// The thing last told, so the same one is not told twice.
    told: Option<(u32, Target)>,
    /// Pictures drawn with kitty's or sixel pictures, where the terminal shows them (`pictures`);
    /// none: in half blocks.
    gfx: Option<crate::pictures::Pieces>,
    /// A dialog is drawn over the view this frame: its pictures in half blocks, which a dialog
    /// covers.
    covered: bool,
    /// A draw has waited for a picture: the others it starts do not wait.
    waited: bool,
    /// File 0 as the session read it: what a proposed change is checked against at Save.
    seen: Option<propose::Seen>,
    /// A proposed change kept aside, shown with Compare until Save or Discard.
    proposal: Option<(propose::Staged, Box<crate::compare::Viewer>)>,
    /// A proposal is being fetched and kept aside, off this thread; Esc leaves it.
    staging: bool,
    /// A save just started, until the app takes it.
    save: Option<Saving>,
    /// The line shown while a save is at work.
    saving: Option<String>,
    /// A new file from a file inside an archive: Save asks where; `Some(text)` while a folder is
    /// typed.
    asking_where: Option<Option<String>>,
    /// N or Shift+N whose hits are still on their way (block, revision, forward): gone to when
    /// they come (#1466).
    hit_wanted: Option<(u32, u32, bool)>,
    /// A text's block just searched: its first hit is gone to once the session has taken the
    /// query.
    search_wanted: Option<u32>,
    /// Enter on a tree's node whose answer is still on its way: the node opens or closes when
    /// the session answers that it does nothing with it.
    toggle_wanted: Option<Toggle>,
    /// The last key, when it was F2 or Ctrl+S, and when it came: the same again soon after is the
    /// key held down, which most terminals send as new presses (`HELD`).
    save_key: Option<(Key, Instant)>,
}

/// F2 or Ctrl+S again within this of the last, with no other key between, is the key held down:
/// it never saves a proposed change. Longer than the longest wait before a key repeats (a second
/// on Windows, at its slowest).
const HELD: std::time::Duration = std::time::Duration::from_millis(1500);

/// A tree node Enter opens or closes: block, revision, node, its parent, index and children, and
/// the tree's roots.
#[derive(Debug, Clone, Copy)]
struct Toggle {
    id: u32,
    rev: u32,
    node: u64,
    parent: Option<u64>,
    index: u64,
    children: u64,
    roots: u64,
    /// Whether it was open at Enter: a key that opened or closed it meanwhile wins.
    was_open: bool,
}

impl Drop for Viewer {
    /// Closed with a change still proposed: what was kept aside for it goes.
    fn drop(&mut self) {
        if let Some((s, _)) = self.proposal.take() {
            s.discard();
        }
    }
}

fn now() -> Instant {
    Instant::now()
}

impl Viewer {
    /// A viewer on a session: `files` as handed to it (a picture or bytes of them are read here),
    /// `title` the file's name, `plugin` the plugin's name when one makes the view.
    pub fn new(driver: Box<dyn Driver>, title: String, plugin: Option<String>) -> Viewer {
        let files = driver.files();
        let seen = propose::Seen::of(&files);
        let mut v = Viewer {
            driver,
            files,
            title,
            plugin,
            view: Rc::default(),
            generation: 0,
            focus: None,
            order: vec![],
            states: HashMap::new(),
            asking: 0,
            typing: None,
            link: None,
            link_fits: false,
            link_at: Instant::now(),
            link_host: String::new(),
            app: None,
            help_key: "F1".into(),
            pick_from: String::new(),
            show: None,
            said: None,
            ticked: now(),
            moved: false,
            numbers: true,
            open: None,
            boards: boards::Boards::plain(),
            pointed: None,
            told: None,
            gfx: crate::pictures::support().map(crate::pictures::Pieces::new),
            covered: false,
            waited: false,
            seen,
            proposal: None,
            staging: false,
            save: None,
            saving: None,
            asking_where: None,
            hit_wanted: None,
            search_wanted: None,
            toggle_wanted: None,
            save_key: None,
        };
        v.refresh();
        v
    }

    /// The app's key for F1, as configured, for the key line.
    pub fn with_help_key(mut self, key: &str) -> Viewer {
        self.help_key = key.to_string();
        self
    }

    /// The games' boards drawn as the app's `[chess]` settings and theme say.
    pub fn with_boards(mut self, cfg: &coxswain_core::config::Config, theme: &Theme) -> Viewer {
        self.boards = boards::Boards::new(cfg, theme);
        self
    }

    /// The file a session's question for a second file starts with.
    pub fn pick_from(&mut self, path: String) {
        self.pick_from = path;
    }

    /// The file or folder the session last asked to show in the panel, once.
    pub fn take_show(&mut self) -> Option<std::path::PathBuf> {
        self.show.take()
    }

    /// Takes the view again; what was fetched stays for each block whose revision is the same.
    fn refresh(&mut self) {
        let generation = self.driver.generation();
        // A session opened again: every block's rows are fetched anew, the user's place stays.
        let reopened = generation != self.generation;
        self.generation = generation;
        let Some(view) = self.driver.view() else { return };
        for s in self.states.values_mut() {
            if reopened {
                *s = s.place(s.revision);
            }
        }
        for p in &view.blocks {
            self.state(p.id, p.revision);
        }
        // Only the blocks of this view and of the pages shown in it are kept.
        let pages: Vec<u32> = view
            .blocks
            .iter()
            .filter_map(|p| self.states.get(&p.id)?.page_shown.as_ref())
            .flat_map(|(_, v)| v.blocks.iter().map(|b| b.id))
            .collect();
        self.states.retain(|id, _| view.blocks.iter().any(|p| p.id == *id) || pages.contains(id));
        // The focus the view asks for, when it asks anew: a busy view that keeps asking for the
        // same one does not pull the user back on each tick.
        let first = self.view.blocks.is_empty();
        if (first || view.focus != self.view.focus)
            && let Some((i, target)) = view.focus
            && let Some(p) = view.blocks.get(i as usize)
        {
            self.focus = Some(p.id);
            // The view moved the cursor: the user's next move is told even to the same place.
            self.told = None;
            let s = self.state(p.id, p.revision);
            match target {
                Target::Row(n) | Target::Item(n) | Target::Span(n, _) => s.cursor = n,
                Target::Cell(x, y) => (s.x, s.y) = (x, y),
                Target::Region(r) => s.x = r,
                Target::Node(_) => {}
            }
        }
        if view.ask != self.view.ask {
            self.asking = 0;
        }
        // The session reveals a node (#1358): its trees open what it names, and the cursor goes
        // where it says. Only when `reveal` changes, so what the user opened stays.
        if first || view.reveal != self.view.reveal {
            let trees: Vec<(u32, u32, u64)> = view
                .blocks
                .iter()
                .filter_map(|p| match p.block {
                    B::Tree { roots, .. } => Some((p.id, p.revision, roots.get())),
                    _ => None,
                })
                .collect();
            // Capped: a tree's rows are counted through its open nodes on every draw.
            for o in view.opens.iter().take(MOST_OPENS) {
                if let Some(&(id, rev, _)) = trees.iter().find(|t| t.0 == o.block)
                    && Some(o.node) != o.parent
                {
                    let s = self.state(id, rev);
                    if o.children > 0 {
                        s.open.insert(o.node, (o.parent, o.index, o.children));
                    } else {
                        s.open.remove(&o.node);
                    }
                }
            }
            if let Some((block, parent, index)) = view.cursor
                && let Some(&(id, rev, roots)) = trees.iter().find(|t| t.0 == block)
                && parent.is_none_or(|p| self.states.get(&id).is_some_and(|s| s.open.contains_key(&p)))
            {
                let s = self.state(id, rev);
                s.cursor = row_of(s, parent, index);
                let n = tree_rows(s, roots);
                if s.cursor < s.top || s.cursor >= s.top.saturating_add(s.page.max(1)) {
                    s.top = s.cursor.saturating_sub(s.page / 3);
                }
                keep_in_sight(s, n);
                self.told = None;
            }
        }
        self.view = Rc::new(view);
    }

    /// What a tree's, table's or text's cursor is on, as a target of `Event::Point`; none while its
    /// node is not fetched.
    fn cursor_target(&mut self, id: u32) -> Option<Target> {
        let p = self.view.blocks.iter().find(|p| p.id == id)?.clone();
        match p.block {
            B::Table { .. } | B::Text { .. } => Some(Target::Row(self.states.get(&id)?.cursor)),
            B::Tree { roots, .. } => {
                let s = self.states.get(&id)?;
                let (parent, index, _) = locate(s, roots.get(), s.cursor)?;
                s.kids.get(&parent)?.get(index).map(|n| Target::Node(n.id))
            }
            _ => None,
        }
    }

    /// A block's state; a new revision drops what was fetched for it and keeps the place.
    /// The tab the user chose in tabs block `id`, unless a later revision of it shows another
    /// than its first: a session that brings a tab forward (an SQL answer, #1563) wins.
    fn chosen_tab(&mut self, id: u32, revision: u32, shown: u32) -> Option<u32> {
        let s = self.state(id, revision);
        s.tab.filter(|_| shown == 0 || s.tab_at == revision)
    }

    fn state(&mut self, id: u32, revision: u32) -> &mut State {
        let s = self.states.entry(id).or_insert_with(|| State { revision, ..State::default() });
        if s.revision != revision {
            *s = s.place(revision);
        }
        s
    }

    /// Sends an event and takes what follows.
    fn send(&mut self, e: Event<'_>) {
        let r = self.driver.event(e, now());
        self.answered(r);
    }

    /// What follows an event.
    fn answered(&mut self, r: Result<Next, Error>) {
        match r {
            // The host has taken a switch of kind already: the terminal app offers blocks alone.
            Ok(Next::View | Next::Switch(_)) => self.refresh(),
            Ok(Next::Same | Next::Reply(_)) => {}
            Ok(Next::Open(path, state)) => self.open = Some((path, state)),
            Ok(Next::Show(path)) => self.show = Some(path),
            // Fetched and kept aside, then shown with Compare until Save or Discard; refused
            // (the file cannot be changed here, no room), the session hears it was not saved.
            Ok(Next::Propose(p)) => {
                let staged = match &self.seen {
                    Some(seen) => self.driver.stage(seen, &p),
                    None => Some(Err(t!("propose.gone"))),
                };
                match staged {
                    Some(r) => self.staged(r),
                    None => self.staging = true,
                }
            }
            // A built-in preview takes the file under the other panel's cursor at once, as the
            // views did (a BOM's or provenance's compare); a plugin is always asked for it.
            Ok(Next::PickFile(_)) if self.typing.is_none() && self.plugin.is_none() && std::path::Path::new(&self.pick_from).is_file() => {
                let r = self.driver.picked(Some(Source::Path(self.pick_from.clone().into())), now());
                self.answered(r);
            }
            Ok(Next::PickFile(prompt)) if self.typing.is_none() => self.typing = Some(Typing::File { prompt, value: self.pick_from.clone() }),
            Ok(Next::PickFile(_)) => {
                let r = self.driver.picked(None, now());
                self.answered(r);
            }
            Err(Error::Stale) => self.refresh(),
            Err(e) => self.failed(e),
        }
    }

    /// The whole change is kept aside: shown with Compare until Save or Discard. Or it was
    /// refused: the session hears it was not saved, and the user why.
    fn staged(&mut self, r: Result<propose::Staged, String>) {
        self.staging = false;
        match r {
            Ok(s) => {
                let who = self.plugin.clone().unwrap_or_else(|| self.title.clone());
                let ask = t!("propose.ask", "who" => who, "summary" => s.summary.clone());
                // The right side: the new file, or file 0 as it would be (✎).
                let name = if s.is_new() { format!("{} {}", s.name(), t!("propose.new_side")) } else { format!("{} ✎", s.name()) };
                let cmp = crate::compare::Viewer::proposal(&s.old, &s.new, name, ask);
                self.proposal = Some((s, Box::new(cmp)));
                self.restamp();
            }
            Err(why) => {
                self.said = Some(why);
                let r = self.driver.decided(false, now());
                self.answered(r);
            }
        }
    }

    /// Esc while the change is fetched: what was kept aside goes, and the session hears no.
    fn stage_left(&mut self) {
        self.staging = false;
        self.driver.stage_stop();
        let r = self.driver.decided(false, now());
        self.answered(r);
    }

    fn failed(&mut self, e: Error) {
        match e {
            Error::Capped(_) | Error::Stopped => {}
            e => self.said = Some(e.to_string()),
        }
    }

    /// Takes answers that came late, ticks a busy view about four times a second, and stops a
    /// session left alone too long.
    pub fn poll(&mut self) {
        while let Some(r) = self.driver.late() {
            // The first answer after Enter on a tree node is that Enter's (nothing else was out).
            // A late error (the hits' fetch among them): N is not asked again by itself.
            if r.is_err() {
                self.hit_wanted = None;
            }
            match self.toggle_wanted.take() {
                Some(t) if matches!(r, Ok(Next::Same)) => self.toggle(t),
                _ => self.answered(r),
            }
        }
        // Pictures decoded since the last draw: the next draw shows them.
        for s in self.states.values_mut() {
            s.decoded(Duration::ZERO);
        }
        if let Some((id, rev, forward)) = self.hit_wanted
            && !self.driver.waiting()
        {
            self.hit_wanted = None;
            // Only while the view still has that block at that revision.
            if self.view.blocks.iter().any(|p| p.id == id && p.revision == rev) {
                self.next_hit(id, rev, forward, 0);
            }
        }
        self.go_to_first_hit();
        if self.staging
            && let Some(r) = self.driver.stage_late()
        {
            self.staged(r);
        }
        // The cursor rested a moment: the session hears where (its details follow).
        // A node not fetched yet is asked about again at the next poll, once drawn.
        if let Some((id, at)) = self.pointed
            && now().saturating_duration_since(at) >= POINT_PAUSE
            && let Some(t) = self.cursor_target(id)
        {
            self.pointed = None;
            if self.told != Some((id, t)) {
                self.told = Some((id, t));
                self.send(Event::Point(id, t));
            }
        }
        let t = now();
        if self.view.busy && self.driver.stopped().is_none() && t.saturating_duration_since(self.ticked) >= TICK {
            self.ticked = t;
            self.send(Event::Tick);
        }
        self.driver.idle(t);
    }

    /// The view works by itself, a call to its session is still out, or an N waits for its hits
    /// or a change for its staging: the app polls it often. What they wait for can come in at the
    /// drain that ends a poll, after it looked; the next poll takes it (#1719).
    pub fn busy(&self) -> bool {
        self.view.busy || self.driver.waiting() || self.hit_wanted.is_some() || self.search_wanted.is_some() || self.staging || self.states.values().any(|s| s.decoding.is_some())
    }

    /// The pages shown by the view's pagers, each the one its pager is on.
    fn pages(&self) -> Vec<Rc<View>> {
        self.view
            .blocks
            .iter()
            .filter_map(|p| match p.block {
                B::Pager { current, .. } => self.states.get(&p.id)?.page_shown.as_ref().filter(|(n, _)| *n == current).map(|(_, v)| v.clone()),
                _ => None,
            })
            .collect()
    }

    /// The path of the file previewed, on the disk or through an archive.
    pub fn path(&self) -> Option<std::path::PathBuf> {
        match self.files.source(0)? {
            Source::Path(p) => Some(p),
            Source::Memory(_) => None,
        }
    }

    /// The file previewed, when it is one on disk: what the pager and the editor get.
    pub fn file(&self) -> Option<std::path::PathBuf> {
        match self.files.source(0)? {
            Source::Path(p) => p.is_file().then_some(p),
            Source::Memory(_) => None,
        }
    }

    /// A button's key as this view has it: Esc only in a built-in preview (`preview_keys::usable`).
    fn key_of(&self, b: &Button) -> Option<Key> {
        b.key.filter(|k| preview_keys::usable(k, self.plugin.is_none()))
    }

    /// The button `key` presses, of the view or the page shown: an enabled one, else any.
    fn button_for(&self, key: Key) -> Option<(String, bool)> {
        let pages = self.pages();
        let mut all: Vec<&Button> = self.view.all_buttons().chain(pages.iter().flat_map(|p| p.all_buttons())).filter(|b| self.key_of(b) == Some(key)).collect();
        all.sort_by_key(|b| !b.enabled);
        all.first().map(|b| (b.id.clone(), b.enabled))
    }

    /// Whether `key` is the preview's own here: one it always keeps, or one the focused block
    /// uses (`preview_keys::taken_by`), and not a button's that shares it.
    pub fn takes(&self, key: Key) -> bool {
        preview_keys::reserved(&key) || self.focused().is_some_and(|(_, p)| preview_keys::taken_by(&p.block, &key))
    }

    /// Whether the cursor of the focused text block is on a line with parts to pick.
    fn on_parts(&self) -> bool {
        let Some((_, p)) = self.focused() else { return false };
        matches!(p.block, B::Text { .. }) && self.states.get(&p.id).is_some_and(|s| s.revision == p.revision && !pickable(s, s.cursor).is_empty())
    }

    /// Whether the focused block is text, whose keys (**g**, **l**, **w**) the menus then list.
    pub fn text_focused(&self) -> bool {
        self.focused().is_some_and(|(_, p)| matches!(p.block, B::Text { .. }))
    }

    /// Whether the focused block is a table, whose ← → scroll its columns sideways.
    pub fn table_focused(&self) -> bool {
        self.focused().is_some_and(|(_, p)| matches!(p.block, B::Table { .. }))
    }

    /// Whether the focused text's or hex view's lines are cut at its edge (or scrolled
    /// sideways), so ← → have something to show.
    fn lines_cut(&self) -> bool {
        self.focused().is_some_and(|(_, p)| matches!(p.block, B::Text { .. } | B::Bytes { .. }) && self.states.get(&p.id).is_some_and(|s| s.revision == p.revision && s.cut))
    }

    /// Whether the preview waits for an answer of its own (a question, a typed line, a link):
    /// a menu over it must not act behind it.
    pub fn modal(&self) -> bool {
        self.proposal.is_some() || self.staging || self.saving.is_some() || self.link.is_some() || self.typing.is_some() || (self.view.ask.is_some() && self.capped().is_none())
    }

    /// A question: a change proposed or on its way, a link, a line a button or Save asks for, or the
    /// view's own. Only keys pressed while it is shown answer it.
    pub fn asking(&self) -> bool {
        self.proposal.is_some()
            || self.staging
            || self.link.is_some()
            || matches!(self.typing, Some(Typing::Prompt { .. } | Typing::File { .. }))
            || self.asking_where.is_some()
            || (self.view.ask.is_some() && self.capped().is_none())
    }

    /// The buttons of the view and of the page shown, as the action menu lists them: key shown,
    /// label (with the plugin's name), id, enabled.
    /// Gives the focus to the view's first tree, as Tab would.
    #[cfg(test)]
    pub(crate) fn focus_tree(&mut self) {
        self.focus = self.view.blocks.iter().find(|p| matches!(p.block, B::Tree { .. })).map(|p| p.id);
    }

    /// The tips of the buttons, by id: F1's list shows them (#1358).
    pub fn tips(&self) -> HashMap<String, String> {
        let pages = self.pages();
        self.view.all_buttons().chain(pages.iter().flat_map(|p| p.all_buttons())).filter(|b| !b.tip.is_empty()).map(|b| (b.id.clone(), b.tip.clone())).collect()
    }

    pub fn buttons(&self) -> Vec<(String, String, String, bool)> {
        let pages = self.pages();
        let mut out = vec![];
        for b in self.view.all_buttons().chain(pages.iter().flat_map(|p| p.all_buttons())) {
            let key = self.key_of(b).map(|k| k.to_string()).unwrap_or_default();
            out.push((key, preview_keys::button_label(self.plugin.as_deref(), &b.label), b.id.clone(), b.enabled));
        }
        out
    }

    /// The session is stopped by a cap: why.
    pub fn capped(&self) -> Option<String> {
        match self.driver.stopped() {
            Some(Stop::Capped(why)) => Some(why),
            _ => None,
        }
    }

    /// Open again, after a cap.
    pub fn open_again(&mut self) {
        match self.driver.open_again(now()) {
            Ok(()) => self.refresh(),
            Err(e) => self.said = Some(e.to_string()),
        }
    }

    /// The archive the session's file is read out of, when it wants a password.
    pub fn locked(&self) -> Option<std::path::PathBuf> {
        self.driver.locked()
    }

    /// Another file's preview the session asked for, once: the app opens it in this one's place.
    pub fn take_open(&mut self) -> Option<(std::path::PathBuf, Vec<u8>)> {
        self.open.take()
    }

    /// Presses a button by its id: asks for its line first when it has a prompt.
    pub fn press(&mut self, id: &str) {
        // A button pressed (by its key, from a menu, by a click) is another act than a held key.
        self.save_key = None;
        if self.modal() {
            return;
        }
        let pages = self.pages();
        let found = self.view.all_buttons().chain(pages.iter().flat_map(|p| p.all_buttons())).find(|b| b.id == id).cloned();
        match found {
            Some(b) if !b.enabled => {}
            // Only Coxswain's own previews ask the app to act; a plugin's `app:` button is a press.
            Some(b) if self.plugin.is_none() && coxswain_core::preview::AppAction::of(&b.id).is_some() => self.app = coxswain_core::preview::AppAction::of(&b.id),
            // The prompt starts with the value now, to change, as the old views' filters did.
            Some(b) if !b.prompt.is_empty() => self.typing = Some(Typing::Prompt { button: b.id, prompt: b.prompt, value: b.value }),
            Some(b) => self.send(Event::Press(&b.id, None)),
            None => {}
        }
    }

    /// The line the preview says last, if any.
    pub fn said(&self) -> Option<String> {
        self.said.clone()
    }

    /// Says `line` on the preview's status line.
    pub fn say(&mut self, line: String) {
        self.said = Some(line);
    }

    /// What a button pressed asks the app itself to do, once.
    pub fn take_app(&mut self) -> Option<coxswain_core::preview::AppAction> {
        self.app.take()
    }

    /// The view's own question, when it asks one.
    pub fn asks(&self) -> bool {
        self.view.ask.is_some()
    }

    // ------------------------------------------------------------ keys

    pub fn key(&mut self, key: Key, action: Option<Action>) -> Outcome {
        let saves = key.code == KeyCode::F(2) || key.ctrl && !key.alt && key.code == KeyCode::Char('s');
        let at = now();
        let held = self.save_key.is_some_and(|(k, t)| k == key && at.duration_since(t) < HELD);
        // A search still on its way does not move a user who has gone on.
        self.search_wanted = None;
        self.save_key = saves.then_some((key, at));
        // The app keeps the keys until the save has ended (`App::hold`).
        if self.saving.is_some() {
            return Outcome::Stay;
        }
        if self.staging {
            // Nothing else is sent to a session while it proposes; Esc leaves, Quit too.
            if key.code == KeyCode::Esc || action == Some(Action::Quit) {
                self.stage_left();
            }
            return if action == Some(Action::Quit) { Outcome::Close } else { Outcome::Stay };
        }
        if let Some((_, cmp)) = &mut self.proposal {
            // Quit leaves the preview too, the change discarded.
            if action == Some(Action::Quit) {
                self.decide(false);
                return Outcome::Close;
            }
            if self.asking_where.is_some() {
                return self.where_key(key);
            }
            return match cmp.key(key, action) {
                crate::compare::Outcome::Stay => Outcome::Stay,
                crate::compare::Outcome::Close => {
                    self.decide(false);
                    Outcome::Stay
                }
                // A picker only chooses: the change is not saved.
                crate::compare::Outcome::Save if coxswain_core::pick::choosing() => {
                    if let Some((_, cmp)) = &mut self.proposal {
                        cmp.say(t!("pick.refused"));
                    }
                    Outcome::Stay
                }
                // F2 or Ctrl+S held down since before this change was shown: no Save, and the
                // line says how to save.
                crate::compare::Outcome::Save if held => {
                    if let Some((_, cmp)) = &mut self.proposal {
                        cmp.say(t!("propose.held"));
                    }
                    Outcome::Stay
                }
                // From a file inside an archive: where, first.
                crate::compare::Outcome::Save if self.proposal.as_ref().is_some_and(|(s, _)| s.is_new() && s.archived().is_some()) => {
                    self.asking_where = Some(None);
                    self.ask_where();
                    Outcome::Stay
                }
                crate::compare::Outcome::Save => self.decide(true),
            };
        }
        if action == Some(Action::Quit) {
            return Outcome::Close;
        }
        if let Some(url) = self.link.take() {
            let yes = matches!(key.code, KeyCode::Enter | KeyCode::Char('y'));
            // Only once the whole address has been on screen, and not by the Enter that asked
            // (held, it repeats; a terminal tells no repeat from a press).
            if yes && (!self.link_fits || self.link_at.elapsed() < crate::LINK_WAIT) {
                self.said = Some(t!(if self.link_fits { "preview.link_wait" } else { "preview.link_enlarge" }));
                self.link = Some(url);
                return Outcome::Stay;
            }
            return if yes { Outcome::Browse(url) } else { Outcome::Stay };
        }
        let picking = matches!(self.typing, Some(Typing::File { .. }));
        if let Some(typing) = &mut self.typing {
            let value = match typing {
                Typing::Prompt { value, .. } | Typing::Query { value, .. } | Typing::File { value, .. } | Typing::Line { value, .. } => value,
            };
            match key.code {
                // The session that asked for a file hears it was cancelled.
                KeyCode::Esc if picking => {
                    self.typing = None;
                    let r = self.driver.picked(None, now());
                    self.answered(r);
                }
                KeyCode::Esc => self.typing = None,
                KeyCode::Backspace => _ = value.pop(),
                KeyCode::Enter => match self.typing.take() {
                    Some(Typing::Prompt { button, value, .. }) => self.send(Event::Press(&button, Some(&value))),
                    Some(Typing::Query { block, value }) => {
                        // Looked up before the event: a PDF page's text goes with the old revision.
                        let text = self.placed(block).is_some_and(|(_, p)| matches!(p.block, B::Text { .. }));
                        self.send(Event::Query(Some(block), &value));
                        if let Some(s) = self.view.blocks.iter().find(|p| p.id == block).map(|p| p.revision) {
                            let s = self.state(block, s);
                            s.hits = None;
                            s.cursor = 0;
                            s.top = 0;
                        }
                        // A text goes to what was searched for; a table's query filters.
                        self.search_wanted = (text && !value.is_empty()).then_some(block);
                        self.go_to_first_hit();
                    }
                    Some(Typing::Line { block, value }) => {
                        let rev = self.placed(block).map(|(_, p)| p.revision);
                        match (value.trim().parse::<u64>(), rev) {
                            (Ok(line), Some(rev)) => {
                                let s = self.state(block, rev);
                                s.cursor = line.saturating_sub(1);
                                // In the middle of the screen; the draw keeps it within the lines.
                                s.top = s.cursor.saturating_sub(s.page / 2);
                            }
                            _ => self.said = Some(t!("viewer.not_found", "text" => value)),
                        }
                    }
                    Some(Typing::File { prompt, value }) => {
                        // A file, as typed (`Files::typed`, as the desktop app reads it): a
                        // folder or nothing is said.
                        if let Some(path) = self.files.typed(&value) {
                            let r = self.driver.picked(Some(Source::Path(path)), now());
                            self.answered(r);
                        } else {
                            self.said = Some(t!("preview.no_file", "path" => value));
                            self.typing = Some(Typing::File { prompt, value });
                        }
                    }
                    None => {}
                },
                KeyCode::Char(c) if !key.ctrl && !key.alt => value.push(if key.shift { c.to_ascii_uppercase() } else { c }),
                _ => {}
            }
            return Outcome::Stay;
        }
        if let Some((_, options)) = self.view.ask.as_ref().filter(|_| self.driver.stopped().is_none()) {
            let n = options.len();
            match key.code {
                KeyCode::Up => self.asking = self.asking.saturating_sub(1),
                KeyCode::Down => self.asking = (self.asking + 1).min(n.saturating_sub(1)),
                KeyCode::Enter if n > 0 => self.send(Event::Answer(Some(self.asking.min(n - 1) as u32))),
                KeyCode::Esc => self.send(Event::Answer(None)),
                _ => {}
            }
            return Outcome::Stay;
        }
        match action {
            Some(Action::ActionMenu) => return Outcome::Menu,
            Some(Action::Menu) => return Outcome::Commands,
            _ => {}
        }
        if self.capped().is_some() {
            match key.code {
                KeyCode::Esc => return Outcome::Close,
                KeyCode::Enter => self.open_again(),
                _ => {}
            }
            return Outcome::Stay;
        }
        self.said = None;
        self.moved = true;
        // The file previewed, in the pager (p, a text block's) or the editor, as the built-in
        // viewer has them.
        let pager = key.code == KeyCode::Char('p') && !key.ctrl && !key.alt && !key.shift && self.text_focused();
        if matches!(action, Some(Action::Edit | Action::EditHere)) || pager {
            return match self.file() {
                Some(f) if key.code == KeyCode::Char('p') => Outcome::Pager(f),
                Some(f) => Outcome::Edit(f, action.unwrap_or(Action::Edit)),
                None => {
                    self.said = Some(t!("preview.no_file_here"));
                    Outcome::Stay
                }
            };
        }
        match key.code {
            // A built-in preview's button with Esc goes back (a game to its table); without one,
            // or in a plugin's view, Esc closes.
            KeyCode::Esc => {
                return match self.button_for(key) {
                    Some((id, true)) => {
                        self.press(&id);
                        Outcome::Stay
                    }
                    _ => Outcome::Close,
                };
            }
            KeyCode::Tab => {
                self.move_focus(!key.shift);
                return Outcome::Stay;
            }
            _ => {}
        }
        // A key the focused block uses is its own (`preview_keys::taken_by`); any other is the
        // button's that has it.
        if !self.focused().is_some_and(|(_, p)| preview_keys::taken_by(&p.block, &key))
            && let Some((id, _)) = self.button_for(key)
        {
            self.press(&id);
            return Outcome::Stay;
        }
        self.block_key(key);
        Outcome::Stay
    }

    fn move_focus(&mut self, forward: bool) {
        let n = self.order.len();
        if n == 0 {
            return;
        }
        let i = self.focus.and_then(|f| self.order.iter().position(|&x| x == f));
        let j = match (i, forward) {
            (None, _) => 0,
            (Some(i), true) => (i + 1) % n,
            (Some(i), false) => (i + n - 1) % n,
        };
        self.focus = Some(self.order[j]);
    }

    /// The focused block, in the view or the page shown.
    fn focused(&self) -> Option<(Rc<View>, pv::Placed)> {
        self.placed(self.focus?)
    }

    /// A block by its id, in the view or a page shown, with the view it is in.
    fn placed(&self, id: u32) -> Option<(Rc<View>, pv::Placed)> {
        if let Some(p) = self.view.blocks.iter().find(|p| p.id == id) {
            return Some((self.view.clone(), p.clone()));
        }
        self.pages().into_iter().find_map(|v| v.blocks.iter().find(|p| p.id == id).cloned().map(|p| (v.clone(), p)))
    }

    fn block_key(&mut self, key: Key) {
        let Some((view, p)) = self.focused() else { return };
        // A tree's, table's or text's cursor that moves is told to the session after a pause
        // (#1358, #1452).
        if self.view.follow && matches!(p.block, B::Tree { .. } | B::Table { .. } | B::Text { .. }) {
            self.pointed = Some((p.id, now()));
        }
        let (id, rev) = (p.id, p.revision);
        let code = key.code;
        let ch = match code {
            KeyCode::Char(c) if !key.ctrl && !key.alt => Some(c),
            _ => None,
        };
        match &p.block {
            B::Text { lines, .. } => {
                let n = lines.get();
                if ch == Some('/') {
                    return self.typing = Some(Typing::Query { block: id, value: String::new() });
                }
                if ch == Some('n') {
                    return self.next_hit(id, rev, !key.shift, n);
                }
                match ch {
                    Some('g') => return self.typing = Some(Typing::Line { block: id, value: String::new() }),
                    Some('l') => return self.numbers = !self.numbers,
                    Some('w') => {
                        let given = matches!(p.block, B::Text { wrap: true, .. });
                        let s = self.state(id, rev);
                        s.wrap = Some(!s.wrap.unwrap_or(given));
                        s.left = 0;
                        return;
                    }
                    _ => {}
                }
                // A line with parts to pick (a log's value, a fold's marker): Enter chooses the
                // first, ← → move between them, Enter again picks the one chosen.
                let s = self.state(id, rev);
                let picks = pickable(s, s.cursor);
                if !picks.is_empty() {
                    let at = s.span.and_then(|k| picks.iter().position(|&p| p == k));
                    match (code, at) {
                        (KeyCode::Enter, Some(i)) => {
                            let target = Target::Span(s.cursor, picks[i]);
                            s.span = None;
                            return self.send(Event::Pick(id, target));
                        }
                        (KeyCode::Enter, None) => return s.span = Some(picks[0]),
                        (KeyCode::Right, Some(i)) => return s.span = Some(picks[(i + 1) % picks.len()]),
                        (KeyCode::Left, Some(i)) => return s.span = Some(picks[(i + picks.len() - 1) % picks.len()]),
                        _ => {}
                    }
                }
                self.state(id, rev).span = None;
                if code == KeyCode::Enter {
                    let cursor = self.state(id, rev).cursor;
                    let link = self.state(id, rev).lines.get(cursor).and_then(|l| l.iter().find_map(|r| r.link.clone()));
                    return match link {
                        Some(l) => self.follow(l),
                        None => self.send(Event::Pick(id, Target::Row(cursor))),
                    };
                }
                let s = self.state(id, rev);
                match code {
                    KeyCode::Left => s.left = s.left.saturating_sub(8),
                    KeyCode::Right => s.left = s.left.saturating_add(8),
                    _ => text_key(s, code, n),
                }
            }
            B::Bytes { range, .. } => {
                let n = range.end.saturating_sub(range.start).div_ceil(16);
                let s = self.state(id, rev);
                match code {
                    KeyCode::Left => s.left = s.left.saturating_sub(8),
                    KeyCode::Right => s.left = s.left.saturating_add(8),
                    _ => rows_key(s, code, n),
                }
            }
            B::Table { rows, columns, sorted, query } => {
                let n = rows.get();
                match (code, ch) {
                    (_, Some('s')) => self.sort(id, view.texts(columns).len() as u32, *sorted),
                    // The query box starts with the query now.
                    (_, Some('/')) if query.is_some() => self.typing = Some(Typing::Query { block: id, value: query.map(|q| view.text(q).to_string()).unwrap_or_default() }),
                    (_, Some('n')) if query.is_some() => self.next_hit(id, rev, !key.shift, n),
                    (KeyCode::Enter, _) if n > 0 => {
                        let c = self.state(id, rev).cursor;
                        self.send(Event::Pick(id, Target::Row(c)));
                    }
                    (KeyCode::Left, _) => self.state(id, rev).left = self.state(id, rev).left.saturating_sub(1),
                    (KeyCode::Right, _) => {
                        let most = view.texts(columns).len().saturating_sub(1);
                        let s = self.state(id, rev);
                        s.left = (s.left + 1).min(most);
                    }
                    _ => rows_key(self.state(id, rev), code, n),
                }
            }
            B::Tree { roots, columns, sorted } => {
                let n = tree_rows(self.state(id, rev), roots.get());
                match (code, ch) {
                    (_, Some('s')) => self.sort(id, view.texts(columns).len() as u32, *sorted),
                    (KeyCode::Enter | KeyCode::Right | KeyCode::Left, _) => {
                        let roots = roots.get();
                        let s = self.state(id, rev);
                        let Some((parent, index, _)) = locate(s, roots, s.cursor) else { return };
                        let Some((node, children)) = s.kids.get(&parent).and_then(|w| w.get(index)).map(|n| (n.id, n.children)) else { return };
                        // A node the session does nothing with opens or closes (#1358).
                        if code == KeyCode::Enter {
                            let alone = !self.driver.waiting();
                            let r = self.driver.event(Event::Pick(id, Target::Node(node)), now());
                            let was_open = self.state(id, rev).open.contains_key(&node);
                            let toggle = Toggle { id, rev, node, parent, index, children, roots, was_open };
                            // An answer still on its way (the worker's) is no `same` yet: when it
                            // comes as one, the node opens or closes then (#1466). Only when
                            // nothing else was out, so the first late answer is this one's.
                            if matches!(r, Ok(Next::Same)) && children > 0 && self.driver.waiting() && alone {
                                self.toggle_wanted = Some(toggle);
                                return;
                            }
                            if !matches!(r, Ok(Next::Same)) || children == 0 || self.driver.waiting() {
                                return self.answered(r);
                            }
                            return self.toggle(toggle);
                        }
                        let s = self.state(id, rev);
                        match code {
                            // A node already open (the same id twice, or under itself) is not
                            // opened again: open nodes form a tree, never a cycle.
                            KeyCode::Right if children > 0 && !s.open.contains_key(&node) => _ = s.open.insert(node, (parent, index, children)),
                            KeyCode::Left if s.open.remove(&node).is_none() => {
                                // On a closed node: up to its parent.
                                if let Some(p) = parent
                                    && let Some(&(pp, pi, _)) = s.open.get(&p)
                                {
                                    s.cursor = row_of(s, pp, pi);
                                }
                            }
                            _ => {}
                        }
                        let n = tree_rows(s, roots);
                        keep_in_sight(s, n);
                    }
                    _ => rows_key(self.state(id, rev), code, n),
                }
            }
            B::Picture { regions, .. } => {
                let n = part(&view.regions, regions).len() as u32;
                let s = self.state(id, rev);
                match code {
                    KeyCode::Right | KeyCode::Down if n > 0 => s.x = (s.x.min(n - 1) + 1) % n,
                    KeyCode::Left | KeyCode::Up if n > 0 => s.x = (s.x.min(n - 1) + n - 1) % n,
                    KeyCode::Enter if n > 0 => {
                        let r = s.x.min(n - 1);
                        self.send(Event::Pick(id, Target::Region(r)));
                    }
                    _ => {}
                }
            }
            B::Pager { current, .. } => match code {
                KeyCode::Left | KeyCode::PageUp => self.send(Event::Step(id, Step::By(-1))),
                KeyCode::Right | KeyCode::PageDown => self.send(Event::Step(id, Step::By(1))),
                KeyCode::Home => self.send(Event::Step(id, Step::First)),
                KeyCode::End => self.send(Event::Step(id, Step::Last)),
                KeyCode::Enter => self.send(Event::Pick(id, Target::Item(*current))),
                _ => {}
            },
            B::Timeline { current, .. } => {
                let page = self.state(id, rev).page.max(1) as i64;
                match code {
                    KeyCode::Up | KeyCode::Left => self.send(Event::Step(id, Step::By(-1))),
                    KeyCode::Down | KeyCode::Right => self.send(Event::Step(id, Step::By(1))),
                    KeyCode::PageUp => self.send(Event::Step(id, Step::By(-page))),
                    KeyCode::PageDown => self.send(Event::Step(id, Step::By(page))),
                    KeyCode::Home => self.send(Event::Step(id, Step::First)),
                    KeyCode::End => self.send(Event::Step(id, Step::Last)),
                    KeyCode::Enter => self.send(Event::Pick(id, Target::Item(*current))),
                    _ => {}
                }
            }
            // A board that steps (`GridKeys::Step`): the arrows walk the game, as the old views'.
            B::Grid { keys: GridKeys::Step, .. } => match code {
                KeyCode::Left => self.send(Event::Step(id, Step::By(-1))),
                KeyCode::Right => self.send(Event::Step(id, Step::By(1))),
                KeyCode::Up => self.send(Event::Step(id, Step::Aside(-1))),
                KeyCode::Down => self.send(Event::Step(id, Step::Aside(1))),
                KeyCode::Home => self.send(Event::Step(id, Step::First)),
                KeyCode::End => self.send(Event::Step(id, Step::Last)),
                // Enter picks the position shown (a game: plays the engine line stepped through).
                KeyCode::Enter => self.send(Event::Pick(id, Target::Item(0))),
                _ => {}
            },
            B::Grid { columns, rows, .. } => {
                let (w, h) = ((*columns).min(64), (*rows).min(64));
                let s = self.state(id, rev);
                match code {
                    KeyCode::Left => s.x = s.x.saturating_sub(1),
                    KeyCode::Right => s.x = s.x.saturating_add(1).min(w.saturating_sub(1)),
                    KeyCode::Up => s.y = s.y.saturating_sub(1),
                    KeyCode::Down => s.y = s.y.saturating_add(1).min(h.saturating_sub(1)),
                    KeyCode::Home => s.x = 0,
                    KeyCode::End => s.x = w.saturating_sub(1),
                    KeyCode::PageUp => s.y = 0,
                    KeyCode::PageDown => s.y = h.saturating_sub(1),
                    KeyCode::Enter if w > 0 && h > 0 => {
                        let at = Target::Cell(s.x.min(w - 1), s.y.min(h - 1));
                        self.send(Event::Pick(id, at));
                    }
                    _ => {}
                }
            }
            B::Buttons { buttons } => {
                let bs = part(&view.buttons, buttons);
                let n = bs.len() as u32;
                let s = self.state(id, rev);
                match code {
                    KeyCode::Left | KeyCode::Up if n > 0 => s.x = s.x.min(n - 1).saturating_sub(1),
                    KeyCode::Right | KeyCode::Down if n > 0 => s.x = s.x.saturating_add(1).min(n - 1),
                    KeyCode::Home => s.x = 0,
                    KeyCode::End => s.x = n.saturating_sub(1),
                    KeyCode::Enter if n > 0 => {
                        let b = bs[s.x.min(n - 1) as usize].id.clone();
                        self.press(&b);
                    }
                    _ => {}
                }
                // What the button with the cursor does, on the status line (#1358).
                if let Some(b) = n.checked_sub(1).map(|last| &bs[self.state(id, rev).x.min(last) as usize])
                    && !b.tip.is_empty()
                {
                    self.said = Some(b.tip.clone());
                }
            }
            B::Choice { id: cid, options, chosen, .. } => {
                let n = view.texts(options).len() as u32;
                let to = match code {
                    KeyCode::Left | KeyCode::Up => chosen.checked_sub(1),
                    KeyCode::Right | KeyCode::Down => chosen.checked_add(1).filter(|&c| c < n),
                    // Enter goes round the options, as r went round the games view's results.
                    KeyCode::Enter if n > 0 => Some(chosen.saturating_add(1) % n),
                    KeyCode::Home => Some(0),
                    KeyCode::End => n.checked_sub(1),
                    _ => None,
                };
                if let Some(to) = to.filter(|&to| to != *chosen && to < n) {
                    let cid = view.text(*cid).to_string();
                    self.send(Event::Choose(&cid, to));
                }
            }
            B::Tabs { labels, children, shown } => {
                let n = view.texts(labels).len().min(part(&view.children, children).len()) as u32;
                let key = tabs_key(&view, labels);
                let built_in = self.plugin.is_none();
                let chosen = self.chosen_tab(id, rev, *shown);
                let at = tab_shown(chosen, *shown, &key, built_in).min(n.saturating_sub(1));
                let s = self.state(id, rev);
                let to = match code {
                    KeyCode::Left if n > 0 => (at + n - 1) % n,
                    KeyCode::Right if n > 0 => (at + 1) % n,
                    _ => return,
                };
                (s.tab, s.tab_at) = (Some(to), rev);
                if built_in {
                    CHOSEN_TABS.with_borrow_mut(|c| c.insert(key, to));
                }
            }
            _ => {}
        }
    }

    /// A block Tab stops at, once however often it is drawn.
    fn takes_focus(&mut self, id: u32) {
        if !self.order.contains(&id) {
            self.order.push(id);
        }
    }

    /// `s`: sorted by the next column, or the same one the other way.
    fn sort(&mut self, id: u32, columns: u32, sorted: Option<(u32, bool)>) {
        if columns == 0 {
            return;
        }
        let (c, desc) = match sorted {
            None => (0, false),
            Some((c, false)) => (c, true),
            Some((c, true)) => (c.saturating_add(1) % columns, false),
        };
        self.send(Event::Sort(id, c, desc));
    }

    /// Opens or closes a tree's node Enter was on, and keeps the cursor in sight.
    fn toggle(&mut self, t: Toggle) {
        let Some(s) = self.states.get_mut(&t.id).filter(|s| s.revision == t.rev && s.open.contains_key(&t.node) == t.was_open) else { return };
        if s.open.remove(&t.node).is_none() {
            s.open.insert(t.node, (t.parent, t.index, t.children));
        }
        let n = tree_rows(s, t.roots);
        keep_in_sight(s, n);
    }

    /// The first hit of a text just searched, its own line among them.
    fn go_to_first_hit(&mut self) {
        if self.driver.waiting() {
            return;
        }
        let Some(id) = self.search_wanted.take() else { return };
        // A PDF page's text is there once the draw has fetched its new page (`draw_pager`).
        let Some(rev) = self.placed(id).map(|(_, p)| p.revision) else { return self.search_wanted = Some(id) };
        let c = match self.driver.fetch(id, rev, Want::Hits(0..pv::MAX_HITS), now()) {
            Ok(c) => c,
            // Still on its way: asked again when it has come.
            Err(Error::Stopped) if self.driver.waiting() => return self.search_wanted = Some(id),
            // A session that does not search says nothing.
            Err(_) => return,
        };
        let s = self.state(id, rev);
        if let Some(&h) = c.hits.first() {
            s.cursor = h;
            s.top = h.saturating_sub(s.page / 2);
            s.to_match = true;
            s.hits = Some(c.hits);
        } else {
            self.said = Some(t!("preview.no_more_hits"));
        }
    }

    /// N and Shift+N: the next or the last row or line that matches the block's query.
    fn next_hit(&mut self, id: u32, rev: u32, forward: bool, _count: u64) {
        if self.state(id, rev).hits.is_none() {
            // shortcut: the first MAX_HITS hits only; fetch further ranges when a block needs more.
            let hits = match self.driver.fetch(id, rev, Want::Hits(0..pv::MAX_HITS), now()) {
                Ok(c) => c.hits,
                Err(Error::Stale) => return self.refresh(),
                // Still on its way: gone to when it comes, not dropped.
                Err(Error::Stopped) if self.driver.waiting() => return self.hit_wanted = Some((id, rev, forward)),
                Err(e) => return self.failed(e),
            };
            self.state(id, rev).hits = Some(hits);
        }
        let s = self.state(id, rev);
        let hits = s.hits.as_deref().unwrap_or(&[]);
        let at = if forward { hits.iter().copied().find(|&h| h > s.cursor) } else { hits.iter().rev().copied().find(|&h| h < s.cursor) };
        match at {
            Some(h) => {
                s.cursor = h;
                s.to_match = true;
                if h < s.top || h >= s.top.saturating_add(s.page.max(1)) {
                    s.top = h.saturating_sub(s.page / 2);
                }
            }
            None => self.said = Some(t!("preview.no_more_hits")),
        }
    }

    /// A link: a web address asks first, with the whole address; anything else goes back.
    fn follow(&mut self, link: String) {
        if weblink::is_web(&link) {
            // Shown as it opens, with its ASCII host first (`preview::weblink`); one that cannot
            // be shown safely does not open, and says why.
            match weblink::web_link(&link) {
                Some(w) => {
                    self.link = Some(w.href);
                    self.link_host = w.host;
                    self.link_fits = false;
                    self.link_at = Instant::now();
                }
                None => self.said = Some(t!("preview.link_refused")),
            }
        } else {
            self.send(Event::Follow(&link));
        }
    }

    // ------------------------------------------------------------ drawing

    /// The question where a new file from a file inside an archive goes, on Compare's info line.
    fn ask_where(&mut self) {
        let Some((s, cmp)) = &mut self.proposal else { return };
        let Some(a) = s.archived() else { return };
        let archive = crate::ui::printable(&a.archive.file_name().unwrap_or_default().to_string_lossy()).into_owned();
        let ask = match &self.asking_where {
            Some(Some(dir)) => format!("{}: {dir}▏", t!("chess.save_folder")),
            _ if a.writable => t!("chess.save_where_in", "archive" => archive),
            _ => t!("chess.save_where", "archive" => archive),
        };
        cmp.set_ask(ask);
    }

    /// A key while Save asks where: b or Enter beside the archive, f a folder typed, i inside
    /// it (when it can be written), Esc back to the difference.
    fn where_key(&mut self, key: Key) -> Outcome {
        let writable = self.proposal.as_ref().and_then(|(s, _)| s.archived()).is_some_and(|a| a.writable);
        let to = match (&mut self.asking_where, key.code) {
            (Some(Some(_)) | Some(None), KeyCode::Esc) => {
                self.asking_where = None;
                if let Some((s, cmp)) = &mut self.proposal {
                    let who = self.plugin.clone().unwrap_or_else(|| self.title.clone());
                    cmp.set_ask(t!("propose.ask", "who" => who, "summary" => s.summary.clone()));
                }
                return Outcome::Stay;
            }
            (Some(Some(dir)), KeyCode::Enter) => Some(place::Place::Folder(std::path::PathBuf::from(dir.as_str()))),
            (Some(Some(dir)), KeyCode::Backspace) => {
                dir.pop();
                None
            }
            (Some(Some(dir)), KeyCode::Char(c)) if !key.ctrl && !key.alt => {
                dir.push(c);
                None
            }
            (Some(None), KeyCode::Enter | KeyCode::Char('b')) => Some(place::Place::Beside),
            (Some(None), KeyCode::Char('i')) if writable => Some(place::Place::Inside),
            (Some(None), KeyCode::Char('f')) => {
                self.asking_where = Some(Some(String::new()));
                None
            }
            _ => None,
        };
        match to {
            Some(to) => {
                self.asking_where = None;
                self.decide_to(true, to)
            }
            None => {
                self.ask_where();
                Outcome::Stay
            }
        }
    }

    /// Save or Discard of the change proposed: written (or not), and the session told which.
    fn decide(&mut self, save: bool) -> Outcome {
        self.decide_to(save, place::Place::Beside)
    }

    /// As `decide`, a new file from a file inside an archive put `to` where the user chose. Save is
    /// made on a thread of its own, which the app takes (`take_saving`) and answers with `saved`.
    fn decide_to(&mut self, save: bool, to: place::Place) -> Outcome {
        self.asking_where = None;
        let Some((s, _)) = self.proposal.take() else { return Outcome::Stay };
        if save {
            let saving = Saving::start(s, to);
            self.saving = Some(saving.line());
            self.save = Some(saving);
            return Outcome::Save;
        }
        s.discard();
        self.said = Some(t!("propose.discarded"));
        self.told_decided(false);
        Outcome::Stay
    }

    /// The session hears whether its change was saved; what was said stays.
    fn told_decided(&mut self, saved: bool) {
        let r = self.driver.decided(saved, now());
        let said = self.said.take();
        self.answered(r);
        self.said = self.said.take().or(said);
    }

    /// The save the user asked for, at work, for the app to wait for.
    pub fn take_saving(&mut self) -> Option<Saving> {
        self.save.take()
    }

    pub fn is_saving(&self) -> bool {
        self.saving.is_some()
    }

    /// The line shown while the save is at work.
    pub fn say_saving(&mut self, line: String) {
        self.saving = Some(line);
    }

    /// The save has ended: said, the session told, and its record for the app's Undo; none when
    /// nothing was saved.
    /// A held save key's time taken from now: a stall (a save, a slow plugin) between its
    /// repeats is no gap a new press would leave.
    fn restamp(&mut self) {
        if let Some((_, t)) = &mut self.save_key {
            *t = now();
        }
    }

    pub fn saved(&mut self, r: Result<propose::Saved, String>) -> Option<coxswain_core::undo::Record> {
        self.restamp();
        self.saving = None;
        let (said, record) = match r {
            Ok(done) => {
                // The session's own change is what it reads from now on.
                if let Some(seen) = done.seen {
                    self.seen = Some(seen);
                }
                (done.said, Some(done.record))
            }
            Err(why) => (why, None),
        };
        self.said = Some(said);
        self.told_decided(record.is_some());
        record
    }

    pub fn draw(&mut self, f: &mut Frame, theme: &Theme) {
        self.waited = false;
        if let Some((_, cmp)) = &mut self.proposal {
            return cmp.draw(f, theme);
        }
        let area = f.area();
        let base = sty(&theme.panel);
        let bg = base.bg.unwrap_or(Color::Reset);
        let title = if self.view.title.is_empty() { format!(" {} ", self.title) } else { format!(" {} · {} ", self.title, self.view.title) };
        let frame = Block::default().borders(Borders::ALL).border_type(BorderType::Double).border_style(sty(&theme.border).bg(bg)).style(base).title(Line::from(title).centered());
        f.render_widget(Clear, area);
        let inner = frame.inner(area);
        f.render_widget(frame, area);
        let [body, info, foot] = Layout::vertical([Constraint::Min(1), Constraint::Length(1), Constraint::Length(1)]).areas(inner);
        let pen = Pen::new(theme);
        self.order.clear();
        // Before the first draw has found the blocks that take the focus: the first of them.
        if self.focus.is_none() {
            self.focus = first_focus(self.view.blocks.iter().filter(|p| takes_focus(&p.block, &self.view)).map(|p| (p.id, &p.block)));
        }
        if let Some(why) = self.capped() {
            let text = format!("{why}\n\n{}: Enter", pv::Label::OpenAgain.text());
            f.render_widget(Paragraph::new(text).style(base).wrap(Wrap { trim: false }).centered(), body);
        } else {
            let view = self.view.clone();
            self.covered = self.view.ask.is_some() || self.link.is_some();
            if !view.blocks.is_empty() {
                self.draw_block(f.buffer_mut(), &pen, &view, 0, body, 0);
            }
        }
        self.boards.finish(f.buffer_mut(), body);
        if self.boards.pictures_unshown() && self.said.is_none() {
            self.said = Some(t!("chess.pictures_none"));
        }
        if let Some(g) = self.gfx.as_mut() {
            g.finish(f.buffer_mut());
        }
        // Drawn, and nothing on its way: a block searched that is not here is not coming.
        if !self.driver.waiting() && self.search_wanted.is_some_and(|id| self.placed(id).is_none()) {
            self.search_wanted = None;
        }
        // A fetch refused while a call is out is asked again on a later draw, still the user's.
        if !self.driver.waiting() {
            self.moved = false;
        }
        if self.focus.is_none_or(|f| !self.order.contains(&f)) {
            let placed: Vec<_> = self.order.iter().filter_map(|&id| self.placed(id)).collect();
            self.focus = first_focus(placed.iter().map(|(_, p)| (p.id, &p.block))).or_else(|| self.order.first().copied());
        }
        // The focus is drawn after the order is known: the focused block's frame is marked.
        let info_text = match (&self.typing, &self.said) {
            _ if self.saving.is_some() => self.saving.clone().unwrap_or_default(),
            (Some(Typing::Prompt { prompt, value, .. }), _) => format!("{prompt} {value}▏"),
            (Some(Typing::Query { value, .. }), _) => format!("{} {value}▏", t!("preview.filter")),
            (Some(Typing::Line { value, .. }), _) => format!("{}: {value}▏", t!("viewer.go_to_line")),
            (Some(Typing::File { prompt, value }), Some(s)) => format!("{s} · {prompt} {value}▏"),
            (Some(Typing::File { prompt, value }), None) => format!("{prompt} {value}▏"),
            (None, _) if self.staging => t!("preview.staging", "what" => self.plugin.clone().unwrap_or_else(|| self.title.clone())),
            (None, Some(s)) => s.clone(),
            (None, None) if self.driver.waiting() => t!("status.busy", "what" => self.plugin.clone().unwrap_or_else(|| self.title.clone())),
            (None, None) => self.view.status.clone(),
        };
        f.render_widget(Paragraph::new(fit(&info_text, info.width as usize)).style(base), info);
        // On a line with parts to pick, Enter chooses one of them.
        let enter = if self.on_parts() { t!("preview.key.span") } else { t!("preview.key.pick") };
        // In a table ← → scroll its columns sideways: said first, where it applies (#1561).
        let columns = if self.table_focused() { format!("← → {}  ", t!("preview.key.columns")) } else { String::new() };
        // Long lines cut at the edge: ← → scroll them, said first, where it applies (#1571).
        let sideways = if self.lines_cut() { format!("← → {}  ", t!("preview.key.sideways")) } else { String::new() };
        let keys = format!("{columns}{sideways}Tab {}  Enter {enter}  {} {}  Esc {}", t!("preview.key.next_block"), self.help_key, t!("preview.this_preview"), t!("preview.key.close"));
        f.render_widget(Paragraph::new(fit(&keys, foot.width as usize)).style(faint(theme).bg(bg)), foot);
        if let Some((q, options)) = self.view.ask.as_ref().filter(|_| self.driver.stopped().is_none()) {
            let items: Vec<String> = options.iter().map(|o| symbol_label(o)).collect();
            // As wide as its longest option, 16 at least, within the screen however narrow; the
            // question wrapped above the options, the options scrolled to the one chosen.
            let most = (area.width.saturating_sub(4) as usize).max(1);
            let w = items.iter().map(|s| s.width()).chain([q.width().min(60)]).max().unwrap_or(10).max(16).min(most) as u16 + 4;
            let inner = w.saturating_sub(2) as usize;
            let question: Vec<String> = crate::ui::wrap(q, inner).into_iter().take(8).collect();
            let room = (area.height.saturating_sub(4) as usize).saturating_sub(question.len() + 1).max(1);
            let first = self.asking.saturating_sub(room.saturating_sub(1));
            let shown = items.len().saturating_sub(first).min(room);
            let h = (question.len() + 1 + shown + 2).min(usize::from(area.height)) as u16;
            let r = crate::ui::centered(area, w, h);
            let mut text: Vec<Line> = question.into_iter().map(Line::from).collect();
            text.push(Line::from(""));
            for (i, o) in items.iter().enumerate().skip(first).take(shown) {
                let st = if i == self.asking { sty(&theme.cursor) } else { sty(&theme.dialog) };
                text.push(Line::styled(fit(&format!(" {o}"), inner), st));
            }
            f.render_widget(Clear, r);
            f.render_widget(Paragraph::new(text).style(sty(&theme.dialog)).block(Block::default().borders(Borders::ALL).border_style(sty(&theme.dialog_border))), r);
        }
        if let Some(url) = &self.link {
            let text = t!("preview.open_link", "url" => url, "by" => self.plugin.clone().unwrap_or_else(|| self.title.clone()));
            let w = area.width.saturating_sub(4).min(100);
            let inner = w.saturating_sub(2) as usize;
            let mut lines = crate::ui::wrap(&self.link_host, inner.max(1));
            lines.extend(crate::ui::wrap(&text, inner.max(1)));
            // Enter opens it only when every line of it was on screen, whole.
            self.link_fits = inner >= 20 && lines.len() + 2 <= usize::from(area.height) && lines.iter().all(|l| l.width() <= inner);
            let r = crate::ui::centered(area, w, (lines.len().min(1000) as u16).saturating_add(2));
            f.render_widget(Clear, r);
            f.render_widget(Paragraph::new(lines.join("\n")).style(sty(&theme.dialog)).block(Block::default().borders(Borders::ALL).border_style(sty(&theme.dialog_border))), r);
        }
    }

    fn draw_block(&mut self, buf: &mut Buffer, pen: &Pen, view: &Rc<View>, index: usize, area: Rect, depth: usize) {
        let Some(p) = view.blocks.get(index).cloned() else { return };
        if area.width == 0 || area.height == 0 || depth > DEEPEST {
            return;
        }
        let (id, rev) = (p.id, p.revision);
        let focused = self.focus == Some(id);
        // Children of a container come after it: no cycle can be drawn.
        let child = |c: u32| (c as usize > index).then_some(c as usize);
        match &p.block {
            B::Split { across, children, shares } => {
                // No more children than cells to draw them in.
                let room = usize::from(if *across { area.width } else { area.height });
                let kids: Vec<usize> = part(&view.children, children).iter().filter_map(|&c| child(c)).take(room).collect();
                if kids.is_empty() {
                    return;
                }
                let sh = part(&view.shares, shares);
                let share = |i: usize| sh.get(i).map_or(1, |&s| u16::from(s.max(1)));
                // Down a column, a block that needs few lines (a note, a choice, the buttons, the
                // fields) gets the lines it needs, and no fewer than its share, up to a third of
                // the column: on a short screen a game's heading and its moves both stay in view.
                let total: u32 = (0..kids.len()).map(|i| u32::from(share(i))).sum::<u32>().max(1);
                let fixed: Vec<Option<u16>> = kids
                    .iter()
                    .enumerate()
                    .map(|(i, &k)| {
                        if *across {
                            return None;
                        }
                        let rows = (u32::from(area.height) * u32::from(share(i)) / total) as u16;
                        // A wide chart (a graph over a game) gets its share, and never fewer rows
                        // than it needs to be read: six of half blocks, its tip and its frame (#1615).
                        if let Some(B::Picture { width, height, regions, .. }) = view.blocks.get(k).map(|p| &p.block)
                            && width > height
                            && is_chart((*width, *height), part(&view.regions, regions))
                        {
                            return Some(rows.max(CHART_ROWS).min(area.height));
                        }
                        let most = rows.max(area.height / 3).max(1);
                        self.natural_height(view, k, area.width).map(|n| n.clamp(1, most))
                    })
                    .collect();
                // A share of 0: the room the child draws in, one line for a row of buttons or a
                // choice that says nothing of its height.
                let cons: Vec<Constraint> = (0..kids.len())
                    .map(|i| match (fixed[i], sh.get(i)) {
                        (Some(n), _) => Constraint::Length(n),
                        (None, Some(0)) if matches!(view.blocks[kids[i]].block, B::Buttons { .. } | B::Choice { .. }) => Constraint::Length(1),
                        (None, _) => Constraint::Fill(share(i)),
                    })
                    .collect();
                // Frames only where the rest has room for them: two lines each.
                let fills = fixed.iter().filter(|f| f.is_none()).count() as u16;
                let rest = area.height.saturating_sub(fixed.iter().flatten().sum());
                let frames = *across || fills == 0 || rest / fills >= 5;
                let areas = if *across { Layout::horizontal(cons).split(area) } else { Layout::vertical(cons).split(area) };
                for (k, a) in kids.into_iter().zip(areas.iter()) {
                    if frames {
                        self.framed(buf, pen, view, k, *a, depth + 1);
                    } else {
                        self.draw_block(buf, pen, view, k, *a, depth + 1);
                    }
                }
            }
            B::Tabs { labels, children, shown } => {
                self.takes_focus(id);
                let names = view.texts(labels);
                let kids = part(&view.children, children);
                let n = names.len().min(kids.len()) as u32;
                let built_in = self.plugin.is_none();
                let chosen = self.chosen_tab(id, rev, *shown);
                let at = tab_shown(chosen, *shown, &tabs_key(view, labels), built_in).min(n.saturating_sub(1));
                let mut x = area.x;
                for (i, name) in names.iter().take(n as usize).enumerate() {
                    let st = if i as u32 == at { if focused { pen.cursor } else { pen.marked } } else { pen.base };
                    let label = format!(" {name} ");
                    x = buf.set_stringn(x, area.y, &label, (area.right().saturating_sub(x)) as usize, st).0.saturating_add(1);
                }
                if let Some(k) = kids.get(at as usize).and_then(|&c| child(c)) {
                    let rest = Rect { y: area.y + 1, height: area.height.saturating_sub(1), ..area };
                    self.draw_block(buf, pen, view, k, rest, depth + 1);
                }
            }
            B::Note { lines } => {
                let text: Vec<Line> = part(&view.lines, lines).iter().map(|l| pen.line(l)).collect();
                Paragraph::new(text).style(pen.base).wrap(Wrap { trim: false }).render_into(area, buf);
            }
            B::Fields { pairs, roles } => {
                let ps = part(&view.pairs, pairs);
                let rs = part(&view.roles, roles);
                let name_w = ps.iter().map(|(n, _)| n.width()).max().unwrap_or(0).min(area.width as usize / 3);
                for (i, (n, v)) in ps.iter().take(area.height as usize).enumerate() {
                    let y = area.y + i as u16;
                    buf.set_stringn(area.x, y, fit(n, name_w), name_w, pen.dim);
                    let vx = area.x + name_w as u16 + 1;
                    // A value in its role (an expired date in red), plain otherwise.
                    let st = rs.get(i).map_or(pen.base, |&r| pen.role(r));
                    buf.set_stringn(vx, y, fit(&printable(v), area.right().saturating_sub(vx) as usize), area.right().saturating_sub(vx) as usize, st);
                }
            }
            B::Text { lines, language, wrap, header } => {
                self.takes_focus(id);
                let n = lines.get();
                let lang = view.text(*language).to_string();
                let header = header.map(|h| printable(view.text(h)).into_owned());
                self.draw_text(buf, pen, id, rev, n, &lang, *wrap, header.as_deref(), area, focused);
            }
            B::Bytes { file, range } => {
                self.takes_focus(id);
                self.draw_bytes(buf, pen, id, rev, *file, range.clone(), area, focused);
            }
            B::Table { columns, rows, sorted, .. } => {
                self.takes_focus(id);
                let cols = view.texts(columns).to_vec();
                self.draw_table(buf, pen, id, rev, &cols, rows.get(), *sorted, area, focused);
            }
            B::Tree { columns, roots, .. } => {
                self.takes_focus(id);
                let cols = view.texts(columns).to_vec();
                self.draw_tree(buf, pen, id, rev, &cols, roots.get(), area, focused);
            }
            B::Picture { width, height, source, alt, regions } => {
                let regs = part(&view.regions, regions).to_vec();
                if !regs.is_empty() {
                    self.takes_focus(id);
                }
                self.draw_picture(buf, pen, id, rev, (*width, *height), source, view.text(*alt), &regs, area, focused);
            }
            B::Pager { pages, current } => {
                self.takes_focus(id);
                let head = t!("preview.page_of", "n" => current.saturating_add(1), "count" => Count::label(*pages));
                let st = if focused { pen.cursor } else { pen.header };
                buf.set_stringn(area.x, area.y, fit(&format!("‹ {head} ›"), area.width as usize), area.width as usize, st);
                let rest = Rect { y: area.y + 1, height: area.height.saturating_sub(1), ..area };
                let shown = self.state(id, rev).page_shown.as_ref().filter(|(n, _)| n == current).map(|(_, v)| v.clone());
                let page = match shown {
                    Some(v) => Some(v),
                    None => self.fetch(id, rev, Want::Page(*current)).and_then(|c| c.page).map(|v| {
                        let v = Rc::new(v);
                        self.state(id, rev).page_shown = Some((*current, v.clone()));
                        v
                    }),
                };
                // A page holds no pager of its own.
                if let Some(page) = page
                    && !page.blocks.iter().any(|b| matches!(b.block, B::Pager { .. }))
                    && !page.blocks.is_empty()
                {
                    self.go_to_first_hit();
                    self.draw_block(buf, pen, &page, 0, rest, depth + 1);
                }
            }
            B::Timeline { steps, current } => {
                self.takes_focus(id);
                self.draw_timeline(buf, pen, id, rev, steps.get(), *current, area, focused);
            }
            B::Grid { on, keys, columns, rows, cells, column_labels, row_labels, arrows } => {
                self.takes_focus(id);
                // A board that steps has no cursor to show.
                let focused = focused && *keys == GridKeys::Cursor;
                let g = GridView {
                    on: *on,
                    w: (*columns).min(64),
                    h: (*rows).min(64),
                    cells: part(&view.cells, cells),
                    columns: view.texts(column_labels),
                    rows: view.texts(row_labels),
                    arrows: part(&view.arrows, arrows),
                };
                let s = self.state(id, rev);
                let cursor = (s.x, s.y);
                if !self.boards.draw(buf, pen, &g, cursor, focused, area) {
                    draw_grid(buf, pen, &g, cursor, focused, area);
                }
            }
            B::Buttons { buttons } => {
                self.takes_focus(id);
                let at = self.state(id, rev).x;
                // On as many lines as they need: none is cut at the block's edge.
                let bs = part(&view.buttons, buttons);
                let labels: Vec<String> = bs.iter().map(|b| self.button_label(b)).collect();
                for (i, (b, (row, x))) in bs.iter().zip(lay_out(&labels, area.width)).enumerate() {
                    if row >= area.height {
                        break;
                    }
                    let st = match (focused && i as u32 == at, b.enabled) {
                        (true, _) => pen.cursor,
                        (false, true) => pen.base,
                        (false, false) => pen.dim,
                    };
                    buf.set_stringn(area.x + x, area.y + row, &labels[i], area.width.saturating_sub(x) as usize, st);
                }
            }
            B::Choice { label, options, chosen, .. } => {
                self.takes_focus(id);
                let mut x = buf.set_stringn(area.x, area.y, format!("{}: ", view.text(*label)), area.width as usize, pen.base).0;
                for (i, o) in view.texts(options).iter().enumerate() {
                    let st = if i as u32 == *chosen { if focused { pen.cursor } else { pen.marked } } else { pen.base };
                    if x >= area.right() {
                        break;
                    }
                    x = buf.set_stringn(x, area.y, format!(" {o} "), area.right().saturating_sub(x) as usize, st).0.saturating_add(1);
                }
            }
            B::Media { range, mime, alt, .. } => {
                let size = crate::ui::size(range.end.saturating_sub(range.start));
                let text = t!("preview.media", "alt" => view.text(*alt), "kind" => view.text(*mime), "size" => size);
                Paragraph::new(text).style(pen.base).wrap(Wrap { trim: false }).render_into(area, buf);
            }
            B::Web { .. } => {
                Paragraph::new(pv::Label::DesktopOnly.text()).style(pen.dim).centered().render_into(area, buf);
            }
        }
    }

    /// A button as the buttons block shows it: its key, when it has one, then its label.
    fn button_label(&self, b: &Button) -> String {
        match self.key_of(b) {
            Some(k) => format!("[{}] {}", k, b.label),
            None => format!("[{}]", b.label),
        }
    }

    /// The lines a block needs at `width` when it needs few (a note, a choice, buttons, fields):
    /// none for a block that takes what it is given.
    fn natural_height(&self, view: &View, index: usize, width: u16) -> Option<u16> {
        let p = view.blocks.get(index)?;
        let n = match &p.block {
            B::Note { lines } => part(&view.lines, lines).iter().map(|l| crate::ui::wrap(&plain(l), usize::from(width)).len().max(1)).sum(),
            B::Buttons { buttons } => {
                let labels: Vec<String> = part(&view.buttons, buttons).iter().map(|b| self.button_label(b)).collect();
                lay_out(&labels, width).last().map_or(0, |&(row, _)| usize::from(row) + 1)
            }
            B::Choice { .. } => 1,
            B::Fields { pairs, .. } => part(&view.pairs, pairs).len(),
            _ => return None,
        };
        Some(n.min(usize::from(u16::MAX)) as u16)
    }

    /// A child of a split, in a frame of its own; the focused one's frame in the accent.
    fn framed(&mut self, buf: &mut Buffer, pen: &Pen, view: &Rc<View>, index: usize, area: Rect, depth: usize) {
        let Some(p) = view.blocks.get(index) else { return };
        let plain = matches!(p.block, B::Note { .. } | B::Fields { .. } | B::Buttons { .. } | B::Choice { .. });
        if plain || area.height < 3 {
            return self.draw_block(buf, pen, view, index, area, depth);
        }
        let style = if self.focus == Some(p.id) { pen.accent } else { pen.dim };
        let b = Block::default().borders(Borders::ALL).border_style(style);
        let inner = b.inner(area);
        ratatui::widgets::Widget::render(b, area, buf);
        self.draw_block(buf, pen, view, index, inner, depth);
    }

    /// Fetches `want` of a block for a draw: the user's after a key, else a redraw's. None when
    /// the view went stale (it is taken again) or the session is stopped.
    fn fetch(&mut self, id: u32, rev: u32, want: Want) -> Option<Chunk> {
        let r = if self.moved { self.driver.fetch(id, rev, want, now()) } else { self.driver.refetch(id, rev, want) };
        match r {
            Ok(c) => Some(c),
            Err(Error::Stale) => {
                self.refresh();
                None
            }
            Err(e) => {
                self.failed(e);
                None
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_text(&mut self, buf: &mut Buffer, pen: &Pen, id: u32, rev: u32, n: u64, lang: &str, wrap: bool, header: Option<&str>, area: Rect, focused: bool) {
        let numbers = self.numbers;
        // The header line above the lines (a log's column names), past the numbers and cut with
        // the lines.
        let (head, area) = match header {
            Some(h) if area.height > 1 => (Some((h, area)), Rect { y: area.y + 1, height: area.height - 1, ..area }),
            _ => (None, area),
        };
        let h = area.height as u64;
        let s = self.state(id, rev);
        s.page = h;
        keep_in_sight(s, n);
        // Fetched when a line on screen is missing: the screen and a screen's margin each way. A
        // text that wraps and goes to its move shown (below) is fetched whole, as the desktop
        // app does, when it is not long: the move may be anywhere in it.
        let follows = wrap && s.followed != Some((area.width, h)) && n <= WRAP_MOST;
        if !s.lines.covers(&shown(s, h, n)) || follows && !s.lines.covers(&(0..n)) {
            let want = if follows { 0..n } else { window(s.top, h, n, pv::MAX_LINES) };
            if let Some(c) = self.fetch(id, rev, Want::Lines(want.clone())) {
                let s = self.state(id, rev);
                s.lines = Window::new(want, c.lines.into_iter().map(untabbed).collect());
                s.numbers = c.numbers;
                s.marks = c.marks.into_iter().collect();
            }
        }
        let s = self.state(id, rev);
        // No numbers where they would leave no room for the text. A line's own number (a file's
        // line under a filter) where the session gives one, else its row's.
        let wrap = s.wrap.unwrap_or(wrap);
        s.widest = s.widest.max(s.numbers.iter().copied().max().unwrap_or(0)).max(n);
        let widest = s.widest;
        let gutter = Some(widest.max(1).to_string().len() + 1).filter(|&g| numbers && g * 2 <= area.width as usize).unwrap_or(0);
        if let Some((h, at)) = head {
            let shown: String = h.chars().skip(if wrap { 0 } else { skipped(h.chars(), s.left) }).collect();
            let w = (at.width as usize).saturating_sub(gutter);
            buf.set_stringn(at.x + gutter as u16, at.y, fit(&shown, w), w, pen.header);
        }
        if s.within_of != s.cursor {
            (s.within, s.within_of) = (0, s.cursor);
        }
        s.tall = 0;
        let w = (area.width as usize).saturating_sub(gutter);
        // The row of `l` holding the first run in `role`.
        let row_of = |l: &Styled, role: Role| {
            let k = l.iter().position(|x| x.role == role)?;
            let at: usize = l[..k].iter().map(|x| printable(&x.text).chars().count()).sum();
            let mut seen = 0;
            Some(by_columns(&pen.cells(l), w).iter().take_while(|c| {
                seen += c.len();
                seen <= at
            }).count())
        };
        // A text that wraps goes to its move shown once for each revision and size (a game's
        // move text, #1458). Focused, only a text with parts to pick does: a move was picked.
        let size = (area.width, h);
        if wrap && w > 0 && s.followed != Some(size) && s.lines.covers(&if n <= WRAP_MOST { 0..n } else { shown(s, h, n) }) {
            s.followed = Some(size);
            let parts = |r: u64| s.marks.keys().any(|t| matches!(t, Target::Span(q, _) if *q == r));
            let found = s.lines.asked.clone().find_map(|r| Some((r, row_of(s.lines.get(r)?, Role::Match)?))).filter(|&(r, _)| !focused || parts(r));
            // A search on its way to the screen comes first.
            if let Some((r, k)) = found.filter(|_| !s.to_match) {
                s.cursor = r;
                keep_in_sight(s, n);
                (s.within, s.within_of) = ((k + 1).saturating_sub(h as usize), r);
            }
        }
        // Wrapped lines take more rows than one each: the top moves down until the cursor's line
        // fits, so ↓ and PgDn keep the cursor on screen (#1572).
        if wrap && w > 0 && s.cursor > s.top {
            let mut rows: std::collections::VecDeque<usize> = (s.top..=s.cursor).map(|r| s.lines.get(r).map_or(1, |l| by_columns(&pen.cells(l), w).len().max(1))).collect();
            let mut total: usize = rows.iter().sum();
            while total > h as usize && rows.len() > 1 {
                total -= rows.pop_front().unwrap_or(0);
                s.top += 1;
            }
        }
        let syntax = (!lang.is_empty()).then(|| crate::viewer::syntaxes().find_syntax_by_token(lang)).flatten();
        // shortcut: highlighting starts afresh at the window's first line, so a comment opened
        // above it is not known; the text block's own renderer (part J) keeps points.
        let mut point = syntax.map(crate::viewer::Point::new);
        let mut slots = crate::viewer::Slots::new();
        let mut y = area.y;
        // The lines fetched above the screen, to carry the highlighting's state: at most a
        // screen of them.
        if let Some(p) = point.as_mut() {
            for i in s.lines.asked.start.max(s.top.saturating_sub(h))..s.top.min(s.lines.asked.end) {
                if let Some(l) = s.lines.get(i) {
                    crate::viewer::paint(p, &plain(l), &mut slots);
                }
            }
        }
        // A line taller than the block is scrolled row by row (`text_key`); a search's hit far
        // down it is shown.
        let mut skip = 0;
        if wrap && w > 0
            && let Some(l) = s.lines.get(s.cursor)
        {
            s.tall = by_columns(&pen.cells(l), w).len().saturating_sub(h as usize);
            // A hit that is the move shown keeps that role.
            if std::mem::take(&mut s.to_match)
                && let Some(k) = row_of(l, Role::Hit).or_else(|| row_of(l, Role::Match))
            {
                s.within = (k + 1).saturating_sub(h as usize);
            }
            s.within = s.within.min(s.tall);
            if s.top == s.cursor {
                skip = s.within;
            }
        }
        let top = s.top;
        let mut row = s.top;
        let cols = |l: &Styled| pen.cells(l).iter().map(|c| unicode_width::UnicodeWidthChar::width(c.0).unwrap_or(0)).sum::<usize>();
        // → stops where the longest line on screen ends at the edge, as a table stops at its last
        // column; only once every line on screen has come, so a scroll keeps its place.
        let longest = (top..n.min(top + h)).map(|r| s.lines.get(r).map(cols)).collect::<Option<Vec<_>>>().map(|v| v.into_iter().max().unwrap_or(0));
        if let Some(l) = longest {
            s.left = s.left.min(l.saturating_sub(w));
        }
        let cut = !wrap && (s.left > 0 || longest.unwrap_or(0) > w);
        while y < area.bottom() && row < n {
            let line = s.lines.get(row).cloned().unwrap_or_default();
            let line = match point.as_mut() {
                Some(p) if line.iter().all(|r| r.role == Role::Plain && r.link.is_none()) => {
                    crate::viewer::paint(p, &plain(&line), &mut slots).into_iter().map(|(slot, text)| Run { text, role: role_of_slot(slot), link: None }).collect()
                }
                _ => line,
            };
            let mark = s.marks.get(&Target::Row(row)).copied().unwrap_or_default();
            let cur = focused && row == s.cursor;
            if gutter > 0 {
                let no = row.checked_sub(s.lines.asked.start).and_then(|k| s.numbers.get(k as usize)).copied().unwrap_or(row + 1);
                buf.set_stringn(area.x, y, format!("{no:>width$} ", width = gutter - 1), gutter, pen.dim);
            }
            let mut cells = pen.cells(&line);
            // The part chosen to pick, on the cursor's line: underlined and reversed.
            if let Some(k) = s.span.filter(|_| cur).map(|k| k as usize).filter(|&k| k < line.len()) {
                let from: usize = line[..k].iter().map(|r| printable(&r.text).chars().count()).sum();
                let len = printable(&line[k].text).chars().count();
                for c in cells.iter_mut().skip(from).take(len) {
                    c.1 = c.1.add_modifier(Modifier::UNDERLINED | Modifier::BOLD | Modifier::REVERSED);
                }
            }
            if !wrap {
                let k = skipped(cells.iter().map(|c| c.0), s.left);
                cells.drain(..k);
            }
            let mut chunks: Vec<&[(char, Style)]> = if wrap && w > 0 { by_columns(&cells, w) } else { vec![&cells[..]] };
            if row == top {
                chunks.drain(..skip.min(chunks.len().saturating_sub(1)));
            }
            for (k, chunk) in chunks.iter().enumerate() {
                if y >= area.bottom() {
                    break;
                }
                put(buf, area.x + gutter as u16, y, chunk, w, pen.row(cur, mark));
                if k + 1 < chunks.len() {
                    y += 1;
                }
            }
            if chunks.is_empty() {
                put(buf, area.x + gutter as u16, y, &[], w, pen.row(cur, mark));
            }
            y += 1;
            row += 1;
        }
        s.cut = cut;
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_bytes(&mut self, buf: &mut Buffer, pen: &Pen, id: u32, rev: u32, file: u32, range: Range<u64>, area: Rect, focused: bool) {
        let end = self.files.size(file).map_or(range.start, |size| range.end.min(size));
        let len = end.saturating_sub(range.start);
        let n = len.div_ceil(16);
        let h = area.height as u64;
        let s = self.state(id, rev);
        s.page = h;
        keep_in_sight(s, n);
        let want = window(s.top, h, n, 4096);
        if !s.bytes.covers(&shown(s, h, n)) {
            let from = range.start + want.start * 16;
            let count = ((want.end - want.start) * 16).min(end.saturating_sub(from));
            let mut bytes = vec![];
            let read = self.files.open(file).and_then(|mut r| {
                r.seek(SeekFrom::Start(from))?;
                r.take(count).read_to_end(&mut bytes)
            });
            if let Err(e) = read {
                self.said = Some(e.to_string());
            }
            // Rows asked for, 16 bytes each: what came, at most that (the read is cut to it).
            self.state(id, rev).bytes = Window { asked: want, items: bytes };
        }
        let s = self.state(id, rev);
        // A row is 75 characters: in a narrower part ← → scroll it, 8 at a time, to its end (#1571).
        const ROW: usize = 75;
        s.left = s.left.min(ROW.saturating_sub(area.width as usize));
        s.cut = ROW > area.width as usize;
        for (i, row) in (s.top..n.min(s.top + h)).enumerate() {
            // A row the last read did not reach (it failed) shows empty.
            let at = row.checked_sub(s.bytes.asked.start).and_then(|k| usize::try_from(k).ok()).and_then(|k| k.checked_mul(16)).unwrap_or(usize::MAX);
            let chunk = s.bytes.items.get(at..at.saturating_add(16).min(s.bytes.items.len())).unwrap_or(&[]);
            let hex: String = chunk.iter().map(|b| format!("{b:02x} ")).collect();
            let text: String = chunk.iter().map(|&b| if b.is_ascii_graphic() || b == b' ' { b as char } else { '.' }).collect();
            let line = format!("{:08x}  {hex:<48} {text}", range.start + row * 16);
            let line = line.get(s.left..).unwrap_or("");
            let st = pen.row(focused && row == s.cursor, Marks::NONE);
            buf.set_stringn(area.x, area.y + i as u16, fit(&line, area.width as usize), area.width as usize, st);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_table(&mut self, buf: &mut Buffer, pen: &Pen, id: u32, rev: u32, cols: &[String], n: u64, sorted: Option<(u32, bool)>, area: Rect, focused: bool) {
        let h = area.height.saturating_sub(1) as u64;
        let s = self.state(id, rev);
        s.page = h;
        keep_in_sight(s, n);
        if !s.rows.covers(&shown(s, h, n)) {
            let want = window(s.top, h, n, pv::MAX_ROWS);
            if let Some(c) = self.fetch(id, rev, Want::Rows(want.clone())) {
                let s = self.state(id, rev);
                s.rows = Window::new(want, c.rows);
                s.marks = c.marks.into_iter().collect();
            }
        }
        let s = self.state(id, rev);
        let left = s.left.min(cols.len().saturating_sub(1));
        // Each column as wide as what shows of it, 40 at most; the last takes the rest.
        let shown: Vec<&Vec<Styled>> = (s.top..n.min(s.top + h)).filter_map(|r| s.rows.get(r)).collect();
        let mut widths: Vec<usize> = (0..cols.len())
            .map(|c| {
                let cells = shown.iter().filter_map(|r| r.get(c)).map(|l| l.iter().map(|r| r.text.width()).sum::<usize>());
                cells.chain([cols[c].width() + 2]).max().unwrap_or(1).clamp(1, 40)
            })
            .collect();
        if let Some(last) = widths.last_mut() {
            *last = (*last).max(area.width as usize);
        }
        let mut x = area.x;
        for (c, name) in cols.iter().enumerate().skip(left) {
            if x >= area.right() {
                break;
            }
            let arrow = match sorted {
                Some((sc, d)) if sc as usize == c => if d { " ▼" } else { " ▲" },
                _ => "",
            };
            let w = widths[c].min(area.right().saturating_sub(x) as usize);
            buf.set_stringn(x, area.y, fit(&format!("{name}{arrow}"), w), w, pen.header);
            x += w as u16 + 1;
        }
        for (i, row) in (s.top..n.min(s.top + h)).enumerate() {
            let y = area.y + 1 + i as u16;
            let mark = s.marks.get(&Target::Row(row)).copied().unwrap_or_default();
            let st = pen.row(focused && row == s.cursor, mark);
            buf.set_stringn(area.x, y, " ".repeat(area.width as usize), area.width as usize, st);
            let cells = s.rows.get(row);
            let mut x = area.x;
            for (c, w) in widths.iter().enumerate().skip(left) {
                if x >= area.right() {
                    break;
                }
                let w = (*w).min(area.right().saturating_sub(x) as usize);
                let line = cells.and_then(|r| r.get(c)).cloned().unwrap_or_else(|| if cells.is_none() { vec![Run { text: "…".into(), ..Run::default() }] } else { vec![] });
                put_cell(buf, x, y, &pen.cells(&line), w, st);
                x += w as u16 + 1;
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_tree(&mut self, buf: &mut Buffer, pen: &Pen, id: u32, rev: u32, cols: &[String], roots: u64, area: Rect, focused: bool) {
        let h = area.height.saturating_sub(1) as u64;
        let s = self.state(id, rev);
        s.page = h;
        let n = tree_rows(s, roots);
        keep_in_sight(s, n);
        let rows = flatten(s, roots, s.top, h as usize);
        // What is missing, by parent: one fetch each, of the range on screen and a margin.
        let mut need: HashMap<Option<u64>, (u64, u64, u64)> = HashMap::new();
        for &(parent, index, _) in &rows {
            if s.kids.get(&parent).is_some_and(|w| w.covers(&(index..index + 1))) {
                continue;
            }
            let count = if parent.is_none() { roots } else { s.open.get(&parent.unwrap_or_default()).map_or(0, |o| o.2) };
            let e = need.entry(parent).or_insert((index, index + 1, count));
            e.0 = e.0.min(index);
            e.1 = e.1.max(index + 1);
        }
        for (parent, (a, b, count)) in need {
            let want = window(a, b - a, count, pv::MAX_NODES);
            let asked = want.clone();
            if let Some(c) = self.fetch(id, rev, Want::Children(parent, want)) {
                let s = self.state(id, rev);
                // A node's count as it came: an open node keeps the rows it said it has.
                s.kids.insert(parent, Window::new(asked, c.nodes));
                // Marks of every parent's nodes, kept to a bound.
                if s.marks.len() > MOST_ITEMS {
                    s.marks.clear();
                }
                s.marks.extend(c.marks);
            } else {
                return;
            }
        }
        let s = self.state(id, rev);
        let label_w = (area.width as usize).saturating_sub(cols.len().saturating_mul(12)).max(area.width as usize / 2);
        // The columns that fit beside the label, each 12 wide.
        let fits = (area.width as usize).saturating_sub(label_w) / 12;
        let col_x = |c: usize| area.x + (label_w + c * 12) as u16;
        buf.set_stringn(area.x, area.y, fit("", label_w), label_w, pen.header);
        for (c, name) in cols.iter().take(fits).enumerate() {
            let x = col_x(c);
            {
                buf.set_stringn(x, area.y, fit(&format!(" {name}"), 12), area.right().saturating_sub(x) as usize, pen.header);
            }
        }
        for (i, &(parent, index, depth)) in rows.iter().enumerate() {
            let y = area.y + 1 + i as u16;
            let row = s.top + i as u64;
            let node = s.kids.get(&parent).and_then(|w| w.get(index));
            let mark = node.and_then(|n| s.marks.get(&Target::Node(n.id))).copied().unwrap_or_default();
            let st = pen.row(focused && row == s.cursor, mark);
            buf.set_stringn(area.x, y, " ".repeat(area.width as usize), area.width as usize, st);
            let Some(node) = node else {
                buf.set_stringn(area.x, y, "…", 1, st);
                continue;
            };
            let sign = match (node.children > 0, s.open.contains_key(&node.id)) {
                (false, _) => "  ",
                (true, false) => "▸ ",
                (true, true) => "▾ ",
            };
            let indent = format!("{}{sign}", "  ".repeat(depth.min(32)));
            let mut cells: Vec<(char, Style)> = indent.chars().map(|c| (c, st)).collect();
            cells.extend(pen.cells(&node.label));
            put_cell(buf, area.x, y, &cells, label_w, st);
            for (c, v) in node.cells.iter().take(cols.len().min(fits)).enumerate() {
                let x = col_x(c);
                {
                    let text = format!("{:>11}", printable(v));
                    buf.set_stringn(x, y, fit(&format!(" {text}"), 12), area.right().saturating_sub(x) as usize, st);
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_timeline(&mut self, buf: &mut Buffer, pen: &Pen, id: u32, rev: u32, n: u64, current: u64, area: Rect, focused: bool) {
        let h = area.height as u64;
        let s = self.state(id, rev);
        s.page = h;
        s.cursor = current.min(n.saturating_sub(1));
        keep_in_sight(s, n);
        if !s.lines.covers(&shown(s, h, n)) {
            let want = window(s.top, h, n, pv::MAX_LINES);
            if let Some(c) = self.fetch(id, rev, Want::Lines(want.clone())) {
                self.state(id, rev).lines = Window::new(want, c.lines);
            }
        }
        let s = self.state(id, rev);
        for (i, step) in (s.top..n.min(s.top + h)).enumerate() {
            let cur = step == current;
            let st = match (cur, focused) {
                (true, true) => pen.cursor,
                (true, false) => pen.marked,
                _ => pen.base,
            };
            let mut cells: Vec<(char, Style)> = format!("{:>5} ", step + 1).chars().map(|c| (c, if cur { st } else { pen.dim })).collect();
            cells.extend(pen.cells(&s.lines.get(step).cloned().unwrap_or_default()));
            put_cell(buf, area.x, area.y + i as u16, &cells, area.width as usize, st);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_picture(&mut self, buf: &mut Buffer, pen: &Pen, id: u32, rev: u32, size: (u32, u32), source: &PictureSource, alt: &str, regions: &[Region], area: Rect, focused: bool) {
        let tip_row = u16::from(!regions.is_empty());
        let pic_area = Rect { height: area.height.saturating_sub(tip_row), ..area };
        if self.state(id, rev).picture.is_none() {
            // Read and decoded by the app's few picture threads, never while it draws (#1466): one
            // done within a frame is drawn at once, a slower one when a later draw finds it done
            // (the view is busy meanwhile, so the app draws again).
            // Until it comes, its alt text (or "Reading…") stands in its place, as in the desktop
            // app: a plugin's SVG can take its 2 seconds on the session's thread (#1634).
            let waiting = |buf: &mut Buffer| {
                let text = if alt.is_empty() { t!("preview.reading") } else { alt.to_string() };
                Paragraph::new(text).style(pen.dim).wrap(Wrap { trim: false }).render_into(pic_area, buf)
            };
            let fresh = self.state(id, rev).decoding.is_none();
            if fresh {
                // A fetch that failed, or is still out on the session's thread, is tried again on
                // the next draw; only what does not decode is kept as no picture.
                let Ok(job) = self.decode(id, rev, size, source) else { return waiting(buf) };
                // Its state replaced (a new revision) or dropped: the job is no longer wanted.
                self.state(id, rev).decoding = Some(decoder::decode(job));
            }
            // One picture a draw is waited for, about a frame; the rest come with later draws.
            let wait = if fresh && !std::mem::replace(&mut self.waited, true) { DECODE_WAIT } else { Duration::ZERO };
            if !self.state(id, rev).decoded(wait) {
                return waiting(buf);
            }
        }
        // Kitty's or sixel pictures where the terminal shows them, unless a dialog covers them
        // or the picture has parts to pick (marked on the half blocks).
        // Taken out only while it draws (the borrow of the picture's state), and always put back:
        // dropping it would take its pictures out of the terminal.
        if !self.covered && regions.is_empty()
            && let Some(mut g) = self.gfx.take()
        {
            let s = self.state(id, rev);
            let drawn = match s.picture.as_ref().and_then(|p| p.image.as_ref()) {
                Some(img) => {
                    let key = u64::from(rev) << 32 | u64::from(img.width()) << 16 | u64::from(img.height());
                    g.image(buf, id, key, img, pic_area, pen.base.bg.unwrap_or(Color::Reset))
                }
                None => false,
            };
            self.gfx = Some(g);
            if drawn {
                return;
            }
        }
        let s = self.state(id, rev);
        let Some(pic) = s.picture.as_mut() else { return };
        let Some(img) = &pic.image else {
            let text = t!("preview.no_picture", "alt" => alt);
            return Paragraph::new(text).style(pen.dim).wrap(Wrap { trim: false }).render_into(area, buf);
        };
        let (w, h) = (pic_area.width, pic_area.height);
        if pic.drawn.as_ref().is_none_or(|(at, _)| *at != (w, h)) {
            pic.drawn = Some(((w, h), fit_pixels(img, u32::from(w), u32::from(h) * 2, is_chart(size, regions))));
        }
        let Some((_, small)) = &pic.drawn else { return };
        let (pw, ph) = small.dimensions();
        let ox = pic_area.x + (w.saturating_sub(pw as u16)) / 2;
        for cy in 0..ph.div_ceil(2) {
            for cx in 0..pw {
                let top = small.get_pixel(cx, cy * 2);
                let bottom = if cy * 2 + 1 < ph { *small.get_pixel(cx, cy * 2 + 1) } else { image::Rgba([0, 0, 0, 0]) };
                let colour = |p: &image::Rgba<u8>, under: Color| if p[3] < 128 { under } else { Color::Rgb(p[0], p[1], p[2]) };
                let under = pen.base.bg.unwrap_or(Color::Reset);
                if let Some(cell) = buf.cell_mut((ox + cx as u16, pic_area.y + cy as u16)) {
                    cell.set_char('▀').set_fg(colour(top, under)).set_bg(colour(&bottom, under));
                }
            }
        }
        // The region under the cursor, reversed, and its tip under the picture.
        if focused && !regions.is_empty() {
            let r = &regions[s.x.min(regions.len() as u32 - 1) as usize];
            let (iw, ih) = (size.0.max(1) as u64, size.1.max(1) as u64);
            let sx = |x: u32| ox as u64 + x as u64 * pw as u64 / iw;
            let sy = |y: u32| pic_area.y as u64 + y as u64 * ph as u64 / ih / 2;
            let (x0, y0) = (sx(r.rect.0), sy(r.rect.1));
            let (x1, y1) = (sx(r.rect.0.saturating_add(r.rect.2)).max(x0 + 1), sy(r.rect.1.saturating_add(r.rect.3)).max(y0 + 1));
            for y in y0..y1.min(pic_area.bottom() as u64) {
                for x in x0..x1.min(pic_area.right() as u64) {
                    if let Some(cell) = buf.cell_mut((x as u16, y as u16)) {
                        cell.modifier.insert(Modifier::REVERSED);
                    }
                }
            }
            buf.set_stringn(area.x, area.bottom() - 1, fit(&r.tip, area.width as usize), area.width as usize, pen.marked);
        }
    }

    /// What makes a picture's pixels, on a thread: a range of a file read and decoded, or the
    /// session's PNG tiles (fetched here) decoded and put together. Its answer is none for what
    /// does not decode; an error here when a fetch failed (try again later).
    fn decode(&mut self, id: u32, rev: u32, size: (u32, u32), source: &PictureSource) -> Result<decoder::Job, ()> {
        match source {
            PictureSource::File { file, range, .. } => {
                let (files, file, range) = (self.files.clone(), *file, range.clone());
                Ok(Box::new(move |stop| {
                    if stop.load(std::sync::atomic::Ordering::Relaxed) {
                        return None;
                    }
                    let len = range.end.saturating_sub(range.start).min(PICTURE_BYTES);
                    let mut bytes = vec![];
                    files.open(file).and_then(|mut r| {
                        r.seek(SeekFrom::Start(range.start))?;
                        r.take(len).read_to_end(&mut bytes)
                    }).ok()?;
                    if stop.load(std::sync::atomic::Ordering::Relaxed) {
                        return None;
                    }
                    // An SVG file (a drawing, a GPX map): drawn by resvg, nothing it names read.
                    // `pictures::svg` draws one at a time and refuses a second: the decoders take
                    // turns, so neither is refused.
                    decode(&bytes, PICTURE_SIDE).or_else(|| {
                        static SVG: std::sync::Mutex<()> = std::sync::Mutex::new(());
                        let _one = SVG.lock().unwrap_or_else(|e| e.into_inner());
                        crate::pictures::svg(&bytes, KEEP)
                    })
                }))
            }
            PictureSource::Tiles(None) => {
                let tile = self.fetch(id, rev, Want::Tile(0, 0, 0)).ok_or(())?.tile;
                Ok(Box::new(move |_| decode(&tile, PICTURE_SIDE)))
            }
            PictureSource::Tiles(Some(n)) => {
                let n = (*n).clamp(16, PICTURE_SIDE);
                let (w, h) = (size.0.clamp(1, PICTURE_SIDE), size.1.clamp(1, PICTURE_SIDE));
                // The largest level that is at most MOST_TILES tiles and CANVAS pixels a side: the
                // terminal shows few pixels, and the size is the session's word.
                let mut level = 0;
                while level < 14 && ((w >> level).div_ceil(n) * (h >> level).div_ceil(n) > MOST_TILES || (w >> level) > CANVAS || (h >> level) > CANVAS) {
                    level += 1;
                }
                let (lw, lh) = ((w >> level).max(1), (h >> level).max(1));
                if lw > CANVAS || lh > CANVAS {
                    return Ok(Box::new(|_| None));
                }
                let mut tiles = vec![];
                for row in 0..lh.div_ceil(n) {
                    for col in 0..lw.div_ceil(n) {
                        tiles.push((col, row, self.fetch(id, rev, Want::Tile(level, col, row)).ok_or(())?.tile));
                    }
                }
                Ok(Box::new(move |stop| {
                    let mut canvas = image::RgbaImage::new(lw, lh);
                    for (col, row, tile) in tiles {
                        if stop.load(std::sync::atomic::Ordering::Relaxed) {
                            return None;
                        }
                        // A tile is n × n at most (and no larger than the canvas): a larger one is
                        // refused while it is decoded.
                        if let Some(t) = decode(&tile, n.min(CANVAS)) {
                            image::imageops::overlay(&mut canvas, &t, i64::from(col * n), i64::from(row * n));
                        }
                    }
                    Some(canvas)
                }))
            }
        }
    }
}

/// A picture's bytes decoded, at most `side` pixels a side and the limits; none for a kind not
/// decoded here.
fn decode(bytes: &[u8], side: u32) -> Option<image::RgbaImage> {
    // The crates' decoders are other people's code, and the bytes a user's file: a panic is no picture.
    std::panic::catch_unwind(|| decode_in(bytes, side)).ok().flatten()
}

fn decode_in(bytes: &[u8], side: u32) -> Option<image::RgbaImage> {
    let mut r = image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format().ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(side);
    limits.max_image_height = Some(side);
    limits.max_alloc = Some(PICTURE_PIXELS * 4);
    r.limits(limits);
    let img = r.decode().ok()?;
    (img.width() <= side && img.height() <= side && u64::from(img.width()) * u64::from(img.height()) <= PICTURE_PIXELS).then(|| img.to_rgba8())
}

/// The fewest rows a wide chart is given down a column, its frame and tip included.
const CHART_ROWS: u16 = 9;

/// Whether a picture is a chart drawn to fill its area (#1615): a bar at least eight times as tall
/// as it is wide whose parts to pick span its whole height (an evaluation bar), or a picture split
/// into two or more columns to pick, each its whole height (a graph over a game). A photo keeps its
/// proportions, even with one part to pick that covers it all, and so does a map.
fn is_chart(size: (u32, u32), regions: &[Region]) -> bool {
    let (w, h) = size;
    let full_height = !regions.is_empty() && regions.iter().all(|r| r.rect.1 == 0 && r.rect.3 >= h);
    let bar = h >= w.saturating_mul(8);
    let columns = regions.len() >= 2 && regions.iter().all(|r| r.rect.2 < w);
    full_height && (bar || columns)
}

/// The picture scaled to fit `w` × `h` pixels, its sides in proportion, or to fill them for a
/// chart: a bar one column wide beside a board, or a graph a few rows high, is unreadable in
/// proportion.
fn fit_pixels(img: &image::RgbaImage, w: u32, h: u32, chart: bool) -> image::RgbaImage {
    let (iw, ih) = img.dimensions();
    if iw == 0 || ih == 0 || w == 0 || h == 0 {
        return image::RgbaImage::new(0, 0);
    }
    if chart {
        return image::imageops::resize(img, w, h, image::imageops::FilterType::Triangle);
    }
    let scale = (w as f64 / iw as f64).min(h as f64 / ih as f64);
    let (nw, nh) = (((iw as f64 * scale) as u32).clamp(1, w), ((ih as f64 * scale) as u32).clamp(1, h));
    image::imageops::thumbnail(img, nw, nh)
}

/// Whether a block takes the focus (Tab stops at it).
fn takes_focus(b: &B, view: &View) -> bool {
    match b {
        B::Picture { regions, .. } => !part(&view.regions, regions).is_empty(),
        B::Note { .. } | B::Fields { .. } | B::Media { .. } | B::Web { .. } | B::Split { .. } => false,
        _ => true,
    }
}

/// The block the focus starts on: the first past rows of tabs and choices, so ↓ and PgDn scroll
/// at once (#1572); the first of all when there is no other. Those rows take ← and → only while
/// they have the focus: **Shift+Tab** (or **Tab**, as the key line says) reaches them.
fn first_focus<'a>(mut blocks: impl Iterator<Item = (u32, &'a B)> + Clone) -> Option<u32> {
    let row = |b: &B| matches!(b, B::Tabs { .. } | B::Choice { .. });
    blocks.clone().find(|(_, b)| !row(b)).or_else(|| blocks.next()).map(|(id, _)| id)
}

/// The items on screen: `h` rows from the top, within `n`.
/// The parts of line `row` the session marked pickable (`Target::Span`), left to right.
fn pickable(s: &State, row: u64) -> Vec<u32> {
    let mut k: Vec<u32> = s.marks.iter().filter_map(|(t, m)| match t {
        Target::Span(r, k) if *r == row && m.contains(Marks::PICKABLE) => Some(*k),
        _ => None,
    }).collect();
    k.sort_unstable();
    k
}

fn shown(s: &State, h: u64, n: u64) -> Range<u64> {
    s.top.min(n)..s.top.saturating_add(h).min(n)
}

/// How many of `chars` a line scrolled `left` columns sideways leaves out: those before the
/// column, a wide character over it, and the marks that go with them. Columns, not characters, so
/// wide characters and combining marks scroll as the clamp and the cut count them (#1571).
fn skipped(chars: impl Iterator<Item = char>, left: usize) -> usize {
    if left == 0 {
        return 0;
    }
    let mut col = 0;
    let mut n = 0;
    for c in chars {
        let cw = unicode_width::UnicodeWidthChar::width(c).unwrap_or(0);
        if col >= left && cw > 0 {
            return n;
        }
        col += cw;
        n += 1;
    }
    n
}

/// A line's characters cut into rows of `w` columns, wide letters counted as two: at a space or
/// after a wide letter, a word cut only when it is wider than the row (#1572). A space past the
/// row's end stays on it, unseen, so a row never starts with the space that broke it. A mark that
/// joins the letter before it (a combining mark, a zero-width joiner) and closing CJK punctuation
/// stay with that letter; a word after nothing but spaces is cut there, not moved to a row of its own.
fn by_columns(cells: &[(char, Style)], w: usize) -> Vec<&[(char, Style)]> {
    let width = |c: char| unicode_width::UnicodeWidthChar::width(c).unwrap_or(0);
    let space = |c: char| c == ' ' || c == '\t';
    let closing = |c: char| matches!(c, '。' | '、' | '，' | '」' | '』' | '）');
    let mut out = vec![];
    let joined = |i: usize| i > 0 && cells[i - 1].0 == '\u{200d}';
    // `brk`: where a row may end, after the last space or wide letter; `cluster`: where the last
    // letter began that no zero-width joiner ties to the one before it.
    let (mut start, mut col, mut brk, mut cluster, mut i) = (0, 0, 0, 0, 0);
    while let Some(&(c, _)) = cells.get(i) {
        let cw = width(c);
        if cw > 0 && !joined(i) {
            cluster = i;
        }
        if cw > 0 && col + cw > w && i > start && !space(c) {
            let indent = cells[start..brk.max(start)].iter().all(|&(c, _)| space(c));
            let at = if brk > start && !indent { brk } else if cluster > start { cluster } else { i };
            out.push(&cells[start..at]);
            start = at;
            col = cells[at..i].iter().map(|&(c, _)| width(c)).sum();
            continue;
        }
        col += cw;
        let next = cells.get(i + 1).map(|&(c, _)| c);
        if space(c) || cw > 1 && next.is_some_and(|n| width(n) > 0 && !closing(n)) {
            brk = i + 1;
        }
        i += 1;
    }
    out.push(&cells[start..]);
    out
}

/// The range of items to fetch for `h` rows from `top`: a screen before and after as a margin,
/// `most` at most, within `n`.
fn window(top: u64, h: u64, n: u64, most: u64) -> Range<u64> {
    let h = h.max(1);
    let a = top.saturating_sub(h).min(n);
    let b = top.saturating_add(h.saturating_mul(2)).min(n).min(a.saturating_add(most));
    a..b
}

/// Up, Down, Page Up, Page Down, Home and End on rows: the cursor moves, the rows follow it.
fn rows_key(s: &mut State, code: KeyCode, n: u64) {
    let last = n.saturating_sub(1);
    let page = s.page.max(1);
    s.cursor = match code {
        KeyCode::Up => s.cursor.saturating_sub(1),
        KeyCode::Down => s.cursor.saturating_add(1).min(last),
        KeyCode::PageUp => s.cursor.saturating_sub(page),
        KeyCode::PageDown => s.cursor.saturating_add(page).min(last),
        KeyCode::Home => 0,
        KeyCode::End => last,
        _ => return,
    };
    keep_in_sight(s, n);
}

/// A text block's keys: in a line taller than the block the arrows and Page Up and Down scroll its
/// rows first; a line come to from below starts at its end.
fn text_key(s: &mut State, code: KeyCode, n: u64) {
    let (page, within) = ((s.page.max(1) as usize), s.within.min(s.tall));
    let within = match code {
        KeyCode::Down if within < s.tall => within + 1,
        KeyCode::PageDown if within < s.tall => (within + page).min(s.tall),
        KeyCode::Up if within > 0 => within - 1,
        KeyCode::PageUp if within > 0 => within.saturating_sub(page),
        _ => {
            let from = s.cursor;
            rows_key(s, code, n);
            s.to_match = false;
            if s.cursor != from || matches!(code, KeyCode::Home | KeyCode::End) {
                // The draw keeps it within the line's rows.
                s.within = if matches!(code, KeyCode::Up | KeyCode::PageUp | KeyCode::End) { usize::MAX } else { 0 };
                (s.within_of, s.tall) = (s.cursor, 0);
            }
            return;
        }
    };
    s.within = within;
}

fn keep_in_sight(s: &mut State, n: u64) {
    let page = s.page.max(1);
    s.cursor = s.cursor.min(n.saturating_sub(1));
    if s.cursor < s.top {
        s.top = s.cursor;
    } else if s.cursor >= s.top.saturating_add(page) {
        s.top = s.cursor + 1 - page;
    }
    s.top = s.top.min(n.saturating_sub(page.min(n)));
}

// ---------------------------------------------------------------- trees

/// The deepest level a tree draws (the roots are 0); nodes below it are neither drawn nor
/// counted, so every counted row can be reached.
const TREE_DEEPEST: usize = 64;

/// The rows a node's open children add below it, its own children counted; `depth` is the
/// level they are drawn at.
fn below(s: &State, node: u64, count: u64, depth: usize) -> u64 {
    if depth > TREE_DEEPEST {
        return 0;
    }
    s.open.iter().filter(|(_, (p, _, _))| *p == Some(node)).fold(count, |n, (&id, &(_, _, c))| n.saturating_add(below(s, id, c, depth + 1)))
}

/// All the rows of a tree: its roots and the children of every open node.
fn tree_rows(s: &State, roots: u64) -> u64 {
    s.open.iter().filter(|(_, (p, _, _))| p.is_none()).fold(roots, |n, (&id, &(_, _, c))| n.saturating_add(below(s, id, c, 1)))
}

/// The open children of `parent`, by their index.
fn open_under(s: &State, parent: Option<u64>) -> Vec<(u64, u64, u64)> {
    let mut v: Vec<(u64, u64, u64)> = s.open.iter().filter(|(_, (p, _, _))| *p == parent).map(|(&id, &(_, i, c))| (i, id, c)).collect();
    v.sort_unstable();
    v
}

/// The rows from `top`, `n` of them, each as (parent, index under it, depth), without reading
/// the rows above: whole stretches with no open node are skipped.
fn flatten(s: &State, roots: u64, top: u64, n: usize) -> Vec<(Option<u64>, u64, usize)> {
    let mut out = vec![];
    let mut skip = top;
    walk(s, None, roots, 0, &mut skip, n, &mut out);
    out
}

fn walk(s: &State, parent: Option<u64>, count: u64, depth: usize, skip: &mut u64, n: usize, out: &mut Vec<(Option<u64>, u64, usize)>) {
    if depth > TREE_DEEPEST {
        return;
    }
    let mut i = 0;
    let open = open_under(s, parent);
    let mut next = open.iter().filter(|o| o.0 < count).peekable();
    while i < count && out.len() < n {
        let o = next.peek().copied().copied();
        // Rows i up to and with the next open node (or to the end).
        let end = o.map_or(count, |o| o.0 + 1).max(i);
        let len = end - i;
        if *skip >= len {
            *skip -= len;
        } else {
            let mut k = i + *skip;
            *skip = 0;
            while k < end && out.len() < n {
                out.push((parent, k, depth));
                k += 1;
            }
        }
        i = end;
        if let Some((_, id, c)) = o {
            next.next();
            let rows = below(s, id, c, depth + 1);
            if *skip >= rows {
                *skip -= rows;
            } else {
                walk(s, Some(id), c, depth + 1, skip, n, out);
            }
        }
    }
}

/// The row of a tree node at `index` under `parent`: the rows before it, counted from the
/// open nodes, none read.
fn row_of(s: &State, parent: Option<u64>, index: u64) -> u64 {
    let mut row = 0u64;
    let (mut parent, mut index) = (parent, index);
    // The level `parent`'s children are drawn at: its open ancestors, itself counted.
    let mut depth = std::iter::successors(parent, |p| s.open.get(p).and_then(|o| o.0)).take(TREE_DEEPEST + 1).count();
    for _ in 0..=TREE_DEEPEST {
        // The siblings before it, and what their open children add.
        let before = open_under(s, parent).into_iter().filter(|o| o.0 < index).fold(index, |n, (_, id, c)| n.saturating_add(below(s, id, c, depth + 1)));
        row = row.saturating_add(before);
        match parent.and_then(|p| s.open.get(&p)) {
            Some(&(pp, pi, _)) => {
                row = row.saturating_add(1);
                (parent, index) = (pp, pi);
                depth = depth.saturating_sub(1);
            }
            None => break,
        }
    }
    row
}

/// The node on a row: its parent, index and depth.
fn locate(s: &State, roots: u64, row: u64) -> Option<(Option<u64>, u64, usize)> {
    flatten(s, roots, row, 1).into_iter().next()
}

// ---------------------------------------------------------------- grids

struct GridView<'a> {
    on: GridOn,
    w: u32,
    h: u32,
    cells: &'a [(String, Marks, Tint)],
    columns: &'a [String],
    rows: &'a [String],
    arrows: &'a [Arrow],
}


/// A symbol as the terminal draws it: the families it knows in their art, any other as its code.
pub fn symbol(s: &str) -> String {
    let (family, code) = s.split_once(':').unwrap_or(("text", s));
    #[cfg(feature = "games")]
    if let Some(k) = boards::kanji(family, code) {
        return k;
    }
    let chess = |c: char| match c.to_ascii_uppercase() {
        'K' => "♚",
        'Q' => "♛",
        'R' => "♜",
        'B' => "♝",
        'N' => "♞",
        'P' => "♟",
        _ => "?",
    };
    let mut cs = code.chars();
    match (family, cs.next(), cs.next()) {
        ("chess", Some('w' | 'b'), Some(p)) => chess(p).to_string(),
        ("go", Some('b'), None) => "●".into(),
        ("go", Some('w'), None) => "○".into(),
        // Backgammon's checkers: both a disc, told apart by their colour (`side`).
        ("backgammon", Some('w' | 'b'), None) => "●".into(),
        ("draughts", Some('w'), Some('K')) => "⛁".into(),
        ("draughts", Some('b'), Some('K')) => "⛃".into(),
        ("draughts", Some('w'), _) => "⛀".into(),
        ("draughts", Some('b'), _) => "⛂".into(),
        _ => printable(code).into_owned(),
    }
}

/// An option of a question as shown: a symbol drawn, then its name.
fn symbol_label(o: &str) -> String {
    match o.split_once(':') {
        Some(("chess" | "go" | "draughts" | "xiangqi" | "shogi", _)) => format!("{} {o}", symbol(o)),
        _ => o.to_string(),
    }
}

/// White's pieces light, Black's dark, whatever the square.
fn side(s: &str) -> Option<bool> {
    let (family, code) = s.split_once(':')?;
    matches!(family, "chess" | "draughts" | "go" | "backgammon").then(|| code.starts_with('w'))
}

fn draw_grid(buf: &mut Buffer, pen: &Pen, g: &GridView<'_>, cursor: (u32, u32), focused: bool, area: Rect) {
    // Row labels as wide as they need (a bridge seat with its player), up to a fifth of the room.
    let label_w = g.rows.iter().map(|r| r.width()).max().unwrap_or(0).min(usize::from(area.width / 5).max(4)) as u16;
    let board = g.cells.iter().any(|(s, _, _)| s.starts_with("chess:") || s.starts_with("draughts:"));
    // A backgammon board (`preview::backgammon`): the points in stripes of the board's two
    // colours, the bar and the trays in the dark one, so both colours of checker show.
    let backgammon = g.cells.iter().any(|(s, _, _)| s.starts_with("backgammon:"));
    let x0 = area.x + label_w + u16::from(label_w > 0);
    let y0 = area.y + u16::from(!g.columns.is_empty());
    // What each cell shows: its symbol drawn, an empty point its crossing.
    let shown: Vec<String> = (0..(g.w * g.h) as usize)
        .map(|i| match g.cells.get(i).map_or("", |c| c.0.as_str()) {
            "" if g.on == GridOn::Points => "┼".to_string(),
            "" => String::new(),
            sym => symbol(sym),
        })
        .collect();
    // Cells as wide as their widest text and a space each side, within the room there is; a
    // longer text (a bridge hand) wraps onto more lines.
    let room = (area.right().saturating_sub(x0) / g.w.max(1) as u16).max(3);
    let cw: u16 = match g.on {
        GridOn::Points => 2,
        GridOn::Cells => (shown.iter().chain(g.columns.iter()).map(|s| s.width()).max().unwrap_or(1).min(200) as u16 + 2).clamp(3, room),
    };
    let lines_of = |s: &str| -> Vec<String> {
        if g.on == GridOn::Points || s.width() + 2 <= cw as usize {
            vec![s.to_string()]
        } else {
            crate::ui::wrap(s, cw as usize - 1)
        }
    };
    for (c, l) in g.columns.iter().take(g.w as usize).enumerate() {
        let x = x0.saturating_add((c as u16).saturating_mul(cw));
        if x < area.right() {
            buf.set_stringn(x, area.y, fit(&format!("{:^w$}", printable(l), w = cw as usize), cw as usize), area.right().saturating_sub(x) as usize, pen.dim);
        }
    }
    let mut y = y0;
    for r in 0..g.h {
        if y >= area.bottom() {
            break;
        }
        let texts: Vec<Vec<String>> = (0..g.w).map(|c| lines_of(&shown[(r * g.w + c) as usize])).collect();
        let height = texts.iter().map(Vec::len).max().unwrap_or(1).clamp(1, 8) as u16;
        if let Some(l) = g.rows.get(r as usize) {
            buf.set_stringn(area.x, y, fit(l, label_w as usize), label_w as usize, pen.dim);
        }
        for c in 0..g.w {
            let x = x0.saturating_add((c as u16).saturating_mul(cw));
            if x.saturating_add(cw) > area.right() {
                break;
            }
            let (sym, marks, tint) = g.cells.get((r * g.w + c) as usize).cloned().unwrap_or_default();
            let square = if backgammon {
                if c == 6 || c == 13 || r == 0 || r + 1 == g.h { pen.dark } else if c % 2 == 0 { pen.light } else { mix(pen.dark, pen.light) }
            } else if board {
                if (r + c) % 2 == 0 { pen.light } else { pen.dark }
            } else {
                pen.base.bg.unwrap_or(Color::Reset)
            };
            // A tint is drawn under the thing, mixed with the square so the piece stays readable.
            let mut st = pen.base.bg(tint_color(tint).map_or(square, |t| mix(t, square)));
            if marks.contains(Marks::LAST) {
                st = st.patch(pen.marked);
            }
            if marks.contains(Marks::SELECTED) {
                st = st.patch(pen.cursor);
            }
            if marks.contains(Marks::HIT) {
                st = st.patch(pen.hit);
            }
            if marks.contains(Marks::ALERT) {
                // A piece keeps its side's colour: its square is tinted, as on a picture's board.
                st = if side(&sym).is_some() { st.bg(mix(ALERT, st.bg.unwrap_or(square))) } else { st.fg(reads(ALERT, st.bg)) };
            }
            // What can be picked (shogi's pieces in hand), as the boards mark it: over the tint.
            #[cfg(feature = "games")]
            if marks.contains(Marks::PICKABLE) {
                let (r, gr, bl) = boards::PICKABLE;
                st = st.bg(mix(Color::Rgb(r, gr, bl), st.bg.unwrap_or(square)));
            }
            // A backgammon board's numbers, dice and cube: dark on the light stripes, light on the dark.
            if backgammon && sym.starts_with("text:") {
                st = st.fg(if square == pen.dark { Color::Rgb(0xf4, 0xf1, 0xea) } else { Color::Rgb(0x16, 0x16, 0x16) }).add_modifier(Modifier::BOLD);
            }
            if let Some(white) = side(&sym) {
                st = st.fg(if white { Color::Rgb(0xf4, 0xf1, 0xea) } else { Color::Rgb(0x16, 0x16, 0x16) }).add_modifier(Modifier::BOLD);
            }
            let mut text = texts[c as usize].clone();
            if text.iter().all(|t| t.is_empty()) && marks.contains(Marks::TARGET) {
                text = vec!["·".into()];
            } else if marks.contains(Marks::TARGET) {
                st = st.add_modifier(Modifier::UNDERLINED);
            }
            if focused && cursor == (c, r) {
                st = st.add_modifier(Modifier::REVERSED);
            }
            if g.on == GridOn::Points {
                let t = fit(&text[0], 1) + if c + 1 < g.w { "─" } else { " " };
                buf.set_stringn(x, y, &t, cw as usize, st);
                continue;
            }
            for k in 0..height {
                if y + k >= area.bottom() {
                    break;
                }
                // Centred; hearts and diamonds red, as cards print them.
                let line = text.get(k as usize).map_or("", String::as_str);
                let pad = (cw as usize).saturating_sub(line.width()) / 2;
                let chars: Vec<(char, Style)> = std::iter::repeat_n((' ', st), pad)
                    .chain(printable(line).chars().map(|ch| (ch, if matches!(ch, '♥' | '♦') { st.fg(Color::Rgb(190, 20, 30)) } else { st })))
                    .collect();
                put_cell(buf, x, y + k, &chars, cw as usize, st);
            }
            #[cfg(feature = "games")]
            if marks.contains(Marks::PICKABLE) {
                boards::pick_mark(buf, Rect::new(x, y, cw, height));
            }
        }
        y = y.saturating_add(height);
    }
    // Arrows as words under the grid: from and to by their labels.
    if !g.arrows.is_empty() {
        let name = |(c, r): (u32, u32)| format!("{}{}", g.columns.get(c as usize).map_or(c.to_string(), |s| s.clone()), g.rows.get(r as usize).map_or(r.to_string(), |s| s.clone()));
        // Each in its tint (the faint colour without one).
        let y = y.saturating_add(1);
        let mut x = area.x;
        for a in g.arrows.iter().take(16) {
            if y >= area.bottom() || x >= area.right() {
                break;
            }
            let st = tint_color(a.tint).map_or(pen.dim, |t| pen.base.fg(reads(t, pen.base.bg)).add_modifier(Modifier::BOLD));
            let text = format!("{}→{}", name(a.from), name(a.to));
            x = buf.set_stringn(x, y, &text, area.right().saturating_sub(x) as usize, st).0.saturating_add(2);
        }
    }
}

// ---------------------------------------------------------------- styles

/// The theme as the blocks use it.
struct Pen {
    base: Style,
    dim: Style,
    header: Style,
    cursor: Style,
    marked: Style,
    hit: Style,
    accent: Style,
    alert: Color,
    light: Color,
    dark: Color,
    roles: [Style; 18],
}

impl Pen {
    fn new(theme: &Theme) -> Pen {
        let base = sty(&theme.panel);
        let fg = |s: &coxswain_core::config::Style| sty(s).fg.map_or(base, |c| base.fg(c));
        let dim = faint(theme).bg(base.bg.unwrap_or(Color::Reset));
        let alert = reads(ALERT, base.bg);
        let roles = [
            base,                                                          // Plain
            sty(&theme.header).bg(base.bg.unwrap_or(Color::Reset)),        // Heading
            dim,                                                           // Dim
            base.add_modifier(Modifier::BOLD),                             // Strong
            base.add_modifier(Modifier::ITALIC),                           // Emphasis
            fg(&theme.executable),                                         // Code
            fg(&theme.symlink).add_modifier(Modifier::UNDERLINED),         // Link
            fg(&theme.symlink),                                            // Keyword
            fg(&theme.git_added),                                          // String
            fg(&theme.search_hit),                                         // Number
            dim.add_modifier(Modifier::ITALIC),                            // Comment
            fg(&theme.git_added),                                          // Added
            fg(&theme.git_deleted),                                        // Removed
            fg(&theme.git_modified),                                       // Changed
            sty(&theme.search_hit),                                        // Match
            sty(&theme.search_hit),                                        // Hit
            fg(&theme.git_modified).add_modifier(Modifier::BOLD),          // Warning
            base.fg(alert).add_modifier(Modifier::BOLD),                   // Error
        ];
        Pen {
            base,
            dim,
            header: sty(&theme.header).bg(base.bg.unwrap_or(Color::Reset)),
            cursor: sty(&theme.cursor),
            marked: sty(&theme.marked),
            hit: sty(&theme.search_hit),
            accent: sty(&theme.accent).bg(base.bg.unwrap_or(Color::Reset)),
            alert,
            // A board's squares: the brown board, in every build (the games module's own colours
            // follow the theme, and are not in a build without it).
            light: Color::Rgb(0xf0, 0xd9, 0xb5),
            dark: Color::Rgb(0xb5, 0x88, 0x63),
            roles,
        }
    }

    fn role(&self, r: Role) -> Style {
        self.roles[r as usize]
    }

    fn line(&self, l: &Styled) -> Line<'static> {
        Line::from(l.iter().map(|r| Span::styled(printable(&r.text).into_owned(), self.role(r.role))).collect::<Vec<_>>())
    }

    /// A line's characters, each with its style; control characters as `?`.
    fn cells(&self, l: &Styled) -> Vec<(char, Style)> {
        l.iter().flat_map(|r| printable(&r.text).chars().map(|c| (c, self.role(r.role))).collect::<Vec<_>>()).collect()
    }

    /// A row's style: the cursor's when on it, else by its marks.
    fn row(&self, cursor: bool, marks: Marks) -> Style {
        if cursor {
            self.cursor
        } else if marks.contains(Marks::SELECTED) {
            self.marked
        } else if marks.contains(Marks::HIT) {
            self.base.patch(self.hit)
        } else if marks.contains(Marks::ALERT) {
            self.base.fg(self.alert)
        } else {
            self.base
        }
    }
}

fn role_of_slot(slot: Option<&str>) -> Role {
    match slot {
        Some("hidden") => Role::Comment,
        Some("git_added") => Role::String,
        Some("search_hit") => Role::Number,
        Some("symlink") => Role::Keyword,
        Some("directory" | "git_modified" | "git_renamed") => Role::Code,
        Some("git_deleted") => Role::Removed,
        _ => Role::Plain,
    }
}

/// Where each of `labels` goes in `width` columns, two apart, a new line when the next would
/// not fit: (line, column). A label wider than the line has a line of its own, cut.
fn lay_out(labels: &[String], width: u16) -> Vec<(u16, u16)> {
    let (mut row, mut x) = (0u16, 0u16);
    labels
        .iter()
        .map(|l| {
            let w = l.width().min(usize::from(u16::MAX)) as u16;
            if x > 0 && x.saturating_add(w) > width {
                (row, x) = (row.saturating_add(1), 0);
            }
            let at = (row, x);
            x = x.saturating_add(w).saturating_add(2);
            at
        })
        .collect()
}

/// A line of a text, its tabs as spaces to the next stop of four columns, as the editor shows
/// them. (In a name a tab is a control character, shown as `?`.) Columns are counted a character at
/// a time, as lines are drawn: joined characters (an emoji family) are as wide as their parts.
fn untabbed(mut l: Styled) -> Styled {
    let wide = |s: &str| s.chars().map(|c| unicode_width::UnicodeWidthChar::width(c).unwrap_or(0)).sum::<usize>();
    let mut col = 0;
    for r in &mut l {
        let mut parts = r.text.split('\t');
        let mut text = parts.next().unwrap_or_default().to_string();
        col += wide(&text);
        for part in parts {
            let to = 4 - col % 4;
            text.extend(std::iter::repeat_n(' ', to));
            text += part;
            col += to + wide(part);
        }
        r.text = text;
    }
    l
}

fn plain(l: &Styled) -> String {
    l.iter().map(|r| r.text.as_str()).collect()
}

fn printable(s: &str) -> std::borrow::Cow<'_, str> {
    crate::ui::printable(s)
}

/// A comment's colours, as the games view drew them: green, red, yellow, and blue for any other.
fn tint_rgb(t: Tint) -> (u8, u8, u8) {
    match t {
        Tint::Green => (21, 160, 27),
        Tint::Red => (220, 30, 30),
        Tint::Yellow => (240, 180, 0),
        _ => (40, 90, 220),
    }
}

/// The same in every theme, whose red and yellow are white in some and alike in others; none for
/// no tint.
fn tint_color(t: Tint) -> Option<Color> {
    let (r, g, b) = tint_rgb(t);
    (t != Tint::None).then_some(Color::Rgb(r, g, b))
}

/// An error's red and a king's in check, before it is made to read on what it stands on.
pub(crate) const ALERT: Color = Color::Rgb(220, 30, 30);

/// `c` so that text in it reads on `bg` (4.5 : 1 or more): as far towards white or black,
/// whichever reads better there, as it takes. As `alertFg` in gui/src/lib.js. A background by name
/// is taken as the desktop app draws it, none or one by number as black.
pub(crate) fn reads(c: Color, bg: Option<Color>) -> Color {
    let Color::Rgb(r, g, b) = c else { return c };
    let on = match bg {
        Some(Color::Rgb(r, g, b)) => [r, g, b],
        Some(named) => coxswain_core::config::color_to_rgb(&named.to_string()).map_or([0; 3], |(r, g, b)| [r, g, b]),
        None => [0; 3],
    };
    let far = if contrast([255; 3], on) >= contrast([0; 3], on) { 255.0 } else { 0.0 };
    (0..=20)
        .map(|k| [r, g, b].map(|v| (f32::from(v) + (far - f32::from(v)) * k as f32 / 20.0).round() as u8))
        .find(|&c| contrast(c, on) >= 4.5)
        .map_or(c, |[r, g, b]| Color::Rgb(r, g, b))
}

/// The contrast of two colours as WCAG counts it, 1 to 21.
fn contrast(a: [u8; 3], b: [u8; 3]) -> f32 {
    let lum = |c: [u8; 3]| {
        let [r, g, b] = c.map(|v| {
            let v = f32::from(v) / 255.0;
            if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
        });
        0.2126 * r + 0.7152 * g + 0.0722 * b + 0.05
    };
    let (a, b) = (lum(a), lum(b));
    a.max(b) / a.min(b)
}

/// Half of `a` over half of `b`: a tint on a square, both still seen. A colour that is not RGB
/// (a terminal's named colour) is taken as it is.
fn mix(a: Color, b: Color) -> Color {
    match (a, b) {
        (Color::Rgb(r1, g1, b1), Color::Rgb(r2, g2, b2)) => Color::Rgb(((r1 as u16 + r2 as u16) / 2) as u8, ((g1 as u16 + g2 as u16) / 2) as u8, ((b1 as u16 + b2 as u16) / 2) as u8),
        (a, _) => a,
    }
}

/// A cell's characters into `w` columns, as [`put`], but those that do not fit end in `…`, as
/// `ui::fit` ends a plain cell: cut at a space (a move of an engine line) when that keeps half
/// the column (#1614).
fn put_cell(buf: &mut Buffer, x: u16, y: u16, cells: &[(char, Style)], w: usize, fill: Style) {
    let width = |c: char| unicode_width::UnicodeWidthChar::width(c).unwrap_or(0);
    let cols = |cells: &[(char, Style)]| cells.iter().map(|&(c, _)| width(c)).sum::<usize>();
    if w == 0 || cols(cells) <= w {
        return put(buf, x, y, cells, w, fill);
    }
    let (mut n, mut used) = (0, 0);
    while n < cells.len() && used + width(cells[n].0) < w {
        used += width(cells[n].0);
        n += 1;
    }
    let n = cells[..n].iter().rposition(|&(c, _)| c == ' ').filter(|&i| cols(&cells[..i]) * 2 >= w).unwrap_or(n);
    // No space left before the `…`: "a  b" cut after its spaces is "a…".
    let n = cells[..n].iter().rposition(|&(c, _)| c != ' ').map_or(0, |i| i + 1);
    let mut cut = cells[..n].to_vec();
    cut.push(('…', cells.get(n).map_or(fill, |&(_, st)| st)));
    put(buf, x, y, &cut, w, fill);
}

/// Characters into `w` columns from `x`, the rest of the columns in `fill`'s style; a row
/// highlighted keeps its background under the characters.
fn put(buf: &mut Buffer, x: u16, y: u16, cells: &[(char, Style)], w: usize, fill: Style) {
    let mut col = 0;
    let row_bg = fill.bg;
    for &(c, st) in cells {
        let cw = unicode_width::UnicodeWidthChar::width(c).unwrap_or(0);
        if cw == 0 {
            continue;
        }
        if col + cw > w {
            break;
        }
        let st = if fill != Style::default() && row_bg.is_some() && fill.bg != st.bg {
            // An alert was made to read on the panel: on the cursor's row it is made to again.
            let st = if st.fg == Some(reads(ALERT, st.bg)) { st.fg(reads(ALERT, row_bg)) } else { st };
            st.bg(row_bg.unwrap_or(Color::Reset))
        } else {
            st
        };
        let st = if fill.add_modifier.contains(Modifier::REVERSED) { st.add_modifier(Modifier::REVERSED) } else { st };
        buf.set_stringn(x + col as u16, y, c.to_string(), cw, st);
        col += cw;
    }
    if col < w {
        buf.set_stringn(x + col as u16, y, " ".repeat(w - col), w - col, fill);
    }
}

/// A widget drawn straight into a buffer.
trait Draw {
    fn render_into(self, area: Rect, buf: &mut Buffer);
}

impl Draw for Paragraph<'_> {
    fn render_into(self, area: Rect, buf: &mut Buffer) {
        ratatui::widgets::Widget::render(self, area, buf);
    }
}

mod decoder;
mod worker;
pub use worker::Worker;

#[cfg(test)]
mod tests;
