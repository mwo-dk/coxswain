//! Video, audio and the pictures a program makes, on the preview blocks (#1382;
//! `docs/plugins/interactive.md`, rows 15, 24, 25 and 26): ffmpeg's frame of a video and a
//! song's waveform, ImageMagick's HEIC, GIMP and RAW photos, GDAL's map of geodata, OpenSCAD's
//! model, KiCad's board and schematic, and calibre's e-books. The programs run through
//! `convert` (installed, or in a container), as the desktop app's preview ran them before.
//!
//! - A video or a song the app's own player plays is a `media` block, with ffmpeg's frame as the
//!   video's poster and the song's waveform above it, made without asking when ffmpeg runs
//!   without a pull. When the player cannot play it (a codec it lacks, [`Event::Unplayable`]),
//!   the preview becomes the frame or waveform, as for a kind no player plays.
//! - Every other kind is a converter: a `choice` of the engines (an installed program, a
//!   container), and by its state a button (Render, Pull its image, Try again, Stop a pull), a
//!   note saying why nothing runs (the kind is off, nothing is installed: with the line that
//!   installs it), `busy` while the program runs, and its result: a picture, a PDF the app's
//!   viewer shows, or a book (its cover, title and authors, its first chapter drawn, and all its
//!   text).
//!
//! A program starts by itself once the file has stayed shown a moment (`Spec::wait`), never
//! when its image must be pulled first. The terminal app gets the file's facts as `fields`, and
//! a tab with what its viewer showed before (the source of a text file, else its bytes).

use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::time::{Duration, Instant};

use super::html::{self, Line};
use super::{
    App, AppAction, Arena, Block, Button, Count, Error, Event, Files, Got, Kind, Next, Offer, PictureSource, Preview, Role,
    Source, Span, Want,
};
use crate::config::{Action, PreviewConfig};
use crate::convert::{self, Converted as Made, Engine};
use crate::t;

/// The kinds this session shows (`viewers::detect_any`).
pub const KINDS: &[&str] = &[
    "video", "audio", "video_other", "audio_other", "heif", "raw", "magick", "geo", "kicad", "scad", "ebook", "latex", "office", "typst", "postscript", "xps",
    "plantuml", "d2", "ditaa", "svgbob", "pikchr", "nomnoml", "wavedrom", "vega", "vegalite", "dbml", "erd", "bytefield", "rst", "duckdb",
];

/// Slide decks: their slides show at once (the desktop app's documents viewer draws them, the
/// terminal app their text), until LibreOffice's PDF is made.
const DECKS: &[&str] = &["pptx", "pptm", "ppsx", "potx"];

/// The most bytes of a PDF a program made whose text the terminal app shows a page at a time.
const MOST_PDF: u64 = 256 * 1024 * 1024;

/// The most bytes of a book's text shown (as the search reads it).
const MOST_BOOK: u64 = 64 * 1024 * 1024;

/// How long a file is shown before its engines are looked for: the old preview's wait.
const LOOK_WAIT: Duration = Duration::from_millis(150);
/// How long a video or song is shown before its frame or waveform is made.
const STILL_WAIT: Duration = Duration::from_millis(200);
/// The most bytes of a text file's source the terminal app shows beside its picture.
const MOST_TEXT_SOURCE: u64 = 16 * 1024 * 1024;

/// The state of a view whose last run failed.
const FAILED: &[u8] = b"failed";
/// The media type of a file no player is known to play.
const OTHER_MIME: &str = "application/octet-stream";

/// Block ids.
const ROOT: u32 = 1;
const FIELDS: u32 = 2;
const ENGINE: u32 = 3;
const NOTE: u32 = 4;
const BUTTONS: u32 = 5;
const ERROR: u32 = 6;
const PICTURE: u32 = 7;
const MEDIA: u32 = 8;
const STILL: u32 = 9;
const CHAPTER: u32 = 10;
const BOOK: u32 = 11;
const COVER: u32 = 12;
const ABOUT: u32 = 13;
const OTHER: u32 = 14;
const SPLIT: u32 = 15;
const TABS: u32 = 16;
const PARTS: u32 = 17;
const HTML: u32 = 18;
const TABLE: u32 = 19;
const PAGER: u32 = 20;
const SLIDES: u32 = 21;
const WEB: u32 = 22;
/// A page's text block in the PDF pager: this plus the page's number.
const PAGE0: u32 = 1_000;
/// A slide's text block in the slides' pager: this plus the slide's number.
const SLIDE0: u32 = 1_000_000;

/// How a kind's converter runs: its tool (`preview_tools`), how long the file stays shown before
/// it starts by itself, and its button's text.
#[derive(Debug, Clone, Copy)]
struct Spec {
    tool: &'static str,
    wait: Duration,
    verb: &'static str,
}

fn spec(kind: &str, terminal: bool) -> Option<Spec> {
    let s = |tool, ms, verb| Some(Spec { tool, wait: Duration::from_millis(ms), verb });
    match kind {
        "video" | "video_other" => s("ffmpeg", 150, "convert.render"),
        "audio" | "audio_other" => s("waveform", 150, "convert.render"),
        "heif" => s("heif", 150, "convert.render"),
        "magick" => s("imagemagick", 150, "convert.render"),
        "raw" => s("raw", 150, "convert.render"),
        "geo" => s("gdal", 150, "convert.render"),
        "scad" => s("openscad", 150, "convert.render"),
        // The terminal app draws pictures, not PDF: the board's picture.
        "kicad" if terminal => s("kicad_thumb", 150, "convert.render"),
        "kicad" => s("kicad", 150, "convert.render"),
        // calibre makes the book an EPUB in a second or two, once it has stayed shown a moment.
        "ebook" => s("calibre", 400, "convert.render"),
        // A build takes a while: by itself (`latex_auto`) once the file has stayed shown.
        "latex" => s("latex", 800, "convert.build_pdf"),
        // LibreOffice takes a few seconds: it starts once the file has been shown a moment.
        "office" => s("libreoffice", 600, "convert.render"),
        "typst" => s("typst", 150, "convert.build_pdf"),
        "postscript" => s("ghostscript", 150, "convert.render"),
        "xps" => s("gxps", 150, "convert.render"),
        "plantuml" => s("plantuml", 150, "convert.render"),
        "rst" => s("pandoc", 150, "convert.render"),
        "duckdb" => s("duckdb", 150, "convert.read_tables"),
        // Kroki's diagram kinds: the tool is the kind.
        k if crate::export::kroki(k).is_some() => KINDS.iter().find(|x| **x == k).and_then(|&k| s(k, 150, "convert.render")),
        _ => None,
    }
}

/// The engine picked for each tool while the app runs, as the desktop app's buttons kept it.
/// The most of a deck the desktop app's documents viewer reads whole.
const MOST_DECK: u64 = 25 * 1024 * 1024;

/// The engine picked for each tool, kept in the state file (`AppState::preview_engines`), so a
/// pick lasts across restarts in both apps; read once.
static CHOSEN: Mutex<Option<std::collections::BTreeMap<String, String>>> = Mutex::new(None);

fn chosen<R>(f: impl FnOnce(&mut std::collections::BTreeMap<String, String>) -> R) -> R {
    let mut c = CHOSEN.lock().unwrap_or_else(|e| e.into_inner());
    f(c.get_or_insert_with(|| crate::state::AppState::load().preview_engines))
}

/// One change to the picks, made to the state file as it is now (another app may have changed
/// others) and to this app's copy.
fn keep(change: impl Fn(&mut std::collections::BTreeMap<String, String>)) {
    chosen(|m| change(m));
    let _ = crate::state::AppState::edit(|st| change(&mut st.preview_engines));
}

fn chosen_of(tool: &str) -> Option<String> {
    chosen(|m| m.get(tool).cloned())
}

/// A kind's choice changed (*Preview with…*, Settings): the engines picked for its tools in a
/// preview are forgotten, so it follows the new choice.
pub fn forget(kind: &str) {
    let Some(k) = crate::preview_tools::kind_of(kind) else { return };
    keep(|m| m.retain(|tool, _| !k.tools.iter().any(|t| t.id == *tool)));
}

fn choose(tool: &'static str, id: &str) {
    keep(|m| {
        m.insert(tool.to_string(), id.to_string());
    });
}

/// Whether `kind` of the file at `path` opens this session: its module is on and the file is on
/// the disk, here (a file inside an archive or only in the cloud keeps its old preview).
pub fn takes(kind: &str, path: &Path) -> bool {
    KINDS.contains(&kind) && crate::modules::off_for(kind).is_none() && path.is_file() && !crate::cloud::unasked(path)
}

/// The media type of a video or a song the app's player plays, by its ending.
fn media_mime(ext: &str) -> &'static str {
    match ext {
        "mp4" | "m4v" => "video/mp4",
        "webm" => "video/webm",
        "mkv" => "video/x-matroska",
        "mov" => "video/quicktime",
        "ogv" => "video/ogg",
        "mp3" => "audio/mpeg",
        "flac" => "audio/flac",
        "wav" => "audio/wav",
        "ogg" | "opus" => "audio/ogg",
        "m4a" | "aac" => "audio/mp4",
        _ => OTHER_MIME,
    }
}

/// What the converter is doing.
enum State {
    /// Shown a moment before the engines are looked for (podman is asked): a cursor moving
    /// through a folder starts nothing.
    Opening(Instant),
    /// The engines being looked for on a thread, and what was made before.
    Looking(Receiver<(Vec<Engine>, Option<usize>, Option<Outcome>)>),
    /// Waiting the moment before it starts by itself.
    Waiting(Instant),
    /// Waiting for the user: a container's image to pull, or Render.
    Idle,
    Running { made: Receiver<Result<Option<Outcome>, String>>, image: Option<String>, pulling: String },
    Failed(String),
    Done(Shown),
}

/// A result as a thread makes it ready: its files by path, a book's text read.
enum Outcome {
    Picture { path: PathBuf, mime: &'static str },
    /// `pages`: its text a page at a time, for the terminal app, which shows no PDF.
    Pdf { path: PathBuf, note: Option<String>, instead: Option<String>, pages: Vec<Vec<String>> },
    Book { cover: Option<PathBuf>, title: String, authors: String, chapter: Vec<Line>, text: Vec<String> },
    /// pandoc's page: the file for the desktop app's documents viewer, its lines for the terminal.
    Html { path: PathBuf, lines: Vec<Line> },
    /// DuckDB's rows: the columns of the first, then each row's cells.
    Table { columns: Vec<String>, rows: Vec<Vec<String>> },
    Text(Vec<String>),
}

/// The text of a PDF a program made, a page at a time, each page its lines.
fn pdf_pages(path: &Path) -> Vec<Vec<String>> {
    // shortcut: reads the whole PDF (ours, made from one file, so small); L (#1384) brings the
    // PDF's page index, which a PDF of thousands of pages would want.
    let mut pages = vec![];
    crate::extract::pdf::pages(path, MOST_PDF, &mut |p| {
        pages.push(crate::extract::tidy(p).lines().map(str::to_string).collect());
        true
    });
    pages
}

/// DuckDB's JSON (an array of objects) as a table, as the desktop app's grid had it: the first
/// object's keys, in its order, are the columns; a value that is no string is written as JSON,
/// none is empty.
fn json_table(text: &str) -> (Vec<String>, Vec<Vec<String>>) {
    /// An object's fields in the order written (`serde_json`'s map sorts them).
    struct Ordered(Vec<(String, serde_json::Value)>);
    impl<'de> serde::Deserialize<'de> for Ordered {
        fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
            struct V;
            impl<'de> serde::de::Visitor<'de> for V {
                type Value = Ordered;
                fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                    f.write_str("an object")
                }
                fn visit_map<A: serde::de::MapAccess<'de>>(self, mut m: A) -> Result<Ordered, A::Error> {
                    let mut v = vec![];
                    while let Some(kv) = m.next_entry()? {
                        v.push(kv);
                    }
                    Ok(Ordered(v))
                }
            }
            d.deserialize_map(V)
        }
    }
    let rows: Vec<Ordered> = serde_json::from_str(text).unwrap_or_default();
    let columns: Vec<String> = rows.first().map(|r| r.0.iter().map(|(k, _)| k.clone()).collect()).unwrap_or_default();
    let cell = |v: Option<&serde_json::Value>| match v {
        None | Some(serde_json::Value::Null) => String::new(),
        Some(serde_json::Value::String(s)) => s.clone(),
        Some(v) => v.to_string(),
    };
    let rows = rows.iter().map(|r| columns.iter().map(|c| cell(r.0.iter().find(|(k, _)| k == c).map(|(_, v)| v))).collect()).collect();
    (columns, rows)
}

/// What a program made, made ready to show, off the app's thread: a book's chapter drawn and
/// its whole text read (a chapter that trips the scanner is left out, never the app).
fn outcome(made: Made, terminal: bool) -> Outcome {
    match made.kind {
        "png" | "svg" if made.file.is_some() => Outcome::Picture { path: made.file.unwrap_or_default(), mime: if made.kind == "png" { "image/png" } else { "image/svg+xml" } },
        "pdf" if made.file.is_some() => {
            let path = made.file.unwrap_or_default();
            let pages = if terminal { pdf_pages(&path) } else { vec![] };
            Outcome::Pdf { path, note: made.note, instead: made.instead, pages }
        }
        "html" if made.file.is_some() => {
            let text = made.text.unwrap_or_default();
            let lines = if terminal { std::panic::catch_unwind(|| html::lines(&text)).unwrap_or_default() } else { vec![] };
            Outcome::Html { path: made.file.unwrap_or_default(), lines }
        }
        "json" => {
            let (columns, rows) = json_table(made.text.as_deref().unwrap_or("[]"));
            Outcome::Table { columns, rows }
        }
        "ebook" => {
            let book = made.book.unwrap_or(convert::Book { title: String::new(), authors: String::new(), html: None, epub: None });
            let chapter = book.html.as_deref().and_then(|h| std::panic::catch_unwind(|| html::lines(h)).ok()).unwrap_or_default();
            // All its text, as the terminal app's viewer showed it: from calibre's EPUB.
            let text = book.epub.as_deref().and_then(|e| crate::extract::book::text(e, MOST_BOOK)).unwrap_or_default();
            Outcome::Book { cover: made.file, title: book.title, authors: book.authors, chapter, text: crate::extract::tidy(&text).lines().map(str::to_string).collect() }
        }
        _ => Outcome::Text(made.text.unwrap_or_default().lines().map(str::to_string).collect()),
    }
}

/// A result, its files handed in.
enum Shown {
    Picture { file: u32, mime: &'static str, note: Option<String> },
    Pdf { file: u32, note: Option<String>, instead: Option<String>, pages: Vec<Vec<String>> },
    Book { cover: Option<u32>, title: String, authors: String, chapter: Vec<Line>, text: Vec<String> },
    Html { file: u32, lines: Vec<Line> },
    Table { columns: Vec<String>, rows: Vec<Vec<String>> },
    /// What came is no kind this session draws.
    Text(Vec<String>),
}

/// The video or song played: its poster or waveform, made without asking once it has been
/// shown a moment.
enum Still {
    Waiting(Instant),
    Making(Receiver<Option<PathBuf>>),
    Made(Option<u32>),
}

enum Mode {
    Play { mime: &'static str, still: Still },
    Convert,
}

/// What the terminal app showed of the file before: its bytes, or its text.
enum Other {
    Bytes,
    Source { text: String, starts: Vec<usize> },
}

/// What `fetch` got ready.
enum Ready {
    Nothing,
    Lines(u32, std::ops::Range<u64>),
    Rows(std::ops::Range<u64>),
    /// A page of the PDF pager or the slides' pager: the pager's id and the page.
    Page(u32, u64),
}

/// One video, song, or file a program draws, open for its preview.
pub struct Converted {
    files: Files,
    path: PathBuf,
    name: String,
    kind: &'static str,
    cfg: PreviewConfig,
    terminal: bool,
    /// The key that opens the file in its app, as the notes name it.
    open_key: String,
    spec: Spec,
    mode: Mode,
    engines: Vec<Engine>,
    /// The engine shown as picked: an index of `engines`.
    engine: Option<usize>,
    state: State,
    /// The status line: why an engine cannot be picked.
    said: String,
    facts: Vec<(String, String)>,
    /// The facts coming from a thread (ffprobe, gdalinfo): F3 shows the view at once, busy.
    facts_coming: Option<Receiver<Vec<(String, String)>>>,
    other: Option<Other>,
    got: Ready,
    /// Bumped when the result changes: its blocks are new.
    revision: u32,
    /// The last run of this session failed: reopened, it waits for Try again.
    failed_before: bool,
    /// A slide deck (`DECKS`).
    deck: bool,
    /// A deck's text a slide at a time, for the terminal app until LibreOffice's PDF is made.
    slides: Vec<String>,
    /// The page shown of the PDF's text, and the slide of the deck's (terminal app).
    page: u64,
    slide: u64,
    /// The kind of view the app draws now; `wanted` tells when it must switch.
    showing: Kind,
}

impl std::fmt::Debug for Converted {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Converted").field("name", &self.name).field("kind", &self.kind).finish_non_exhaustive()
    }
}

fn ending(path: &Path) -> String {
    path.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default()
}

/// Lines of `text`, at their starts.
fn starts(text: &str) -> Vec<usize> {
    std::iter::once(0).chain(text.match_indices('\n').map(|(i, _)| i + 1)).filter(|&i| i < text.len() || i == 0).collect()
}

/// A pager's page after `step`, among `n`.
fn stepped(at: u64, n: u64, step: super::Step) -> u64 {
    let last = n.saturating_sub(1);
    match step {
        super::Step::By(d) => at.saturating_add_signed(d).min(last),
        super::Step::First => 0,
        super::Step::Last => last,
        // A move aside is a game's (a variation): a page has none.
        super::Step::Aside(_) => at,
    }
}

/// When nothing shows the file without an install or a download: what would, the line that
/// installs its program, and the container to pull (an index of `engines`).
struct Would {
    text: String,
    note: String,
    install: Option<String>,
    pull: Option<usize>,
}

fn would(engines: &[Engine], tool: &str) -> Option<Would> {
    let local: Vec<&Engine> = engines.iter().filter(|x| x.id.starts_with("local:")).collect();
    let ctr = engines.iter().position(|x| x.id.starts_with("container:"));
    let c = ctr.map(|i| &engines[i]);
    if local.iter().any(|x| x.available) || c.is_some_and(|c| c.available && !c.needs_pull) {
        return None;
    }
    let size = c.and_then(|c| c.size.as_ref()).map(|s| format!(" ({s})")).unwrap_or_default();
    let text = match (local.first(), c) {
        (None, _) => t!("convert.container_only", "tool" => tool),
        (Some(p), Some(c)) if c.available => t!("ptools.would", "program" => p.label, "size" => size),
        (Some(p), Some(c)) if c.image.is_some() => t!("ptools.would_runtime", "program" => p.label, "size" => size),
        (Some(p), _) => t!("ptools.would_install", "program" => p.label),
    };
    Some(Would {
        text,
        note: c.filter(|c| !c.available && c.image.is_some()).map(|c| c.note.clone()).unwrap_or_default(),
        install: local.iter().find_map(|x| x.install.clone()),
        pull: ctr.filter(|&i| engines[i].available),
    })
}

impl Converted {
    /// The engine a run uses: the one picked, when it is available, else the first available.
    fn engine(&self) -> Option<&Engine> {
        self.engine.and_then(|i| self.engines.get(i)).filter(|e| e.available).or_else(|| self.engines.iter().find(|e| e.available))
    }

    fn off(&self) -> bool {
        self.engines.first().is_some_and(|e| e.id == "off:")
    }

    /// Starts the program on a thread.
    fn start(&mut self) {
        let Some(eng) = self.engine().cloned() else { return self.state = State::Idle };
        let (tx, rx) = channel();
        let (cfg, path, tool, terminal) = (self.cfg.clone(), self.path.clone(), self.spec.tool, self.terminal);
        let image = eng.image.clone().filter(|_| eng.id.starts_with("container:"));
        std::thread::spawn(move || {
            let _ = tx.send(convert::convert(&cfg, &path, tool, &eng.id, false).map(|m| m.map(|m| outcome(m, terminal))));
        });
        self.state = State::Running { made: rx, image, pulling: String::new() };
    }

    /// File `p` handed in, once: a result shown again keeps its number.
    fn add(&self, p: &Path) -> u32 {
        (0..self.files.len()).find(|&n| self.files.source(n) == Some(Source::Path(p.to_path_buf()))).unwrap_or_else(|| self.files.add(Source::Path(p.to_path_buf())))
    }

    /// A result, its files handed in.
    fn shown(&mut self, made: Outcome) -> State {
        let shown = match made {
            Outcome::Picture { path, mime } => {
                let note = match self.kind {
                    "video_other" | "video" => Some(t!("media.frame_note", "key" => self.open_key)),
                    "audio_other" | "audio" => Some(t!("media.wave_note", "key" => self.open_key)),
                    _ => None,
                };
                Shown::Picture { file: self.add(&path), mime, note }
            }
            Outcome::Pdf { path, note, instead, pages } => Shown::Pdf { file: self.add(&path), note, instead, pages },
            Outcome::Html { path, lines } => Shown::Html { file: self.add(&path), lines },
            Outcome::Table { columns, rows } => Shown::Table { columns, rows },
            Outcome::Book { cover, title, authors, chapter, text } => Shown::Book { cover: cover.map(|c| self.add(&c)), title, authors, chapter, text },
            Outcome::Text(t) => Shown::Text(t),
        };
        self.revision += 1;
        // A new result starts on its first page: the last one may have had more.
        self.page = 0;
        State::Done(shown)
    }

    /// Looks for the engines and what was made before, on a thread.
    fn look(&mut self) {
        let (tx, rx) = channel();
        let (cfg, path, tool, terminal) = (self.cfg.clone(), self.path.clone(), self.spec.tool, self.terminal);
        std::thread::spawn(move || {
            let engines = convert::engines(&cfg, tool);
            // An engine picked in a preview counts while the kind's choice (Settings, Preview
            // with…) is the default; a choice made there wins.
            let picked = (crate::preview_tools::choice(&cfg, tool) == "auto")
                .then(|| chosen_of(tool))
                .flatten()
                .and_then(|id| engines.iter().position(|e| e.id == id && e.available));
            let eng = picked.or_else(|| engines.iter().position(|e| e.available));
            let cached = eng.and_then(|i| convert::convert(&cfg, &path, tool, &engines[i].id, true).ok().flatten()).map(|m| outcome(m, terminal));
            let _ = tx.send((engines, picked, cached));
        });
        self.state = State::Looking(rx);
    }

    /// The engines found and what was made before: shown at once; else a run starts by itself in
    /// a moment, unless an image must be pulled, nothing is installed, or the last run failed.
    fn found(&mut self, engines: Vec<Engine>, picked: Option<usize>, cached: Option<Outcome>) {
        self.engines = engines;
        self.engine = picked;
        let tool = self.spec.tool;
        self.state = match (self.off(), self.engine().cloned(), cached) {
            (true, ..) | (_, None, _) => State::Idle,
            (_, _, Some(made)) => self.shown(made),
            (_, Some(eng), None) if eng.needs_pull || would(&self.engines, tool).is_some() || self.failed_before || (self.kind == "latex" && !self.cfg.latex_auto) => State::Idle,
            _ => State::Waiting(Instant::now()),
        };
    }

    /// The answer of a run that ended; whether anything changed.
    fn poll(&mut self) -> bool {
        let mut changed = false;
        if let Some(rx) = &self.facts_coming {
            match rx.try_recv() {
                Ok(f) => {
                    self.facts = f;
                    self.facts_coming = None;
                    changed = true;
                }
                Err(TryRecvError::Disconnected) => self.facts_coming = None,
                Err(TryRecvError::Empty) => {}
            }
        }
        if let Mode::Play { mime, still: Still::Waiting(at) } = &self.mode
            && at.elapsed() >= STILL_WAIT
        {
            let (tx, rx) = channel();
            let (c, p, tool) = (self.cfg.clone(), self.path.clone(), self.spec.tool);
            std::thread::spawn(move || {
                let _ = tx.send(convert::thumbnail(&c, &p, tool).ok().flatten());
            });
            self.mode = Mode::Play { mime, still: Still::Making(rx) };
        }
        if let Mode::Play { still: Still::Making(rx), .. } = &self.mode {
            match rx.try_recv() {
                Ok(p) => {
                    let n = p.map(|p| self.add(&p));
                    self.mode = match &self.mode {
                        Mode::Play { mime, .. } => Mode::Play { mime, still: Still::Made(n) },
                        Mode::Convert => Mode::Convert,
                    };
                    changed = true;
                }
                Err(TryRecvError::Disconnected) => {
                    if let Mode::Play { mime, .. } = self.mode {
                        self.mode = Mode::Play { mime, still: Still::Made(None) };
                    }
                    changed = true;
                }
                Err(TryRecvError::Empty) => {}
            }
        }
        // A player shown runs no converter: only once it cannot play (`Unplayable`).
        if matches!(self.mode, Mode::Play { .. }) {
            return changed;
        }
        match &mut self.state {
            State::Opening(at) if at.elapsed() >= LOOK_WAIT => {
                self.look();
            }
            State::Looking(rx) => match rx.try_recv() {
                Ok((engines, picked, cached)) => {
                    self.found(engines, picked, cached);
                    changed = true;
                }
                Err(TryRecvError::Disconnected) => {
                    self.state = State::Failed(t!("convert.no_result"));
                    changed = true;
                }
                Err(TryRecvError::Empty) => {}
            },
            State::Waiting(at) if at.elapsed() >= self.spec.wait => {
                self.start();
                changed = true;
            }
            State::Running { made, image, pulling } => {
                let line = image.as_ref().and_then(|i| crate::images::pulling().remove(i)).map(|l| crate::images::pulling_line(image.as_deref().unwrap_or_default(), &l));
                let line = line.unwrap_or_default();
                if *pulling != line {
                    *pulling = line;
                    changed = true;
                }
                match made.try_recv() {
                    Ok(Ok(Some(m))) => {
                        self.state = self.shown(m);
                        changed = true;
                    }
                    Ok(Ok(None)) => {
                        self.state = State::Failed(t!("convert.no_result"));
                        changed = true;
                    }
                    Ok(Err(e)) => {
                        self.state = State::Failed(e);
                        changed = true;
                    }
                    Err(TryRecvError::Disconnected) => {
                        self.state = State::Failed(t!("convert.no_result"));
                        changed = true;
                    }
                    Err(TryRecvError::Empty) => {}
                }
            }
            _ => {}
        }
        changed
    }

    fn busy(&self) -> bool {
        let converting = matches!(self.mode, Mode::Convert) && matches!(self.state, State::Opening(_) | State::Looking(_) | State::Waiting(_) | State::Running { .. });
        converting || self.facts_coming.is_some() || matches!(self.mode, Mode::Play { still: Still::Waiting(_) | Still::Making(_), .. })
    }

    /// A note block of lines, each in `role`.
    fn note<'s>(out: &mut Arena<'s>, id: u32, lines: &[(String, Role)]) -> u32 {
        let start = out.lines.len() as u32;
        for (l, role) in lines {
            let text = out.make(format_args!("{l}"));
            out.line([Span { text, role: *role, link: None }]);
        }
        let end = out.lines.len() as u32;
        out.block(id, 0, Block::Note { lines: start..end })
    }

    /// A row of buttons: (id, label).
    /// A row of buttons: (id, label). An id of `AppAction`'s is the app's to act on.
    fn buttons<'s>(out: &mut Arena<'s>, id: u32, list: &[(String, String)]) -> u32 {
        let start = out.buttons.len() as u32;
        for (bid, label) in list {
            let (bid, label) = (out.make(format_args!("{bid}")), out.make(format_args!("{label}")));
            out.buttons.push(Button { id: bid, label, enabled: true, ..Button::default() });
        }
        let end = out.buttons.len() as u32;
        out.block(id, 0, Block::Buttons { buttons: start..end })
    }

    /// The desktop app's documents viewer (`entry`: its page, `#` the kind it draws), served
    /// file `file` whole as its first file.
    fn web<'s>(out: &mut Arena<'s>, entry: &'static str, file: u32, size: u64, revision: u32) -> u32 {
        let entry = out.text(entry);
        let at = out.serves.len() as u32;
        out.serves.push((file, 0..size));
        out.block(WEB, revision, Block::Web { entry, serves: at..at + 1 })
    }

    /// A deck's slides until its PDF is made: drawn by the documents viewer (desktop), or their
    /// text a slide at a time (terminal).
    fn deck_slides<'s>(&'s self, out: &mut Arena<'s>) -> u32 {
        if self.terminal {
            out.block(SLIDES, 0, Block::Pager { pages: Count::Exact(self.slides.len() as u64), current: self.slide })
        } else {
            // The viewer reads the deck whole: up to 25 MB, as the page read it before.
            let size = self.files.size(0).unwrap_or(0);
            if size > MOST_DECK {
                return Self::note(out, SLIDES, &[(t!("render.too_large"), Role::Dim)]);
            }
            Self::web(out, "docs/index.html#pptx", 0, size, 0)
        }
    }

    fn picture<'s>(&'s self, out: &mut Arena<'s>, id: u32, file: u32, mime: &'static str) -> u32 {
        let (mime, alt) = (out.text(mime), out.text(self.name.as_str()));
        let size = self.files.size(file).unwrap_or(0);
        out.block(id, self.revision, Block::Picture { width: 0, height: 0, source: PictureSource::File { file, range: 0..size, mime }, alt, regions: 0..0 })
    }

    /// The converter's parts, onto `parts` as (block, share).
    fn converter<'s>(&'s self, out: &mut Arena<'s>, parts: &mut Vec<(u32, u8)>) {
        if matches!(self.state, State::Opening(_) | State::Looking(_)) {
            parts.push((Self::note(out, NOTE, &[(t!("preview.reading"), Role::Dim)]), 5));
            return;
        }
        if self.off() {
            let note = self.engines[0].note.clone();
            parts.push((Self::note(out, NOTE, &[(note, Role::Dim)]), 5));
            parts.push((Self::buttons(out, BUTTONS, &[(self.settings().id(), t!("preview.settings"))]), 5));
            return;
        }
        // The engines, the one a run uses picked.
        let picked = self.engine().and_then(|e| self.engines.iter().position(|x| x.id == e.id)).unwrap_or(0);
        let cid = out.text("engine");
        let label = out.make(format_args!("{}", t!("preview.render_with")));
        let label = out.text(label);
        let options = out.texts(self.engines.iter().map(|e| e.label.as_str()));
        parts.push((out.block(ENGINE, 0, Block::Choice { id: cid, label, options, chosen: picked as u32 }), 5));
        let busy_note = |s: &Self| s.engine().map(|e| e.note.clone()).unwrap_or_default();
        match &self.state {
            State::Waiting(_) | State::Idle if self.state_waits_for_user() => {
                if let Some(w) = would(&self.engines, self.spec.tool) {
                    let mut lines = vec![(w.text, Role::Plain)];
                    if !w.note.is_empty() {
                        lines.push((w.note, Role::Dim));
                    }
                    if let Some(i) = &w.install {
                        lines.push((format!("{} {i}", t!("install.with")), Role::Code));
                    }
                    parts.push((Self::note(out, NOTE, &lines), 10));
                    let mut b = vec![];
                    if w.install.is_some() {
                        b.push((AppAction::Copy(w.install.clone().unwrap_or_default()).id(), t!("common.copy")));
                    }
                    if let Some(i) = w.pull {
                        let size = self.engines[i].size.as_ref().map(|s| format!(" ({s})")).unwrap_or_default();
                        b.push(("pull".to_string(), t!("ptools.pull", "size" => size)));
                    }
                    b.push((self.settings().id(), t!("preview.settings")));
                    parts.push((Self::buttons(out, BUTTONS, &b), 5));
                } else {
                    parts.push((Self::buttons(out, BUTTONS, &[("render".to_string(), t!(self.spec.verb))]), 5));
                    parts.push((Self::note(out, NOTE, &[(busy_note(self), Role::Dim)]), 5));
                }
            }
            State::Waiting(_) | State::Idle | State::Opening(_) | State::Looking(_) => {}
            State::Running { pulling, .. } => {
                let engine = self.engine().map(|e| e.label.clone()).unwrap_or_default();
                // A deck's slides show meanwhile: the exact rendering is coming.
                let doing = if self.deck { t!("preview.exact_coming", "engine" => engine) } else { t!("preview.rendering_with", "engine" => engine) };
                let mut lines = vec![(doing, Role::Dim)];
                if !pulling.is_empty() {
                    lines.push((pulling.clone(), Role::Code));
                }
                parts.push((Self::note(out, NOTE, &lines), 10));
                if !pulling.is_empty() {
                    parts.push((Self::buttons(out, BUTTONS, &[("stop".to_string(), t!("searchable.stop"))]), 5));
                }
            }
            State::Failed(why) => {
                parts.push((Self::note(out, ERROR, &why.lines().take(200).map(|l| (l.to_string(), Role::Error)).collect::<Vec<_>>()), 20));
                parts.push((Self::buttons(out, BUTTONS, &[("again".to_string(), t!("common.try_again"))]), 5));
            }
            State::Done(shown) => self.result(out, shown, parts),
        }
    }

    /// Settings where what is missing is set: the container runtime when containers are off and
    /// nothing is installed, else Preview tools.
    fn settings(&self) -> AppAction {
        let at = if self.cfg.container == "off" && would(&self.engines, self.spec.tool).is_some() { "preview_container" } else { "preview_tools" };
        AppAction::Settings(at.into())
    }

    /// The kind of view this state is drawn in: the documents viewer's web view for a deck's
    /// slides (until its PDF is made) and for pandoc's page, in the desktop app; else blocks.
    fn wanted(&self) -> Kind {
        let web = match &self.state {
            State::Done(Shown::Html { .. }) => true,
            State::Done(Shown::Pdf { .. }) => false,
            _ => self.deck,
        };
        if web && !self.terminal { Kind::Web } else { Kind::Blocks }
    }

    /// `next`, or a switch to the other kind of view when the state wants it.
    fn switched(&mut self, next: Next) -> Next {
        let want = self.wanted();
        if next == Next::View && want != self.showing {
            self.showing = want;
            return Next::Switch(want);
        }
        next
    }

    /// Nothing runs by itself: an image to pull, nothing installed, or a run cut short.
    fn state_waits_for_user(&self) -> bool {
        match self.state {
            State::Idle => true,
            State::Waiting(_) => self.engine().is_none_or(|e| e.needs_pull) || would(&self.engines, self.spec.tool).is_some(),
            _ => false,
        }
    }

    fn result<'s>(&'s self, out: &mut Arena<'s>, shown: &'s Shown, parts: &mut Vec<(u32, u8)>) {
        match shown {
            Shown::Picture { file, mime, note } => {
                if let Some(n) = note {
                    parts.push((Self::note(out, NOTE, &[(n.clone(), Role::Dim)]), 5));
                }
                parts.push((self.picture(out, PICTURE, *file, mime), 75));
            }
            Shown::Pdf { file, note, instead, pages } => {
                let mut lines = vec![];
                if let Some(i) = instead {
                    lines.push((i.clone(), Role::Dim));
                }
                if let Some(n) = note {
                    lines.push((t!("preview.built_with_errors"), Role::Warning));
                    lines.extend(n.lines().take(50).map(|l| (l.to_string(), Role::Code)));
                }
                if !lines.is_empty() {
                    parts.push((Self::note(out, NOTE, &lines), 10));
                }
                if self.terminal {
                    // The terminal app shows no PDF: its text, a page at a time.
                    parts.push((out.block(PAGER, self.revision, Block::Pager { pages: Count::Exact(pages.len() as u64), current: self.page }), 80));
                } else {
                    let (mime, alt) = (out.text("application/pdf"), out.text(self.name.as_str()));
                    let size = self.files.size(*file).unwrap_or(0);
                    parts.push((out.block(MEDIA, self.revision, Block::Media { file: *file, range: 0..size, mime, alt, poster: None }), 80));
                }
            }
            Shown::Html { file, lines } => {
                if self.terminal {
                    let lang = out.text("");
                    parts.push((out.block(HTML, self.revision, Block::Text { lines: Count::Exact(lines.len() as u64), language: lang, wrap: true, header: None }), 80));
                } else {
                    parts.push((Self::web(out, "docs/index.html#html", *file, self.files.size(*file).unwrap_or(0), self.revision), 80));
                }
            }
            Shown::Table { columns, rows } => {
                let columns = out.texts(columns.iter().map(String::as_str));
                parts.push((out.block(TABLE, self.revision, Block::Table { columns, rows: Count::Exact(rows.len() as u64), sorted: None, query: None }), 80));
            }
            Shown::Book { cover, title, authors, chapter, text } => {
                // The apps draw a container's children only from later blocks: each container
                // is written before its children, and filled in after them.
                let split = out.block(SPLIT, 0, Block::Split { across: true, children: 0..0, shares: 0..0 });
                let mut about = vec![];
                if let Some(c) = cover {
                    about.push(self.picture(out, COVER, *c, "image/jpeg"));
                }
                let start = out.pairs.len() as u32;
                if !title.is_empty() {
                    let k = out.make(format_args!("{}", t!("facts.title")));
                    out.pairs.push((k, title.as_str().into()));
                }
                if !authors.is_empty() {
                    let k = out.make(format_args!("{}", t!("preview.authors")));
                    out.pairs.push((k, authors.as_str().into()));
                }
                let end = out.pairs.len() as u32;
                about.push(out.block(ABOUT, 0, Block::Fields { pairs: start..end, roles: 0..0 }));
                about.push(Self::buttons(out, BUTTONS, &[(AppAction::ConvertEbook.id(), t!("action.convert_ebook"))]));
                let c0 = out.children.len() as u32;
                out.children.extend(&about);
                let s0 = out.shares.len() as u32;
                let n = about.len() as u8;
                out.shares.extend((0..n).map(|i| if i == 0 { 100 - (100 / n) * (n - 1) } else { 100 / n }));
                out.blocks[split as usize].block = Block::Split { across: true, children: c0..out.children.len() as u32, shares: s0..out.shares.len() as u32 };
                parts.push((split, 25));
                // The first chapter drawn, and all the text.
                let tabs = out.block(TABS, 0, Block::Tabs { labels: 0..0, children: 0..0, shown: 0 });
                let lang = out.text(super::PROSE);
                let ch = if chapter.is_empty() {
                    Self::note(out, CHAPTER, &[(t!("err.no_readable_chapter"), Role::Dim)])
                } else {
                    out.block(CHAPTER, self.revision, Block::Text { lines: Count::Exact(chapter.len() as u64), language: lang, wrap: true, header: None })
                };
                let all = out.block(BOOK, self.revision, Block::Text { lines: Count::Exact(text.len() as u64), language: lang, wrap: true, header: None });
                let labels = {
                    let a = out.make(format_args!("{}", t!("preview.chapter")));
                    let b = out.make(format_args!("{}", t!("preview.book_text")));
                    out.texts([a, b])
                };
                let at = out.children.len() as u32;
                out.children.extend([ch, all]);
                out.blocks[tabs as usize].block = Block::Tabs { labels, children: at..at + 2, shown: 0 };
                parts.push((tabs, 75));
            }
            Shown::Text(lines) => {
                let lang = out.text("");
                parts.push((out.block(BOOK, self.revision, Block::Text { lines: Count::Exact(lines.len() as u64), language: lang, wrap: true, header: None }), 80));
            }
        }
    }
}

impl Preview for Converted {
    fn open(files: Files, kind: &str, offer: &Offer, state: Option<&[u8]>) -> Result<(Self, Kind), Error> {
        let Some(Source::Path(path)) = files.source(0) else { return Err(Error::Failed("not on the disk".into())) };
        let kind: &'static str = KINDS.iter().find(|k| **k == kind).ok_or_else(|| Error::Failed("not of this kind".into()))?;
        let terminal = offer.app == App::Terminal;
        let spec = spec(kind, terminal).ok_or_else(|| Error::Failed("not of this kind".into()))?;
        let config = crate::config::Config::load().unwrap_or_default();
        let cfg = config.preview.clone();
        let open_key = if terminal { config.tty_key(Action::Open) } else { config.keys.get(&Action::Open).and_then(|k| k.first()).map(String::as_str) };
        let open_key = open_key.unwrap_or("Enter").to_string();
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        files.work().made(1);
        let ext = ending(&path);
        // A video or song by its content whose ending no player knows: as one no player plays.
        let (kind, spec) = match kind {
            "video" if media_mime(&ext) == OTHER_MIME => ("video_other", spec),
            "audio" if media_mime(&ext) == OTHER_MIME => ("audio_other", spec),
            k => (k, spec),
        };
        let deck = kind == "office" && DECKS.contains(&ext.as_str());
        // The terminal app shows a deck's slides as text at once; the desktop app's documents
        // viewer draws them.
        let slides = if deck && terminal { crate::extract::slides::per_slide(&path, MOST_TEXT_SOURCE).unwrap_or_default() } else { vec![] };
        let mut facts_coming = None;
        let mut other = None;
        if terminal {
            let (tx, rx) = channel();
            let (c, p) = (cfg.clone(), path.clone());
            std::thread::spawn(move || {
                let facts = match kind {
                    "video" | "video_other" => crate::media::facts(&c, &p),
                    // A song's tags, as the desktop app shows; ffprobe for one they do not know.
                    "audio" | "audio_other" => crate::facts::of(&p).unwrap_or_else(|| crate::media::facts(&c, &p)),
                    "geo" => crate::geo::facts(&c, &p),
                    _ => crate::facts::of(&p).unwrap_or_default(),
                };
                let _ = tx.send(facts);
            });
            facts_coming = Some(rx);
            // What the viewer showed before: the text of a text file, else its bytes. Its first
            // 8 KiB tell which; only a text is read further.
            let mut r = files.open(0)?;
            let mut head = vec![];
            (&mut r).take(8192).read_to_end(&mut head)?;
            let text = !head.is_empty() && !head.contains(&0) && std::str::from_utf8(&head).map_or_else(|e| e.error_len().is_none(), |_| true);
            other = Some(if text {
                r.take(MOST_TEXT_SOURCE - head.len() as u64).read_to_end(&mut head)?;
                let text = String::from_utf8_lossy(&head).into_owned();
                let starts = starts(&text);
                Other::Source { text, starts }
            } else {
                Other::Bytes
            });
        }
        let mode = match kind {
            // The app's player, and its poster or waveform: made without asking, only by an
            // engine that needs no pull. The terminal app shows the frame and the facts.
            // The terminal app plays nothing: its frame or waveform with the engines, as for
            // a kind no player plays.
            "video" | "audio" if !terminal => Mode::Play { mime: media_mime(&ext), still: Still::Waiting(Instant::now()) },
            _ => Mode::Convert,
        };
        let s = Converted {
            files,
            path,
            name,
            kind,
            cfg,
            terminal,
            open_key,
            spec,
            mode,
            engines: vec![],
            engine: None,
            state: State::Opening(Instant::now()),
            said: String::new(),
            facts: vec![],
            facts_coming,
            other,
            got: Ready::Nothing,
            revision: 0,
            failed_before: state == Some(FAILED),
            deck,
            slides,
            page: 0,
            slide: 0,
            showing: Kind::Blocks,
        };
        let mut s = s;
        let kind_of_view = offer.choose(&[s.wanted(), Kind::Blocks]).ok_or_else(|| Error::Failed(super::Label::DesktopOnly.text()))?;
        s.showing = kind_of_view;
        Ok((s, kind_of_view))
    }

    fn open_text(_: Files, _: &str) -> Result<Self, Error> {
        // Search keeps its own readers (owner's answer 9).
        Err(Error::Failed("not of this kind".into()))
    }

    fn event(&mut self, event: Event<'_>) -> Result<Next, Error> {
        self.said.clear();
        match event {
            Event::Tick => {
                let next = if self.poll() { Next::View } else { Next::Same };
                return Ok(self.switched(next));
            }
            Event::Step(PAGER, step) => {
                let n = match &self.state {
                    State::Done(Shown::Pdf { pages, .. }) => pages.len() as u64,
                    _ => return Ok(Next::Same),
                };
                self.page = stepped(self.page, n, step);
            }
            Event::Step(SLIDES, step) => self.slide = stepped(self.slide, self.slides.len() as u64, step),
            Event::Unplayable(MEDIA) if matches!(self.mode, Mode::Play { .. }) => {
                // As a kind no player plays: the frame or the waveform, by any engine.
                self.mode = Mode::Convert;
                self.state = State::Opening(Instant::now());
            }
            // A run under way keeps its engine: the one it shows is the one it uses.
            Event::Choose(..) if matches!(self.state, State::Running { .. }) => return Ok(Next::Same),
            Event::Choose("engine", i) => match self.engines.get(i as usize) {
                Some(e) if e.available => {
                    choose(self.spec.tool, &e.id);
                    self.engine = Some(i as usize);
                    if !matches!(self.state, State::Running { .. }) {
                        self.start();
                    }
                }
                Some(e) => self.said = e.note.clone(),
                None => return Ok(Next::Same),
            },
            Event::Press("render" | "again", _) if !matches!(self.state, State::Running { .. }) => self.start(),
            Event::Press("pull", _) if !matches!(self.state, State::Running { .. }) => {
                if let Some(i) = self.engines.iter().position(|e| e.id.starts_with("container:") && e.available) {
                    choose(self.spec.tool, &self.engines[i].id);
                    self.engine = Some(i);
                    self.start();
                }
            }
            Event::Press("stop", _) => {
                if let State::Running { image: Some(i), .. } = &self.state {
                    crate::images::stop_pull(i);
                }
                return Ok(Next::Same);
            }
            _ => return Ok(Next::Same),
        }
        Ok(self.switched(Next::View))
    }

    fn view<'s>(&'s self, out: &mut Arena<'s>) {
        out.head.title = self.name.as_str().into();
        out.head.busy = self.busy();
        if matches!(self.state, State::Failed(_)) {
            out.state.extend_from_slice(FAILED);
        }
        if !self.said.is_empty() {
            out.head.status = self.said.as_str().into();
        }
        let root = match &self.other {
            Some(_) => {
                out.block(ROOT, 0, Block::Tabs { labels: 0..0, children: 0..0, shown: 0 });
                out.block(PARTS, 0, Block::Split { across: false, children: 0..0, shares: 0..0 })
            }
            None => out.block(ROOT, 0, Block::Split { across: false, children: 0..0, shares: 0..0 }),
        } as usize;
        let mut parts: Vec<(u32, u8)> = vec![];
        if !self.facts.is_empty() {
            let start = out.pairs.len() as u32;
            out.pairs.extend(self.facts.iter().map(|(k, v)| (k.as_str().into(), v.as_str().into())));
            let end = out.pairs.len() as u32;
            parts.push((out.block(FIELDS, 0, Block::Fields { pairs: start..end, roles: 0..0 }), 20));
        }
        match &self.mode {
            Mode::Play { mime, still } => {
                let poster = match still {
                    Still::Made(p) => *p,
                    Still::Waiting(_) | Still::Making(_) => None,
                };
                let audio = mime.starts_with("audio/");
                // The player's block is written first, so it keeps its place (and goes on
                // playing) when the waveform comes.
                let (m, alt) = (out.text(*mime), out.text(self.name.as_str()));
                let size = self.files.size(0).unwrap_or(0);
                let media = out.block(MEDIA, 0, Block::Media { file: 0, range: 0..size, mime: m, alt, poster: poster.filter(|_| !audio) });
                // The waveform above a song's player; in the terminal app, which plays nothing,
                // the frame or the waveform is the picture.
                if let Some(p) = poster
                    && (audio || self.terminal)
                {
                    parts.push((self.picture(out, STILL, p, "image/png"), 40));
                }
                parts.push((media, 60));
            }
            Mode::Convert => {
                // The slides are written first, so they keep their place (and are not drawn
                // again) while the converter's parts above them change.
                let slides = (self.deck && !matches!(self.state, State::Done(Shown::Pdf { .. }))).then(|| self.deck_slides(out));
                self.converter(out, &mut parts);
                if let Some(s) = slides {
                    parts.push((s, 80));
                }
            }
        }
        // The shares add up to 100; the last part takes what is left.
        let total: u32 = parts.iter().map(|p| u32::from(p.1)).sum();
        if let Some(last) = parts.last_mut() {
            last.1 = (100 - (total - u32::from(last.1)).min(100)) as u8;
        }
        let children = out.children.len() as u32;
        out.children.extend(parts.iter().map(|p| p.0));
        let shares = out.shares.len() as u32;
        out.shares.extend(parts.iter().map(|p| p.1));
        out.blocks[root].block = Block::Split { across: false, children: children..out.children.len() as u32, shares: shares..out.shares.len() as u32 };
        let Some(other) = &self.other else { return };
        let size = self.files.size(0).unwrap_or(0);
        let (label, b) = match other {
            Other::Bytes => (t!("preview.bytes"), out.block(OTHER, 0, Block::Bytes { file: 0, range: 0..size })),
            Other::Source { starts, .. } => {
                // Highlighted as the viewer did, by its ending.
                let language = out.text(match ending(&self.path).as_str() {
                    "geojson" | "json" | "topojson" => "json",
                    "kml" | "gml" | "gpx" | "svg" => "xml",
                    _ => "",
                });
                (t!("preview.source"), out.block(OTHER, 0, Block::Text { lines: Count::Exact(starts.len() as u64), language, wrap: false, header: None }))
            }
        };
        let (a, c) = (out.make(format_args!("{}", t!("preview.rendered"))), out.make(format_args!("{label}")));
        let labels = out.texts([a, c]);
        let at = out.children.len() as u32;
        out.children.extend([root as u32, b]);
        out.blocks[0].block = Block::Tabs { labels, children: at..at + 2, shown: 0 };
    }

    fn fetch(&mut self, block: u32, revision: u32, want: Want) -> Result<(), Error> {
        let want = match want {
            Want::Rows(r) => {
                let State::Done(Shown::Table { rows, .. }) = &self.state else { return Err(Error::Stale) };
                if block != TABLE || revision != self.revision {
                    return Err(Error::Stale);
                }
                let n = rows.len() as u64;
                self.got = Ready::Rows(r.start.min(n)..r.end.min(n).min(r.start.saturating_add(super::MAX_ROWS)));
                return Ok(());
            }
            Want::Page(p) => {
                let n = match (block, &self.state) {
                    (PAGER, State::Done(Shown::Pdf { pages, .. })) if revision == self.revision => pages.len(),
                    (SLIDES, _) if revision == 0 => self.slides.len(),
                    (PAGER | SLIDES, _) => return Err(Error::Stale),
                    _ => return Err(Error::Failed("nothing to fetch".into())),
                } as u64;
                if p >= n {
                    return Err(Error::Failed("no such page".into()));
                }
                self.got = Ready::Page(block, p);
                return Ok(());
            }
            Want::Lines(r) => r,
            _ => return Err(Error::Failed("nothing to fetch".into())),
        };
        let r = want;
        let n = match (block, &self.state, &self.other) {
            (b, State::Done(Shown::Pdf { pages, .. }), _) if (PAGE0..SLIDE0).contains(&b) && revision == self.revision => {
                pages.get((b - PAGE0) as usize).ok_or(Error::Stale)?.len()
            }
            (b, ..) if b >= SLIDE0 && revision == 0 => self.slides.get((b - SLIDE0) as usize).ok_or(Error::Stale)?.lines().count(),
            (HTML, State::Done(Shown::Html { lines, .. }), _) if revision == self.revision => lines.len(),
            (OTHER, _, Some(Other::Source { starts, .. })) if revision == 0 => starts.len(),
            (CHAPTER, State::Done(Shown::Book { chapter, .. }), _) if revision == self.revision => chapter.len(),
            (BOOK, State::Done(Shown::Book { text, .. } | Shown::Text(text)), _) if revision == self.revision => text.len(),
            (OTHER | CHAPTER | BOOK | HTML, ..) => return Err(Error::Stale),
            (b, ..) if b >= PAGE0 => return Err(Error::Stale),
            _ => return Err(Error::Failed("nothing to fetch".into())),
        } as u64;
        self.got = Ready::Lines(block, r.start.min(n)..r.end.min(n).min(r.start.saturating_add(super::MAX_LINES)));
        Ok(())
    }

    fn chunk<'s>(&'s self, out: &mut Arena<'s>) {
        match &self.got {
            Ready::Rows(r) => {
                out.got = Got::Rows;
                let State::Done(Shown::Table { rows, .. }) = &self.state else { return };
                for row in rows.get(r.start as usize..r.end as usize).unwrap_or_default() {
                    let start = out.lines.len() as u32;
                    for c in row {
                        out.line([Span { text: c.as_str().into(), ..Default::default() }]);
                    }
                    out.rows.push(start..out.lines.len() as u32);
                }
                return;
            }
            Ready::Page(pager, p) => {
                // A page is a view of its own: its text, fetched by its block.
                out.got = Got::Page;
                let lang = out.text("");
                let (id, revision, n) = match (*pager, &self.state) {
                    (PAGER, State::Done(Shown::Pdf { pages, .. })) => (PAGE0 + *p as u32, self.revision, pages.get(*p as usize).map_or(0, Vec::len)),
                    _ => (SLIDE0 + *p as u32, 0, self.slides.get(*p as usize).map_or(0, |s| s.lines().count())),
                };
                out.block(id, revision, Block::Text { lines: Count::Exact(n as u64), language: lang, wrap: true, header: None });
                return;
            }
            Ready::Nothing | Ready::Lines(..) => {}
        }
        let Ready::Lines(block, r) = &self.got else { return };
        out.got = Got::Lines;
        for i in r.clone() {
            let i = i as usize;
            match (block, &self.state, &self.other) {
                (&OTHER, _, Some(Other::Source { text, starts })) => {
                    let end = starts.get(i + 1).copied().unwrap_or(text.len());
                    out.line([Span { text: text[starts[i]..end].trim_end_matches(['\n', '\r']).into(), ..Default::default() }]);
                }
                (&CHAPTER, State::Done(Shown::Book { chapter, .. }), _) => {
                    out.line(chapter[i].iter().map(|r| Span { text: r.text.as_str().into(), role: r.role, link: r.link.as_deref().map(Into::into) }));
                }
                (&BOOK, State::Done(Shown::Book { text, .. } | Shown::Text(text)), _) => {
                    out.line([Span { text: text[i].as_str().into(), ..Default::default() }]);
                }
                (&HTML, State::Done(Shown::Html { lines, .. }), _) => {
                    out.line(lines[i].iter().map(|r| Span { text: r.text.as_str().into(), role: r.role, link: r.link.as_deref().map(Into::into) }));
                }
                (&b, State::Done(Shown::Pdf { pages, .. }), _) if (PAGE0..SLIDE0).contains(&b) => {
                    out.line([Span { text: pages[(b - PAGE0) as usize][i].as_str().into(), ..Default::default() }]);
                }
                (&b, ..) if b >= SLIDE0 => {
                    if let Some(l) = self.slides[(b - SLIDE0) as usize].lines().nth(i) {
                        out.line([Span { text: l.into(), ..Default::default() }]);
                    }
                }
                _ => {}
            }
        }
    }

    fn text(&mut self, _: u64, _: &mut String) -> Result<Option<u64>, Error> {
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::preview::{Host, Session};

    fn blocks(h: &mut Host<Session>) -> Vec<(u32, Block)> {
        h.view(|a| a.blocks.iter().map(|p| (p.id, p.block.clone())).collect()).unwrap()
    }

    #[test]
    fn kinds_open_their_session_and_say_what_would_show_them() {
        let d = std::env::temp_dir().join(format!("coxswain-converted-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        // A HEIC photo: a converter, its engines a choice; nothing made yet.
        let heic = d.join("photo.heic");
        std::fs::write(&heic, b"\0\0\0\x18ftypheic").unwrap();
        for offer in [Offer::desktop("en-GB", 800, 600), Offer::terminal("en-GB", 80, 24)] {
            let mut h = Host::<Session>::open(Files::path(&heic), "heif", offer.clone(), Instant::now()).unwrap();
            assert!(matches!(h.session(), Some(Session::Converted(_))));
            // Reading first; the engines come on a thread, ticked as the apps tick a busy view.
            assert!(h.view(|a| a.head.busy).unwrap());
            let end = Instant::now() + crate::test_limit(Duration::from_secs(10));
            while h.view(|a| a.head.busy).unwrap() && Instant::now() < end {
                std::thread::sleep(Duration::from_millis(50));
                h.event(Event::Tick, Instant::now()).unwrap();
            }
            let b = blocks(&mut h);
            assert!(b.iter().any(|(id, b)| *id == ENGINE && matches!(b, Block::Choice { .. })) || b.iter().any(|(id, _)| *id == NOTE), "{b:?}");
            // In the terminal app: the facts, and the bytes as the viewer showed them.
            if offer.app == App::Terminal {
                assert!(matches!(b[0].1, Block::Tabs { .. }) && matches!(b.last().unwrap().1, Block::Bytes { file: 0, .. }), "{b:?}");
            }
        }
        // A video: the app's player, by its media type.
        let mp4 = d.join("launch.mp4");
        std::fs::write(&mp4, b"\0\0\0\x18ftypmp42").unwrap();
        let mut h = Host::<Session>::open(Files::path(&mp4), "video", Offer::desktop("en-GB", 800, 600), Instant::now()).unwrap();
        let b = blocks(&mut h);
        let Some((_, Block::Media { file: 0, poster: None, .. })) = b.iter().find(|(id, _)| *id == MEDIA) else { panic!("{b:?}") };
        // Unplayable: it becomes a converter.
        assert_eq!(h.event(Event::Unplayable(MEDIA), Instant::now()).unwrap(), Next::View);
        assert!(blocks(&mut h).iter().all(|(id, _)| *id != MEDIA));
        // Settings is the app's to do: its button's id says so.
        let ids: Vec<String> = h.view(|a| a.buttons.iter().map(|b| a.str(&b.id).to_string()).collect()).unwrap();
        assert!(ids.iter().all(|id| AppAction::of(id).is_none() || id.starts_with("app:settings:") || id.starts_with("app:copy:")), "{ids:?}");
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn document_kinds_run_their_programs() {
        for (kind, tool, verb) in [
            ("latex", "latex", "convert.build_pdf"),
            ("office", "libreoffice", "convert.render"),
            ("typst", "typst", "convert.build_pdf"),
            ("postscript", "ghostscript", "convert.render"),
            ("xps", "gxps", "convert.render"),
            ("plantuml", "plantuml", "convert.render"),
            ("d2", "d2", "convert.render"),
            ("bytefield", "bytefield", "convert.render"),
            ("rst", "pandoc", "convert.render"),
            ("duckdb", "duckdb", "convert.read_tables"),
        ] {
            let s = spec(kind, false).unwrap();
            assert_eq!((s.tool, s.verb), (tool, verb), "{kind}");
            assert!(KINDS.contains(&kind) && crate::preview_tools::kind_of(tool).is_some(), "{kind}");
        }
        assert_eq!(spec("latex", true).unwrap().wait, Duration::from_millis(800));
    }

    #[test]
    fn duckdb_rows_are_a_table() {
        let (c, r) = json_table(r#"[{"name":"Ada","n":1,"x":null},{"name":"Bo","n":2.5,"y":true}]"#);
        assert_eq!(c, ["name", "n", "x"]);
        assert_eq!(r, [vec!["Ada", "1", ""], vec!["Bo", "2.5", ""]]);
        assert_eq!(json_table("nonsense"), (vec![], vec![]));
    }

    fn deck(d: &Path) -> PathBuf {
        let f = d.join("deck.pptx");
        let slide = |t: &str| format!(r#"<p:sld xmlns:a="a" xmlns:p="p"><p:cSld><p:spTree><p:sp><p:txBody><a:p><a:r><a:t>{t}</a:t></a:r></a:p></p:txBody></p:sp></p:spTree></p:cSld></p:sld>"#);
        crate::extract::tests::zip_file(&f, &[("ppt/slides/slide1.xml", slide("Launch").as_bytes()), ("ppt/slides/slide2.xml", slide("Landing").as_bytes())]);
        f
    }

    /// The desktop app's deck: its slides in the documents viewer, then LibreOffice's PDF as
    /// blocks, by a switch of kind; the terminal app reads the slides as text and never switches.
    #[test]
    fn a_deck_switches_to_its_pdf_on_the_desktop() {
        let d = std::env::temp_dir().join(format!("coxswain-converted-deck-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let f = deck(&d);
        let pdf = d.join("deck.pdf");
        std::fs::write(&pdf, b"%PDF-1.4").unwrap();
        let mut h = Host::<Session>::open(Files::path(&f), "office", Offer::desktop("en-GB", 800, 600), Instant::now()).unwrap();
        assert_eq!(h.view_kind(), Kind::Web);
        let b = blocks(&mut h);
        assert!(b.iter().any(|(id, b)| *id == WEB && matches!(b, Block::Web { .. })), "{b:?}");
        assert!(h.view(|a| a.str(&a.texts[a.texts.len() - 1]).to_string()).is_some());
        let Some(Session::Converted(c)) = h.session_mut() else { panic!() };
        let file = c.add(&pdf);
        c.state = State::Done(Shown::Pdf { file, note: None, instead: None, pages: vec![] });
        assert_eq!(h.event(Event::Step(PAGER, crate::preview::Step::By(1)), Instant::now()).unwrap(), Next::View);
        assert_eq!(h.view_kind(), Kind::Blocks);
        let b = blocks(&mut h);
        assert!(b.iter().any(|(id, b)| *id == MEDIA && matches!(b, Block::Media { .. })) && b.iter().all(|(id, _)| *id != WEB), "{b:?}");

        // The terminal app: the slides' text a slide at a time, then the PDF's pages.
        let mut h = Host::<Session>::open(Files::path(&f), "office", Offer::terminal("en-GB", 80, 24), Instant::now()).unwrap();
        assert_eq!(h.view_kind(), Kind::Blocks);
        let b = blocks(&mut h);
        assert!(b.iter().any(|(id, b)| *id == SLIDES && matches!(b, Block::Pager { pages: Count::Exact(2), .. })), "{b:?}");
        let page = h.fetch(SLIDES, 0, Want::Page(1), Instant::now(), |a| a.blocks[0].id).unwrap();
        let text = h.fetch(page, 0, Want::Lines(0..10), Instant::now(), |a| a.lines.iter().map(|l| a.spans[l.start as usize].text.clone()).map(|t| a.str(&t).to_string()).collect::<Vec<_>>()).unwrap();
        assert!(text.iter().any(|l| l.contains("Landing")), "{text:?}");
        // `/` in a page's text: the pager is new, so the page is fetched anew.
        assert_eq!(h.event(Event::Query(Some(page), "LAND"), Instant::now()).unwrap(), Next::View);
        assert!(matches!(h.fetch(SLIDES, 0, Want::Page(1), Instant::now(), |_| ()), Err(Error::Stale)));
        let (same, rev) = h.fetch(SLIDES, 1, Want::Page(1), Instant::now(), |a| (a.blocks[0].id, a.blocks[0].revision)).unwrap();
        assert_eq!((same, rev), (page, 1));
        assert_eq!(h.fetch(page, rev, Want::Hits(0..10), Instant::now(), |a| a.hits.clone()).unwrap(), [0]);
        let Some(Session::Converted(c)) = h.session_mut() else { panic!() };
        let file = c.add(&pdf);
        c.revision += 1;
        c.state = State::Done(Shown::Pdf { file, note: None, instead: None, pages: vec![vec!["one".into()], vec!["two".into(), "2".into()]] });
        let rev = c.revision;
        assert_eq!(h.event(Event::Step(PAGER, crate::preview::Step::Last), Instant::now()).unwrap(), Next::View);
        assert_eq!(h.view_kind(), Kind::Blocks);
        let b = blocks(&mut h);
        assert!(b.iter().any(|(id, b)| *id == PAGER && matches!(b, Block::Pager { current: 1, .. })) && b.iter().all(|(id, _)| *id != SLIDES), "{b:?}");
        let page = h.fetch(PAGER, rev, Want::Page(1), Instant::now(), |a| a.blocks[0].id).unwrap();
        assert_eq!(page, PAGE0 + 1);
        assert_eq!(h.fetch(page, rev, Want::Lines(0..10), Instant::now(), |a| a.lines.len()).unwrap(), 2);
        std::fs::remove_dir_all(d).unwrap();
    }

    /// pandoc's page: drawn as lines in the terminal app; in the desktop app the documents
    /// viewer is served the page, by a switch to the web view.
    #[test]
    fn a_page_pandoc_made_shows_in_both_apps() {
        let d = std::env::temp_dir().join(format!("coxswain-converted-rst-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let rst = d.join("a.rst");
        std::fs::write(&rst, "Title\n=====\n").unwrap();
        let page = d.join("doc.html");
        std::fs::write(&page, "<h1>Title</h1><p>Some <a href='https://x.org'>link</a></p>").unwrap();
        let mut h = Host::<Session>::open(Files::path(&rst), "rst", Offer::desktop("en-GB", 800, 600), Instant::now()).unwrap();
        assert_eq!(h.view_kind(), Kind::Blocks);
        let Some(Session::Converted(c)) = h.session_mut() else { panic!() };
        let file = c.add(&page);
        c.state = State::Done(Shown::Html { file, lines: vec![] });
        assert_eq!(h.event(Event::Press("nothing", None), Instant::now()).unwrap(), Next::Same);
        let Some(Session::Converted(c)) = h.session_mut() else { panic!() };
        assert_eq!(c.switched(Next::View), Next::Switch(Kind::Web));
        let serves = h.view(|a| a.serves.clone()).unwrap();
        assert_eq!(serves, [(file, 0..std::fs::metadata(&page).unwrap().len())]);

        let mut h = Host::<Session>::open(Files::path(&rst), "rst", Offer::terminal("en-GB", 80, 24), Instant::now()).unwrap();
        let Some(Session::Converted(c)) = h.session_mut() else { panic!() };
        let made = Made { kind: "html", file: Some(page.clone()), text: std::fs::read_to_string(&page).ok(), note: None, instead: None, book: None };
        let o = outcome(made, true);
        c.state = c.shown(o);
        let rev = c.revision;
        let lines = h.fetch(HTML, rev, Want::Lines(0..10), Instant::now(), |a| a.spans.iter().map(|s| (a.str(&s.text).to_string(), s.role)).collect::<Vec<_>>()).unwrap();
        assert!(lines.contains(&("Title".to_string(), Role::Heading)) && lines.iter().any(|(t, r)| t == "link" && *r == Role::Link), "{lines:?}");
        assert!(!crate::preview::host::searched(&mut h).is_empty());
        std::fs::remove_dir_all(d).unwrap();
    }

    /// A book calibre made before (#1477): its cover, title, authors, Convert e-book and its
    /// chapter, read from the cache, in both apps; each container before its children.
    #[test]
    #[cfg(feature = "ebooks")]
    fn a_book_calibre_made_shows_from_the_cache_in_both_apps() {
        let d = crate::fs::Scratch::named("converted-ebook");
        let book = d.join("the-rocket-garden.fb2");
        std::fs::write(&book, "<FictionBook/>").unwrap();
        let words = "The rocket garden lay quiet before the launch window opened. ".repeat(12);
        let chapter = format!("<html><body><h1>Launch window</h1><p>{words}</p></body></html>");
        let engine = "container:podman";
        let out = convert::cache_dir(&book, &book, "calibre", engine).unwrap();
        std::fs::create_dir_all(&out).unwrap();
        crate::extract::tests::zip_file(
            &out.join("out.epub"),
            &[
                ("mimetype", b"application/epub+zip"),
                ("META-INF/container.xml", br#"<container><rootfiles><rootfile full-path="content.opf"/></rootfiles></container>"#),
                ("content.opf", br#"<package><metadata><title>The Rocket Garden</title></metadata><manifest><item id="c1" href="c1.xhtml"/></manifest><spine><itemref idref="c1"/></spine></package>"#),
                ("c1.xhtml", chapter.as_bytes()),
            ],
        );
        std::fs::write(out.join("meta.txt"), "Title               : The Rocket Garden\nAuthor(s)           : Ada Lovelace\n").unwrap();
        std::fs::write(out.join("cover.jpg"), b"\xff\xd8\xff\xe0 a cover").unwrap();
        for offer in [Offer::desktop("en-GB", 800, 600), Offer::terminal("en-GB", 80, 24)] {
            let terminal = offer.app == App::Terminal;
            let made = convert::convert(&PreviewConfig::default(), &book, "calibre", engine, true).unwrap().expect("read from the cache");
            let mut h = Host::<Session>::open(Files::path(&book), "ebook", offer, Instant::now()).unwrap();
            let Some(Session::Converted(c)) = h.session_mut() else { panic!() };
            c.state = c.shown(outcome(made, terminal));
            let rev = c.revision;
            let b = blocks(&mut h);
            assert!(b.iter().any(|(id, b)| *id == COVER && matches!(b, Block::Picture { .. })), "{b:?}");
            let fields = h.view(|a| a.pairs.iter().map(|(k, v)| (a.str(k).to_string(), a.str(v).to_string())).collect::<Vec<_>>()).unwrap();
            assert!(fields.iter().any(|(_, v)| v == "The Rocket Garden") && fields.iter().any(|(_, v)| v == "Ada Lovelace"), "{fields:?}");
            let ids: Vec<String> = h.view(|a| a.buttons.iter().map(|b| a.str(&b.id).to_string()).collect()).unwrap();
            assert!(ids.contains(&AppAction::ConvertEbook.id()), "{ids:?}");
            let lines = h.fetch(CHAPTER, rev, Want::Lines(0..10), Instant::now(), |a| a.spans.iter().map(|s| a.str(&s.text).to_string()).collect::<String>()).unwrap();
            assert!(lines.contains("rocket garden"), "{lines}");
        }
    }

    #[test]
    fn would_says_install_or_pull() {
        let e = |id: &str, available, needs_pull, install: Option<&str>, image: Option<&str>| Engine {
            id: id.into(),
            label: id.trim_start_matches("local:").into(),
            available,
            note: "n".into(),
            needs_pull,
            install: install.map(Into::into),
            image: image.map(Into::into),
            size: Some("12 MB".into()),
        };
        let none = [e("local:ffmpeg", false, false, Some("apt install ffmpeg"), None), e("container:podman", true, true, None, Some("img"))];
        let w = would(&none, "ffmpeg").unwrap();
        assert_eq!((w.install.as_deref(), w.pull), (Some("apt install ffmpeg"), Some(1)));
        assert!(w.text.contains("ffmpeg") && w.text.contains("12 MB"), "{}", w.text);
        let there = [e("local:ffmpeg", true, false, None, None)];
        assert!(would(&there, "ffmpeg").is_none());
    }
}
