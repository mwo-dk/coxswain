//! Interactive previews: one contract for any file type (`docs/plugins/interactive.md`).
//!
//! A preview is a session on a file. It answers each user event (a step, a pick, a press) with
//! the next view, and gives large blocks (text, tables, trees, pages) by range when the app
//! fetches what is on screen. Coxswain's own previews and bragd's adapter implement [`Preview`]
//! in process; the plugin host implements it over `wit/preview.wit`. The apps hold one
//! [`Session`] (static dispatch, no `Box<dyn>`) inside a [`Host`], which keeps the [`Arena`]
//! views are written into, the last view's state, and stops and reopens the session.

pub mod archive;
mod arena;
#[cfg(feature = "bom")]
pub mod bom;
mod converted;
mod document;
mod files;
mod find;
#[cfg(feature = "games")]
pub mod backgammon;
#[cfg(feature = "games")]
pub mod games;
#[cfg(feature = "games")]
pub mod go;
mod host;
mod models;
#[cfg(feature = "data")]
pub mod parquet_rows;
#[cfg(feature = "data")]
pub mod tables;
pub mod text;
#[cfg(feature = "documents")]
mod pdf;
#[cfg(feature = "provenance")]
pub mod provenance;
pub mod html;
mod media;
pub mod control;
pub mod place;
pub mod propose;
pub mod weblink;
mod structured;
pub mod view;

pub use arena::{
    Arena, Arrow, Ask, Block, Button, Cell, Got, GridKeys, GridOn, Head, Marks, Node, Open,
    PictureSource, Placed, Region, Role, Span, Text, Tint,
};
pub use files::{Files, Reader, Source};
pub use host::{Host, IDLE, Stop};
pub use models::Models;
#[cfg(feature = "documents")]
pub use pdf::Pdf;
pub use converted::{Converted, forget as forget_engines};
pub use document::Document;
pub use media::Media;
pub use structured::Structured;

use std::ops::Range;

/// A text block's language for prose (a mail's body, a book's text): drawn in the app's font
/// on the desktop, as 2.40 did (#1573). Every other text keeps the code font.
pub const PROSE: &str = "prose";
/// The most lines (text) or labels (timeline) one fetch asks for.
pub const MAX_LINES: u64 = 10_000;
/// The most rows of a table one fetch asks for.
pub const MAX_ROWS: u64 = 1_000;
/// The most children of a tree node one fetch asks for.
pub const MAX_NODES: u64 = 1_000;
/// The most hit numbers one fetch asks for.
pub const MAX_HITS: u64 = 10_000;
/// The most bytes of a view's state.
pub const MAX_STATE: usize = 64 * 1024;
/// The most bytes one `text` or `proposed` call gives.
pub const MAX_CHUNK: usize = 1024 * 1024;

/// The longest text an app copies out of a session's arena: a line or note is cut at 64 KiB.
pub const LONGEST: usize = 64 * 1024;
/// The longest link target an app copies out.
pub const LONGEST_LINK: usize = 2 * 1024;
/// The bytes one view or chunk may take of an app's memory for its texts, and again for its lists, in
/// both apps (`Budget`).
pub const BUDGET: usize = 32 * 1024 * 1024;

/// What one view or chunk an app copies out of a session's arena may take of its memory. A
/// session's ranges may overlap, so a small arena could otherwise be copied out many times over,
/// and a file of 1 MB lines would be sent whole: each text is cut at `LONGEST`, and past the
/// budget only `…` comes of it.
pub struct Budget(std::cell::Cell<usize>);

impl Default for Budget {
    fn default() -> Budget {
        Budget::new()
    }
}

impl Budget {
    pub fn new() -> Budget {
        Budget::of(BUDGET)
    }
    fn of(bytes: usize) -> Budget {
        Budget(std::cell::Cell::new(bytes))
    }
    /// `n` bytes taken: false once the budget had less left.
    pub fn take(&self, n: usize) -> bool {
        let left = self.0.get();
        self.0.set(left.saturating_sub(n));
        n <= left
    }
    /// `s` cut to `most` bytes on a character's edge and taken from the budget, with what a
    /// `String` holding it costs; nothing of it past the budget. A text cut ends in `…`.
    pub fn text(&self, s: &str, most: usize) -> String {
        let end = s.floor_char_boundary(most);
        let end = if self.take(end + std::mem::size_of::<String>()) { end } else { 0 };
        if end < s.len() { format!("{}…", &s[..end]) } else { s.to_string() }
    }
}

/// Whether a plugin may show a sealed web view in the desktop app. Not on macOS (the owner,
/// 14 Dec 2026) and not on Windows (16 Dec): their web views let a page's WebRTC (and on macOS its
/// `preconnect`) out past any policy (`docs/previews/safety.md`, #1404). Coxswain's own viewers
/// keep their sealed views everywhere; a plugin there shows its blocks. Only where the desktop
/// app runs on WebKitGTK, which keeps the app's keys from a plugin's page (`plugin_page`).
pub const PLUGIN_WEB: bool = cfg!(any(target_os = "linux", target_os = "dragonfly", target_os = "freebsd", target_os = "openbsd", target_os = "netbsd"));

/// Whether the desktop app runs a web page's own scripts when asked (*Run this page's scripts*,
/// #1565): where a plugin's page may run sealed ([`PLUGIN_WEB`]), for the same reason. The page
/// runs in a sealed window of its own, whose web process an endless loop cannot share with the
/// app's (#1507).
pub const PAGE_SCRIPTS: bool = PLUGIN_WEB;

/// Which app asks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum App {
    Terminal,
    Desktop,
}

/// The two kinds of view: blocks Coxswain draws (both apps), or a sealed web view (desktop).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Blocks,
    Web,
}

/// What the app offers when it opens a session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Offer {
    pub app: App,
    /// The kinds this app draws, richest first.
    pub kinds: &'static [Kind],
    /// The user's language, as a BCP 47 tag.
    pub language: String,
    /// The preview's size: cells (terminal) or CSS pixels (desktop). A hint.
    pub width: u32,
    pub height: u32,
    /// The other pane's folder, where a built-in preview also looks for the files its file names
    /// (provenance's outputs and checkouts, #1358). Never handed to a plugin.
    pub beside: Option<std::path::PathBuf>,
}

impl Offer {
    /// Whether the preview is wide enough for parts side by side: 100 terminal cells, or 640 of
    /// the desktop app's pixels (0, not known yet, counts as wide).
    pub(crate) fn wide(&self) -> bool {
        match self.app {
            App::Terminal => self.width >= 100,
            App::Desktop => self.width == 0 || self.width >= 640,
        }
    }

    /// The terminal app's offer: blocks only.
    pub fn terminal(language: impl Into<String>, width: u32, height: u32) -> Offer {
        Offer {
            app: App::Terminal,
            kinds: &[Kind::Blocks],
            language: language.into(),
            width,
            height,
            beside: None,
        }
    }

    /// The desktop app's offer: a web view, else blocks.
    pub fn desktop(language: impl Into<String>, width: u32, height: u32) -> Offer {
        Offer {
            app: App::Desktop,
            kinds: &[Kind::Web, Kind::Blocks],
            language: language.into(),
            width,
            height,
            beside: None,
        }
    }

    /// The desktop app's offer to a plugin: a web view only where plugins get one
    /// ([`PLUGIN_WEB`]), else blocks alone.
    pub fn desktop_plugin(language: impl Into<String>, width: u32, height: u32) -> Offer {
        Offer {
            kinds: if PLUGIN_WEB { &[Kind::Web, Kind::Blocks] } else { &[Kind::Blocks] },
            ..Offer::desktop(language, width, height)
        }
    }

    /// The same offer, with the other pane's folder.
    pub fn beside(mut self, dir: Option<std::path::PathBuf>) -> Offer {
        self.beside = dir;
        self
    }

    /// The richest kind offered that a preview gives; none when it gives none of them (a
    /// desktop-only plugin in the terminal app).
    pub fn choose(&self, gives: &[Kind]) -> Option<Kind> {
        self.kinds.iter().copied().find(|k| gives.contains(k))
    }
}

/// How many there are: exact, or at least this many while still counting. A count that only
/// grows keeps its block's revision.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Count {
    Exact(u64),
    AtLeast(u64),
}

impl Count {
    pub fn get(self) -> u64 {
        match self {
            Count::Exact(n) | Count::AtLeast(n) => n,
        }
    }

    /// The count as the user reads it: "120", or "at least 120".
    pub fn label(self) -> String {
        match self {
            Count::Exact(n) => n.to_string(),
            Count::AtLeast(n) => crate::t!("preview.at_least", "count" => n),
        }
    }
}

/// `{ n, exact }`, as the desktop app's page reads it.
impl serde::Serialize for Count {
    fn serialize<S: serde::Serializer>(&self, to: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;
        let mut s = to.serialize_struct("Count", 2)?;
        s.serialize_field("n", &self.get())?;
        s.serialize_field("exact", &matches!(self, Count::Exact(_)))?;
        s.end()
    }
}

impl Default for Count {
    fn default() -> Self {
        Count::Exact(0)
    }
}

/// A thing the user can pick, named within its block.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Target {
    /// A row of a table, or a line of a text block.
    Row(u64),
    /// A tree node, by its id.
    Node(#[serde(serialize_with = "view::as_text", deserialize_with = "view::from_text")] u64),
    /// A grid cell or point: column, row, from the top left.
    Cell(u32, u32),
    /// A page of a pager, or a step of a timeline.
    Item(u64),
    /// A picture's region, by its index.
    Region(u32),
    /// A span of a fetched text line: the line's row and the span's index in it. A span is
    /// picked only when the chunk marks it [`Marks::PICKABLE`] (a log's column value, a folded
    /// trace's marker).
    Span(u64, u32),
}

/// A step in a timeline or pager.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Step {
    /// By a count; negative is back.
    By(i64),
    First,
    Last,
    /// Sideways, to another line at the same place (a game's other variation of the move
    /// shown); negative is up. A grid with [`GridKeys::Step`] sends it; pagers and timelines
    /// ignore it.
    Aside(i64),
}

/// A user event. Block numbers are block ids.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event<'e> {
    /// A click on, or Enter on, a thing.
    Pick(u32, Target),
    /// The cursor rests on a thing of a tree, table or text, when the view asks ([`Head::follow`]).
    Point(u32, Target),
    /// A button by its id, with the line typed for a button with a prompt.
    Press(&'e str, Option<&'e str>),
    /// An option of a choice block, by the choice's id.
    Choose(&'e str, u32),
    /// The answer to the view's question; none for Esc.
    Answer(Option<u32>),
    Step(u32, Step),
    /// Block, column, descending.
    Sort(u32, u32, bool),
    /// A query typed into a block, or into the preview's own search (none).
    Query(Option<u32>, &'e str),
    /// A link that is no web address.
    Follow(&'e str),
    /// The file the user picked after [`Next::PickFile`], by its new number; none if cancelled.
    Picked(Option<u32>),
    /// The view is busy and a quarter of a second has passed. Not user input.
    Tick,
    /// The sealed web view sent its session a message.
    Message(&'e str),
    /// A message the web frame's own script sent while the user is not in the frame (no focus,
    /// no pointer): delivered like [`Message`](Event::Message), but not input, so it keeps
    /// nothing alive and fills no fuel.
    Heard(&'e str),
    /// The app's own player could not play the media block with this id (a codec it lacks).
    /// Sent by the desktop app; a session may answer with what it can show instead.
    Unplayable(u32),
}

impl Event<'_> {
    /// Whether the event is the user's (everything but a tick and a message heard while the user is not in the frame): it keeps the session alive. A
    /// web view's messages count, since the user acts in it only through them; a plugin's
    /// session bounds what they cost on its own (`plugins::Live`).
    pub fn is_input(&self) -> bool {
        !matches!(self, Event::Tick | Event::Heard(_))
    }
}

/// What the app asks a large block for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Want {
    /// Lines of a text block, or labels of a timeline.
    Lines(Range<u64>),
    Rows(Range<u64>),
    /// Children of a tree node (none: the roots).
    Children(Option<u64>, Range<u64>),
    /// A picture tile: level, column, row.
    Tile(u32, u32, u32),
    Page(u64),
    /// Numbers of the rows or lines that match the block's query, a range of them.
    Hits(Range<u64>),
}

/// A change to file 0 a session proposes; the new bytes come from [`Preview::proposed`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    /// A new file beside file 0: its name and length.
    NewFile(String, u64),
    /// Bytes added at the end: their length.
    Append(u64),
    /// A range replaced by this many bytes.
    Splice(Range<u64>, u64),
    /// The whole new content: its length.
    Whole(u64),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Proposal {
    /// One line saying what changes.
    pub summary: String,
    pub change: Change,
}

/// The answer to an event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Next {
    /// A new view: the host calls [`Preview::view`].
    View,
    /// Nothing changed.
    Same,
    Propose(Proposal),
    /// Ask the user for another file, with this prompt.
    PickFile(String),
    /// A message to the sealed web view.
    Reply(String),
    /// Open another file's preview at a place in it (its session's state): a game Find this
    /// position found in another file. Trusted sessions only; the plugin host never gives it.
    Open(std::path::PathBuf, Vec<u8>),
    /// Show this file or folder in the panel: a folder is entered, a file gets the panel's cursor
    /// (a BOM's source file, provenance's output or checkout, #1358). The app shows only what
    /// is there.
    Show(std::path::PathBuf),
    /// A new view of the other kind (`web` to blocks, or back), which the app offered: the host
    /// takes it as the kind of view from now on and calls [`Preview::view`]; the app draws the
    /// new kind. A slide deck shows its slides at once in the web view, then LibreOffice's PDF
    /// as blocks once it is made. A kind the app did not offer is refused ([`Error::Failed`]),
    /// the view kept. Plugins may answer so too (`preview.wit`, `switch`).
    Switch(Kind),
}

/// Why a call failed.
#[derive(Debug)]
pub enum Error {
    /// A fetch named a revision the block no longer has; the app takes the view again.
    Stale,
    /// `proposed` with no proposal.
    NothingProposed,
    /// The session passed a cap and is stopped; it does not reopen by itself.
    Capped(String),
    /// The session is not running: stopped by a cap (only [`Host::open_again`] starts it), or,
    /// for [`Host::refetch`], stopped while idle.
    Stopped,
    /// A short message for the user.
    Failed(String),
    Io(std::io::Error),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Stale => f.write_str("stale revision"),
            Error::NothingProposed => f.write_str("nothing proposed"),
            Error::Capped(why) | Error::Failed(why) => f.write_str(why),
            Error::Stopped => f.write_str("stopped"),
            Error::Io(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for Error {}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Error::Io(e)
    }
}

/// One open preview of a file. Changing calls (`event`, `fetch`) return nothing borrowed;
/// reading calls (`view`, `chunk`) borrow the session and write into an arena the host keeps.
pub trait Preview: Sized {
    /// Opens file 0 of `files` (and its companions) for `offer`'s app, at `state` when the
    /// session is reopened. Returns the session and the kind of view chosen.
    fn open(
        files: Files,
        kind: &str,
        offer: &Offer,
        state: Option<&[u8]>,
    ) -> Result<(Self, Kind), Error>;
    /// Opens file 0 for its text only: the indexing helper's way in.
    fn open_text(files: Files, kind: &str) -> Result<Self, Error>;

    /// Takes a user event. The host then calls `view`, unless the answer is not [`Next::View`].
    fn event(&mut self, event: Event<'_>) -> Result<Next, Error>;
    /// Writes the view now into `out`, which the host has emptied; with its state in
    /// `out.state`.
    fn view<'s>(&'s self, out: &mut Arena<'s>);

    /// Gets part of a large block ready; a stale revision is [`Error::Stale`].
    fn fetch(&mut self, block: u32, revision: u32, want: Want) -> Result<(), Error>;
    /// Writes what `fetch` got ready into `out`, which the host has emptied.
    fn chunk<'s>(&'s self, out: &mut Arena<'s>);

    /// Appends text from `cursor` (at most [`MAX_CHUNK`]) to `out`; the next cursor, or none
    /// at the end.
    fn text(&mut self, cursor: u64, out: &mut String) -> Result<Option<u64>, Error>;

    /// Appends the new bytes of the last proposal from `offset` (at most [`MAX_CHUNK`]) to
    /// `out`. Only sessions that propose implement it.
    fn proposed(&mut self, _offset: u64, _out: &mut Vec<u8>) -> Result<(), Error> {
        Err(Error::NothingProposed)
    }
    /// What the user decided about the last proposal.
    fn decided(&mut self, _saved: bool) -> Result<Next, Error> {
        Ok(Next::Same)
    }

    /// Whether the host stops this session after [`IDLE`] with no user input. Trusted code
    /// (built-ins, bragd's adapter) has no caps and runs on (a long first pass finishes);
    /// plugins idle.
    fn idles(&self) -> bool {
        false
    }
    /// The archive file 0 is read out of, when it stopped for want of a password: the app asks
    /// for it and opens the preview again. Trusted sessions only.
    fn locked(&self) -> Option<std::path::PathBuf> {
        None
    }
    /// Whether the session has no search of its own, so the host does `/` in its text blocks
    /// (`find`). Not a plugin: it gets the query itself.
    fn searched_by_host(&self) -> bool {
        false
    }
    /// Whether the session is Coxswain's own: only then may a button have Esc, which presses it
    /// instead of closing the view (`preview_keys::usable`). Not unless said: a plugin never
    /// keeps the user in its view.
    fn built_in(&self) -> bool {
        false
    }
}

/// The text preview of any file no other arm took (`preview::text`): a text read by its lines,
/// else its bytes. A file inside an archive has none: the desktop app draws it from memory by
/// its kind (`Preview.svelte`), the terminal app's F3 reads it there (`peek`).
fn any_text(files: Files) -> Result<text::TextFile, Error> {
    if matches!(files.source(0), Some(Source::Path(p)) if !p.exists() && crate::archive::split(&p).is_some()) {
        return Err(Error::Failed("inside an archive".into()));
    }
    text::TextFile::open_files(files)?.ok_or_else(|| Error::Failed("no text".into()))
}

/// Every kind of preview the apps open. One arm a preview; the parts of #1325 add theirs.
#[derive(Debug)]
pub enum Session {
    /// A neural network model or a local model (GGUF, safetensors): facts, layers, a chat
    /// template; Netron in the sealed web view in the desktop app.
    Models(Box<Models>),
    /// Chess and its family, EPD and FEN (`games`, #1350).
    #[cfg(feature = "games")]
    Games(Box<games::Games>),
    /// Go games in SGF (`go`, #1351).
    #[cfg(feature = "games")]
    Go(Box<go::Go>),
    /// Backgammon matches: `.mat`, and SGF files of backgammon games (`backgammon`, #1323).
    #[cfg(feature = "games")]
    Backgammon(Box<backgammon::Backgammon>),
    /// Workbooks, CSV and TSV, SQLite, dBase, and Parquet in the terminal app (`tables`, #1355).
    #[cfg(feature = "data")]
    Tables(Box<tables::Tables>),
    /// Text, code, logs, hex and command output (`text.rs`).
    Text(text::TextFile),
    /// A PDF: the platform's viewer in the desktop app, pages in a pager in the terminal app.
    #[cfg(feature = "documents")]
    Pdf(Pdf),
    /// A file a plugin shows (`plugins::Live`): a sealed instance of the plugin, with caps.
    #[cfg(feature = "plugins")]
    Plugin(Box<crate::plugins::Live>),
    /// Archives, container images and disk images (`archive`, #1353).
    Archive(Box<archive::Archive>),
    /// Comics (`archive`, #1353).
    Comic(Box<archive::Comic>),
    /// A CycloneDX BOM (#1358).
    #[cfg(feature = "bom")]
    Bom(Box<bom::BomPreview>),
    /// Build provenance and other attestations (#1358).
    #[cfg(feature = "provenance")]
    Provenance(Box<provenance::ProvenancePreview>),
    /// Pictures, old pictures, fonts, tracker music and GPX maps (`media`).
    Media(Media),
    /// Video, audio and the pictures a program makes (`converted`).
    Converted(Box<Converted>),
    /// Rendered documents: Markdown, diagrams, AsciiDoc, HTML pages, Word, notebooks
    /// (`document`).
    Document(Document),
    /// Calendars, address books, mail, EPUB books, certificates, property lists and data
    /// files' trees (`structured`).
    Structured(Structured),
}

impl Preview for Session {
    fn open(
        files: Files,
        kind: &str,
        offer: &Offer,
        state: Option<&[u8]>,
    ) -> Result<(Self, Kind), Error> {
        // Each part of #1325 adds its kinds here, before the fallback.
        if let Some(Source::Path(p)) = files.source(0)
            && Models::takes(&p, kind)
            && let Ok((s, k)) = Models::open(files.clone(), kind, offer, state)
        {
            return Ok((Session::Models(Box::new(s)), k));
        }
        #[cfg(feature = "games")]
        if kind == "chess"
            && crate::modules::off_for(kind).is_none()
            && files.source(0).is_some_and(|s| matches!(s, Source::Path(p) if games::Games::reads(&p)))
        {
            let (s, k) = games::Games::open(files, kind, offer, state)?;
            return Ok((Session::Games(Box::new(s)), k));
        }
        // A match file: a `.mat` (told from MATLAB's by its bytes) or an SGF file of backgammon
        // games (told from Go's), on the disk or inside an archive.
        #[cfg(feature = "games")]
        if matches!(kind, "backgammon" | "go" | "text")
            && crate::modules::on("games")
            && files.source(0).is_some_and(|s| matches!(s, Source::Path(p) if backgammon::Backgammon::reads(&p)))
        {
            let (s, k) = backgammon::Backgammon::open(files, kind, offer, state)?;
            return Ok((Session::Backgammon(Box::new(s)), k));
        }
        #[cfg(feature = "games")]
        if kind == "go"
            && crate::modules::off_for(kind).is_none()
            && files.source(0).is_some_and(|s| matches!(s, Source::Path(p) if go::Go::reads(&p)))
        {
            let (s, k) = go::Go::open(files, kind, offer, state)?;
            return Ok((Session::Go(Box::new(s)), k));
        }
        #[cfg(feature = "data")]
        if matches!(files.source(0), Some(Source::Path(p)) if tables::Tables::reads(kind, &p)) {
            // A file named as one that is none (Thumbs.db, Berkeley DB) is shown as today.
            if let Ok((s, k)) = tables::Tables::open(files.clone(), kind, offer, state) {
                return Ok((Session::Tables(Box::new(s)), k));
            }
        }
        if text::takes(&files, kind)
            && let Some(t) = text::TextFile::open_files(files.clone())?
        {
            return Ok((Session::Text(t), offer.choose(&[Kind::Blocks]).unwrap_or(Kind::Blocks)));
        }
        #[cfg(feature = "documents")]
        if kind == "pdf" {
            let (s, k) = Pdf::open(files, kind, offer, state)?;
            return Ok((Session::Pdf(s), k));
        }
        #[cfg(feature = "plugins")]
        if crate::plugins::plugin_kind(kind).is_some() {
            let (s, k) = crate::plugins::Live::open(files, kind, offer, state)?;
            return Ok((Session::Plugin(Box::new(s)), k));
        }
        if let Some(Source::Path(p)) = files.source(0)
            && media::takes(kind, &p)
            && let Ok((s, k)) = Media::open(files.clone(), kind, offer, state)
        {
            return Ok((Session::Media(s), k));
        }
        if let Some(Source::Path(p)) = files.source(0) {
            if archive::Archive::reads(&p, kind) {
                let (s, k) = archive::Archive::open(files, kind, offer, state)?;
                return Ok((Session::Archive(Box::new(s)), k));
            }
            if archive::Comic::reads(&p, kind) {
                let (s, k) = archive::Comic::open(files, kind, offer, state)?;
                return Ok((Session::Comic(Box::new(s)), k));
            }
        }
        // A BOM or provenance is read from a file on disk; bytes in memory (a command's output)
        // are neither.
        let path = match files.source(0) {
            Some(Source::Path(p)) => Some(p),
            Some(Source::Memory(_)) => None,
            None => return Err(Error::Failed("no file".into())),
        };
        let _ = &path;
        #[cfg(feature = "provenance")]
        if kind == "provenance" && path.is_some() && crate::modules::on("provenance") {
            match provenance::ProvenancePreview::open(files.clone(), offer) {
                Ok(p) => return Ok((Session::Provenance(Box::new(p)), Kind::Blocks)),
                // Not readable as provenance: a statement may still be a CycloneDX BOM.
                #[cfg(feature = "bom")]
                Err(_) if crate::modules::on("bom") && path.as_deref().is_some_and(crate::bom::sniff) => {}
                Err(e) => return Err(e),
            }
        }
        #[cfg(feature = "bom")]
        if let Some(path) = &path
            && crate::modules::on("bom")
            && (kind == "bom" || (kind == "provenance" && crate::bom::sniff(path)))
        {
            let (b, _) = <bom::BomPreview as Preview>::open(files, kind, offer, None)?;
            return Ok((Session::Bom(Box::new(b)), Kind::Blocks));
        }
        // A GeoTIFF of heights the picture reader cannot draw: GDAL's map, as before.
        let kind = match files.source(0) {
            Some(Source::Path(p)) if kind == "picture" && crate::geo::is_geotiff(&p) => "geo",
            _ => kind,
        };
        if let Some(Source::Path(p)) = files.source(0)
            && converted::takes(kind, &p)
            && let Ok((s, k)) = Converted::open(files.clone(), kind, offer, state)
        {
            return Ok((Session::Converted(Box::new(s)), k));
        }
        if let Some(Source::Path(p)) = files.source(0)
            && document::takes(kind, &p)
            && let Ok((s, k)) = Document::open(files.clone(), kind, offer, state)
        {
            return Ok((Session::Document(s), k));
        }
        if let Some(Source::Path(p)) = files.source(0)
            && structured::takes(kind, &p)
            && let Ok((s, k)) = Structured::open(files.clone(), kind, offer, state)
        {
            return Ok((Session::Structured(s), k));
        }
        // Any other file, and one of a module that is off: its text or its bytes.
        Ok((Session::Text(any_text(files)?), offer.choose(&[Kind::Blocks]).unwrap_or(Kind::Blocks)))
    }
    fn open_text(files: Files, kind: &str) -> Result<Self, Error> {
        #[cfg(feature = "data")]
        if matches!(files.source(0), Some(Source::Path(p)) if tables::Tables::reads(kind, &p))
            && let Ok(s) = tables::Tables::open_text(files.clone(), kind)
        {
            return Ok(Session::Tables(Box::new(s)));
        }
        if text::takes(&files, kind)
            && let Some(t) = text::TextFile::open_files(files.clone())?
        {
            return Ok(Session::Text(t));
        }
        #[cfg(feature = "documents")]
        if kind == "pdf" {
            return Pdf::open_text(files, kind).map(Session::Pdf);
        }
        #[cfg(feature = "plugins")]
        if crate::plugins::plugin_kind(kind).is_some() {
            return crate::plugins::Live::open_text(files, kind).map(|s| Session::Plugin(Box::new(s)));
        }
        any_text(files).map(Session::Text)
    }
    fn event(&mut self, event: Event<'_>) -> Result<Next, Error> {
        match self {
            Session::Models(s) => s.event(event),
            #[cfg(feature = "games")]
            Session::Games(s) => s.event(event),
            #[cfg(feature = "games")]
            Session::Go(s) => s.event(event),
            #[cfg(feature = "games")]
            Session::Backgammon(s) => s.event(event),
            #[cfg(feature = "data")]
            Session::Tables(s) => s.event(event),
            Session::Text(s) => s.event(event),
            #[cfg(feature = "documents")]
            Session::Pdf(s) => s.event(event),
            #[cfg(feature = "plugins")]
            Session::Plugin(s) => s.event(event),
            Session::Archive(s) => s.event(event),
            Session::Comic(s) => s.event(event),
            #[cfg(feature = "bom")]
            Session::Bom(s) => s.event(event),
            #[cfg(feature = "provenance")]
            Session::Provenance(s) => s.event(event),
            Session::Media(s) => s.event(event),
            Session::Converted(s) => s.event(event),
            Session::Document(s) => s.event(event),
            Session::Structured(s) => s.event(event),
        }
    }
    fn view<'s>(&'s self, out: &mut Arena<'s>) {
        match self {
            Session::Models(s) => s.view(out),
            #[cfg(feature = "games")]
            Session::Games(s) => s.view(out),
            #[cfg(feature = "games")]
            Session::Go(s) => s.view(out),
            #[cfg(feature = "games")]
            Session::Backgammon(s) => s.view(out),
            #[cfg(feature = "data")]
            Session::Tables(s) => s.view(out),
            Session::Text(s) => s.view(out),
            #[cfg(feature = "documents")]
            Session::Pdf(s) => s.view(out),
            #[cfg(feature = "plugins")]
            Session::Plugin(s) => s.view(out),
            Session::Archive(s) => s.view(out),
            Session::Comic(s) => s.view(out),
            #[cfg(feature = "bom")]
            Session::Bom(s) => s.view(out),
            #[cfg(feature = "provenance")]
            Session::Provenance(s) => s.view(out),
            Session::Media(s) => s.view(out),
            Session::Converted(s) => s.view(out),
            Session::Document(s) => s.view(out),
            Session::Structured(s) => s.view(out),
        }
    }
    fn fetch(&mut self, block: u32, revision: u32, want: Want) -> Result<(), Error> {
        match self {
            Session::Models(s) => s.fetch(block, revision, want),
            #[cfg(feature = "games")]
            Session::Games(s) => s.fetch(block, revision, want),
            #[cfg(feature = "games")]
            Session::Go(s) => s.fetch(block, revision, want),
            #[cfg(feature = "games")]
            Session::Backgammon(s) => s.fetch(block, revision, want),
            #[cfg(feature = "data")]
            Session::Tables(s) => s.fetch(block, revision, want),
            Session::Text(s) => s.fetch(block, revision, want),
            #[cfg(feature = "documents")]
            Session::Pdf(s) => s.fetch(block, revision, want),
            #[cfg(feature = "plugins")]
            Session::Plugin(s) => s.fetch(block, revision, want),
            Session::Archive(s) => s.fetch(block, revision, want),
            Session::Comic(s) => s.fetch(block, revision, want),
            #[cfg(feature = "bom")]
            Session::Bom(s) => s.fetch(block, revision, want),
            #[cfg(feature = "provenance")]
            Session::Provenance(s) => s.fetch(block, revision, want),
            Session::Media(s) => s.fetch(block, revision, want),
            Session::Converted(s) => s.fetch(block, revision, want),
            Session::Document(s) => s.fetch(block, revision, want),
            Session::Structured(s) => s.fetch(block, revision, want),
        }
    }
    fn chunk<'s>(&'s self, out: &mut Arena<'s>) {
        match self {
            Session::Models(s) => s.chunk(out),
            #[cfg(feature = "games")]
            Session::Games(s) => s.chunk(out),
            #[cfg(feature = "games")]
            Session::Go(s) => s.chunk(out),
            #[cfg(feature = "games")]
            Session::Backgammon(s) => s.chunk(out),
            #[cfg(feature = "data")]
            Session::Tables(s) => s.chunk(out),
            Session::Text(s) => s.chunk(out),
            #[cfg(feature = "documents")]
            Session::Pdf(s) => s.chunk(out),
            #[cfg(feature = "plugins")]
            Session::Plugin(s) => s.chunk(out),
            Session::Archive(s) => s.chunk(out),
            Session::Comic(s) => s.chunk(out),
            #[cfg(feature = "bom")]
            Session::Bom(s) => s.chunk(out),
            #[cfg(feature = "provenance")]
            Session::Provenance(s) => s.chunk(out),
            Session::Media(s) => s.chunk(out),
            Session::Converted(s) => s.chunk(out),
            Session::Document(s) => s.chunk(out),
            Session::Structured(s) => s.chunk(out),
        }
    }
    fn text(&mut self, cursor: u64, out: &mut String) -> Result<Option<u64>, Error> {
        match self {
            Session::Models(s) => s.text(cursor, out),
            #[cfg(feature = "games")]
            Session::Games(s) => s.text(cursor, out),
            #[cfg(feature = "games")]
            Session::Go(s) => s.text(cursor, out),
            #[cfg(feature = "games")]
            Session::Backgammon(s) => s.text(cursor, out),
            #[cfg(feature = "data")]
            Session::Tables(s) => s.text(cursor, out),
            Session::Text(s) => s.text(cursor, out),
            #[cfg(feature = "documents")]
            Session::Pdf(s) => s.text(cursor, out),
            #[cfg(feature = "plugins")]
            Session::Plugin(s) => s.text(cursor, out),
            Session::Archive(s) => s.text(cursor, out),
            Session::Comic(s) => s.text(cursor, out),
            #[cfg(feature = "bom")]
            Session::Bom(s) => s.text(cursor, out),
            #[cfg(feature = "provenance")]
            Session::Provenance(s) => s.text(cursor, out),
            Session::Media(s) => s.text(cursor, out),
            Session::Converted(s) => s.text(cursor, out),
            Session::Document(s) => s.text(cursor, out),
            Session::Structured(s) => s.text(cursor, out),
        }
    }
    fn proposed(&mut self, offset: u64, out: &mut Vec<u8>) -> Result<(), Error> {
        match self {
            Session::Models(s) => s.proposed(offset, out),
            #[cfg(feature = "games")]
            Session::Games(s) => s.proposed(offset, out),
            #[cfg(feature = "games")]
            Session::Go(s) => s.proposed(offset, out),
            #[cfg(feature = "games")]
            Session::Backgammon(s) => s.proposed(offset, out),
            #[cfg(feature = "data")]
            Session::Tables(s) => s.proposed(offset, out),
            Session::Text(s) => s.proposed(offset, out),
            #[cfg(feature = "documents")]
            Session::Pdf(s) => s.proposed(offset, out),
            #[cfg(feature = "plugins")]
            Session::Plugin(s) => s.proposed(offset, out),
            Session::Archive(s) => s.proposed(offset, out),
            Session::Comic(s) => s.proposed(offset, out),
            #[cfg(feature = "bom")]
            Session::Bom(s) => s.proposed(offset, out),
            #[cfg(feature = "provenance")]
            Session::Provenance(s) => s.proposed(offset, out),
            Session::Media(s) => s.proposed(offset, out),
            Session::Converted(s) => s.proposed(offset, out),
            Session::Document(s) => s.proposed(offset, out),
            Session::Structured(s) => s.proposed(offset, out),
        }
    }
    fn decided(&mut self, saved: bool) -> Result<Next, Error> {
        match self {
            Session::Models(s) => s.decided(saved),
            #[cfg(feature = "games")]
            Session::Games(s) => s.decided(saved),
            #[cfg(feature = "games")]
            Session::Go(s) => s.decided(saved),
            #[cfg(feature = "games")]
            Session::Backgammon(s) => s.decided(saved),
            #[cfg(feature = "data")]
            Session::Tables(s) => s.decided(saved),
            Session::Text(s) => s.decided(saved),
            #[cfg(feature = "documents")]
            Session::Pdf(s) => s.decided(saved),
            #[cfg(feature = "plugins")]
            Session::Plugin(s) => s.decided(saved),
            Session::Archive(s) => s.decided(saved),
            Session::Comic(s) => s.decided(saved),
            #[cfg(feature = "bom")]
            Session::Bom(s) => s.decided(saved),
            #[cfg(feature = "provenance")]
            Session::Provenance(s) => s.decided(saved),
            Session::Media(s) => s.decided(saved),
            Session::Converted(s) => s.decided(saved),
            Session::Document(s) => s.decided(saved),
            Session::Structured(s) => s.decided(saved),
        }
    }
    fn idles(&self) -> bool {
        match self {
            Session::Models(s) => s.idles(),
            #[cfg(feature = "games")]
            Session::Games(s) => s.idles(),
            #[cfg(feature = "games")]
            Session::Go(s) => s.idles(),
            #[cfg(feature = "games")]
            Session::Backgammon(s) => s.idles(),
            #[cfg(feature = "data")]
            Session::Tables(s) => s.idles(),
            Session::Text(s) => s.idles(),
            #[cfg(feature = "documents")]
            Session::Pdf(s) => s.idles(),
            #[cfg(feature = "plugins")]
            Session::Plugin(s) => s.idles(),
            Session::Archive(s) => s.idles(),
            Session::Comic(s) => s.idles(),
            #[cfg(feature = "bom")]
            Session::Bom(s) => s.idles(),
            #[cfg(feature = "provenance")]
            Session::Provenance(s) => s.idles(),
            Session::Media(s) => s.idles(),
            Session::Converted(s) => s.idles(),
            Session::Document(s) => s.idles(),
            Session::Structured(s) => s.idles(),
        }
    }
    fn searched_by_host(&self) -> bool {
        match self {
            // These search by themselves.
            Session::Models(_) | Session::Text(_) => false,
            #[cfg(feature = "data")]
            Session::Tables(_) => false,
            #[cfg(feature = "documents")]
            Session::Pdf(_) => false,
            #[cfg(feature = "plugins")]
            Session::Plugin(_) => false,
            _ => true,
        }
    }
    fn locked(&self) -> Option<std::path::PathBuf> {
        match self {
            #[cfg(feature = "games")]
            Session::Games(s) => s.locked(),
            #[cfg(feature = "games")]
            Session::Go(s) => s.locked(),
            #[cfg(feature = "games")]
            Session::Backgammon(s) => s.locked(),
            _ => None,
        }
    }
    /// Every arm is Coxswain's own; a plugin's arm answers false.
    fn built_in(&self) -> bool {
        match self {
            Session::Text(_) | Session::Archive(_) | Session::Comic(_) | Session::Media(_) | Session::Models(_) | Session::Converted(_) | Session::Document(_) | Session::Structured(_) => true,
            #[cfg(feature = "documents")]
            Session::Pdf(_) => true,
            #[cfg(feature = "games")]
            Session::Games(_) | Session::Go(_) | Session::Backgammon(_) => true,
            #[cfg(feature = "data")]
            Session::Tables(_) => true,
            #[cfg(feature = "bom")]
            Session::Bom(_) => true,
            #[cfg(feature = "provenance")]
            Session::Provenance(_) => true,
            #[cfg(feature = "plugins")]
            Session::Plugin(_) => false,
        }
    }
}

/// What a button asks the app itself to do, by the button's id (`app:settings:<section>`,
/// `app:copy:<text>`): the app does it and the session hears nothing of it. Only built-in
/// previews give such buttons; the plugin host refuses ids that start with `app:`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AppAction {
    /// Open Settings at this section (its `--settings=` name).
    Settings(String),
    /// Put this text on the clipboard (an install line), and say so.
    Copy(String),
    /// *Convert e-book* on the book shown (`preview::Converted`).
    ConvertEbook,
    /// *Build PDF of AsciiDoc* on the document shown (`preview::Document`).
    AdocPdf,
    /// *Run this page's scripts* on the page shown (`preview::Document`).
    PageScripts,
}

impl AppAction {
    /// The id of a button that asks for `self`.
    pub fn id(&self) -> String {
        match self {
            AppAction::Settings(s) => format!("app:settings:{s}"),
            AppAction::Copy(t) => format!("app:copy:{t}"),
            AppAction::ConvertEbook | AppAction::AdocPdf | AppAction::PageScripts => self.id_str().into(),
        }
    }

    /// The id of an action that carries no text.
    pub const fn id_str(&self) -> &'static str {
        match self {
            AppAction::ConvertEbook => "app:convert_ebook",
            AppAction::AdocPdf => "app:adoc_pdf",
            AppAction::PageScripts => "app:page_scripts",
            AppAction::Settings(_) | AppAction::Copy(_) => "app:",
        }
    }

    /// The action a button id asks the app for; none for a session's own button.
    pub fn of(id: &str) -> Option<AppAction> {
        let rest = id.strip_prefix("app:")?;
        match rest {
            "convert_ebook" => return Some(AppAction::ConvertEbook),
            "adoc_pdf" => return Some(AppAction::AdocPdf),
            "page_scripts" => return Some(AppAction::PageScripts),
            _ => {}
        }
        if let Some(s) = rest.strip_prefix("settings:") {
            return Some(AppAction::Settings(s.to_string()));
        }
        rest.strip_prefix("copy:").map(|t| AppAction::Copy(t.to_string()))
    }
}

/// The texts every preview shares, in the user's language.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Label {
    /// The button of a session stopped by a cap.
    OpenAgain,
    /// A preview, or a plugin, that gives only a web view, in the terminal app.
    DesktopOnly,
    /// A plugin whose manifest says `edits = true`, in Settings → Plugins and when installing.
    MayPropose,
    /// Keep a proposed change.
    Save,
    /// Drop a proposed change.
    Discard,
}

impl Label {
    pub fn text(self) -> String {
        match self {
            Label::OpenAgain => crate::t!("preview.open_again"),
            Label::DesktopOnly => crate::t!("preview.desktop_only"),
            Label::MayPropose => crate::t!("preview.may_propose"),
            Label::Save => crate::t!("preview.save"),
            Label::Discard => crate::t!("preview.discard"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offer_gives_the_richest_kind_both_know() {
        let t = Offer::terminal("en-GB", 80, 24);
        let d = Offer::desktop("en-GB", 800, 600);
        assert_eq!(t.choose(&[Kind::Web]), None);
        assert_eq!(t.choose(&[Kind::Web, Kind::Blocks]), Some(Kind::Blocks));
        assert_eq!(d.choose(&[Kind::Blocks, Kind::Web]), Some(Kind::Web));
        assert_eq!(d.choose(&[Kind::Blocks]), Some(Kind::Blocks));
        // A plugin gets a web view only where its sealed view holds; elsewhere its blocks, and a
        // plugin with no blocks gets nothing chosen (the app then says it needs a web view).
        let p = Offer::desktop_plugin("en-GB", 800, 600);
        assert_eq!(p.choose(&[Kind::Web, Kind::Blocks]), Some(if PLUGIN_WEB { Kind::Web } else { Kind::Blocks }));
        assert_eq!(p.choose(&[Kind::Web]), PLUGIN_WEB.then_some(Kind::Web));
    }

    #[test]
    fn app_actions_round_trip_by_their_ids() {
        for a in [AppAction::Settings("disk_images".into()), AppAction::Copy("pkg install 7-zip".into()), AppAction::ConvertEbook, AppAction::AdocPdf, AppAction::PageScripts] {
            assert_eq!(AppAction::of(&a.id()), Some(a));
        }
        assert_eq!(AppAction::of("unlock"), None);
        assert_eq!(AppAction::of("app:other"), None);
    }

    #[test]
    fn counts_read_as_numbers() {
        assert_eq!(Count::Exact(12).label(), "12");
        assert!(Count::AtLeast(12).label().contains("12"));
        assert_eq!(Count::AtLeast(7).get(), 7);
        for l in [
            Label::OpenAgain,
            Label::DesktopOnly,
            Label::MayPropose,
            Label::Save,
            Label::Discard,
        ] {
            assert!(!l.text().starts_with("preview."), "{l:?}");
        }
    }
}
