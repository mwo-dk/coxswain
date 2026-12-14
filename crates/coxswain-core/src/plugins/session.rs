//! A plugin's preview session (`preview::Session::Plugin`): one sealed instance of the plugin a
//! preview, living while the preview is open, speaking `wit/preview.wit`. It implements
//! [`Preview`] like Coxswain's own previews, so both apps draw it with their one renderer.
//!
//! Its caps (`docs/plugins/interactive.md`, "Sessions and caps"): per call the fuel and deadline
//! of [`Limits`] and an answer of at most 64 MiB; per session the instance's memory, a store of
//! fuel that only the user's input fills up again, and at most [`MAX_SESSIONS`] preview sessions
//! of one plugin at once. A cap passed stops the session ([`Error::Capped`]): the preview says
//! why and offers Open again. The host stops it after [`crate::preview::IDLE`] with no input
//! ([`Preview::idles`]) and reopens it at its state. Every answer is checked (`check`) before it
//! is written into the app's arena; a wrong one fails the call.

use super::check::{self, Ctx};
use super::content::plain_error;
use super::limits::{MAX_CHUNK, MAX_MESSAGE, MAX_NAME, MAX_TEXT};
use super::registry::Claim;
use super::wasm::bindings::coxswain::preview::types as w;
use super::wasm::{Handle, Instance};
use super::{Error as PluginError, Limits, Usage};
use crate::preview::{
    Arena, Block, Button, Cell, Change, Count, Error, Event, Files, Got, GridOn, Head, Kind, Marks, Next, Node, Offer,
    PictureSource, Placed, Preview, Proposal, Region, Role, Source, Span, Step, Target, Text, Want,
};
use std::collections::HashMap;
use std::sync::Mutex;

/// The door's kind for a file a plugin shows: `Session::open` asks the registry which.
pub const KIND: &str = "plugin";

/// The most preview sessions one plugin has at once; text sessions for Find and Ask are counted
/// apart (one a search thread, by how the search helper runs them).
pub const MAX_SESSIONS: usize = 4;
/// The most `text` calls for one file's text, and its walk's time in calls' deadlines.
pub const TEXT_CALLS: usize = 256;
pub const TEXT_TIME: u32 = 4;

static OPEN: Mutex<Option<HashMap<String, usize>>> = Mutex::new(None);

/// One of a plugin's preview sessions, counted while it lives.
pub struct Slot(String);

impl Slot {
    pub fn take(id: &str) -> Result<Slot, Error> {
        let mut open = OPEN.lock().unwrap_or_else(|e| e.into_inner());
        let n = open.get_or_insert_default().entry(id.to_string()).or_default();
        if *n >= MAX_SESSIONS {
            return Err(Error::Failed(crate::t!("plugins.too_many", "n" => MAX_SESSIONS)));
        }
        *n += 1;
        Ok(Slot(id.to_string()))
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        if let Some(n) = OPEN.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_default().get_mut(&self.0) {
            *n = n.saturating_sub(1);
        }
    }
}

/// A plugin's session on a file.
pub struct Live {
    /// The plugin's name, put before its buttons and links so nothing passes for Coxswain's own.
    name: String,
    /// What it may give: its manifest's kinds, and whether it may propose changes.
    kinds: Vec<Kind>,
    edits: bool,
    /// The package's `web/` folder, for a session whose view is `web`.
    web: std::path::PathBuf,
    instance: Instance,
    handle: Handle,
    /// One call's deadline, which the text walk's time is counted in.
    deadline: std::time::Duration,
    files: Files,
    kind: Kind,
    view: w::View,
    /// The last fetch: for what, and what came.
    chunk: Option<w::Chunk>,
    /// The pages fetched of each pager, by the pager's (id, revision): their large blocks are
    /// fetched too, while the pager's revision lasts.
    pages: HashMap<(u32, u32), HashMap<u64, w::View>>,
    /// What the apps keep of each large block's revision, by (id, revision).
    fetched: HashMap<(u32, u32), Kept>,
    /// When a message from the web frame last filled the fuel store: at most once a minute.
    message_fill: Option<std::time::Instant>,
    /// The app's offer: which app draws it.
    app: crate::preview::App,
    /// When the bytes of the last proposal began to be asked for: the whole staging has
    /// `STAGE_TIME` calls' deadlines.
    staging: Option<std::time::Instant>,
    _slot: Option<Slot>,
}

/// What the apps keep of one large block's revision: its parts counted once each (a line, a
/// row, a node's range, a tile, a page), however often a redraw fetches them again.
#[derive(Default)]
struct Kept {
    /// Lines, rows and hits by number, as ranges that do not overlap.
    ranges: Vec<std::ops::Range<u64>>,
    /// Other parts: a tile, a page, the children of a node from a start.
    parts: std::collections::HashSet<(u8, u64, u64, u64)>,
    bytes: usize,
}

impl Kept {
    /// Counts `bytes` of a chunk for `want`, only the share not counted before.
    fn add(&mut self, want: &Want, bytes: usize) {
        let new = match want {
            Want::Lines(r) | Want::Rows(r) | Want::Hits(r) => {
                let total = r.end.saturating_sub(r.start).max(1);
                let mut new = total;
                for k in &self.ranges {
                    new = new.saturating_sub(r.end.min(k.end).saturating_sub(r.start.max(k.start)));
                }
                self.ranges.push(r.clone());
                self.ranges.sort_by_key(|k| k.start);
                let mut merged: Vec<std::ops::Range<u64>> = Vec::with_capacity(self.ranges.len());
                for k in self.ranges.drain(..) {
                    match merged.last_mut() {
                        Some(m) if k.start <= m.end => m.end = m.end.max(k.end),
                        _ => merged.push(k),
                    }
                }
                self.ranges = merged;
                (bytes as u128 * u128::from(new) / u128::from(total)) as usize
            }
            Want::Children(p, r) => usize::from(self.parts.insert((0, p.map_or(u64::MAX, |p| p), r.start, r.end))) * bytes,
            Want::Tile(l, c, row) => usize::from(self.parts.insert((1, u64::from(*l), u64::from(*c), u64::from(*row)))) * bytes,
            Want::Page(n) => usize::from(self.parts.insert((2, *n, 0, 0))) * bytes,
        };
        self.bytes = self.bytes.saturating_add(new);
    }
}

/// What the apps keep of one large block's revision at most (lines, rows, nodes, tiles): past
/// it, a fetch fails. The apps keep what they fetched until the revision changes.
pub const MAX_KEPT: usize = 64 * 1024 * 1024;
/// What the apps keep of all a view's large blocks together at most.
pub const MAX_KEPT_ALL: usize = 192 * 1024 * 1024;
/// A call after `open` ends at this, whatever `Limits::deadline` says: the terminal app waits
/// for each call it makes while it draws.
pub const CALL_TIME: std::time::Duration = std::time::Duration::from_secs(2);
/// A proposal's bytes are staged within this many calls' deadlines in all.
pub const STAGE_TIME: u32 = 15;

impl std::fmt::Debug for Live {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Live").field("plugin", &self.name).field("kind", &self.kind).finish()
    }
}

/// A failed call as the host sees it: a cap passed or a trap stops the session; the plugin's
/// own refusal or a wrong answer fails the call only.
fn stopped(e: PluginError) -> Error {
    match e {
        PluginError::Plugin(m) => Error::Failed(m),
        PluginError::Contract(m) => Error::Failed(PluginError::Contract(m).to_string()),
        PluginError::Io(m) => Error::Failed(m),
        e => Error::Capped(e.to_string()),
    }
}

fn broken(m: Vec<String>) -> Error {
    Error::Failed(PluginError::Contract(m).to_string())
}

/// What `open` of the door needs from the registry: the plugin that takes file 0, and its files
/// (file 0, then its companions, added once).
fn claimed(files: &Files) -> Result<Claim, Error> {
    let Some(Source::Path(path)) = files.source(0) else {
        return Err(Error::Failed(crate::t!("plugins.none_claims")));
    };
    let c = super::registry::claim(&path).ok_or_else(|| Error::Failed(crate::t!("plugins.none_claims")))?;
    // The first open adds the companions; a reopen finds them there (and any file picked since
    // after them).
    if files.len() == 1 {
        for p in super::install::companions(&path, c.read(), u64::MAX, |_| false).0 {
            files.add(Source::Path(p));
        }
    }
    Ok(c)
}

fn offer(o: &Offer) -> w::Offer {
    w::Offer {
        app: match o.app {
            crate::preview::App::Terminal => w::App::Terminal,
            crate::preview::App::Desktop => w::App::Desktop,
        },
        kinds: o.kinds.iter().map(|k| kind_to(*k)).collect(),
        language: o.language.clone(),
        width: o.width,
        height: o.height,
    }
}

fn kind_to(k: Kind) -> w::Kind {
    match k {
        Kind::Blocks => w::Kind::Blocks,
        Kind::Web => w::Kind::Web,
    }
}

fn kind_of(k: w::Kind) -> Kind {
    match k {
        w::Kind::Blocks => Kind::Blocks,
        w::Kind::Web => Kind::Web,
    }
}

impl Live {
    /// The plugin's name, as the apps put it before its buttons.
    pub fn plugin(&self) -> &str {
        &self.name
    }

    /// The package's `web/` folder: the only root a plugin's web view is served from.
    pub fn web_folder(&self) -> &std::path::Path {
        &self.web
    }

    /// What the last call used, against its limits (`coxswain --plugin test`).
    pub fn usage(&self) -> &Usage {
        &self.instance.usage
    }

    /// Opens a session of the plugin `c` names on `files`, for `offer`'s app, at `state` when
    /// reopened, under `limits`.
    pub fn open_claimed(c: &Claim, files: Files, offer: &Offer, state: Option<&[u8]>, limits: &Limits) -> Result<(Live, Kind), Error> {
        let slot = Slot::take(&c.manifest.id)?;
        let plugin = super::run::loaded(c).map_err(|e| Error::Failed(format!("{}: {e}", c.manifest.name)))?;
        Live::start(&plugin, c, files, offer, state, limits, Some(slot))
    }

    /// `open_claimed`, with the plugin given (a package not installed, for `--plugin test`).
    pub fn start(plugin: &super::Plugin, c: &Claim, files: Files, o: &Offer, state: Option<&[u8]>, limits: &Limits, slot: Option<Slot>) -> Result<(Live, Kind), Error> {
        let m = &c.manifest;
        // On macOS the web view's network is not sealed yet (`gui/src-tauri/src/sealed.rs`,
        // `no_network`): a plugin is offered blocks only there.
        let sealed_web = !cfg!(target_os = "macos");
        let o = &Offer { kinds: if sealed_web { o.kinds } else { &[Kind::Blocks] }, ..o.clone() };
        // A desktop-only plugin in the terminal app opens no session at all.
        let Some(_) = o.choose(&m.kinds) else {
            return Err(Error::Failed(crate::preview::Label::DesktopOnly.text()));
        };
        let mut instance = plugin.instance(files.clone(), limits).map_err(stopped)?;
        let (read, wo) = (c.read.clone(), offer(o));
        let state = state.map(<[u8]>::to_vec);
        let got = instance.call(true, move |store, p| p.coxswain_preview_preview().session().call_open(store, &read, &wo, state.as_deref())).map_err(stopped)?;
        let (handle, k, view) = got.map_err(|m| Error::Failed(plain_error(&m)))?;
        let kind = kind_of(k);
        if !o.kinds.contains(&kind) || !m.kinds.contains(&kind) {
            return Err(broken(vec![format!("a view of kind {kind:?}, which the app did not offer or the manifest does not name")]));
        }
        let ctx = Ctx { files: files.len(), web: kind == Kind::Web };
        check::view(&view, &ctx, false).map_err(broken)?;
        let mut view = view;
        shown_view(&mut view, &m.name);
        instance.deadline(limits.deadline.min(CALL_TIME));
        let live = Live {
            name: m.name.clone(),
            kinds: m.kinds.clone(),
            edits: m.edits,
            web: c.dir.join("web"),
            instance,
            handle,
            deadline: limits.deadline,
            files,
            kind,
            view,
            chunk: None,
            pages: HashMap::new(),
            fetched: HashMap::new(),
            message_fill: None,
            app: o.app,
            staging: None,
            _slot: slot,
        };
        Ok((live, kind))
    }

    /// A text session for Find and Ask: the plugin's `open-text`, under `limits`.
    pub fn open_text_with(plugin: &super::Plugin, c: &Claim, files: Files, limits: &Limits) -> Result<Live, PluginError> {
        let mut instance = plugin.instance(files.clone(), limits)?;
        let read = c.read.clone();
        let handle = instance
            .call(true, move |store, p| p.coxswain_preview_preview().session().call_open_text(store, &read))?
            .map_err(|m| PluginError::Plugin(plain_error(&m)))?;
        Ok(Live {
            name: c.manifest.name.clone(),
            kinds: c.manifest.kinds.clone(),
            edits: false,
            web: c.dir.join("web"),
            instance,
            handle,
            deadline: limits.deadline,
            files,
            kind: Kind::Blocks,
            view: w::View { title: String::new(), blocks: vec![], focus: None, busy: false, ask: None, status: String::new(), state: vec![] },
            chunk: None,
            pages: HashMap::new(),
            fetched: HashMap::new(),
            message_fill: None,
            app: crate::preview::App::Terminal,
            staging: None,
            _slot: None,
        })
    }

    /// All the text the plugin gives for Find and Ask, up to `MAX_TEXT`: `text` from cursor to
    /// cursor until it says there is no more. Bounded whatever the plugin answers: the first call
    /// fills the fuel store and no later one does, so the calls share it; at most `TEXT_CALLS`
    /// calls; the cursor must grow; and the whole walk has `TEXT_TIME` times one call's deadline.
    pub fn all_text(&mut self) -> Result<String, PluginError> {
        let began = std::time::Instant::now();
        let mut out = String::new();
        let mut cursor = Some(0u64);
        let mut calls = 0;
        while let Some(at) = cursor {
            if calls == TEXT_CALLS || began.elapsed() > self.deadline * TEXT_TIME {
                return Err(PluginError::Contract(vec![format!("text for Find and Ask not done after {calls} calls")]));
            }
            let (h, first) = (self.handle, calls == 0);
            calls += 1;
            let (t, next) = self
                .instance
                .call(first, move |store, p| p.coxswain_preview_preview().session().call_text(store, h, at))?
                .map_err(|m| PluginError::Plugin(plain_error(&m)))?;
            if t.len() > MAX_CHUNK {
                return Err(PluginError::Contract(vec![format!("text of more than {MAX_CHUNK} bytes in one call")]));
            }
            if next.is_some_and(|n| n <= at) {
                return Err(PluginError::Contract(vec!["a text cursor that does not grow".into()]));
            }
            if out.len() + t.len() > MAX_TEXT {
                break;
            }
            out.push_str(&t);
            cursor = next;
        }
        Ok(out)
    }

    /// An answer to the user (`event`, `decided`), checked; a new view is kept. `user`: the
    /// event was the user's own act (a press, a pick, a choice, an answer); only then may the
    /// answer ask the user anything (a proposal, a file): never on a tick or a frame's message,
    /// which would put Compare or a prompt before the user with nothing done.
    fn next(&mut self, n: w::Next, user: bool) -> Result<Next, Error> {
        if !user && matches!(n, w::Next::Propose(_) | w::Next::PickFile(_)) {
            return Ok(Next::Same);
        }
        Ok(match n {
            w::Next::View(v) => {
                check::view(&v, &Ctx { files: self.files.len(), web: self.kind == Kind::Web }, false).map_err(broken)?;
                self.view = v;
                shown_view(&mut self.view, &self.name);
                self.chunk = None;
                // What the apps keep of a revision no longer shown goes with it; a page's blocks
                // last as long as their pager's revision.
                let live: std::collections::HashSet<(u32, u32)> = self.view.blocks.iter().map(|b| (b.id, b.revision)).collect();
                self.pages.retain(|k, _| live.contains(k));
                let in_pages: Vec<(u32, u32)> = self.pages.values().flat_map(|ps| ps.values()).flat_map(|p| p.blocks.iter().map(|b| (b.id, b.revision))).collect();
                self.fetched.retain(|k, _| live.contains(k) || in_pages.contains(k));
                Next::View
            }
            w::Next::Same => Next::Same,
            w::Next::Propose(_) if !self.edits => return Err(Error::Failed(crate::t!("plugins.no_edits", "name" => self.name))),
            w::Next::Propose(p) => {
                check::proposal(&p).map_err(broken)?;
                self.staging = None;
                Next::Propose(Proposal {
                    // Both apps put the plugin's name before it when they ask (`propose.ask`).
                    summary: super::content::line(&p.summary),
                    change: match p.change {
                        w::Change::NewFile((name, n)) => Change::NewFile(name, n),
                        w::Change::Append(n) => Change::Append(n),
                        w::Change::Splice((r, n)) => Change::Splice(r.start..r.end, n),
                        w::Change::Whole(n) => Change::Whole(n),
                    },
                })
            }
            w::Next::PickFile(prompt) if prompt.len() > MAX_NAME => return Err(broken(vec![format!("a prompt longer than {MAX_NAME} bytes")])),
            // The desktop app has no picker for a session's second file yet: it would wait for an
            // answer that never comes, and the session would never idle.
            w::Next::PickFile(_) if self.app == crate::preview::App::Desktop => return Err(Error::Failed(crate::t!("plugins.no_pick_here"))),
            w::Next::PickFile(prompt) => Next::PickFile(crate::preview_keys::button_label(Some(&self.name), &super::content::line(&prompt))),
            w::Next::Reply(r) if r.len() > MAX_MESSAGE || self.kind != Kind::Web => return Err(broken(vec!["a reply longer than 1 MiB, or for no web view".into()])),
            w::Next::Reply(r) => Next::Reply(r),
        })
    }
}

fn target_to(t: Target) -> w::Target {
    match t {
        Target::Row(n) => w::Target::Row(n),
        Target::Node(n) => w::Target::Node(n),
        Target::Cell(c, r) => w::Target::Cell((c, r)),
        Target::Item(n) => w::Target::Item(n),
        Target::Region(n) => w::Target::Region(n),
    }
}

fn target_of(t: &w::Target) -> Target {
    match *t {
        w::Target::Row(n) => Target::Row(n),
        w::Target::Node(n) => Target::Node(n),
        w::Target::Cell((c, r)) => Target::Cell(c, r),
        w::Target::Item(n) => Target::Item(n),
        w::Target::Region(n) => Target::Region(n),
    }
}

fn event_to(e: Event<'_>) -> w::Event {
    match e {
        Event::Pick(b, t) => w::Event::Pick((b, target_to(t))),
        Event::Press(id, text) => w::Event::Press((id.to_string(), text.map(String::from))),
        Event::Choose(id, n) => w::Event::Choose((id.to_string(), n)),
        Event::Answer(a) => w::Event::Answer(a),
        Event::Step(b, s) => w::Event::Step((
            b,
            match s {
                Step::By(n) => w::Step::By(n),
                Step::First => w::Step::First,
                Step::Last => w::Step::Last,
            },
        )),
        Event::Sort(b, c, d) => w::Event::Sort((b, c, d)),
        Event::Query(b, q) => w::Event::Query((b, q.to_string())),
        Event::Follow(l) => w::Event::Follow(l.to_string()),
        Event::Picked(f) => w::Event::Picked(f),
        Event::Tick => w::Event::Tick,
        Event::Message(m) => w::Event::Message(m.to_string()),
    }
}

fn want_to(want: &Want) -> w::Want {
    let r = |r: &std::ops::Range<u64>| w::Range { start: r.start, end: r.end };
    match want {
        Want::Lines(x) => w::Want::Lines(r(x)),
        Want::Rows(x) => w::Want::Rows(r(x)),
        Want::Children(p, x) => w::Want::Children((*p, r(x))),
        Want::Tile(l, c, row) => w::Want::Tile((*l, *c, *row)),
        Want::Page(n) => w::Want::Page(*n),
        Want::Hits(x) => w::Want::Hits(r(x)),
    }
}

fn count(c: &w::Count) -> Count {
    match *c {
        w::Count::Exact(n) => Count::Exact(n),
        w::Count::AtLeast(n) => Count::AtLeast(n),
    }
}

fn marks(m: &w::Marks) -> Marks {
    let mut out = Marks::NONE;
    for (f, to) in [
        (w::Marks::SELECTED, Marks::SELECTED),
        (w::Marks::TARGET, Marks::TARGET),
        (w::Marks::LAST, Marks::LAST),
        (w::Marks::ALERT, Marks::ALERT),
        (w::Marks::HIT, Marks::HIT),
        (w::Marks::PICKABLE, Marks::PICKABLE),
    ] {
        if m.contains(f) {
            out |= to;
        }
    }
    out
}

fn role(r: w::Role) -> Role {
    match r {
        w::Role::Plain => Role::Plain,
        w::Role::Heading => Role::Heading,
        w::Role::Dim => Role::Dim,
        w::Role::Strong => Role::Strong,
        w::Role::Emphasis => Role::Emphasis,
        w::Role::Code => Role::Code,
        w::Role::Link => Role::Link,
        w::Role::Keyword => Role::Keyword,
        w::Role::String => Role::String,
        w::Role::Number => Role::Number,
        w::Role::Comment => Role::Comment,
        w::Role::Added => Role::Added,
        w::Role::Removed => Role::Removed,
        w::Role::Changed => Role::Changed,
        w::Role::Match => Role::Match,
        w::Role::Warning => Role::Warning,
        w::Role::Error => Role::Error,
    }
}

fn spans<'s>(l: &'s w::Line) -> impl Iterator<Item = Span<'s>> + 's {
    l.iter().map(|s| Span { text: Text::Borrowed(&s.text), role: role(s.role), link: s.link.as_deref().map(Text::Borrowed) })
}

fn line<'s>(out: &mut Arena<'s>, l: &'s w::Line) -> u32 {
    out.line(spans(l))
}

fn lines<'s>(out: &mut Arena<'s>, ls: &'s [w::Line]) -> std::ops::Range<u32> {
    let start = out.lines.len() as u32;
    for l in ls {
        line(out, l);
    }
    start..out.lines.len() as u32
}

fn texts<'s>(out: &mut Arena<'s>, v: &'s [String]) -> std::ops::Range<u32> {
    out.texts(v.iter().map(String::as_str))
}

/// A view, checked, written into the arena as Coxswain's own previews write theirs.
fn write_view<'s>(v: &'s w::View, out: &mut Arena<'s>) {
    for p in &v.blocks {
        let block = match &p.block {
            w::Block::Note(ls) => Block::Note { lines: lines(out, ls) },
            w::Block::Fields(fs) => {
                let start = out.pairs.len() as u32;
                out.pairs.extend(fs.iter().map(|f| (Text::Borrowed(f.name.as_str()), Text::Borrowed(f.value.as_str()))));
                Block::Fields { pairs: start..out.pairs.len() as u32 }
            }
            w::Block::Text(t) => Block::Text { lines: count(&t.lines), language: out.text(t.language.as_str()), wrap: t.wrap },
            w::Block::Bytes(b) => Block::Bytes { file: b.file, range: b.range.start..b.range.end },
            w::Block::Table(t) => Block::Table { columns: texts(out, &t.columns), rows: count(&t.rows), sorted: t.sorted, query: t.query },
            w::Block::Tree(t) => Block::Tree { columns: texts(out, &t.columns), roots: count(&t.roots), sorted: t.sorted },
            w::Block::Picture(pic) => {
                let alt = out.text(pic.alt.as_str());
                let start = out.regions.len() as u32;
                out.regions.extend(pic.regions.iter().map(|r| Region { x: r.x, y: r.y, width: r.width, height: r.height, tip: Text::Borrowed(&r.tip) }));
                let regions = start..out.regions.len() as u32;
                let source = match &pic.source {
                    w::PictureSource::Tiles(n) => PictureSource::Tiles(*n),
                    w::PictureSource::File((file, r, mime)) => PictureSource::File { file: *file, range: r.start..r.end, mime: out.text(mime.as_str()) },
                };
                Block::Picture { width: pic.width, height: pic.height, source, alt, regions }
            }
            w::Block::Pager(pg) => Block::Pager { pages: count(&pg.pages), current: pg.current },
            w::Block::Timeline(t) => Block::Timeline { steps: count(&t.steps), current: t.current },
            w::Block::Grid(g) => {
                let start = out.cells.len() as u32;
                out.cells.extend(g.cells.iter().map(|c| Cell { symbol: Text::Borrowed(&c.symbol), marks: marks(&c.marks) }));
                let cells = start..out.cells.len() as u32;
                let column_labels = texts(out, &g.column_labels);
                let row_labels = texts(out, &g.row_labels);
                let start = out.arrows.len() as u32;
                out.arrows.extend(g.arrows.iter().copied());
                let arrows = start..out.arrows.len() as u32;
                let on = match g.on {
                    w::GridOn::Cells => GridOn::Cells,
                    w::GridOn::Points => GridOn::Points,
                };
                Block::Grid { on, columns: g.columns, rows: g.rows, cells, column_labels, row_labels, arrows }
            }
            w::Block::Buttons(b) => {
                let start = out.buttons.len() as u32;
                out.buttons.extend(b.buttons.iter().map(|b| Button {
                    id: Text::Borrowed(&b.id),
                    label: Text::Borrowed(&b.label),
                    key: Text::Borrowed(&b.key),
                    enabled: b.enabled,
                    prompt: Text::Borrowed(&b.prompt),
                }));
                Block::Buttons { buttons: start..out.buttons.len() as u32 }
            }
            w::Block::Choice(c) => {
                let id = out.text(c.id.as_str());
                let label = out.text(c.label.as_str());
                Block::Choice { id, label, options: texts(out, &c.options), chosen: c.chosen }
            }
            w::Block::Media(m) => {
                let mime = out.text(m.mime.as_str());
                let alt = out.text(m.alt.as_str());
                Block::Media { file: m.file, range: m.range.start..m.range.end, mime, alt }
            }
            w::Block::Tabs(t) => {
                let labels = texts(out, &t.labels);
                let start = out.children.len() as u32;
                out.children.extend(&t.children);
                Block::Tabs { labels, children: start..out.children.len() as u32, shown: t.shown }
            }
            w::Block::Split(s) => {
                let start = out.children.len() as u32;
                out.children.extend(&s.children);
                let children = start..out.children.len() as u32;
                let start = out.shares.len() as u32;
                out.shares.extend(&s.shares);
                Block::Split { across: s.across, children, shares: start..out.shares.len() as u32 }
            }
            w::Block::Web(web) => {
                let entry = out.text(web.entry.as_str());
                let start = out.serves.len() as u32;
                out.serves.extend(web.serves.iter().map(|(f, r)| (*f, r.start..r.end)));
                Block::Web { entry, serves: start..out.serves.len() as u32 }
            }
        };
        out.blocks.push(Placed { id: p.id, revision: p.revision, block });
    }
    let options = v.ask.as_ref().map(|a| texts(out, &a.options));
    out.head = Head {
        title: Text::Borrowed(&v.title),
        focus: v.focus.as_ref().map(|(b, t)| (*b, target_of(t))),
        busy: v.busy,
        ask: v.ask.as_ref().zip(options).map(|(a, options)| crate::preview::Ask { question: Text::Borrowed(&a.question), options }),
        status: Text::Borrowed(&v.status),
    };
}

/// `s` as an app may show it: one line, control and direction characters replaced.
fn shown_line(s: &mut String) {
    if s.chars().any(super::content::unsafe_char) {
        *s = super::content::line(s);
    }
}

/// A link's target as the user is shown it before it opens: printable ASCII, the rest
/// percent-encoded, so no character can make one address read as another.
fn shown_link(s: &mut String) {
    // Only a web address, which the user is shown before it opens; another target goes back to
    // the plugin as sent (`check` refuses unsafe characters in it).
    let web = s.get(..8).is_some_and(|h| h.eq_ignore_ascii_case("https://")) || s.get(..7).is_some_and(|h| h.eq_ignore_ascii_case("http://"));
    if web && s.bytes().any(|b| !(0x21..0x7f).contains(&b)) {
        let mut out = String::with_capacity(s.len());
        for b in s.bytes() {
            if (0x21..0x7f).contains(&b) {
                out.push(b as char);
            } else {
                out.push_str(&format!("%{b:02X}"));
            }
        }
        *s = out;
    }
}

/// A span's text as it is shown: as `shown_line`, but a tab is kept (code, columns).
fn shown_span(s: &mut String) {
    if s.chars().any(|c| c != '\t' && super::content::unsafe_char(c)) {
        *s = s.chars().map(|c| if c != '\t' && super::content::unsafe_char(c) { '\u{FFFD}' } else { c }).collect();
    }
}

fn shown_lines(ls: &mut [w::Line]) {
    for l in ls {
        for s in l.iter_mut() {
            shown_span(&mut s.text);
            if let Some(t) = &mut s.link {
                shown_link(t);
            }
            // Encoded past 2 KiB: no link at all, rather than a cut address.
            if s.link.as_ref().is_some_and(|t| t.len() > super::limits::MAX_LINK) {
                s.link = None;
            }
        }
    }
}

fn shown_all(v: &mut [String]) {
    v.iter_mut().for_each(shown_line);
}

/// Every text of a checked view made fit to show, in both apps alike: control and direction
/// characters replaced (ids, sent back to the plugin, are kept as they are); its question and
/// status line with the plugin's name first, so neither passes for the app's own.
fn shown_view(v: &mut w::View, plugin: &str) {
    shown_line(&mut v.title);
    shown_line(&mut v.status);
    if !v.status.is_empty() {
        v.status = crate::preview_keys::button_label(Some(plugin), &v.status);
    }
    if let Some(a) = &mut v.ask {
        shown_line(&mut a.question);
        a.question = crate::preview_keys::button_label(Some(plugin), &a.question);
        shown_all(&mut a.options);
    }
    for p in &mut v.blocks {
        match &mut p.block {
            w::Block::Note(ls) => shown_lines(ls),
            w::Block::Fields(fs) => fs.iter_mut().for_each(|f| {
                shown_line(&mut f.name);
                shown_line(&mut f.value);
            }),
            w::Block::Text(t) => shown_line(&mut t.language),
            w::Block::Table(t) => shown_all(&mut t.columns),
            w::Block::Tree(t) => shown_all(&mut t.columns),
            w::Block::Picture(pic) => {
                shown_line(&mut pic.alt);
                pic.regions.iter_mut().for_each(|r| shown_line(&mut r.tip));
            }
            w::Block::Grid(g) => {
                g.cells.iter_mut().for_each(|c| shown_line(&mut c.symbol));
                shown_all(&mut g.column_labels);
                shown_all(&mut g.row_labels);
            }
            w::Block::Buttons(b) => b.buttons.iter_mut().for_each(|b| {
                shown_line(&mut b.label);
                shown_line(&mut b.key);
                shown_line(&mut b.prompt);
            }),
            w::Block::Choice(c) => {
                shown_line(&mut c.label);
                shown_all(&mut c.options);
            }
            w::Block::Media(m) => shown_line(&mut m.alt),
            w::Block::Tabs(t) => shown_all(&mut t.labels),
            _ => {}
        }
    }
}

/// A chunk's texts made fit to show (a page is done as a view).
fn shown_chunk(c: &mut w::Chunk) {
    match &mut c.got {
        w::Got::Lines(ls) => shown_lines(ls),
        w::Got::Rows(rows) => rows.iter_mut().for_each(|r| shown_lines(r)),
        w::Got::Nodes(ns) => ns.iter_mut().for_each(|n| {
            shown_lines(std::slice::from_mut(&mut n.label));
            shown_all(&mut n.cells);
        }),
        _ => {}
    }
}

/// What the apps keep of a chunk, about: its texts and a tile's bytes.
fn chunk_bytes(c: &w::Chunk) -> usize {
    // Each span, line, row and node costs its JSON's frame too, about 24 bytes.
    let line = |l: &w::Line| 24 + l.iter().map(|s| 24 + s.text.len() + s.link.as_ref().map_or(0, String::len)).sum::<usize>();
    match &c.got {
        w::Got::Lines(ls) => ls.iter().map(line).sum(),
        w::Got::Rows(rows) => rows.iter().flatten().map(line).sum(),
        w::Got::Nodes(ns) => ns.iter().map(|n| 24 + line(&n.label) + n.cells.iter().map(|c| 24 + c.len()).sum::<usize>()).sum(),
        w::Got::Tile(t) => t.len(),
        w::Got::Page(v) => view_bytes(v),
        w::Got::Hits(h) => 8 * h.len(),
    }
}

/// A page's texts as the apps keep them, about: what `chunk_bytes` counts of a chunk.
fn view_bytes(v: &w::View) -> usize {
    let line = |l: &w::Line| 24 + l.iter().map(|s| 24 + s.text.len()).sum::<usize>();
    let strs = |v: &[String]| v.iter().map(|s| 24 + s.len()).sum::<usize>();
    v.title.len()
        + v.blocks
            .iter()
            .map(|b| {
                64 + match &b.block {
                    w::Block::Note(ls) => ls.iter().map(line).sum(),
                    w::Block::Fields(f) => f.iter().map(|f| 48 + f.name.len() + f.value.len()).sum(),
                    w::Block::Table(t) => strs(&t.columns),
                    w::Block::Tree(t) => strs(&t.columns),
                    w::Block::Picture(p) => p.alt.len() + p.regions.iter().map(|r| 48 + r.tip.len()).sum::<usize>(),
                    w::Block::Grid(g) => g.cells.iter().map(|c| 24 + c.symbol.len()).sum::<usize>() + strs(&g.column_labels) + strs(&g.row_labels),
                    w::Block::Buttons(b) => b.buttons.iter().map(|b| 96 + b.id.len() + b.label.len() + b.key.len() + b.prompt.len()).sum(),
                    w::Block::Choice(c) => strs(&c.options),
                    w::Block::Tabs(t) => strs(&t.labels),
                    _ => 0,
                }
            })
            .sum::<usize>()
}

/// The block of the last view a fetch names, by id.
fn block_of(v: &w::View, id: u32) -> Option<&w::Block> {
    v.blocks.iter().find(|b| b.id == id).map(|b| &b.block)
}

impl Preview for Live {
    fn open(files: Files, _kind: &str, offer: &Offer, state: Option<&[u8]>) -> Result<(Self, Kind), Error> {
        let c = claimed(&files)?;
        Live::open_claimed(&c, files, offer, state, &Limits::default())
    }

    fn open_text(files: Files, _kind: &str) -> Result<Self, Error> {
        let c = claimed(&files)?;
        let plugin = super::run::loaded(&c).map_err(stopped)?;
        Live::open_text_with(&plugin, &c, files, &super::run::helper_limits()).map_err(stopped)
    }

    fn event(&mut self, event: Event<'_>) -> Result<Next, Error> {
        // Only the user's own acts fill the fuel store and may ask the user anything; a tick, and
        // a message the web frame's own script sends, are not. A tick costs at least a twentieth
        // of a call's fuel, so a busy view that answers cheaply still empties the store.
        let user = matches!(event, Event::Pick(..) | Event::Press(..) | Event::Choose(..) | Event::Answer(_) | Event::Step(..) | Event::Sort(..) | Event::Query(..) | Event::Follow(_) | Event::Picked(_));
        if matches!(event, Event::Tick | Event::Message(_)) {
            self.instance.floor();
        }
        // A web view's user acts only through its frame's messages: those fill the store, at
        // most once a minute, so its own script cannot keep it running for nothing.
        let fill = user || (matches!(event, Event::Message(_)) && self.message_fill.is_none_or(|t| t.elapsed() >= std::time::Duration::from_secs(60)));
        if fill && matches!(event, Event::Message(_)) {
            self.message_fill = Some(std::time::Instant::now());
        }
        let (input, e, h) = (fill, event_to(event), self.handle);
        if let w::Event::Message(m) | w::Event::Follow(m) = &e
            && m.len() > MAX_MESSAGE
        {
            return Err(Error::Failed(format!("a message longer than {MAX_MESSAGE} bytes")));
        }
        let n = self
            .instance
            .call(input, move |store, p| p.coxswain_preview_preview().session().call_event(store, h, &e))
            .map_err(stopped)?
            .map_err(|m| Error::Failed(plain_error(&m)))?;
        self.next(n, user)
    }

    fn view<'s>(&'s self, out: &mut Arena<'s>) {
        write_view(&self.view, out);
        out.state.extend_from_slice(&self.view.state);
    }

    fn fetch(&mut self, block: u32, revision: u32, want: Want) -> Result<(), Error> {
        let of = block_of(&self.view, block).or_else(|| self.pages.values().flat_map(|ps| ps.values()).find_map(|p| block_of(p, block)));
        let found = self.view.blocks.iter().chain(self.pages.values().flat_map(|ps| ps.values()).flat_map(|p| p.blocks.iter())).find(|b| b.id == block);
        let Some(b) = found else {
            return Err(Error::Stale);
        };
        if b.revision != revision {
            return Err(Error::Stale);
        }
        let kept = self.fetched.get(&(block, revision)).map_or(0, |k| k.bytes);
        if kept >= MAX_KEPT || self.fetched.values().map(|k| k.bytes).sum::<usize>() >= MAX_KEPT_ALL {
            return Err(Error::Failed(format!("more than {} MiB fetched of one block", MAX_KEPT >> 20)));
        }
        let of = of.cloned();
        let (wt, h) = (want_to(&want), self.handle);
        let asked = wt;
        // A fetch does not fill the fuel store: a redraw fetches too (`Host::refetch`), and a
        // busy view redrawn on every tick would otherwise never empty it. The user's events do.
        let c = self
            .instance
            .call(false, move |store, p| p.coxswain_preview_preview().session().call_fetch(store, h, block, revision, wt))
            .map_err(stopped)?
            .map_err(|m| if m == "stale" { Error::Stale } else { Error::Failed(plain_error(&m)) })?;
        check::chunk(&c, &asked, of.as_ref(), &Ctx { files: self.files.len(), web: false }).map_err(broken)?;
        let mut c = c;
        shown_chunk(&mut c);
        let bytes = chunk_bytes(&c);
        self.fetched.entry((block, revision)).or_default().add(&want, bytes);
        if let (w::Got::Page(p), Want::Page(n)) = (&mut c.got, &want) {
            // A page's ids are the session's too: none may name a block of the view or of a page
            // of another pager.
            let taken = |id: u32| self.view.blocks.iter().any(|v| v.id == id) || self.pages.iter().filter(|(k, _)| k.0 != block).flat_map(|(_, ps)| ps.values()).any(|q| q.blocks.iter().any(|v| v.id == id));
            if p.blocks.iter().any(|b| taken(b.id)) {
                return Err(broken(vec!["a page's block has the id of a block of the view or another page".into()]));
            }
            shown_view(p, &self.name);
            self.pages.entry((block, revision)).or_default().insert(*n, p.clone());
        }
        self.chunk = Some(c);
        Ok(())
    }

    fn chunk<'s>(&'s self, out: &mut Arena<'s>) {
        let Some(c) = &self.chunk else { return };
        out.marks.extend(c.marks.iter().map(|m| (target_of(&m.target), marks(&m.marks))));
        out.got = match &c.got {
            w::Got::Lines(ls) => {
                lines(out, ls);
                Got::Lines
            }
            w::Got::Rows(rows) => {
                for row in rows {
                    let r = lines(out, row);
                    out.rows.push(r);
                }
                Got::Rows
            }
            w::Got::Nodes(nodes) => {
                for n in nodes {
                    let label = {
                        let start = out.spans.len() as u32;
                        out.spans.extend(spans(&n.label));
                        start..out.spans.len() as u32
                    };
                    let cells = texts(out, &n.cells);
                    out.nodes.push(Node { id: n.id, label, cells, children: count(&n.children) });
                }
                Got::Nodes
            }
            w::Got::Tile(png) => Got::Tile(png),
            w::Got::Page(v) => {
                write_view(v, out);
                Got::Page
            }
            w::Got::Hits(h) => {
                out.hits.extend(h);
                Got::Hits
            }
        };
    }

    fn text(&mut self, cursor: u64, out: &mut String) -> Result<Option<u64>, Error> {
        let h = self.handle;
        let (t, next) = self
            .instance
            .call(false, move |store, p| p.coxswain_preview_preview().session().call_text(store, h, cursor))
            .map_err(stopped)?
            .map_err(|m| Error::Failed(plain_error(&m)))?;
        if t.len() > MAX_CHUNK {
            return Err(broken(vec![format!("text of more than {MAX_CHUNK} bytes in one call")]));
        }
        if next.is_some_and(|n| n <= cursor) {
            return Err(broken(vec!["a text cursor that does not grow".into()]));
        }
        out.push_str(&t);
        Ok(next)
    }

    fn proposed(&mut self, offset: u64, out: &mut Vec<u8>) -> Result<(), Error> {
        if !self.edits {
            return Err(Error::NothingProposed);
        }
        let began = *self.staging.get_or_insert_with(std::time::Instant::now);
        if began.elapsed() > CALL_TIME * STAGE_TIME {
            return Err(Error::Capped(format!("{}: the proposed change took longer than {} s to hand over", self.name, (CALL_TIME * STAGE_TIME).as_secs())));
        }
        let h = self.handle;
        // The proposal's bytes share one fuel store: staging fills nothing.
        let b = self
            .instance
            .call(false, move |store, p| p.coxswain_preview_preview().session().call_proposed(store, h, offset, MAX_CHUNK as u32))
            .map_err(stopped)?
            .map_err(|m| Error::Failed(plain_error(&m)))?;
        if b.len() > MAX_CHUNK {
            return Err(broken(vec![format!("more than {MAX_CHUNK} bytes of a proposal in one call")]));
        }
        out.extend_from_slice(&b);
        Ok(())
    }

    fn decided(&mut self, saved: bool) -> Result<Next, Error> {
        let h = self.handle;
        let n = self
            .instance
            .call(true, move |store, p| p.coxswain_preview_preview().session().call_decided(store, h, saved))
            .map_err(stopped)?
            .map_err(|m| Error::Failed(plain_error(&m)))?;
        self.staging = None;
        // Never another proposal in answer to a decision (`Host::decided` holds that too).
        self.next(n, false)
    }

    fn idles(&self) -> bool {
        true
    }
}

impl Live {
    /// The kinds its manifest names.
    pub fn kinds(&self) -> &[Kind] {
        &self.kinds
    }
}

/// `coxswain --plugin test` on one file: a session for each app the plugin gives a view to, its
/// first view described in a few plain lines and the first part of each large block fetched,
/// then a text session for Find and Ask. Every call that fails is named in `tried.failed`.
pub fn try_session(plugin: &super::Plugin, c: &Claim, files: impl Fn() -> Files, limits: &Limits, tried: &mut super::install::Tried) {
    let most = |u: &Usage, t: &mut super::install::Tried| {
        t.usage.fuel = t.usage.fuel.max(u.fuel);
        t.usage.memory = t.usage.memory.max(u.memory);
        if t.usage.output.len() < 64 * 1024 {
            t.usage.output.extend_from_slice(&u.output);
        }
        t.usage.output_dropped += u.output_dropped;
    };
    let language = crate::i18n::language();
    for (app, o) in [("terminal", Offer::terminal(language, 80, 24)), ("desktop", Offer::desktop(language, 800, 600))] {
        if o.choose(&c.manifest.kinds).is_none() {
            tried.shown.push(format!("{app}: {}", crate::preview::Label::DesktopOnly.text()));
            continue;
        }
        let (mut live, kind) = match Live::start(plugin, c, files(), &o, None, limits, None) {
            Ok(l) => l,
            Err(e) => {
                tried.failed.push(format!("{app}: open: {e}"));
                continue;
            }
        };
        most(live.usage(), tried);
        let mut a = Arena::default();
        live.view(&mut a);
        tried.shown.push(format!("{app}: {kind:?} · {}", plain_error(a.str(&a.head.title))));
        let mut wants = Vec::new();
        for b in &a.blocks {
            let (what, want) = match &b.block {
                Block::Note { lines } => (format!("note, {} lines", lines.len()), None),
                Block::Fields { pairs } => (format!("fields, {}", pairs.len()), None),
                Block::Text { lines, .. } => (format!("text, {} lines", lines.label()), (lines.get() > 0).then(|| Want::Lines(0..lines.get().min(5)))),
                Block::Bytes { range, .. } => (format!("bytes {}..{}", range.start, range.end), None),
                Block::Table { columns, rows, .. } => (format!("table, {} columns, {} rows", columns.len(), rows.label()), (rows.get() > 0).then(|| Want::Rows(0..rows.get().min(5)))),
                Block::Tree { roots, .. } => (format!("tree, {} roots", roots.label()), (roots.get() > 0).then(|| Want::Children(None, 0..roots.get().min(5)))),
                Block::Picture { width, height, source, .. } => (format!("picture {width}×{height}"), matches!(source, PictureSource::Tiles(_)).then_some(Want::Tile(0, 0, 0))),
                Block::Pager { pages, .. } => (format!("pager, {} pages", pages.label()), (pages.get() > 0).then_some(Want::Page(0))),
                Block::Timeline { steps, .. } => (format!("timeline, {} steps", steps.label()), (steps.get() > 0).then(|| Want::Lines(0..steps.get().min(5)))),
                Block::Grid { columns, rows, .. } => (format!("grid {columns}×{rows}"), None),
                Block::Buttons { buttons } => (format!("buttons, {}", buttons.len()), None),
                Block::Choice { options, .. } => (format!("choice of {}", options.len()), None),
                Block::Media { .. } => ("media".into(), None),
                Block::Tabs { children, .. } => (format!("tabs, {}", children.len()), None),
                Block::Split { children, .. } => (format!("split, {}", children.len()), None),
                Block::Web { entry, .. } => (format!("web view of {}", plain_error(a.texts.get(*entry as usize).map_or("", |t| a.str(t)))), None),
            };
            tried.shown.push(format!("  #{} {what}", b.id));
            if let Some(w) = want {
                wants.push((b.id, b.revision, w));
            }
        }
        drop(a);
        for (id, revision, want) in wants {
            if let Err(e) = live.fetch(id, revision, want) {
                tried.failed.push(format!("{app}: fetch from block {id}: {e}"));
            }
            most(live.usage(), tried);
        }
    }
    match Live::open_text_with(plugin, c, files(), &super::run::helper_limits()).and_then(|mut l| {
        let t = l.all_text();
        most(l.usage(), tried);
        t
    }) {
        Ok(t) => tried.shown.push(format!("text for Find and Ask: {} bytes", t.len())),
        Err(e) => tried.failed.push(format!("text: {e}")),
    }
}
