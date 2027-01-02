//! The index helper: one process holds the file name index, and every window and the terminal
//! app ask it. Two windows no longer scan the disk twice or keep two copies in memory.
//!
//! The helper is the app itself, started with `--index-helper`, so packages ship nothing
//! extra. The first app that finds no helper starts one; it lingers a while after the last
//! app has gone, then exits. Registered with the system (`service`), it starts with the
//! session instead. What goes wrong when it starts is in `helper.log` in the cache folder.
//!
//! They talk over a Unix socket in the cache folder (a named pipe on Windows), one JSON line per
//! request and per reply; the kernel lets in this user alone (`socket`). The endpoint and two
//! tokens are in a file only the user can read: a connection that does not start with the first
//! is dropped, and the helper answers with the second, so an app knows it talks to its own
//! helper. An app dials only while a helper holds `index.lock`. If no helper can be reached, the
//! app indexes by itself as before, and looks for the helper again now and then.

use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::config::{Config, SearchConfig};
use crate::find::{Found, Kind};
use crate::index::{Results, Service, State};
use crate::sizes::Size;
use crate::store::{self, Store};

mod socket;
use socket::Stream;

/// The argument that makes an app the helper.
pub const ARG: &str = "--index-helper";
/// How long the helper stays after the last app has gone.
const LINGER: Duration = Duration::from_secs(600);
/// How often the helper looks whether an update replaced its program or its socket was removed.
const LOOK: Duration = Duration::from_secs(5);
/// A helper of an older version steps down for ours; one of a newer version serves us while
/// it speaks our `PROTOCOL`.
const VERSION: &str = env!("CARGO_PKG_VERSION");
/// The wire format. One more when a request or a reply changes so that another version cannot
/// read it; added fields with defaults do not count.
const PROTOCOL: u32 = 2;
/// A helper's or an app's version and protocol: other ones in tests.
type Ours = (&'static str, u32);
const OURS: Ours = (VERSION, PROTOCOL);

/// Apps before the protocol was named spoke the first one.
fn first_protocol() -> u32 {
    1
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum Request {
    Hello {
        token: String,
        version: String,
        #[serde(default = "first_protocol")]
        protocol: u32,
    },
    /// File names alone.
    Search {
        query: String,
        scope: Option<PathBuf>,
        max: usize,
    },
    /// Find: names, words in files and meaning, `rows` hits per group.
    Find {
        query: String,
        scope: Option<PathBuf>,
        kind: Kind,
        rows: usize,
        /// With the hits on disks that are not plugged in, marked: an older app, which cannot
        /// mark them, sends none and gets them left out.
        #[serde(default)]
        away: bool,
    },
    Status,
    /// Ask: excerpts of the files closest to a question, `bytes` in all, below `scope` when given.
    Passages {
        query: String,
        scope: Option<PathBuf>,
        bytes: usize,
        /// With the files of disks that are not plugged in, as for `Find`.
        #[serde(default)]
        away: bool,
    },
    /// Bytes and files below a folder, from the store.
    Size {
        path: PathBuf,
    },
    /// Which of these files are on disks that are not plugged in: Ask's sources.
    Away {
        paths: Vec<PathBuf>,
    },
    /// Read the backlog without rests.
    IndexNow,
    /// Read every file's meaning again with the model in use (`Store::read_again`).
    ReadAgain,
    /// Empty the store; it fills again.
    Forget,
    /// Go, so that a helper with the new settings comes.
    Restart,
    /// Ask the built-in chat model, `cpu` alone or on the GPU, `think` first if it can: the
    /// answer comes in pieces.
    Ask {
        model: String,
        cpu: bool,
        think: bool,
        earlier: Vec<crate::meaning::Turn>,
        question: String,
        sources: Vec<(PathBuf, String)>,
    },
    /// The built-in chat model does `system`'s task on `user`'s text (the guide translated):
    /// the result comes in pieces, as an answer does.
    Instruct {
        model: String,
        cpu: bool,
        system: String,
        user: String,
    },
    /// Let the built-in chat model go now, freeing its memory.
    Unload,
    /// Transcribe these files (folders: the files with speech in them), in the background.
    Transcribe {
        paths: Vec<PathBuf>,
        /// The app's `HF_ENDPOINT` (empty: none), which its question named: the helper, started
        /// by the system, has not the shell's variables. An older app sends nothing.
        #[serde(default)]
        endpoint: Option<String>,
    },
    /// Pull again at once every image that waits to be pulled again.
    RetryPulls,
    /// Pause transcribing, or go on; `stop`: let every file waiting go.
    TranscribePause {
        pause: bool,
        #[serde(default)]
        stop: bool,
    },
    /// The transcript of a file, done or under way.
    Transcript {
        path: PathBuf,
    },
    /// The PGN games that reach the position with this Polyglot key (`Store::games_at`).
    Positions {
        hash: u64,
        max: usize,
    },
    /// What keeping long files as `rule` says would cost (`Store::long_files_cost`), of the
    /// files below `under` when given.
    LongFiles {
        rule: crate::long_files::Rule,
        #[serde(default)]
        under: Option<PathBuf>,
    },
}

// One reply at a time, read and dropped: its size on the stack does not add up.
#[allow(clippy::large_enum_variant)]
#[derive(Serialize, Deserialize)]
#[serde(tag = "re", rename_all = "snake_case")]
enum Reply {
    /// `same`: the app may use this helper. Otherwise the helper is an older one leaving for the
    /// app's, or, with `newer` (its version), a newer one the app cannot talk to: it stays, and
    /// the app indexes by itself.
    Hello {
        same: bool,
        #[serde(default)]
        newer: Option<String>,
        /// The second token of `index.addr`: this is the helper of that file. Older apps
        /// ignore it; a helper of before sends none, and only ever asks a newer app to wait.
        #[serde(default)]
        proof: Option<String>,
    },
    Results(Results),
    Found(Found),
    /// Games by file and index; `None` without the store (words in files off).
    Games {
        games: Option<Vec<(PathBuf, u32)>>,
    },
    /// Each source with how many similar files it stands for.
    Passages {
        found: Vec<(PathBuf, String, usize)>,
        /// Why nothing was found, when the files could not be looked at.
        #[serde(default)]
        off: Option<crate::find::Off>,
    },
    Status(Status),
    /// With the time the walk they come from began.
    Size {
        size: Option<(Size, u64)>,
    },
    /// Each file's disk, when it is not plugged in.
    Away {
        away: Vec<Option<store::Away>>,
    },
    Done,
    /// A piece of an answer; empty while the model reads.
    Piece {
        text: String,
    },
    /// The answer is complete, or why there is none.
    Answered {
        error: Option<String>,
    },
    /// Files taken in to be transcribed.
    Transcribing {
        files: usize,
    },
    Transcript {
        transcript: Option<crate::transcribe::Transcript>,
    },
    /// `None` without the store (words in files off).
    LongFiles {
        cost: Option<crate::long_files::Cost>,
    },
}

/// How the index is doing.
#[derive(Default, Clone, Debug, Serialize, Deserialize)]
pub struct Status {
    pub state: State,
    /// File names in the index.
    pub len: usize,
    /// Files whose text can be searched, and files still to be read.
    #[serde(default)]
    pub texts: usize,
    #[serde(default)]
    pub pending: usize,
    /// Bytes the store takes on disk.
    #[serde(default)]
    pub bytes: u64,
    /// Search by meaning: on, files still to get their vectors, files that have them.
    #[serde(default)]
    pub meaning: bool,
    #[serde(default)]
    pub meaning_pending: usize,
    #[serde(default)]
    pub meaning_done: usize,
    /// Files still to get their vectors that changed within `store::QUIET`: not to go yet.
    #[serde(default)]
    pub meaning_changing: usize,
    /// Passages that have their vectors: what a change of model makes again.
    #[serde(default)]
    pub meaning_passages: usize,
    /// Files whose vectors are being made again for a new way of cutting passages (0 when
    /// none), and how long a passage takes here, in milliseconds (0 until measured).
    #[serde(default)]
    pub meaning_renewing: usize,
    /// The renewal leaves no other model's vectors in the store (`store::one_model`); the old
    /// ones are found until each file has its new ones.
    #[serde(default)]
    pub meaning_renew_model: bool,
    #[serde(default)]
    pub meaning_ms_per_passage: usize,
    /// Which model makes the vectors (`builtin:…`, `ollama:bge-m3`), and why it could not.
    #[serde(default)]
    pub meaning_engine: String,
    #[serde(default)]
    pub meaning_error: Option<String>,
    /// Why what was read is kept and not searched, until the user decides.
    #[serde(default)]
    pub meaning_held: Option<crate::store::Held>,
    /// Where the built-in model runs: the GPU or the CPU, and why the CPU on a Mac.
    #[serde(default)]
    pub meaning_runs: Option<crate::meaning::Runs>,
    /// The built-in chat model loaded in the helper, and whether on a Mac's GPU.
    #[serde(default)]
    pub chat_loaded: Option<(String, bool)>,
    /// Why reading the files' text failed last time; nothing further on is read until it works.
    #[serde(default)]
    pub error: Option<String>,
    /// Reading waits until the machine is off its battery.
    #[serde(default)]
    pub paused: bool,
    /// Reading waits until other programs leave the machine alone (`gentle`).
    #[serde(default)]
    pub idle_wait: bool,
    /// Paused by hand until then, in seconds since 1970; 0 until resumed. Read by the app itself.
    #[serde(default)]
    pub by_hand: Option<u64>,
    /// Since when files wait for an idle machine, in seconds since 1970, until all is read.
    #[serde(default)]
    pub waits_since: Option<u64>,
    /// The folders read, each with where it is now (none while its disk is not plugged in)
    /// and its bytes and files.
    #[serde(default)]
    pub roots: Vec<(PathBuf, Option<PathBuf>, Size)>,
    /// The folders read that were deleted or renamed on a disk that is here: their files are
    /// left out of Find and Ask.
    #[serde(default)]
    pub gone: Vec<PathBuf>,
    /// The installed programs that read more (OCR, LibreOffice), and whether each is there.
    #[serde(default)]
    pub tools: Vec<(String, bool)>,
    /// The clouds whose files the walk found only in the cloud: (name, folder).
    #[serde(default)]
    pub clouds: Vec<(String, PathBuf)>,
    /// Apache Tika, when `[search] tika` is on: pulling its image, ready, or why not.
    #[serde(default)]
    pub tika: Option<crate::images::pulls::State>,
    /// calibre for the search, when e-books and text search are on and it runs in a container.
    #[serde(default)]
    pub ebooks: Option<crate::images::pulls::State>,
    /// Transcripts, when `[search] whisper` is on: how many wait, are done, how far.
    #[serde(default)]
    pub transcripts: Option<crate::transcribe::Status>,
    /// The helper is this newer version, which this app cannot talk to: it indexes by itself
    /// until it is restarted. Never sent by a helper.
    #[serde(default)]
    pub outdated: Option<String>,
    /// Commits whose changes are being read now (`commit_changes`), and the bytes the last
    /// time they were taken out freed, with when (seconds since 1970).
    #[serde(default)]
    pub changes_left: usize,
    #[serde(default)]
    pub changes_freed: Option<(u64, u64)>,
}

impl Status {
    /// What was read for its meaning is kept and not searched: why, and the way out.
    pub fn held_text(&self) -> Option<String> {
        Some(match self.meaning_held.as_ref().filter(|_| self.meaning)? {
            crate::store::Held::Changed(_) => crate::meaning::changed_text(&self.meaning_engine, self.meaning_done),
            crate::store::Held::Unsaid => crate::meaning::unsaid_text(self.meaning_done),
        })
    }
}

/// Where the helper's address and lock live: the cache folder, which is the user's own.
pub fn folder() -> Option<PathBuf> {
    Some(crate::dirs::cache_dir()?.join("coxswain"))
}

/// The files that have vectors and their passages, in this user's store (`store::vectors_kept`).
pub fn vectors_kept() -> Option<crate::store::Kept> {
    vectors_in(folder().as_deref())
}

/// `vectors_kept` of the store in `dir`; without a cache folder nothing is kept.
fn vectors_in(dir: Option<&Path>) -> Option<crate::store::Kept> {
    dir.map_or_else(|| Some(Default::default()), |d| crate::store::vectors_kept(&d.join("search.db")))
}

/// Whether a helper runs now: it holds `index.lock` for as long as it does.
pub fn runs() -> bool {
    folder().is_some_and(|d| runs_in(&d))
}

/// Whether a helper of before 3.3.0 runs, which an older app that is still open keeps: it knows no
/// pause by hand (`gentle::pause`) and reads on.
/// shortcut: remove with `ask_tcp_helper_to_leave` (#1905).
pub(crate) fn older_reads() -> bool {
    folder().is_some_and(|d| older_reads_in(&d))
}

fn older_reads_in(dir: &Path) -> bool {
    // Its address is a port; one of 3.3.0 or later names a socket.
    runs_in(dir) && std::fs::read_to_string(dir.join("index.addr")).is_ok_and(|t| t.lines().next().is_some_and(|l| l.parse::<u16>().is_ok()))
}

fn runs_in(dir: &Path) -> bool {
    held_in(dir, "index.lock")
}

/// Whether a helper is starting: it holds `starting.lock` from before it opens its store until
/// it serves or leaves (#1803).
fn starts_in(dir: &Path) -> bool {
    held_in(dir, "starting.lock")
}

/// Whether a helper holds the lock file `name` in `dir`.
fn held_in(dir: &Path, name: &str) -> bool {
    let Ok(lock) = std::fs::File::open(dir.join(name)) else {
        return false;
    };
    // Got: let go at once, by `Held`, so no program started meanwhile keeps it (#802). Shared,
    // so two apps looking at once never take each other for the helper.
    matches!(crate::fs::Held::try_lock_shared(lock), Err(std::fs::TryLockError::WouldBlock))
}

/// Where a helper's errors go: `helper.log` beside its address.
pub fn log() -> Option<PathBuf> {
    Some(folder()?.join("helper.log"))
}

/// A line in helper.log (the helper's stderr), with the time.
pub(crate) fn note(what: std::fmt::Arguments) {
    if SERVING.load(Ordering::Relaxed) {
        keep_log_small();
    }
    eprintln!(
        "{} coxswain {VERSION}: {what}",
        crate::clock::now_local("%Y-%m-%d %H:%M:%S")
    );
}

/// The most helper.log holds: past it, it is emptied (at the helper's start, and before each
/// line while a helper or an app writes to it), so a helper that runs for weeks or fails again
/// and again never fills the disk.
const LOG_MOST: u64 = 1 << 20;

fn keep_log_small() {
    if let Some(log) = log().and_then(|l| std::fs::OpenOptions::new().write(true).open(l).ok())
        && log.metadata().is_ok_and(|m| m.len() > LOG_MOST)
    {
        let _ = log.set_len(0);
    }
}

/// Why the search store could not be opened (one a newer Coxswain made): the apps' notice
/// and Settings say so, since there is no store to hold the error.
static UNOPENED: Mutex<Option<String>> = Mutex::new(None);

/// The system was to start the registered helper and did not, so this app started one: a
/// notice says where to allow it.
pub static UNSTARTED: AtomicBool = AtomicBool::new(false);

/// This process is the helper: its stderr is helper.log, not an app's screen.
pub(crate) static SERVING: AtomicBool = AtomicBool::new(false);

/// A request longer than this is nobody's: the connection is dropped, so a stray process on the
/// machine cannot make the helper swallow memory.
const LINE_MAX: u64 = 1 << 20;
/// How long a connection has, in all, to say hello; an app does so at once. A deadline, not a
/// wait for each read: a stranger sending a byte now and then is cut off all the same.
const HELLO_WAIT: Duration = Duration::from_secs(5);
/// The longest hello: a token, a version and a number.
const HELLO_MAX: u64 = 4 << 10;
/// Connections that have not said hello, at most: for one more the one waiting longest is
/// closed, so another program on the machine cannot take all the helper's threads and
/// descriptors, nor keep an app out by filling the places (an app says hello at once).
const UNGREETED_MOST: usize = 16;

/// The connections that have not said hello, oldest first, each with a number of its own.
#[derive(Clone, Default)]
struct Waiting(Arc<Mutex<(u64, std::collections::VecDeque<(u64, Stream)>)>>);

impl Waiting {
    /// `stream` in the queue, the oldest closed when the queue is full; `None` when the stream
    /// cannot be kept (no descriptor for its copy).
    fn take(&self, stream: &Stream) -> Option<Ungreeted> {
        let copy = stream.try_clone().ok()?;
        let mut w = self.0.lock().unwrap();
        while w.1.len() >= UNGREETED_MOST {
            if let Some((_, old)) = w.1.pop_front() {
                // Its read ends now, or at its deadline at the latest.
                old.shutdown();
            }
        }
        w.0 += 1;
        let id = w.0;
        w.1.push_back((id, copy));
        Some(Ungreeted(id, self.clone()))
    }
}

/// Each test helper's queue of connections that have not said hello, by its folder: a test
/// waits until the helper has taken a connection in, which the connect returning does not prove
/// (the accept comes later), so the test sees the queue's state instead of assuming it (#1944).
#[cfg(test)]
static TAKEN_IN: Mutex<Vec<(PathBuf, Waiting)>> = Mutex::new(Vec::new());

/// One connection that has not said hello yet, out of the queue when it says hello or ends.
struct Ungreeted(u64, Waiting);

impl Drop for Ungreeted {
    fn drop(&mut self) {
        self.1 .0.lock().unwrap().1.retain(|(id, _)| *id != self.0);
    }
}

/// A connection whose every read gets only what is left of the time until `until`, while that
/// is set; then it times out without reading.
struct Until {
    stream: Stream,
    until: Option<Instant>,
}

impl Read for Until {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if let Some(until) = self.until {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(io::ErrorKind::TimedOut.into());
            }
            self.stream.set_read_timeout(Some(left))?;
        }
        self.stream.read(buf)
    }
}

/// 128 bits from the system's random source, as hex.
fn token() -> String {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).expect("the system's random source");
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Whether `theirs` is the token, taking the same time whatever the first wrong byte.
fn is_token(theirs: &str, token: &str) -> bool {
    theirs.len() == token.len()
        && theirs
            .bytes()
            .zip(token.bytes())
            .fold(0u8, |acc, (a, b)| acc | (a ^ b))
            == 0
}

// ---------------------------------------------------------------- the helper

/// Be the helper: serve until no app has asked for `LINGER`. Returns at once when another
/// helper already runs.
pub fn serve() -> io::Result<()> {
    // The keys an app handed it, then its settings, which wipe those its environment holds
    // (`secret_env`): first of all, before it starts a thread or a program.
    crate::secret_env::take_handed();
    let search = Config::load_search();
    // The rest of the settings for transcripts (their model, how whisper.cpp runs), its
    // `[search]` the one kept even when the rest is refused.
    let loaded = Config::load();
    // Its answers and faults are shown in the apps (a built-in chat model that cannot be read).
    crate::i18n::set_language(crate::i18n::resolve(loaded.as_ref().map_or("", |c| c.language.as_str())));
    SERVING.store(true, Ordering::Relaxed);
    PROGRAM.get_or_init(|| std::env::current_exe().ok().and_then(|p| Some((program(&p)?, p))));
    // Not one that grows without end, when a helper fails again and again.
    keep_log_small();
    // Known as alive to the other runs' sweeps; what runs that ended left goes.
    crate::spill::register();
    std::thread::spawn(crate::spill::at_start);
    note(format_args!(
        "helper starts, process {}",
        std::process::id()
    ));
    let served = serve_here(search, loaded);
    if let Err(e) = &served {
        note(format_args!("helper stops: {e}"));
    }
    crate::spill::at_exit();
    // Not a success, so launchd (`SuccessfulExit` false) and systemd (`on-failure`) start the
    // new program in its place.
    if REPLACED.load(Ordering::Relaxed) {
        std::process::exit(75);
    }
    served
}

/// The helper's own program when it started, and where: an update that replaces it (a new
/// app bundle, a package) is noticed, and the helper leaves by itself before the system stops
/// it (macOS kills a program whose signed file changed under it, and says it crashed).
static PROGRAM: OnceLock<Option<(Program, PathBuf)>> = OnceLock::new();
/// The helper left because its program was replaced.
static REPLACED: AtomicBool = AtomicBool::new(false);

/// What tells one program file from the next at the same path.
#[derive(Debug, PartialEq)]
struct Program {
    len: u64,
    modified: Option<std::time::SystemTime>,
    /// Device and inode: a file put in its place is another one.
    #[cfg(unix)]
    id: (u64, u64),
}

fn program(path: &Path) -> Option<Program> {
    let m = std::fs::metadata(path).ok()?;
    Some(Program {
        len: m.len(),
        modified: m.modified().ok(),
        #[cfg(unix)]
        id: (std::os::unix::fs::MetadataExt::dev(&m), std::os::unix::fs::MetadataExt::ino(&m)),
    })
}

/// Whether the program at `path` is no longer `was`: changed, replaced or gone.
fn replaced(was: &Program, path: &Path) -> bool {
    program(path).as_ref() != Some(was)
}

fn serve_here(search: SearchConfig, loaded: Result<Config, String>) -> io::Result<()> {
    crate::fs::lock_down();
    // Started by launchd, the helper has the bare system PATH, without the programs that read
    // more (Homebrew's tesseract, pdftotext).
    if cfg!(target_os = "macos") {
        crate::tools::login_path();
    }
    let dir = folder().ok_or_else(|| io::Error::other("no cache folder"))?;
    // Which plugin reads which type of file (#1288), as the apps have it, read again as each
    // scan begins; when config.toml does not load, not known: what plugins read in the store
    // is left as it is.
    #[cfg(feature = "plugins")]
    crate::plugins::registry::follow_config();
    let config = Config { search: search.clone(), ..loaded.unwrap_or_default() };
    // First, or the store cannot be made on a machine that has no cache folder yet.
    std::fs::create_dir_all(&dir)?;
    // Starting, until it serves (`serve_in`): an app waits for this helper while it opens its
    // store, rather than walking the disks by itself. Another helper starting holds it already,
    // which says the same.
    let starting = std::fs::File::create(dir.join("starting.lock"))?;
    let _ = starting.try_lock();
    // A store locked for a moment (a helper still leaving, a compaction) is waited for, up to
    // half a minute: giving it up would leave reading off until the next restart.
    let open = || {
        let wait = Instant::now();
        loop {
            match Store::open(&dir.join("search.db")) {
                Err(e)
                    if e.to_string().contains("locked")
                        && wait.elapsed() < Duration::from_secs(30) =>
                {
                    std::thread::sleep(Duration::from_secs(2))
                }
                r => return r,
            }
        }
    };
    let store = if search.text {
        open()
            .inspect_err(|e| {
                note(format_args!(
                    "search inside files is off: the search store: {e}"
                ));
                *UNOPENED.lock().unwrap() = Some(format!("the search store: {e}"));
            })
            .ok()
            .map(Arc::new)
    } else {
        None
    };
    if let Some(s) = &store {
        s.set_engine(if search.meaning {
            crate::meaning::Engine::from_config(&search)
        } else {
            None
        });
        *s.meaning_error.lock().unwrap() = crate::meaning::unloadable(&search).filter(|_| s.engine_id().is_none());
    }
    // Its backlog gives way to the machine's other programs, as the settings ask.
    let gate = store.as_ref().map(|s| s.gate.clone()).unwrap_or_default();
    crate::gentle::keep(&gate, crate::gentle::Background::of(&search));
    // Apache Tika's image, when it is turned on and not pulled yet: once there, the files it
    // reads are read at once.
    if let Some(s) = store.clone() {
        crate::extract::tika::prepare(move || {
            s.rescan.store(true, Ordering::Relaxed);
            s.gate.bell.ring();
        });
    }
    // calibre, when it can run: the books it reads are read.
    crate::ebook::prepare();
    // Transcripts, when they are turned on: what was asked for, in the background.
    if let Some(s) = store.clone() {
        std::thread::spawn(move || crate::transcribe::work(s, config, Arc::new(AtomicBool::new(false))));
    }
    let cfg = search.clone();
    // Registered to start with the session: it stays when the apps have gone.
    let linger = if std::env::args().any(|a| a == crate::service::STAY) {
        Duration::MAX
    } else {
        LINGER
    };
    serve_in(
        OURS,
        &dir,
        linger,
        move || Service::start(&search, crate::index::Index::cache_path()),
        store.map(|s| (s, cfg)),
        &starting,
    )
}

/// `serve` with its version, folder, patience and index given, for tests. `starting`, its hold
/// on `starting.lock`, is let go once connections are answered.
fn serve_in(
    ours: Ours,
    dir: &Path,
    linger: Duration,
    index: impl FnOnce() -> Arc<Service>,
    texts: Option<(Arc<Store>, SearchConfig)>,
    starting: &std::fs::File,
) -> io::Result<()> {
    std::fs::create_dir_all(dir)?;
    #[cfg(unix)]
    std::fs::set_permissions(dir, std::os::unix::fs::PermissionsExt::from_mode(0o700))?;
    // One helper at a time: the lock is released when this process ends, however it ends.
    let lock = std::fs::File::create(dir.join("index.lock"))?;
    // A helper that was asked to go may take a moment to let go.
    let wait = Instant::now();
    while lock.try_lock().is_err() {
        // The one that has it says whether it is starting.
        let _ = starting.unlock();
        if wait.elapsed() > Duration::from_secs(3) {
            note(format_args!("another helper runs: this one leaves"));
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let addr = dir.join("index.addr");
    // A helper that ended without tidying left its address: no app dials it from now on.
    let _ = std::fs::remove_file(&addr);
    // Taken again, as another one starting may have it until it sees `index.lock` taken: waited
    // for a moment only, for it may be stuck. Let go first: a lock this handle has already is
    // refused on Windows.
    let _ = starting.unlock();
    let wait = Instant::now();
    while starting.try_lock().is_err() && wait.elapsed() < Duration::from_secs(3) {
        std::thread::sleep(Duration::from_millis(50));
    }
    let (listener, endpoint) = socket::bind(dir)?;
    let (token, proof) = (token(), token());
    // Readable by this user alone; on Windows the cache folder is in the user's profile, which
    // is theirs alone already. A name of its own on the way (#962). The endpoint first: an app
    // of before #1850 reads a port there, finds none and indexes by itself.
    crate::fs::replace(&addr, format!("{endpoint}\n{token}\n{proof}\n").as_bytes(), true)?;

    let index = index();
    let stop = Arc::new(AtomicBool::new(false));
    let text_roots: Arc<[PathBuf]> = texts
        .as_ref()
        .map(|(_, cfg)| store::roots(cfg))
        .unwrap_or_default()
        .into();
    let gate = texts.as_ref().map(|(store, _)| store.gate.clone());
    let store = texts.map(|(store, cfg)| {
        let (s, stop) = (store.clone(), stop.clone());
        let changes = index.changes();
        std::thread::spawn(move || store::keep_current(&s, &cfg, &stop, Some(changes)));
        store
    });
    let (clients, quit, last) = (
        Arc::new(AtomicUsize::new(0)),
        Arc::new(AtomicBool::new(false)),
        Arc::new(Mutex::new(Instant::now())),
    );
    // Rung when an app has gone, or asked the helper to go.
    let left = Arc::new(Left::default());
    let counted = Arc::new(Counted::default());
    {
        let (clients, quit, left, last, text_roots) = (
            clients.clone(),
            quit.clone(),
            left.clone(),
            last.clone(),
            text_roots.clone(),
        );
        let ungreeted = Waiting::default();
        #[cfg(test)]
        TAKEN_IN.lock().unwrap().push((dir.to_path_buf(), ungreeted.clone()));
        std::thread::spawn(move || {
            loop {
                let stream = match listener.accept() {
                    Ok(stream) => stream,
                    // Out of descriptors, mostly: some come back as connections end.
                    Err(_) => {
                        std::thread::sleep(Duration::from_millis(100));
                        continue;
                    }
                };
                // Out of descriptors for its copy: closed, as an accept error would be.
                let Some(waiting) = ungreeted.take(&stream) else {
                    std::thread::sleep(Duration::from_millis(100));
                    continue;
                };
                let (index, store, roots, token, proof, clients, quit, left, last, counted) = (
                    index.clone(),
                    store.clone(),
                    text_roots.clone(),
                    token.clone(),
                    proof.clone(),
                    clients.clone(),
                    quit.clone(),
                    left.clone(),
                    last.clone(),
                    counted.clone(),
                );
                let spawned = std::thread::Builder::new().spawn(move || {
                    // A client from its hello on: until then it keeps no helper here.
                    let mut waiting = Some(waiting);
                    let _ = answer(
                        ours,
                        stream,
                        &index,
                        store.as_deref(),
                        &roots,
                        &token,
                        &proof,
                        &quit,
                        &left,
                        &counted,
                        &mut || {
                            waiting = None;
                            clients.fetch_add(1, Ordering::SeqCst);
                        },
                    );
                    if waiting.is_none() {
                        clients.fetch_sub(1, Ordering::SeqCst);
                        *last.lock().unwrap() = Instant::now();
                        left.bell.ring();
                    }
                });
                // No thread to be had: the connection is closed, and its count goes with it.
                if let Err(e) = spawned {
                    note_once(format!("a connection was closed: no thread for it ({e})"));
                    std::thread::sleep(Duration::from_millis(100));
                }
            }
        });
    }
    let _ = starting.unlock();
    let mut looked = Instant::now();
    while !left.go.load(Ordering::SeqCst)
        && (clients.load(Ordering::SeqCst) > 0 || last.lock().unwrap().elapsed() < linger)
    {
        let heard = left.bell.heard();
        let mut most = LOOK.saturating_sub(looked.elapsed());
        if clients.load(Ordering::SeqCst) == 0 {
            most = most.min(linger.saturating_sub(last.lock().unwrap().elapsed()));
        }
        if !left.go.load(Ordering::SeqCst) {
            left.bell.wait(heard, most);
        }
        if looked.elapsed() < LOOK {
            continue;
        }
        looked = Instant::now();
        // An update replaced the program it runs.
        if PROGRAM.get().and_then(Option::as_ref).is_some_and(|(was, at)| replaced(was, at)) {
            REPLACED.store(true, Ordering::SeqCst);
            break;
        }
        // Its socket removed (a cleaner of the temporary folder): it leaves, and the next app
        // starts one that can be reached.
        if socket::gone(dir, &endpoint) {
            note(format_args!("helper leaves: its socket was removed"));
            break;
        }
    }
    stop.store(true, Ordering::SeqCst);
    if let Some(gate) = gate {
        gate.bell.ring();
    }
    let _ = std::fs::remove_file(addr);
    socket::unbind(dir, &endpoint);
    note(format_args!(
        "helper leaves: {}",
        if REPLACED.load(Ordering::SeqCst) {
            "an update replaced its program; the new one takes over"
        } else if quit.load(Ordering::SeqCst) {
            "an app asked it to, for new settings or its own version"
        } else {
            "no app asked for a while"
        }
    ));
    Ok(())
}

/// What the helper's main thread waits for.
#[derive(Default)]
struct Left {
    /// An app asked the helper to go, and has its answer.
    go: AtomicBool,
    /// Rung with `go`, and when an app has gone.
    bell: crate::gentle::Bell,
}

/// What a helper of `ours` does when an app of `version`, speaking `protocol`, says hello.
#[derive(Debug, PartialEq)]
enum Greet {
    /// A newer app: the helper leaves, and the app starts its own.
    Leave,
    /// The same or an older app that speaks its protocol.
    Serve,
    /// An older app that does not: the helper stays, and the app indexes by itself. An old app
    /// does not hand over to an older helper: that one would leave again for the next newer app.
    Refuse,
}

fn greet(ours: Ours, version: &str, protocol: u32) -> Greet {
    if newer(version, ours.0) {
        Greet::Leave
    } else if protocol == ours.1 {
        Greet::Serve
    } else {
        Greet::Refuse
    }
}

/// Whether version `a` comes before `b`.
pub(crate) fn older(a: &str, b: &str) -> bool {
    newer(b, a)
}

/// Whether version `a` comes after `b`: 2.10.0 after 2.9.1.
fn newer(a: &str, b: &str) -> bool {
    let parts = |v: &str| {
        v.split('.')
            .map(|p| {
                p.split(|c: char| !c.is_ascii_digit())
                    .next()
                    .and_then(|n| n.parse().ok())
                    .unwrap_or(0u64)
            })
            .collect::<Vec<_>>()
    };
    parts(a) > parts(b)
}

/// `what` in helper.log the first time only: an app that cannot be served asks again and again.
pub(crate) fn note_once(what: String) {
    static TOLD: Mutex<Vec<String>> = Mutex::new(Vec::new());
    let mut told = TOLD.lock().unwrap();
    if !told.contains(&what) {
        note(format_args!("{what}"));
        told.push(what);
    }
}

/// The parts of a Status that scan the store or the PATH, as the terminal app asks with its
/// frames and Settings every 2 s: counted once for every client that asks within
/// `COUNTED_FOR`, and after that only when the store was written since, or `UNCHANGED_FOR`
/// went by (a disk plugged in, a program installed). A store at rest is not counted through.
#[derive(Clone, Default)]
struct Costly {
    texts: usize,
    meaning: (usize, usize),
    changing: usize,
    passages: usize,
    roots: Vec<(PathBuf, Option<PathBuf>, Size)>,
    gone: Vec<PathBuf>,
    tools: Vec<(String, bool)>,
}
/// When it was counted, the store's writes then, and the counts.
type Counted = Mutex<Option<(Instant, u64, Costly)>>;
const COUNTED_FOR: Duration = Duration::from_secs(2);
const UNCHANGED_FOR: Duration = Duration::from_secs(30);

fn costly(store: Option<&Store>, counted: &Counted) -> Costly {
    let mut c = counted.lock().unwrap();
    if let Some((at, _, costly)) = c.as_ref()
        && at.elapsed() < COUNTED_FOR
    {
        return costly.clone();
    }
    let writes = store.map_or(0, Store::writes);
    if let Some((at, then, costly)) = c.as_ref()
        && *then == writes
        && at.elapsed() < UNCHANGED_FOR
    {
        return costly.clone();
    }
    let costly = Costly {
        texts: store.map_or(0, Store::texts),
        meaning: store.map(Store::meaning_counts).unwrap_or_default(),
        changing: store.map_or(0, Store::meaning_changing),
        passages: store.map_or(0, Store::passage_count),
        roots: store.map(Store::root_sizes).unwrap_or_default(),
        gone: store.map(Store::gone_roots).unwrap_or_default(),
        tools: crate::extract::installed::found()
            .iter()
            .map(|(n, p)| (n.to_string(), p.is_some()))
            .collect(),
    };
    *c = Some((Instant::now(), writes, costly.clone()));
    costly
}

#[allow(clippy::too_many_arguments)]
fn answer(
    ours: Ours,
    stream: Stream,
    index: &Service,
    store: Option<&Store>,
    text_roots: &[PathBuf],
    token: &str,
    proof: &str,
    quit: &AtomicBool,
    left: &Left,
    counted: &Counted,
    greeted: &mut dyn FnMut(),
) -> io::Result<()> {
    #[cfg(not(test))]
    let hello_wait = HELLO_WAIT;
    // Twice a test's waits, so a test of a connection that never says hello sees it still open
    // whatever the machine, and a test waiting for one to be closed by the helper times out
    // before the deadline could close it instead (#1944).
    #[cfg(test)]
    let hello_wait = crate::test_limit(HELLO_WAIT) * 2;
    let mut out = stream.try_clone()?;
    let mut from = BufReader::new(Until {
        stream,
        until: Some(Instant::now() + hello_wait),
    });
    let mut said_hello = false;
    // The app's version: a reply it could not read is sent in the form it knows.
    let mut app_version = String::new();
    let mut line = String::new();
    loop {
        line.clear();
        let most = if said_hello { LINE_MAX } else { HELLO_MAX };
        if (&mut from).take(most).read_line(&mut line)? == 0 || !line.ends_with('\n') {
            return Ok(());
        }
        let reply = match serde_json::from_str(&line).map_err(io::Error::other)? {
            Request::Hello {
                token: theirs,
                version,
                protocol,
            } => {
                if !is_token(&theirs, token) {
                    return Ok(());
                }
                if !said_hello {
                    greeted();
                }
                said_hello = true;
                app_version.clone_from(&version);
                // An app keeps its line open for as long as it runs.
                from.get_mut().until = None;
                out.set_read_timeout(None)?;
                match greet(ours, &version, protocol) {
                    // A helper on its way out sends newcomers to the next one.
                    _ if quit.load(Ordering::SeqCst) => Reply::Hello {
                        same: false,
                        newer: None,
                        proof: Some(proof.into()),
                    },
                    Greet::Leave => {
                        if !quit.fetch_or(true, Ordering::SeqCst) {
                            note(format_args!(
                                "an app of the newer version {version} came: leaving for its helper"
                            ));
                        }
                        Reply::Hello {
                            same: false,
                            newer: None,
                            proof: Some(proof.into()),
                        }
                    }
                    Greet::Serve => {
                        if version != ours.0 {
                            note_once(format!(
                                "an app of the older version {version} came: it uses this helper, which stays"
                            ));
                        }
                        Reply::Hello {
                            same: true,
                            newer: None,
                            proof: Some(proof.into()),
                        }
                    }
                    Greet::Refuse => {
                        note_once(format!(
                            "an app of the older version {version} came, which speaks protocol {protocol} and this helper {}: it stays, and the app indexes by itself until it is restarted",
                            ours.1
                        ));
                        Reply::Hello {
                            same: false,
                            newer: Some(ours.0.into()),
                            proof: Some(proof.into()),
                        }
                    }
                }
            }
            _ if !said_hello => return Ok(()),
            Request::Search { query, scope, max } => {
                Reply::Results(index.search(&query, scope.as_deref(), max))
            }
            Request::Find {
                query,
                scope,
                kind,
                rows,
                away,
            } => {
                let (roots, exclude) = index.cover();
                // An app that gave up waiting closed the line: the rest of the Find is dropped.
                let gone = || out.closed();
                let mut found = crate::find::run(
                    |q, max| index.search(q, scope.as_deref(), max),
                    store.ok_or(crate::find::Off::TextOff),
                    text_roots,
                    (&roots, &exclude),
                    &query,
                    scope.as_deref(),
                    kind,
                    rows,
                    away,
                    &gone,
                );
                found.off = found.off.into_iter().map(|o| o.for_app(&app_version)).collect();
                Reply::Found(found)
            }
            Request::Passages {
                query,
                scope,
                bytes,
                away,
            } => {
                let (found, why) = match store.map(|s| s.passages_with(&query, scope.as_deref(), bytes, away)) {
                    Some(Err(e)) => (vec![], Some(e)),
                    found => (found.and_then(Result::ok).unwrap_or_default(), None),
                };
                let off = store.filter(|_| found.is_empty()).and_then(|s| crate::find::nothing_close(s, scope.as_deref(), why));
                Reply::Passages { found, off: off.map(|o| o.for_app(&app_version)) }
            }
            Request::Positions { hash, max } => Reply::Games {
                games: store.and_then(|s| s.games_at(hash, max).ok()),
            },
            Request::LongFiles { rule, under } => Reply::LongFiles {
                cost: store.and_then(|s| s.long_files_cost(&rule, under.as_deref()).ok()),
            },
            Request::Size { path } => Reply::Size {
                size: store.and_then(|s| s.size(&path)),
            },
            Request::Away { paths } => Reply::Away {
                away: paths.iter().map(|p| store.and_then(|s| s.away(p))).collect(),
            },
            Request::Transcribe { paths, endpoint } => {
                // Before the files: their model is fetched as soon as one waits.
                if let (Some(s), Some(e)) = (store, &endpoint) {
                    s.set_model_endpoint(e).map_err(io::Error::other)?;
                }
                let files = crate::transcribe::survey(&paths).files;
                Reply::Transcribing {
                    files: store.map_or(Ok(0), |s| s.transcribe_ask(&files)).map_err(io::Error::other)?,
                }
            }
            Request::TranscribePause { pause, stop } => {
                crate::transcribe::pause(pause);
                if stop {
                    store.map(Store::transcribe_stop).transpose().map_err(io::Error::other)?;
                }
                Reply::Done
            }
            Request::Transcript { path } => Reply::Transcript {
                transcript: store.and_then(|s| s.transcript(&path)),
            },
            Request::IndexNow => {
                store.inspect(|s| {
                    // The app took the pause by hand away before it sent this. One there now was
                    // set since, while this waited to be sent, and stands.
                    s.gate.look_by_hand();
                    if !s.gate.by_hand() {
                        s.gate.read_now();
                    }
                });
                *counted.lock().unwrap() = None;
                Reply::Done
            }
            Request::ReadAgain => {
                store.map(Store::read_again).transpose().map_err(io::Error::other)?;
                // At once and at full speed; a pause by hand ends when the app hears it is taken.
                store.inspect(|s| s.gate.read_now());
                *counted.lock().unwrap() = None;
                Reply::Done
            }
            Request::Forget => {
                store
                    .map(Store::clear)
                    .transpose()
                    .map_err(io::Error::other)?;
                *counted.lock().unwrap() = None;
                Reply::Done
            }
            Request::Restart => {
                quit.store(true, Ordering::SeqCst);
                Reply::Done
            }
            Request::RetryPulls => {
                crate::images::pulls::retry_now();
                Reply::Done
            }
            Request::Unload => {
                // Known to older apps, which pass over what it says.
                if crate::chat::unload() { Reply::Done } else { Reply::Answered { error: Some("answering".into()) } }
            }
            // An app that stops the answer closes the line: the next piece cannot be sent.
            Request::Ask {
                model,
                cpu,
                think,
                earlier,
                question,
                sources,
            } => {
                let _reading_waits = store.map(|s| s.gate.answering());
                let mut gone = false;
                let done = match crate::chat::of(&model) {
                    Some(m) => {
                        crate::chat::ask(&m, cpu, think, &earlier, &question, &sources, |text| {
                            gone = send(&mut out, &Reply::Piece { text: text.into() }).is_err();
                            !gone
                        })
                    }
                    None => Err(format!("no built-in model {model}")),
                };
                if gone {
                    return Ok(());
                }
                Reply::Answered { error: done.err() }
            }
            Request::Instruct { model, cpu, system, user } => {
                let _reading_waits = store.map(|s| s.gate.answering());
                let mut gone = false;
                let done = match crate::chat::of(&model) {
                    Some(m) => crate::chat::instruct(&m, cpu, &system, &user, |text| {
                        gone = send(&mut out, &Reply::Piece { text: text.into() }).is_err();
                        !gone
                    }),
                    None => Err(format!("no built-in model {model}")),
                };
                if gone {
                    return Ok(());
                }
                Reply::Answered { error: done.err() }
            }
            Request::Status => Reply::Status({
                let Costly {
                    texts,
                    meaning: counts,
                    changing,
                    passages,
                    roots,
                    gone,
                    tools,
                } = costly(store, counted);
                Status {
                    state: index.state(),
                    len: index.len(),
                    texts,
                    pending: store.map_or(0, |s| s.pending.load(Ordering::Relaxed)),
                    bytes: store.map_or(0, Store::bytes),
                    meaning: store.is_some_and(|s| s.meaning.load(Ordering::Relaxed)),
                    meaning_pending: counts.0,
                    meaning_done: counts.1,
                    meaning_changing: changing,
                    meaning_passages: passages,
                    meaning_renewing: store.map_or(0, |s| s.renewing.load(Ordering::Relaxed)),
                    meaning_renew_model: store.is_some_and(|s| s.renew_model.load(Ordering::Relaxed)),
                    meaning_ms_per_passage: store
                        .map_or(0, |s| s.ms_per_passage.load(Ordering::Relaxed)),
                    meaning_engine: store.and_then(Store::engine_id).unwrap_or_default(),
                    meaning_error: store.and_then(|s| s.meaning_error.lock().unwrap().clone()),
                    meaning_held: store.and_then(Store::vectors_held),
                    meaning_runs: store.and_then(Store::engine_runs),
                    chat_loaded: crate::chat::loaded().map(|(id, metal)| (id.to_string(), metal)),
                    error: store.map_or_else(
                        || UNOPENED.lock().unwrap().clone(),
                        |s| s.error.lock().unwrap().clone(),
                    ),
                    paused: store.is_some_and(|s| s.paused.load(Ordering::Relaxed)),
                    by_hand: None,
                    waits_since: store.map(|s| s.waits_since.load(Ordering::Relaxed)).filter(|t| (1..u64::MAX).contains(t)),
                    idle_wait: store.is_some_and(|s| s.idle_wait.load(Ordering::Relaxed)),
                    roots,
                    gone,
                    tools,
                    clouds: store.map(Store::clouds).unwrap_or_default(),
                    tika: store.and(crate::extract::tika::state()).map(|s| s.for_app(&app_version, "Tika")),
                    ebooks: store.and(crate::ebook::state()).map(|s| s.for_app(&app_version, "calibre")),
                    transcripts: store.and_then(crate::transcribe::status),
                    outdated: None,
                    changes_left: store.map_or(0, |s| s.changes_left.load(Ordering::Relaxed)),
                    changes_freed: store.and_then(Store::changes_freed),
                }
            }),
        };
        let sent = send(&mut out, &reply);
        // Only now, so the helper does not go before its answer has.
        if quit.load(Ordering::SeqCst) {
            left.go.store(true, Ordering::SeqCst);
            left.bell.ring();
        }
        sent?;
    }
}

fn send(out: &mut Stream, reply: &Reply) -> io::Result<()> {
    let mut text = serde_json::to_string(reply).map_err(io::Error::other)?;
    text.push('\n');
    out.write_all(text.as_bytes())
}

// ---------------------------------------------------------------- the apps' side

/// The helper's replies, read within the hello's deadline until it has said hello, and the
/// stream to it.
type Line = (BufReader<Until>, Stream);

/// The index as an app sees it: the helper's, or its own when no helper can be had.
pub struct Client {
    dir: Option<PathBuf>,
    /// Starts a helper, the `n`th time no helper answers (`STEPS`). The apps start themselves
    /// with `ARG`.
    spawn: Box<dyn Fn(usize) + Send + Sync>,
    search: SearchConfig,
    ours: Ours,
    /// A newer helper this app cannot talk to answered: its version.
    outdated: OnceLock<String>,
    /// The last dial found a helper of before 3.3.0 that an older app keeps bringing back.
    older_stays: AtomicBool,
    line: Mutex<Option<Line>>,
    /// The last status and when it was asked: the terminal app asks with every frame.
    status: Mutex<Option<(Instant, Status)>>,
    /// The app's own index, while no helper serves it.
    own: Mutex<Option<Arc<Service>>>,
    /// When the app on its own index looks for a helper next, and how often (#969).
    redial: Mutex<Instant>,
    redial_every: Duration,
    /// Whether a helper answered the last dial. One that is there but silent (its store busy
    /// with a big change) is waited for, not replaced by the app's own index for good.
    reachable: AtomicBool,
    /// How long an answer is waited for once the helper took a request (`ANSWER_WAIT`).
    answer_wait: Duration,
    /// A restart asked for and not sent yet: the next request, or the thread that connects,
    /// sends it first.
    restart_wanted: AtomicBool,
    /// Whether a thread of `reconnect` runs.
    reconnecting: AtomicBool,
    /// This client, for the thread that connects in the background.
    me: Weak<Client>,
}

/// What a request to the helper came to.
enum Asked {
    Reply(Reply),
    /// The helper took the request and did not answer within `answer_wait`: still at it (a
    /// model loading, a big search). Never sent again: the line is closed instead, which is how
    /// the helper learns to drop a Find.
    Busy,
    /// No helper answers: none could be reached, or the line broke.
    Nobody,
}

impl Client {
    /// Connects in the background, so the app starts without waiting for the helper.
    pub fn start(search: &SearchConfig) -> Arc<Client> {
        let client = Client::with(folder(), search, |n| {
            let registered = crate::service::installed();
            let Ok(exe) = crate::tools::this_app() else {
                return;
            };
            // A registration that starts another program (an older version, or one an upgrade
            // has removed) is taken over by this app, unless an upgrade removed this one, or it
            // starts the other Coxswain app, which serves as well.
            if n == 0
                && registered
                && exe.exists()
                && !crate::service::starts(&exe)
                && !crate::service::other_app(&exe)
                && crate::service::install(&exe).is_ok()
            {
                return;
            }
            match step(n, registered, crate::service::supervised()) {
                Step::Ask => crate::service::kick(),
                Step::Own { stay } => {
                    let _ = launch(&exe, stay);
                }
                Step::Rescue => {
                    UNSTARTED.store(true, Ordering::Relaxed);
                    let _ = launch(&exe, true);
                }
                Step::Wait => {}
            }
        });
        let c = client.clone();
        std::thread::spawn(move || {
            crate::service::refresh();
            c.status_now()
        });
        client
    }

    pub fn with(
        dir: Option<PathBuf>,
        search: &SearchConfig,
        spawn: impl Fn(usize) + Send + Sync + 'static,
    ) -> Arc<Client> {
        Client::of(OURS, dir, search, spawn)
    }

    /// `with` for an app of another version, for tests.
    fn of(
        ours: Ours,
        dir: Option<PathBuf>,
        search: &SearchConfig,
        spawn: impl Fn(usize) + Send + Sync + 'static,
    ) -> Arc<Client> {
        Client::waiting(ours, dir, search, spawn, (REDIAL, ANSWER_WAIT))
    }

    /// `of` with how often an app on its own index looks for a helper and how long it waits
    /// for an answer, which tests shorten.
    fn waiting(
        ours: Ours,
        dir: Option<PathBuf>,
        search: &SearchConfig,
        spawn: impl Fn(usize) + Send + Sync + 'static,
        (redial_every, answer_wait): (Duration, Duration),
    ) -> Arc<Client> {
        Arc::new_cyclic(|me| Client {
            dir,
            spawn: Box::new(spawn),
            search: search.clone(),
            ours,
            outdated: OnceLock::new(),
            older_stays: AtomicBool::new(false),
            line: Mutex::default(),
            status: Mutex::default(),
            own: Mutex::default(),
            redial: Mutex::new(Instant::now()),
            redial_every,
            reachable: AtomicBool::new(false),
            answer_wait,
            restart_wanted: AtomicBool::new(false),
            reconnecting: AtomicBool::new(false),
            me: me.clone(),
        })
    }

    pub fn search(&self, query: &str, scope: Option<&Path>, max: usize) -> Results {
        match self.ask(&Request::Search {
            query: query.into(),
            scope: scope.map(Path::to_path_buf),
            max,
        }) {
            Some(Reply::Results(r)) => r,
            _ => self
                .fallback()
                .map(|own| own.search(query, scope, max))
                .unwrap_or_default(),
        }
    }

    /// Find: names, words in files and meaning, below `scope` when given, `rows` hits per
    /// group. Without the helper, names alone from the app's own index: the store is the
    /// helper's alone.
    /// `away`: with the hits on disks that are not plugged in (`find::away_shown`).
    pub fn find(&self, query: &str, scope: Option<&Path>, kind: Kind, rows: usize, away: bool) -> Found {
        let names_here = |q: &str, max| {
            self.fallback()
                .map(|own| own.search(q, scope, max))
                .unwrap_or_default()
        };
        // The helper is still at it (a model loading, a big store) and drops the Find, whose line
        // is closed: the names from a quick search of its index, words and meaning said to be
        // busy. The Find is not sent again (#1803).
        let names_there = |q: &str, max| match self.asked(&Request::Search {
            query: q.into(),
            scope: scope.map(Path::to_path_buf),
            max,
        }) {
            Asked::Reply(Reply::Results(r)) => r,
            _ => names_here(q, max),
        };
        let off = match self.asked(&Request::Find {
            query: query.into(),
            scope: scope.map(Path::to_path_buf),
            kind,
            rows,
            away,
        }) {
            Asked::Reply(Reply::Found(f)) => return f,
            Asked::Busy => {
                return crate::find::run(names_there, Err(crate::find::Off::Busy), &[], (&[], &[]), query, scope, kind, rows, away, &|| false);
            }
            _ if self.search.text => crate::find::Off::NoHelper,
            _ => crate::find::Off::TextOff,
        };
        crate::find::run(names_here, Err(off), &[], (&[], &[]), query, scope, kind, rows, away, &|| false)
    }

    /// Ask: excerpts of the files closest to `question`, `bytes` in all, below `scope` when
    /// given (`Store::passages`). Nothing while search by meaning is off; without the helper,
    /// or when it cannot look (busy, its model gone or changed), why not.
    pub fn passages(
        &self,
        question: &str,
        scope: Option<&Path>,
        bytes: usize,
        away: bool,
    ) -> Result<Vec<(PathBuf, String, usize)>, String> {
        match self.asked(&Request::Passages {
            query: question.into(),
            scope: scope.map(Path::to_path_buf),
            bytes,
            away,
        }) {
            Asked::Reply(Reply::Passages { found, off }) => off.map_or(Ok(found), |o| Err(o.text())),
            Asked::Reply(_) => Err(crate::t!("ask.helper_odd_reply")),
            Asked::Busy => Err(crate::t!("find.off_busy")),
            _ if crate::chat::of(&self.search.ask_model).is_some() => Err(self.no_helper()),
            _ => Err(crate::t!("find.off_no_helper")),
        }
    }

    /// Which of `paths` are on disks that are not plugged in, and those disks: Ask's sources,
    /// marked as Find's hits are. None of them without the helper.
    pub fn away(&self, paths: &[PathBuf]) -> Vec<Option<store::Away>> {
        match self.ask(&Request::Away { paths: paths.to_vec() }) {
            Some(Reply::Away { away }) if away.len() == paths.len() => away,
            _ => vec![None; paths.len()],
        }
    }

    /// Ask's answer, piece by piece to `piece` (false stops it). The built-in model answers only
    /// in the helper, on a line of its own, so that every app shares one copy of it in memory,
    /// the app's other questions go on meanwhile, and a model file that brings its process down
    /// takes the helper with it, never the app (#1872). A server's model is asked from here.
    pub fn answer(
        &self,
        cfg: &SearchConfig,
        earlier: &[crate::meaning::Turn],
        question: &str,
        sources: &[(PathBuf, String)],
        mut piece: impl FnMut(&str) -> bool,
    ) -> Result<(), String> {
        // Both apps show what the model says as it is: never an escape a terminal obeys.
        let mut piece = |text: &str| piece(&crate::meaning::printable(text));
        // A question about code goes to the model for code, when one is set.
        let model = crate::ask::code_model(cfg, question, sources).unwrap_or_else(|| cfg.ask_model.clone());
        if crate::chat::of(&model).is_none() {
            return crate::meaning::ask(cfg, earlier, question, sources, piece);
        }
        let ask = Request::Ask {
            model,
            cpu: cfg.meaning_device == "cpu",
            think: cfg.ask_think,
            earlier: earlier.to_vec(),
            question: question.into(),
            sources: sources.to_vec(),
        };
        self.in_helper(&ask, &mut piece)
    }

    /// `system`'s task done on `user`'s text by Ask's chat model, piece by piece to `piece`
    /// (false stops it): the built-in one in the helper alone, as `answer`; a server's from here.
    pub fn instruct(
        &self,
        cfg: &SearchConfig,
        system: &str,
        user: &str,
        mut piece: impl FnMut(&str) -> bool,
    ) -> Result<(), String> {
        if crate::chat::of(&cfg.ask_model).is_none() {
            return crate::meaning::instruct(cfg, system, user, piece);
        }
        let instruct = Request::Instruct {
            model: cfg.ask_model.clone(),
            cpu: cfg.meaning_device == "cpu",
            system: system.into(),
            user: user.into(),
        };
        self.in_helper(&instruct, &mut piece)
    }

    /// Why the built-in chat model cannot be asked: no helper came.
    fn no_helper(&self) -> String {
        match self.outdated.get() {
            // A newer helper this app cannot talk to: only a restart brings one it can.
            Some(v) => crate::t!("ask.helper_outdated", "version" => v.as_str()),
            None if self.older_stays.load(Ordering::Relaxed) => crate::t!("ask.helper_older"),
            None => crate::t!("ask.helper_none"),
        }
    }

    /// `request` to the built-in chat model in the helper, on a line of its own, its pieces to
    /// `piece`. With no helper to be had, or one that stops half-way, the user is told so; the
    /// next question dials again, which starts a helper when none runs (`connect`). Never in
    /// this app's process.
    fn in_helper(&self, request: &Request, piece: &mut dyn FnMut(&str) -> bool) -> Result<(), String> {
        let mut line = self.connect();
        // A restart still wanted goes first, or it would end the helper in the middle of the answer.
        if let Some(l) = line.as_mut()
            && self.restart_wanted.swap(false, Ordering::SeqCst)
        {
            let _ = exchange(l, &Request::Restart);
            // The app's own line leads to the helper that leaves: its status would count as the
            // new one's. Not waited for: whoever holds it finds it broken.
            if let Ok(mut l) = self.line.try_lock() {
                *l = None;
            }
            self.restarted();
            line = self.connect();
        }
        let Some((mut from, mut to)) = line else {
            return Err(self.no_helper());
        };
        let mut text = serde_json::to_string(request).map_err(|e| e.to_string())?;
        text.push('\n');
        // A helper silent past the read's time limit is there but busy (another window's long
        // answer holds the model): said as such, not as one that stopped.
        let stopped = |e: io::Error| match e.kind() {
            io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut => crate::t!("ask.helper_slow"),
            _ => crate::t!("ask.helper_stopped"),
        };
        // Pieces come at least between parts of the prompt, seconds apart on a slow CPU.
        to.set_read_timeout(Some(Duration::from_secs(600)))
            .map_err(stopped)?;
        to.write_all(text.as_bytes()).map_err(stopped)?;
        loop {
            let mut line = String::new();
            if from.read_line(&mut line).map_err(stopped)? == 0 {
                return Err(crate::t!("ask.helper_stopped"));
            }
            match serde_json::from_str(&line) {
                Ok(Reply::Piece { text }) if piece(&text) => {}
                Ok(Reply::Piece { .. }) => return Ok(()),
                Ok(Reply::Answered { error }) => return error.map_or(Ok(()), Err),
                // A line cut short by the helper's end reads as no reply at all.
                Err(_) if !line.ends_with('\n') => return Err(crate::t!("ask.helper_stopped")),
                _ => return Err(crate::t!("ask.helper_odd_reply")),
            }
        }
    }

    /// Bytes and files below `dir` as the store knew them, with when its walk began.
    pub fn size(&self, dir: &Path) -> Option<(Size, u64)> {
        match self.ask(&Request::Size {
            path: dir.to_path_buf(),
        }) {
            Some(Reply::Size { size }) => size,
            _ => None,
        }
    }

    /// The PGN games that reach the position with the Polyglot key `hash`, at most `max`:
    /// (file, game index from 0). `None` when the store is not there (words in files off, or no
    /// helper).
    pub fn games_at(&self, hash: u64, max: usize) -> Option<Vec<(PathBuf, u32)>> {
        match self.ask(&Request::Positions { hash, max }) {
            Some(Reply::Games { games }) => games,
            _ => None,
        }
    }

    /// What keeping long files as `rule` says would cost, from the store, of the files below
    /// `under` when given (a folder's choice); `None` without it (no helper, or words in files
    /// off).
    pub fn long_files_cost(&self, rule: &crate::long_files::Rule, under: Option<&Path>) -> Option<crate::long_files::Cost> {
        match self.ask(&Request::LongFiles { rule: rule.clone(), under: under.map(Path::to_path_buf) }) {
            Some(Reply::LongFiles { cost }) => cost,
            _ => None,
        }
    }

    /// The files that have vectors and their passages, for `meaning::change_notice`: read from
    /// the store itself, so a helper not answered yet, or none, hides no vectors. Not from the
    /// screen's thread: a large store takes a while to count.
    pub fn vectors_kept(&self) -> Option<crate::store::Kept> {
        vectors_in(self.dir.as_deref())
    }

    /// Read the backlog of the files' text at full speed.
    pub fn index_now(&self) {
        let _ = self.pause_reading(None);
        self.tell(Request::IndexNow);
    }

    /// A request whose answer nobody waits for, sent from a thread of its own: it may come from
    /// the screen's thread, and sending may wait for the line or for a helper to start.
    fn tell(&self, request: Request) {
        let Some(me) = self.me.upgrade() else { return };
        let _ = std::thread::Builder::new().spawn(move || me.ask(&request));
    }

    /// Background reading paused by hand until `until` (0: until resumed), or with `None` resumed.
    /// A small file the helper looks at: nothing is asked of it, so this waits for none.
    pub fn pause_reading(&self, until: Option<u64>) -> io::Result<()> {
        let done = self.dir.as_deref().map_or(Ok(()), |d| crate::gentle::pause::set_in(d, until));
        if let Some((_, known)) = self.status.lock().unwrap().as_mut() {
            known.by_hand = self.by_hand();
        }
        done
    }

    /// Until when reading is paused by hand, which the app reads itself: it says so whether a
    /// helper answers or not.
    fn by_hand(&self) -> Option<u64> {
        self.dir.as_deref().and_then(crate::gentle::pause::now_in)
    }

    /// Transcribe `paths` in the helper's background: how many files were taken in, or None
    /// when no helper answers (transcribing needs it).
    pub fn transcribe(&self, paths: &[PathBuf]) -> Option<usize> {
        self.transcribe_from(paths, crate::meaning::env_endpoint().unwrap_or_default())
    }

    /// `transcribe` with the app's `HF_ENDPOINT` given, for tests.
    fn transcribe_from(&self, paths: &[PathBuf], endpoint: String) -> Option<usize> {
        match self.ask(&Request::Transcribe { paths: paths.to_vec(), endpoint: Some(endpoint) }) {
            Some(Reply::Transcribing { files }) => Some(files),
            _ => None,
        }
    }

    /// *Retry now*: every image waiting to be pulled again is pulled at once.
    pub fn retry_pulls(&self) {
        self.tell(Request::RetryPulls);
        self.ask_anew();
    }

    /// Pause transcribing or go on; `stop` lets every file waiting go.
    pub fn transcribe_pause(&self, pause: bool, stop: bool) {
        self.tell(Request::TranscribePause { pause, stop });
        self.ask_anew();
    }

    /// The transcript of `path`, done or under way.
    pub fn transcript(&self, path: &Path) -> Option<crate::transcribe::Transcript> {
        match self.ask(&Request::Transcript { path: path.to_path_buf() }) {
            Some(Reply::Transcript { transcript }) => transcript,
            _ => None,
        }
    }

    /// *Read every file again*, when what was read is kept and not searched
    /// (`Status::meaning_held`), which ends a pause by hand; or why not, the pause then as it
    /// was: no helper took it. Not from the screen's thread.
    pub fn read_again(&self) -> Result<(), String> {
        // Late: a large store takes a while to let its vectors go, and the helper is at it.
        if !matches!(self.asked(&Request::ReadAgain), Asked::Reply(Reply::Done) | Asked::Busy) {
            return Err(crate::t!("settings.status.text_no_helper"));
        }
        self.ask_anew();
        self.pause_reading(None).map_err(|e| e.to_string())
    }

    /// Empty the search store; the helper fills it again.
    pub fn forget(&self) {
        self.ask(&Request::Forget);
    }

    /// The built-in chat model is let go in the helper, the one place it runs: `false` when it
    /// answers now and goes once that is done.
    pub fn unload(&self) -> bool {
        !matches!(self.asked(&Request::Unload), Asked::Reply(Reply::Answered { .. }) | Asked::Busy)
    }

    /// The same before a model's folder is deleted: a short answer, or a model still being read
    /// from its files, is waited for as long as any reply.
    pub(crate) fn unload_for_delete(&self) {
        let until = Instant::now() + ANSWER_WAIT;
        while !self.unload() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    /// What is loaded of the built-in models, in the helper.
    pub fn loaded(&self) -> crate::models::Loaded {
        let st = self.status();
        crate::models::Loaded {
            chat: st.chat_loaded,
            meaning: st.meaning_runs,
        }
    }

    /// The helper goes and a new one comes, with the settings as they are now. Waits for
    /// nothing, so it may come from the screen's thread: the restart goes before the next
    /// request, or from a thread of its own (`reconnect`).
    pub fn restart(&self) {
        self.restart_wanted.store(true, Ordering::SeqCst);
        self.restarted();
        self.reconnect();
    }

    /// The next `status` asks the helper, and what is known answers while the line is held.
    fn ask_anew(&self) {
        if let Some((at, _)) = self.status.lock().unwrap().as_mut() {
            *at = at.checked_sub(Duration::from_millis(500)).unwrap_or(*at);
        }
    }

    /// The status known, for a helper on its way again: nothing is loaded in it yet, but what is
    /// stored stays counted, or a change of model made now would not ask before all is read again.
    fn restarted(&self) {
        if let Some((_, s)) = self.status.lock().unwrap().as_mut() {
            (s.state, s.idle_wait, s.chat_loaded, s.meaning_runs) = (State::Building, false, None, None);
        }
    }

    /// A restart still wanted is sent now, waiting for the line: for an app that quits, so a
    /// Settings change made just before still reaches the helper.
    pub fn flush(&self) {
        if self.restart_wanted.load(Ordering::SeqCst) {
            self.restart_now();
        }
    }

    /// `restart`, sent before it returns, connecting first when no line is open (which starts a
    /// helper when none runs): for a command that ends right after.
    pub fn restart_now(&self) {
        let mut line = self.line.lock().unwrap();
        self.restart_wanted.store(false, Ordering::SeqCst);
        let _ = self.ask_on(&mut line, &Request::Restart, true);
        *line = None;
        self.restarted();
    }

    /// A wanted restart sent on `line`: on the open line, else to a helper that answers one dial
    /// (none answering, the next helper starts with the settings as they are anyway).
    fn restart_on(&self, line: &mut Option<Line>) {
        if line.is_none()
            && !self.on_own()
            && let Some(dir) = self.dir.as_deref()
        {
            match self.hello(dir) {
                Hi::Served(l) => *line = Some(l),
                // A helper still starting may have read the settings before they changed: it is
                // restarted once it answers.
                _ if runs_in(dir) || starts_in(dir) => self.restart_wanted.store(true, Ordering::SeqCst),
                _ => {}
            }
        }
        if let Some(l) = line.as_mut() {
            let _ = exchange(l, &Request::Restart);
        }
        *line = None;
        self.restarted();
    }

    /// A thread of its own connects (and sends a wanted restart first), as at the start: it may
    /// wait seconds for a helper to start, which the screen's thread must not. One at a time.
    fn reconnect(&self) {
        if self.reconnecting.swap(true, Ordering::SeqCst) {
            return;
        }
        let Some(me) = self.me.upgrade() else {
            self.reconnecting.store(false, Ordering::SeqCst);
            return;
        };
        let spawned = std::thread::Builder::new().spawn(move || {
            loop {
                me.status_now();
                me.reconnecting.store(false, Ordering::SeqCst);
                // A restart asked for while this one connected is sent too.
                if !me.restart_wanted.load(Ordering::SeqCst) || me.reconnecting.swap(true, Ordering::SeqCst) {
                    break;
                }
            }
        });
        if spawned.is_err() {
            self.reconnecting.store(false, Ordering::SeqCst);
        }
    }

    pub fn state(&self) -> State {
        self.status().state
    }

    pub fn len(&self) -> usize {
        self.status().len
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Whether the index is the helper's (and not our own, the fallback).
    pub fn shared(&self) -> bool {
        !self.on_own()
    }

    fn on_own(&self) -> bool {
        self.own.lock().unwrap().is_some()
    }

    /// The helper's status, asked at most every half second, for drawing the screen: it never
    /// connects or waits for a helper to start. With no line open (a helper restarted or gone) a
    /// thread of its own connects (`reconnect`), and the status known before, or one that says
    /// the index is on its way, will do meanwhile (#1803).
    pub fn status(&self) -> Status {
        let known = self.status.lock().unwrap().clone();
        if let Some((at, known)) = &known
            && at.elapsed() < Duration::from_millis(500)
        {
            return known.clone();
        }
        let starting = |known: Option<(Instant, Status)>| Status {
            by_hand: self.by_hand(),
            ..known.map_or_else(
                || Status {
                    state: State::Building,
                    outdated: self.outdated.get().cloned(),
                    ..Status::default()
                },
                |(_, known)| known,
            )
        };
        // Another thread holds the line, for a search or to connect: what is known will do.
        let Ok(mut line) = self.line.try_lock() else {
            return starting(known);
        };
        // Without a cache folder there is no helper to wait for: the app's own index answers here.
        let unconnected = |line: &Option<Line>| {
            line.is_none() && !self.on_own() && self.dir.is_some() || self.restart_wanted.load(Ordering::SeqCst)
        };
        if unconnected(&line) {
            drop(line);
            self.reconnect();
            return starting(known);
        }
        let now = self.status_on(&mut line, false);
        // The line broke or the answer was late: connected again off this thread.
        if unconnected(&line) {
            drop(line);
            self.reconnect();
        }
        now
    }

    /// The status asked now, connecting first when no line is open, which waits for a helper
    /// to start (or starts one): never from the screen's thread. For the thread that connects in
    /// the background and for commands that ask once.
    pub fn status_now(&self) -> Status {
        let mut line = self.line.lock().unwrap();
        self.status_on(&mut line, true)
    }

    /// The status asked on `line`, held; `dial`: connecting when it is not open.
    fn status_on(&self, line: &mut Option<Line>, dial: bool) -> Status {
        let before = self.status.lock().unwrap().clone();
        let asked = self.ask_on(line, &Request::Status, dial);
        // As a restart sent or asked for meanwhile left it (`restarted`).
        let known = self.status.lock().unwrap().clone().or(before);
        let now = match (asked, known) {
            (Asked::Reply(Reply::Status(s)), _) => Status { by_hand: self.by_hand(), ..s },
            // A helper that is there but did not answer in time: the status from before.
            (_, Some((_, known))) if self.reachable.load(Ordering::Relaxed) => {
                let known = Status { by_hand: self.by_hand(), ..known };
                // Kept as asked now, so the next frames do not ask (and connect) again at once.
                *self.status.lock().unwrap() = Some((Instant::now(), known.clone()));
                return known;
            }
            (_, known) => Status {
                state: self.fallback().map_or(State::Building, |own| own.state()),
                len: self.fallback().map_or(0, |own| own.len()),
                outdated: self.outdated.get().cloned(),
                // No helper to ask, but the store is as it was.
                meaning_done: known.as_ref().map_or(0, |(_, s)| s.meaning_done),
                meaning_passages: known.as_ref().map_or(0, |(_, s)| s.meaning_passages),
                by_hand: self.by_hand(),
                ..Status::default()
            },
        };
        *self.status.lock().unwrap() = Some((Instant::now(), now.clone()));
        // The answer of the helper that is to leave says nothing of the next one.
        if self.restart_wanted.load(Ordering::SeqCst) {
            self.restarted();
        }
        now
    }

    fn own(&self) -> Arc<Service> {
        self.own
            .lock()
            .unwrap()
            .get_or_insert_with(|| {
                *self.redial.lock().unwrap() = Instant::now() + self.redial_every;
                Service::start(&self.search, self.dir.as_ref().map(|d| d.join("index.bin")))
            })
            .clone()
    }

    /// The app's own index, started when no helper can be reached: not for one that is
    /// there and slow.
    fn fallback(&self) -> Option<Arc<Service>> {
        (!self.reachable.load(Ordering::Relaxed)).then(|| self.own())
    }

    /// One request, one reply: `asked`, the reply alone.
    fn ask(&self, request: &Request) -> Option<Reply> {
        match self.asked(request) {
            Asked::Reply(r) => Some(r),
            Asked::Busy | Asked::Nobody => None,
        }
    }

    /// One request, one reply. A line that broke before the helper had the request is opened
    /// again once, which starts a helper when none runs; an answer that is late is not asked for
    /// again (`Asked::Busy`). `Nobody` when no helper answers: then the app's own index
    /// answers, until a helper is found again (`back`).
    fn asked(&self, request: &Request) -> Asked {
        self.ask_on(&mut self.line.lock().unwrap(), request, true)
    }

    /// `asked` on a line already held; `dial`: connecting when it is not open, else `Nobody`.
    fn ask_on(&self, line: &mut Option<Line>, request: &Request, dial: bool) -> Asked {
        if self.restart_wanted.swap(false, Ordering::SeqCst) && !matches!(request, Request::Restart) {
            self.restart_on(line);
        }
        if self.on_own() && !self.back(line) {
            return Asked::Nobody;
        }
        for _ in 0..2 {
            if line.is_none() {
                if !dial {
                    return Asked::Nobody;
                }
                *line = self.connect();
                self.reachable.store(line.is_some(), Ordering::Relaxed);
            }
            let Some(l) = line.as_mut() else { break };
            match exchange(l, request) {
                Ok(reply) => return Asked::Reply(reply),
                // The helper has the request and works on it: the line goes, so its late answer
                // is never taken for the next request's, and the helper drops a Find.
                Err(Exchange::Late) => {
                    *line = None;
                    return Asked::Busy;
                }
                // Broken before an answer began (a helper that left, a stale line): once more on
                // a new line.
                Err(Exchange::Broken) => *line = None,
                Err(Exchange::Odd) => {
                    *line = None;
                    return Asked::Nobody;
                }
            }
        }
        Asked::Nobody
    }

    /// An app on its own index looks for a helper again, every `redial_every`: one that came
    /// after the app stopped waiting (a slow start) serves it from then on, and its own index
    /// stops. One dial, which starts nothing and waits for nothing: it may come from the
    /// screen's thread (`status`).
    fn back(&self, line: &mut Option<Line>) -> bool {
        {
            let mut next = self.redial.lock().unwrap();
            if self.outdated.get().is_some() || Instant::now() < *next {
                return false;
            }
            *next = Instant::now() + self.redial_every;
        }
        let Some(dir) = self.dir.as_deref() else {
            return false;
        };
        *line = match self.hello(dir) {
            Hi::Served(l) => Some(l),
            _ => None,
        };
        if line.is_none() {
            return false;
        }
        if let Some(own) = self.own.lock().unwrap().take() {
            own.stop();
        }
        self.reachable.store(true, Ordering::Relaxed);
        *self.status.lock().unwrap() = None;
        app_note(dir, format_args!("the helper answers: this app uses it again"));
        true
    }

    /// One dial of the helper and its hello.
    fn hello(&self, dir: &Path) -> Hi {
        let (mut line, token, proof) = match dial(dir) {
            Some(Dialled::Line(line, token, proof)) => (line, token, proof),
            Some(Dialled::OnTcp(port, token)) => return Hi::OnTcp(port, token),
            None => return Hi::Nobody,
        };
        // Whatever listens there is heard out only for a hello's length before its proof counts.
        let reply = exchange_within(
            &mut line,
            &Request::Hello {
                token,
                version: self.ours.0.into(),
                protocol: self.ours.1,
            },
            HELLO_MAX,
        );
        // Whatever listens on the port must show the address file's second token to be heard.
        let ours = |theirs: &Option<String>| {
            proof
                .as_deref()
                .zip(theirs.as_deref())
                .is_some_and(|(p, t)| is_token(t, p))
        };
        match reply {
            Ok(Reply::Hello {
                same: true, proof, ..
            }) if ours(&proof) && line.1.set_read_timeout(Some(self.answer_wait)).is_ok() => {
                // An app keeps its line open for as long as it runs.
                line.0.get_mut().until = None;
                Hi::Served(line)
            }
            // A newer helper that cannot serve us stays: neither asking it to go nor starting
            // ours, which would be that newer version again.
            Ok(Reply::Hello {
                newer: Some(v),
                proof,
                ..
            }) if ours(&proof) => {
                if self.outdated.set(v.clone()).is_ok() {
                    app_note(
                        dir,
                        format_args!(
                            "the helper is the newer version {v}, which this app of {} cannot talk to: it indexes by itself until it is restarted",
                            self.ours.0
                        ),
                    );
                }
                Hi::Outdated
            }
            // An older helper leaving for ours, or one still starting: ours comes next.
            _ => Hi::Again,
        }
    }

    /// A helper of before #1850, which listens on loopback TCP, is asked to leave as a newer
    /// app asks (it does so for any newer version), so ours comes in its place; the new
    /// helper's socket is not one it can serve. Its answer is waited for, at most a hello's
    /// length and the hello's time, so it has read the hello before the next dial.
    /// A helper on TCP of the very same version (a build of master before the next bump) stays,
    /// and the app indexes by itself.
    /// Only while this app is about to start its own (`connect`), each helper once and
    /// `TCP_ASKS` in all: an app of before that is still open starts its helper again, which
    /// then reads everything from the start. `false` once they are used up: that helper stays,
    /// and this app indexes by itself.
    /// shortcut: remove once no helper of before 3.3.0 can still run (#1905).
    fn ask_tcp_helper_to_leave(&self, dir: &Path, port: u16, token: String) -> bool {
        // By folder and token, for the whole process: a command connects more than once.
        static ASKED: Mutex<Vec<(PathBuf, String)>> = Mutex::new(Vec::new());
        let mut asked = ASKED.lock().unwrap();
        if asked.iter().any(|(d, t)| d == dir && *t == token) {
            return true;
        }
        if asked.iter().filter(|(d, _)| d == dir).count() >= TCP_ASKS {
            app_note(dir, format_args!("an older search helper keeps coming back on TCP port {port}, for an older app that is still open: it stays, and this app indexes by itself"));
            return false;
        }
        static TOLD: AtomicBool = AtomicBool::new(false);
        if !TOLD.swap(true, Ordering::Relaxed) {
            app_note(dir, format_args!("an older search helper listens on TCP port {port}: asking it to leave for this version's"));
        }
        let Ok(stream) = TcpStream::connect_timeout(&SocketAddr::from((Ipv4Addr::LOCALHOST, port)), Duration::from_millis(300)) else {
            return true;
        };
        let hello = Request::Hello { token: token.clone(), version: self.ours.0.into(), protocol: self.ours.1 };
        let Ok(mut text) = serde_json::to_string(&hello) else { return true };
        text.push('\n');
        if (&stream).write_all(text.as_bytes()).is_err() {
            return true;
        }
        asked.push((dir.to_path_buf(), token));
        // A deadline for the whole answer, not a wait for each read.
        let until = Instant::now() + Duration::from_secs(2);
        let (mut buf, mut got) = ([0u8; HELLO_MAX as usize], 0);
        while got < buf.len() && !buf[..got].contains(&b'\n') {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() || stream.set_read_timeout(Some(left)).is_err() {
                return true;
            }
            match (&stream).read(&mut buf[got..]) {
                Ok(0) | Err(_) => return true,
                Ok(n) => got += n,
            }
        }
        true
    }

    fn connect(&self) -> Option<Line> {
        let dir = self.dir.as_deref()?;
        let mut tries = 0;
        let wait = Instant::now();
        // A registered helper that was asked to go takes the system a moment to start again.
        let patience = Duration::from_secs(if crate::service::installed() { 15 } else { 5 });
        // A test's helper on a slow machine may take longer to come than a real one.
        #[cfg(test)]
        let patience = crate::test_limit(patience);
        loop {
            match self.hello(dir) {
                Hi::Served(line) => {
                    self.older_stays.store(false, Ordering::Relaxed);
                    return Some(line);
                }
                Hi::Outdated => return None,
                Hi::Again => {}
                Hi::OnTcp(port, token) => {
                    if !self.ask_tcp_helper_to_leave(dir, port, token) {
                        self.older_stays.store(true, Ordering::Relaxed);
                        return None;
                    }
                }
                Hi::Nobody if STEPS.get(tries).is_some_and(|&at| wait.elapsed() >= at) => {
                    (self.spawn)(tries);
                    tries += 1;
                }
                Hi::Nobody => {}
            }
            // It is gone, or leaves.
            self.older_stays.store(false, Ordering::Relaxed);
            if given_up(dir, wait.elapsed(), patience) {
                return None;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

/// Whether an app that found no helper for `waited` goes on by itself. One that is starting
/// (opening its store) is waited for longer than `patience`, so the app does not walk the disks
/// meanwhile; not one that only holds `index.lock`: another user's or another machine's, on a
/// home they share, never answers here.
fn given_up(dir: &Path, waited: Duration, patience: Duration) -> bool {
    waited > patience && (waited > STARTING.max(patience) || !starts_in(dir))
}

/// What one dial of the helper found.
enum Hi {
    Served(Line),
    /// A newer helper this app cannot talk to.
    Outdated,
    /// Something answered that does not serve us (yet): an older helper leaving for ours.
    Again,
    /// A helper of before #1850, on loopback TCP: its port and token.
    OnTcp(u16, String),
    /// No helper holds the lock, or it has no address yet.
    Nobody,
}

/// A search over a million names answers in milliseconds; a helper that is silent this long
/// is stuck.
const ANSWER_WAIT: Duration = Duration::from_secs(10);

/// How long an app waits for a helper that is still starting.
const STARTING: Duration = Duration::from_secs(60);

/// How many helpers on TCP an app asks to leave, at most, for as long as it runs.
const TCP_ASKS: usize = 3;

/// How often an app on its own index looks for a helper again.
const REDIAL: Duration = Duration::from_secs(30);

/// When, after the first try, an app that finds no helper starts one again (see `step`).
const STEPS: [Duration; 3] = [
    Duration::ZERO,
    Duration::from_secs(3),
    Duration::from_secs(8),
];

/// What an app does the `n`th time it finds no helper.
#[derive(Debug, PartialEq)]
enum Step {
    /// Ask systemd or launchd to start the registered one.
    Ask,
    /// Start one, which stays when it is registered.
    Own {
        stay: bool,
    },
    /// The service manager did not start it: start one that stays, and say so.
    Rescue,
    Wait,
}

/// A registered helper is the service manager's to start (twice: a helper that was just asked
/// to go may still be leaving), then the app's own; the lock lets only one of them serve. On
/// Windows and the BSDs nothing starts it again, so the app does at once.
fn step(n: usize, registered: bool, supervised: bool) -> Step {
    match (n, registered && supervised) {
        (0 | 1, true) => Step::Ask,
        (_, true) => Step::Rescue,
        (0, false) => Step::Own { stay: registered },
        _ => Step::Wait,
    }
}

/// What `index.addr` names.
enum Dialled {
    /// The line to the helper, the token to send and the one the helper answers with.
    Line(Line, String, Option<String>),
    /// A helper of before #1850 on loopback TCP: its port and token.
    OnTcp(u16, String),
}

/// The helper's address file, read and dialled. Only while a helper holds `index.lock` (no
/// other user can: the folder is the user's alone), so an address a helper that ended without
/// tidying left behind is not dialled (#959). The exception is the moment between a new helper
/// taking the lock and writing its address (#1177): an app dialling then finds the old socket
/// gone, or sends the old helper's token, worth nothing to the new one, and dials again.
fn dial(dir: &Path) -> Option<Dialled> {
    if !runs_in(dir) {
        return None;
    }
    let text = std::fs::read_to_string(dir.join("index.addr")).ok()?;
    let mut lines = text.lines();
    let (endpoint, token) = (lines.next()?, lines.next()?.to_string());
    if let Ok(port) = endpoint.parse() {
        return Some(Dialled::OnTcp(port, token));
    }
    let proof = lines.next().map(str::to_string);
    let stream = socket::connect(dir, endpoint, Duration::from_millis(300))
        .inspect_err(|e| {
            static TOLD: AtomicBool = AtomicBool::new(false);
            if e.kind() == io::ErrorKind::InvalidData && !TOLD.swap(true, Ordering::Relaxed) {
                app_note(dir, format_args!("the helper's address names {endpoint}, which is not a place this app dials: it indexes by itself"));
            }
        })
        .ok()?;
    // Hello is answered at once: an app looking again from its screen's thread never waits
    // long for a helper that is stuck (`ANSWER_WAIT` once it serves). A deadline for the whole
    // answer, not a wait for each read.
    let hello_wait = Duration::from_secs(2);
    #[cfg(test)]
    let hello_wait = crate::test_limit(hello_wait);
    let reader = Until { stream: stream.try_clone().ok()?, until: Some(Instant::now() + hello_wait) };
    Some(Dialled::Line((BufReader::new(reader), stream), token, proof))
}

/// Why an exchange brought no reply.
#[derive(Debug)]
enum Exchange {
    /// The line broke before an answer came: the helper left, or the line was stale.
    Broken,
    /// No answer within the line's wait: the helper works on the request.
    Late,
    /// An answer that is not one.
    Odd,
}

fn exchange(line: &mut Line, request: &Request) -> Result<Reply, Exchange> {
    exchange_within(line, request, u64::MAX).map_err(|e| match e.kind() {
        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut => Exchange::Late,
        io::ErrorKind::InvalidData | io::ErrorKind::Other => Exchange::Odd,
        _ => Exchange::Broken,
    })
}

/// `exchange` with an answer of at most `most` bytes: a longer one is an error.
fn exchange_within((from, to): &mut Line, request: &Request, most: u64) -> io::Result<Reply> {
    let mut text = serde_json::to_string(request).map_err(io::Error::other)?;
    text.push('\n');
    to.write_all(text.as_bytes())?;
    let mut line = String::new();
    if from.take(most).read_line(&mut line)? == 0 {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    if line.len() as u64 >= most && !line.ends_with('\n') {
        return Err(io::ErrorKind::InvalidData.into());
    }
    serde_json::from_str(&line).map_err(io::Error::other)
}

/// A line in helper.log from this app: an error's full text, where the screen showed it short.
pub fn app_log(what: &str) {
    if let Some(dir) = folder().filter(|d| d.is_dir()) {
        app_note(&dir, format_args!("{what}"));
    }
}

/// A line in helper.log from an app, which has its own stderr.
fn app_note(dir: &Path, what: std::fmt::Arguments) {
    keep_log_small();
    let mut o = std::fs::OpenOptions::new();
    o.create(true).append(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    if let Ok(mut f) = o.open(dir.join("helper.log")) {
        let _ = writeln!(
            f,
            "{} coxswain {VERSION} (app, process {}): {what}",
            crate::clock::now_local("%Y-%m-%d %H:%M:%S"),
            std::process::id()
        );
    }
}

/// Start `exe` as a helper that outlives the app and its terminal, staying when `stay`. Waited
/// for in a thread, so that one which leaves before the app does not stay behind as a zombie.
pub(crate) fn launch(exe: &Path, stay: bool) -> io::Result<()> {
    let mut c = detached(exe);
    if stay {
        c.arg(crate::service::STAY);
    }
    let mut child = start(c, &Config::load_search())?;
    std::thread::spawn(move || child.wait());
    Ok(())
}

/// `c` started, handed the keys `search` names on its stdin where the app has wiped them from
/// its environment (`secret_env`, macOS): the helper makes vectors with the meaning server's
/// key, and in its environment the key would be readable to any process (`kern.procargs2`).
pub(crate) fn start(mut c: std::process::Command, search: &SearchConfig) -> io::Result<std::process::Child> {
    let keys = crate::secret_env::hand_to(&mut c, search);
    let mut child = c.spawn()?;
    // A few hundred bytes at most, which the pipe takes whole; closed after them.
    if let (Some(keys), Some(mut to)) = (keys, child.stdin.take()) {
        let _ = to.write_all(&keys);
    }
    Ok(child)
}

fn detached(exe: &Path) -> std::process::Command {
    use std::process::Stdio;
    let mut c = crate::tools::command(exe);
    // Its errors to helper.log, which only this user can read.
    let log = log().and_then(|l| {
        crate::fs::private(l.parent()?, None).ok()?;
        let mut o = std::fs::OpenOptions::new();
        o.create(true).append(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
        o.open(l).ok()
    });
    c.arg(ARG)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(log.map_or_else(Stdio::null, Stdio::from));
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut c, 0);
    #[cfg(windows)]
    {
        // DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP: no console, and Ctrl+C in the app's is not ours.
        std::os::windows::process::CommandExt::creation_flags(&mut c, 0x0000_0008 | 0x0000_0200);
        // Windows hands a child every inheritable handle, and the app's own stdin, stdout and
        // stderr are: the helper kept `coxswain --meaning | more` (or a script reading its
        // output) waiting until it left, ten minutes later. Children that are to have them get
        // copies of their own from std, so ours need not be inheritable.
        use windows_sys::Win32::{Foundation::{HANDLE_FLAG_INHERIT, SetHandleInformation}, System::Console::{GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE}};
        for std in [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
            // SAFETY: a handle of this process, or null or invalid, which the call refuses.
            unsafe { SetHandleInformation(GetStdHandle(std), HANDLE_FLAG_INHERIT, 0) };
        }
    }
    c
}

#[cfg(test)]
mod tests {
    /// No helper runs: `runs` says so every time, also while other threads start programs,
    /// which before `Held` kept the probe's lock for a moment (#802). A count, not a time.
    #[cfg(unix)]
    #[test]
    fn no_helper_is_seen_while_programs_start() {
        let d = crate::fs::Scratch::named("helper-runs-held");
        std::fs::write(d.join("index.lock"), "").unwrap();
        let seen = crate::fs::while_programs_start(|| (0..2000).filter(|_| super::runs_in(&d)).count());
        assert_eq!(seen, 0);
    }

    use super::*;

    /// A log past its most is emptied before the next line, not only at the helper's start.
    #[test]
    fn helper_log_is_kept_small_while_it_is_written() {
        let log = log().unwrap();
        std::fs::create_dir_all(log.parent().unwrap()).unwrap();
        std::fs::write(&log, vec![b'x'; (LOG_MOST + 1) as usize]).unwrap();
        app_log("one more line");
        let len = std::fs::metadata(&log).unwrap().len();
        assert!(len < 1000, "{len}");
    }

    #[test]
    fn counts_are_kept_while_the_store_is_not_written() {
        let d = tree("costly");
        let store = Store::open(&d.join("search.db")).unwrap();
        let counted = Counted::default();
        assert_eq!(costly(Some(&store), &counted).texts, 0);
        // Long enough ago that it would be counted again, had the store been written.
        let past = |counted: &Counted| {
            let mut c = counted.lock().unwrap();
            let at = &mut c.as_mut().unwrap().0;
            *at = at.checked_sub(COUNTED_FOR * 2).unwrap();
        };
        past(&counted);
        // A file with text written past the store's own connection: not one of its writes.
        rusqlite::Connection::open(d.join("search.db"))
            .unwrap()
            .execute(
                "INSERT INTO files(path, size, modified, has_text) VALUES ('/a', 1, 1, 1)",
                [],
            )
            .unwrap();
        assert_eq!(costly(Some(&store), &counted).texts, 0, "kept");
        // A write of its own: counted again.
        store
            .put_hashes(&[(d.join("x"), 1, 1, "h".into())])
            .unwrap();
        past(&counted);
        assert_eq!(costly(Some(&store), &counted).texts, 1, "counted again");
        let _ = std::fs::remove_dir_all(&d);
    }

    fn tree(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("cx-helper-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("files/src")).unwrap();
        std::fs::create_dir_all(d.join("cache")).unwrap();
        for (f, text) in [
            ("files/src/main.rs", "fn main() { launch(); }"),
            ("files/src/lib.rs", "pub fn orbit() {}"),
            ("files/README.md", "# Rocket"),
        ] {
            std::fs::write(d.join(f), text).unwrap();
        }
        d
    }

    fn config(d: &Path) -> SearchConfig {
        SearchConfig {
            roots: vec![d.join("files")],
            text_roots: vec![d.join("files")],
            watch: false,
            ..SearchConfig::default()
        }
    }

    /// A helper in a thread of this test, as an app would start one.
    fn helper(d: &Path, linger: Duration) -> impl Fn() + Send + Sync + Clone + 'static {
        helper_of(OURS, d, linger)
    }

    /// The same, of another version. Its linger scaled as every wait of a test is
    /// (`test_limit`): on a slow VM a helper must not leave between two dials (#1246).
    fn helper_of(ours: Ours, d: &Path, linger: Duration) -> impl Fn() + Send + Sync + Clone + 'static {
        lingering(ours, d, crate::test_limit(linger))
    }

    /// `helper_of` with the linger as it is: for a test that waits for the helper to leave.
    fn lingering(
        ours: Ours,
        d: &Path,
        linger: Duration,
    ) -> impl Fn() + Send + Sync + Clone + 'static {
        let (dir, search) = (d.join("cache"), config(d));
        move || {
            let (dir, search) = (dir.clone(), search.clone());
            std::thread::spawn(move || {
                let starting = std::fs::File::create(dir.join("starting.lock")).unwrap();
                let _ = starting.try_lock();
                let store = Arc::new(Store::open(&dir.join("search.db")).unwrap());
                serve_in(
                    ours,
                    &dir,
                    linger,
                    {
                        let (s, cache) = (search.clone(), dir.join("index.bin"));
                        move || Service::start(&s, Some(cache.clone()))
                    },
                    Some((store, search)),
                    &starting,
                )
                .unwrap()
            });
        }
    }

    /// `dial` that found a line, not a helper of before on TCP.
    fn dial_line(dir: &Path) -> Option<(Line, String, Option<String>)> {
        match dial(dir)? {
            Dialled::Line(line, token, proof) => Some((line, token, proof)),
            Dialled::OnTcp(..) => None,
        }
    }

    /// Two ends of one connection, through a listener in `dir`.
    fn pair(dir: &Path) -> (Stream, Stream) {
        let (listener, endpoint) = socket::bind(dir).unwrap();
        let to = socket::connect(dir, &endpoint, Duration::from_secs(1)).unwrap();
        (to, listener.accept().unwrap())
    }

    /// Whether nothing has closed `s`: a read finds nothing yet, neither bytes nor the end.
    fn open(s: &Stream) -> bool {
        let mut buf = [0u8; 1];
        s.set_read_timeout(Some(crate::test_limit(Duration::from_millis(50)).min(Duration::from_secs(1)))).unwrap();
        matches!((&*s).read(&mut buf), Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut))
    }

    fn ready(c: &Client) {
        let wait = Instant::now();
        while c.state() != State::Ready
            && wait.elapsed() < crate::test_limit(Duration::from_secs(10))
        {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(c.state(), State::Ready);
    }

    /// Ask end to end with the built-in models (downloads 1.6 GB once): the helper reads the
    /// files for meaning, finds the passages closest to a question, and its chat model answers
    /// from them, piece by piece over the line.
    #[test]
    #[ignore]
    fn asks_the_builtin_model_through_the_helper() {
        let d = tree("ask");
        std::fs::write(d.join("files/plan.md"), "# Launch plan\n\nThe rocket is called Kestrel. It launches from Andøya on 14 March, weather permitting. The crew of three trains in Tromsø all winter.").unwrap();
        std::fs::write(d.join("files/budget.md"), "# Budget\n\nFuel costs 40,000 euros per flight, more than the crew and the launch pad together. The board meets in April.").unwrap();
        let m = &crate::chat::MODELS[0];
        crate::meaning::download(&Default::default()).unwrap();
        m.download(&Default::default()).unwrap();
        let search = SearchConfig {
            text: true,
            meaning: true,
            ask_model: m.key(),
            ..config(&d)
        };
        let (dir, s) = (d.join("cache"), search.clone());
        std::thread::spawn(move || {
            let store = Arc::new(Store::open(&dir.join("search.db")).unwrap());
            store.set_engine(crate::meaning::Engine::from_config(&s));
            serve_in(
                OURS,
                &dir,
                Duration::from_secs(5),
                {
                    let (s, cache) = (s.clone(), dir.join("index.bin"));
                    move || Service::start(&s, Some(cache.clone()))
                },
                Some((store, s)),
                &std::fs::File::create(dir.join("starting.lock")).unwrap(),
            )
            .unwrap()
        });
        let c = Client::with(Some(d.join("cache")), &search, |_| {});
        let (question, wait) = ("What does the fuel cost per flight?", Instant::now());
        let mut sources = vec![];
        while sources.len() < 2 && wait.elapsed() < Duration::from_secs(120) {
            std::thread::sleep(Duration::from_millis(500));
            sources = c.passages(question, None, 10, true).unwrap_or_default().into_iter().map(|(p, t, _)| (p, t)).collect();
        }
        assert!(!sources.is_empty(), "no passages");
        let (mut answer, mut pieces, start) = (String::new(), 0, Instant::now());
        c.answer(&search, &[], question, &sources, |t| {
            pieces += !t.is_empty() as usize;
            answer.push_str(t);
            true
        })
        .unwrap();
        eprintln!("{answer}\n-- {pieces} pieces in {:.1?}", start.elapsed());
        assert!(answer.contains("40") && pieces > 3, "{answer}");
    }

    /// A helper as `serve_in` is to an app, for one app's line: it holds the lock, says hello
    /// and takes one built-in question. `die`: it sends a piece of the answer and ends, as a
    /// helper that candle brought down; else it answers in full. No model is loaded.
    fn questioned_helper(dir: &Path, die: bool) -> std::sync::mpsc::Receiver<Request> {
        let (seen, request) = std::sync::mpsc::channel();
        let lock = std::fs::File::create(dir.join("index.lock")).unwrap();
        lock.try_lock().unwrap();
        let (listener, endpoint) = socket::bind(dir).unwrap();
        let (token, proof) = (token(), token());
        let (dir, addr) = (dir.to_path_buf(), dir.join("index.addr"));
        std::fs::write(&addr, format!("{endpoint}\n{token}\n{proof}\n")).unwrap();
        std::thread::spawn(move || {
            let stream = listener.accept().unwrap();
            let mut out = stream.try_clone().unwrap();
            let mut from = BufReader::new(stream);
            let mut line = String::new();
            from.read_line(&mut line).unwrap();
            assert!(matches!(serde_json::from_str(&line).unwrap(), Request::Hello { .. }), "{line}");
            send(&mut out, &Reply::Hello { same: true, newer: None, proof: Some(proof) }).unwrap();
            line.clear();
            from.read_line(&mut line).unwrap();
            let asked: Request = serde_json::from_str(&line).unwrap();
            assert!(matches!(asked, Request::Ask { .. } | Request::Instruct { .. }), "{line}");
            let _ = seen.send(asked);
            send(&mut out, &Reply::Piece { text: "The rocket ".into() }).unwrap();
            // Gone as a process that ended is: its address, its lock and its line, the line last,
            // so an app that sees it end (or has its answer) finds the lock free.
            let _ = std::fs::remove_file(&addr);
            drop(listener);
            socket::unbind(&dir, &endpoint);
            drop(lock);
            if !die {
                send(&mut out, &Reply::Piece { text: "is Kestrel.".into() }).unwrap();
                send(&mut out, &Reply::Answered { error: None }).unwrap();
            }
            // Closed by going out of scope, as the system closes an ended process's handles.
            // Not `shutdown`: on Windows it takes back what the app has not read yet.
        });
        request
    }

    /// The built-in chat model is never asked in the app (#1872): a helper that ends half-way
    /// through an answer is reported, the next question starts a helper again and is
    /// answered, and with no helper to be had Ask says so instead of loading the model here.
    #[test]
    fn a_helper_that_dies_in_an_answer_is_reported_and_started_again() {
        let _one = crate::chat::tests::ONE_MODEL.lock().unwrap_or_else(|e| e.into_inner());
        let d = tree("dies");
        let dir = d.join("cache");
        let search = SearchConfig { ask_model: crate::chat::MODELS[0].key(), ..config(&d) };
        let sources = [(PathBuf::from("plan.md"), "The rocket is called Kestrel.".to_string())];
        let starts = Arc::new(AtomicUsize::new(0));
        let c = {
            let (starts, dir) = (starts.clone(), dir.clone());
            // The first helper dies in its answer; the one started after it answers.
            Client::with(Some(dir.clone()), &search, move |n| {
                if n == 0 {
                    let died = starts.fetch_add(1, Ordering::SeqCst) == 0;
                    questioned_helper(&dir, died);
                }
            })
        };
        let ask = |c: &Client| {
            let mut said = String::new();
            let done = c.answer(&search, &[], "What is the rocket called?", &sources, |t| {
                said.push_str(t);
                true
            });
            (done, said)
        };
        let (done, said) = ask(&c);
        assert_eq!(done, Err(crate::t!("ask.helper_stopped")), "{said}");
        assert_eq!(said, "The rocket ");
        // The dead helper's lock goes with it; the next question starts another.
        let (done, said) = ask(&c);
        assert_eq!(done, Ok(()));
        assert_eq!(said, "The rocket is Kestrel.");
        assert_eq!(starts.load(Ordering::SeqCst), 2);
        assert_eq!(crate::chat::loaded(), None, "the model loaded in the app");

        // No helper to be had: said, and nothing runs here.
        let none = Client::with(None, &search, |_| {});
        let (done, _) = ask(&none);
        assert_eq!(done, Err(crate::t!("ask.helper_none")));
        assert_eq!(crate::chat::loaded(), None, "the model loaded in the app");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A question about code goes to the built-in model for code, in the helper, even with a
    /// server as Ask's model; the guide's translation with a built-in model goes there as
    /// `Instruct` (#1872).
    #[test]
    fn code_questions_and_the_guide_go_to_the_helper_with_their_model() {
        let _one = crate::chat::tests::ONE_MODEL.lock().unwrap_or_else(|e| e.into_inner());
        let d = tree("instruct");
        let dir = d.join("cache");
        let code = crate::chat::MODELS[1].key();
        let search = SearchConfig { ask_model: "qwen3:8b".into(), ask_code_model: code.clone(), ..config(&d) };
        let seen = Arc::new(Mutex::new(vec![]));
        let c = {
            let (seen, dir) = (seen.clone(), dir.clone());
            Client::with(Some(dir.clone()), &search, move |n| {
                if n == 0 {
                    seen.lock().unwrap().push(questioned_helper(&dir, false));
                }
            })
        };
        let asked = || seen.lock().unwrap().remove(0).recv_timeout(crate::test_limit(Duration::from_secs(10))).unwrap();
        let sources = [(PathBuf::from("src/main.rs"), "fn main() { launch(); }".to_string())];
        let mut said = String::new();
        c.answer(&search, &[], "What does main do?", &sources, |t| {
            said.push_str(t);
            true
        })
        .unwrap();
        assert_eq!(said, "The rocket is Kestrel.");
        assert!(matches!(asked(), Request::Ask { model, .. } if model == code));
        let builtin = SearchConfig { ask_model: crate::chat::MODELS[0].key(), ..search.clone() };
        said.clear();
        c.instruct(&builtin, "Translate", "Hello", |t| {
            said.push_str(t);
            true
        })
        .unwrap();
        assert_eq!(said, "The rocket is Kestrel.");
        assert!(matches!(asked(), Request::Instruct { model, system, user, .. } if model == builtin.ask_model && system == "Translate" && user == "Hello"));
        assert_eq!(crate::chat::loaded(), None, "the model loaded in the app");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// The helper takes a question to the built-in chat model and answers while the backlog waits
    /// for an idle machine and reading is paused by hand, and ends neither. The model named is
    /// none, so nothing is loaded: what `chat` does with one is not tried here.
    #[test]
    fn a_question_is_answered_while_reading_waits() {
        let d = tree("ask-waits");
        let (dir, search) = (d.join("cache"), config(&d));
        let store = Arc::new(Store::open(&dir.join("search.db")).unwrap());
        store.gate.set(true);
        store.gate.pause(true);
        let (at, cfg, kept) = (dir.clone(), search.clone(), store.clone());
        std::thread::spawn(move || {
            let starting = std::fs::File::create(at.join("starting.lock")).unwrap();
            let names = cfg.clone();
            serve_in(OURS, &at, crate::test_limit(Duration::from_secs(2)), move || Service::start(&names, None), Some((kept, cfg)), &starting).unwrap()
        });
        let c = Client::with(Some(dir), &search, |_| {});
        let ask = Request::Ask { model: "none".into(), cpu: true, think: false, earlier: vec![], question: "Which rocket?".into(), sources: vec![] };
        assert_eq!(c.in_helper(&ask, &mut |_| true), Err("no built-in model none".into()));
        assert!(store.gate.waits() && store.gate.by_hand(), "still waiting");
        drop(c);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// The program the helper runs, written again or put in its place by an update, or gone, is
    /// noticed; the same file untouched is not.
    #[test]
    fn helper_notices_its_program_replaced() {
        let d = crate::fs::Scratch::named("helper-program");
        let exe = d.join("coxswain");
        std::fs::write(&exe, "one").unwrap();
        let was = program(&exe).unwrap();
        assert!(!replaced(&was, &exe));
        // An update writes the new program beside it and moves it into its place.
        std::fs::write(d.join("new"), "two, longer").unwrap();
        std::fs::rename(d.join("new"), &exe).unwrap();
        assert!(replaced(&was, &exe));
        let was = program(&exe).unwrap();
        std::fs::remove_file(&exe).unwrap();
        assert!(replaced(&was, &exe));
    }

    #[test]
    fn helper_is_started_shared_and_leaves() {
        let d = tree("shared");
        let starts = Arc::new(AtomicUsize::new(0));
        let start = {
            // Not scaled: this test waits for it to leave.
            let (starts, helper) = (starts.clone(), lingering(OURS, &d, Duration::from_secs(2)));
            // As an app without a registered helper: its own at the first try, later ones wait.
            move |n| {
                if n == 0 {
                    starts.fetch_add(1, Ordering::SeqCst);
                    helper()
                }
            }
        };
        let start = Arc::new(start);
        let start = move |n| start(n);
        let one = Client::with(Some(d.join("cache")), &config(&d), start.clone());
        let two = Client::with(Some(d.join("cache")), &config(&d), start);
        ready(&one);
        ready(&two);
        assert!(one.shared() && two.shared());
        assert_eq!(
            starts.load(Ordering::SeqCst),
            1,
            "the second app found the first one's helper"
        );
        let names = |c: &Client| {
            c.search("*.rs", None, 10)
                .hits
                .iter()
                .map(|h| h.path.file_name().unwrap().to_string_lossy().into_owned())
                .collect::<Vec<_>>()
        };
        assert_eq!(names(&one).len(), 2);
        assert_eq!(names(&one), names(&two));
        assert_eq!(one.len(), two.len());

        // The text of the files, from the same helper.
        let wait = Instant::now();
        while one.status().texts < 3 && wait.elapsed() < crate::test_limit(Duration::from_secs(10))
        {
            std::thread::sleep(Duration::from_millis(100));
        }
        let found = two.find("launch", None, Kind::All, 10, true);
        assert_eq!(
            found
                .in_files
                .hits
                .iter()
                .map(|h| h.path.file_name().unwrap().to_string_lossy().into_owned())
                .collect::<Vec<_>>(),
            ["main.rs"]
        );
        assert!(
            found.in_files.hits[0]
                .snippet
                .as_deref()
                .unwrap()
                .contains("launch")
        );
        assert!(found.off.contains(&crate::find::Off::MeaningOff));
        // Limited to a folder: its files alone, names and text; a folder whose text is not read says so.
        let src = two.find("main", Some(&d.join("files/src")), Kind::All, 10, true);
        assert_eq!(src.names.hits.len(), 1);
        let away = two.find("launch", Some(&d.join("cache")), Kind::InFiles, 10, true);
        assert_eq!(away.off, [crate::find::Off::NotRead(d.join("cache"))]);
        // And folder sizes from its store.
        assert_eq!(
            two.size(&d.join("files/src")).map(|s| s.0),
            Some(crate::fs::dir_size(&d.join("files/src")))
        );
        // Which the sizer takes without a walk.
        let sizer = crate::sizes::Sizer::new(Some(Client::with(
            Some(d.join("cache")),
            &config(&d),
            |_| {},
        )));
        assert_eq!(
            sizer.known_only(&d.join("files/src")),
            Some(crate::fs::dir_size(&d.join("files/src")))
        );
        assert_eq!(
            sizer.known(&d.join("files/src")),
            None,
            "from the store, not measured"
        );
        drop(sizer);

        // A restart brings a new helper.
        one.restart();
        ready(&one);
        assert_eq!(starts.load(Ordering::SeqCst), 2, "a new helper came");

        // Both apps go: the helper waits its while, then takes its address with it.
        drop((one, two));
        let wait = Instant::now();
        while d.join("cache/index.addr").exists()
            && wait.elapsed() < crate::test_limit(Duration::from_secs(5))
        {
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(!d.join("cache/index.addr").exists());
        // The helper may still hold the store: on Windows an open file cannot be removed.
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn helpers_hand_over_to_newer_apps_alone() {
        assert!(
            newer("2.10.0", "2.9.1")
                && newer("2.3.0", "2.2.0")
                && !newer("2.2.0", "2.3.0")
                && !newer("2.3.0", "2.3.0")
        );
        let ours = ("2.3.0", 2);
        assert_eq!(
            greet(ours, "2.4.0", 1),
            Greet::Leave,
            "a newer app, whatever it speaks"
        );
        assert_eq!(
            [greet(ours, "2.3.0", 2), greet(ours, "2.2.0", 2)],
            [Greet::Serve, Greet::Serve]
        );
        assert_eq!(greet(ours, "2.2.0", 1), Greet::Refuse);
    }

    /// Wait until a helper answers at `d`'s cache folder.
    fn up(d: &Path) {
        let wait = Instant::now();
        while dial(&d.join("cache")).is_none()
            && wait.elapsed() < crate::test_limit(Duration::from_secs(5))
        {
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// An app that counts the helpers it starts, and starts `start` with each: as an app without
    /// a registered helper, at the first try (`step`), and later tries wait for that one.
    fn counting(
        start: impl Fn() + Send + Sync + 'static,
    ) -> (Arc<AtomicUsize>, impl Fn(usize) + Send + Sync + 'static) {
        let n = Arc::new(AtomicUsize::new(0));
        let m = n.clone();
        (n, move |t| {
            if t == 0 {
                m.fetch_add(1, Ordering::SeqCst);
                start()
            }
        })
    }

    /// A request to transcribe carries the app's `HF_ENDPOINT` to the helper; an older app's,
    /// which carries none, is still taken.
    #[test]
    fn a_request_to_transcribe_names_where_the_model_comes_from() {
        let d = tree("endpoint");
        std::fs::write(d.join("files/talk.mp3"), b"sound").unwrap();
        helper(&d, Duration::from_secs(5))();
        up(&d);
        let app = Client::with(Some(d.join("cache")), &config(&d), |_| panic!("a helper runs"));
        assert_eq!(app.transcribe_from(&[d.join("files/talk.mp3")], "https://proxy.example/hf".into()), Some(1));
        let kept = || Store::open(&d.join("cache/search.db")).unwrap().model_endpoint();
        assert_eq!(kept().as_deref(), Some("https://proxy.example/hf"));
        let old: Request = serde_json::from_str(r#"{"op":"transcribe","paths":[]}"#).unwrap();
        assert!(matches!(old, Request::Transcribe { endpoint: None, .. }));
        assert_eq!(app.transcribe_from(&[], String::new()), Some(0));
        assert_eq!(kept().as_deref(), Some(""), "an app without the variable: the Hub, as its question said");
        drop(app);
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn an_old_app_uses_a_newer_helper_that_speaks_its_protocol() {
        let d = tree("older");
        helper_of(("9.0.0", PROTOCOL), &d, Duration::from_secs(5))();
        up(&d);
        // The old app's own start would be the new version again, through the link on PATH.
        let (starts, spawn) = counting(helper_of(("9.0.0", PROTOCOL), &d, Duration::from_secs(5)));
        let old = Client::of(
            ("1.0.0", PROTOCOL),
            Some(d.join("cache")),
            &config(&d),
            spawn,
        );
        ready(&old);
        assert!(old.shared(), "served by the newer helper");
        assert_eq!(old.search("README", None, 10).total, 1);
        // An app from before the protocol was named says no protocol: it speaks the first, which
        // this one no longer does.
        let (mut line, token, _) = dial_line(&d.join("cache")).unwrap();
        line.1
            .write_all(
                format!("{{\"op\":\"hello\",\"token\":\"{token}\",\"version\":\"1.0.0\"}}\n")
                    .as_bytes(),
            )
            .unwrap();
        let mut reply = String::new();
        line.0.read_line(&mut reply).unwrap();
        assert_eq!(
            reply.contains("\"same\":true"),
            PROTOCOL == first_protocol(),
            "{reply}"
        );
        // The helper stayed: the new app finds it, and nobody started another.
        let new = Client::of(
            ("9.0.0", PROTOCOL),
            Some(d.join("cache")),
            &config(&d),
            |_| panic!("the helper left"),
        );
        ready(&new);
        assert!(new.shared() && old.shared());
        assert_eq!(starts.load(Ordering::SeqCst), 0);
        drop((old, new));
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn an_old_app_leaves_a_newer_helper_it_cannot_talk_to_alone() {
        let d = tree("refused");
        helper_of(("9.0.0", PROTOCOL + 1), &d, Duration::from_secs(5))();
        up(&d);
        let (starts, spawn) = counting(helper_of(
            ("9.0.0", PROTOCOL + 1),
            &d,
            Duration::from_secs(5),
        ));
        let old = Client::of(
            ("1.0.0", PROTOCOL),
            Some(d.join("cache")),
            &config(&d),
            spawn,
        );
        ready(&old);
        // Its own index, at once, and a notice to restart; the helper neither left nor came again.
        assert!(!old.shared());
        assert_eq!(old.search("README", None, 10).total, 1);
        assert_eq!(old.status().outdated.as_deref(), Some("9.0.0"));
        assert_eq!(starts.load(Ordering::SeqCst), 0);
        let log = std::fs::read_to_string(d.join("cache/helper.log")).unwrap();
        assert!(
            log.contains("the helper is the newer version 9.0.0"),
            "{log}"
        );
        let new = Client::of(
            ("9.0.0", PROTOCOL + 1),
            Some(d.join("cache")),
            &config(&d),
            |_| panic!("the helper left"),
        );
        ready(&new);
        assert!(new.shared());
        drop((old, new));
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_new_app_takes_over_from_an_old_helper_and_the_old_app_follows() {
        let d = tree("newer");
        helper_of(("1.0.0", PROTOCOL), &d, Duration::from_secs(5))();
        up(&d);
        // It stays a while after an app lets go: on a loaded runner the new app's line may break
        // while the helper rebuilds the index it found, and it must still be there to come back
        // to (this app starts no second one).
        let new_helper = helper_of(("9.0.0", PROTOCOL), &d, Duration::from_secs(5));
        let (new_starts, spawn) = counting(new_helper.clone());
        let new = Client::of(
            ("9.0.0", PROTOCOL),
            Some(d.join("cache")),
            &config(&d),
            spawn,
        );
        ready(&new);
        assert!(new.shared());
        assert_eq!(
            new_starts.load(Ordering::SeqCst),
            1,
            "the old helper left, and the new app started its own"
        );
        // The old app comes back to the new helper, which stays: no ping-pong.
        let (old_starts, spawn) = counting(new_helper);
        let old = Client::of(
            ("1.0.0", PROTOCOL),
            Some(d.join("cache")),
            &config(&d),
            spawn,
        );
        ready(&old);
        std::thread::sleep(Duration::from_millis(500));
        assert_eq!(new.search("README", None, 10).total, 1);
        assert!(old.shared() && new.shared());
        assert_eq!(
            (
                new_starts.load(Ordering::SeqCst),
                old_starts.load(Ordering::SeqCst)
            ),
            (1, 0)
        );
        drop((old, new));
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_helper_the_system_does_not_start_is_started_by_the_app() {
        // Registered with systemd or launchd: asked for twice, then the app's own, and a notice.
        assert_eq!(
            [0, 1, 2, 3].map(|n| step(n, true, true)),
            [Step::Ask, Step::Ask, Step::Rescue, Step::Rescue]
        );
        // Windows and the BSDs: the app starts one that stays, at once.
        assert_eq!(
            [0, 1].map(|n| step(n, true, false)),
            [Step::Own { stay: true }, Step::Wait]
        );
        // Not registered: one that leaves after the last app.
        assert_eq!(
            [0, 1, 2].map(|n| step(n, false, true)),
            [Step::Own { stay: false }, Step::Wait, Step::Wait]
        );

        // The first try brings nothing (the system was asked, and did not start it); the second does.
        let d = tree("rescue");
        let tries = Arc::new(Mutex::new(vec![]));
        let start = {
            // It stays while the app runs: the app holds its line until the end.
            let (tries, helper) = (tries.clone(), helper(&d, Duration::from_secs(5)));
            move |n| {
                tries.lock().unwrap().push(n);
                if n == 1 {
                    helper()
                }
            }
        };
        let app = Client::with(Some(d.join("cache")), &config(&d), start);
        ready(&app);
        assert!(app.shared(), "the helper started on the second try answers");
        // A slow machine may try a third time, at 8 s, before the second try's helper answers.
        assert_eq!(tries.lock().unwrap()[..2], [0, 1]);
        drop(app);
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn helper_wants_the_token_and_the_app_manages_without_one() {
        let d = tree("token");
        // A slow machine can stall the helper or this thread for seconds with no client
        // connected: a helper that lingered out by the next dial left nothing to dial (#1234).
        helper(&d, Duration::from_secs(30))();
        let wait = Instant::now();
        while dial(&d.join("cache")).is_none()
            && wait.elapsed() < crate::test_limit(Duration::from_secs(5))
        {
            std::thread::sleep(Duration::from_millis(20));
        }
        let (mut line, token, _) = dial_line(&d.join("cache")).unwrap();
        assert!(
            exchange(&mut line, &Request::Status).is_err(),
            "no hello, no answer"
        );
        let (mut line, ..) = dial_line(&d.join("cache")).unwrap();
        assert!(
            exchange(
                &mut line,
                &Request::Hello {
                    token: "guess".into(),
                    version: VERSION.into(),
                    protocol: PROTOCOL
                }
            )
            .is_err()
        );
        let (mut line, ..) = dial_line(&d.join("cache")).unwrap();
        assert!(matches!(
            exchange(
                &mut line,
                &Request::Hello {
                    token: token.clone(),
                    version: VERSION.into(),
                    protocol: PROTOCOL
                }
            ),
            Ok(Reply::Hello { same: true, .. })
        ));
        // Ask with a built-in model there is not: the answer is why, and the line goes on.
        let ask = Request::Ask {
            model: "builtin:none".into(),
            cpu: true,
            think: false,
            earlier: vec![],
            question: "?".into(),
            sources: vec![],
        };
        assert!(matches!(
            exchange(&mut line, &ask),
            Ok(Reply::Answered { error: Some(_) })
        ));
        assert!(matches!(
            exchange(&mut line, &Request::Status),
            Ok(Reply::Status(_))
        ));
        assert_eq!(token.len(), 32);
        assert!(token.bytes().all(|b| b.is_ascii_hexdigit()) && token != super::token());
        assert!(
            is_token(&token, &token)
                && !is_token(&token[1..], &token)
                && !is_token(&format!("{token}0"), &token)
        );
        // A line without end that goes on and on is dropped before it fills the memory.
        let (mut long, ..) = dial_line(&d.join("cache")).unwrap();
        let _ = long.1.write_all(&vec![b'a'; 2 << 20]);
        let _ = long.1.write_all(b"\n");
        assert!(
            exchange(
                &mut long,
                &Request::Hello {
                    token,
                    version: VERSION.into(),
                    protocol: PROTOCOL
                }
            )
            .is_err()
        );

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(d.join("cache/index.addr"))
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                0o600
            );
            assert_eq!(
                std::fs::metadata(d.join("cache/index.sock"))
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                0o600
            );
        }

        // No helper to be had: the app indexes by itself.
        let alone = Client::with(None, &config(&d), |_| {});
        ready(&alone);
        assert_eq!(alone.search("README", None, 10).total, 1);
        assert!(!alone.shared());
        // The helper may still hold the store: on Windows an open file cannot be removed.
        let _ = std::fs::remove_dir_all(d);
    }

    /// A connection's time to say hello is a deadline: once it is gone a read times out though
    /// bytes wait, so a stranger sending one now and then is cut off all the same (#1804).
    #[test]
    fn the_time_to_say_hello_is_a_deadline() {
        let d = tree("deadline");
        let (mut them, stream) = pair(&d.join("cache"));
        them.write_all(b"{").unwrap();
        let mut until = Until {
            stream,
            until: Some(Instant::now()),
        };
        let mut buf = [0u8; 8];
        assert_eq!(until.read(&mut buf).unwrap_err().kind(), io::ErrorKind::TimedOut);
        until.until = None;
        assert_eq!(until.read(&mut buf).unwrap(), 1);
        drop((them, until));
        let _ = std::fs::remove_dir_all(d);
    }

    /// The helper's endpoint, once it runs, found without connecting to it.
    fn endpoint_of(dir: &Path) -> String {
        let wait = Instant::now();
        loop {
            if let Some(endpoint) = runs_in(dir)
                .then(|| std::fs::read_to_string(dir.join("index.addr")).ok())
                .flatten()
                .and_then(|t| Some(t.lines().next()?.to_string()))
            {
                return endpoint;
            }
            assert!(wait.elapsed() < crate::test_limit(Duration::from_secs(5)), "no helper");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// How many connections the helper serving `dir` holds that have not said hello.
    fn ungreeted_in(dir: &Path) -> usize {
        TAKEN_IN
            .lock()
            .unwrap()
            .iter()
            .rfind(|(d, _)| d == dir)
            .map_or(0, |(_, w)| w.0.lock().unwrap().1.len())
    }

    /// Places for connections that have not said hello are full of strangers: an app still comes
    /// in, says hello and is answered, and the stranger waiting longest is closed for it while
    /// the others wait on; an app that said hello holds no place (#1804).
    #[test]
    fn an_app_comes_in_when_strangers_fill_the_places() {
        let d = tree("strangers");
        let dir = d.join("cache");
        helper(&d, Duration::from_secs(30))();
        let at = endpoint_of(&dir);
        let hello = |line: &mut Line, token: String| {
            exchange(
                line,
                &Request::Hello {
                    token,
                    version: VERSION.into(),
                    protocol: PROTOCOL,
                },
            )
        };
        // Programs of this user that say nothing: no other user's can connect at all.
        // Each taken in before the next connects, so the helper's queue holds them in this
        // order and is full when the app comes: a connect returning promises neither (#1944).
        let strangers: Vec<Stream> = (0..UNGREETED_MOST)
            .map(|i| {
                let s = socket::connect(&dir, &at, crate::test_limit(Duration::from_secs(5))).unwrap();
                let wait = Instant::now();
                while ungreeted_in(&dir) <= i {
                    assert!(
                        wait.elapsed() < crate::test_limit(Duration::from_secs(5)),
                        "stranger {i} not taken in: {} waiting",
                        ungreeted_in(&dir)
                    );
                    std::thread::sleep(Duration::from_millis(5));
                }
                s
            })
            .collect();
        // Taken in turn after them: let in, the first stranger closed for it.
        let (mut app, token, _) = dial_line(&dir).unwrap();
        assert!(matches!(hello(&mut app, token), Ok(Reply::Hello { same: true, .. })));
        assert!(matches!(exchange(&mut app, &Request::Status), Ok(Reply::Status(_))));
        strangers[0].set_read_timeout(Some(crate::test_limit(Duration::from_secs(5)))).unwrap();
        let mut buf = [0u8; 1];
        // Closed, not timed out: a time running out would prove nothing. The helper's own deadline
        // for a hello is longer than this wait, so only the app's coming closes it.
        let read = (&strangers[0]).read(&mut buf);
        assert!(
            matches!(&read, Ok(0))
                || matches!(&read, Err(e) if matches!(e.kind(), io::ErrorKind::ConnectionReset | io::ErrorKind::ConnectionAborted)),
            "the stranger waiting longest is closed"
        );
        // An app that said hello holds no place: the next one closes no stranger.
        let (mut next, token, _) = dial_line(&dir).unwrap();
        assert!(matches!(hello(&mut next, token), Ok(Reply::Hello { same: true, .. })));
        assert_eq!(strangers[1..].iter().filter(|s| open(s)).count(), UNGREETED_MOST - 1);
        assert!(matches!(exchange(&mut app, &Request::Status), Ok(Reply::Status(_))));
        drop(strangers);
        let _ = std::fs::remove_dir_all(d);
    }

    /// A connection that never says hello keeps no helper: one that lingers briefly leaves while
    /// the stranger's connection is still open (#1804).
    #[test]
    fn a_stranger_keeps_no_helper() {
        let d = tree("stranger-stays");
        let dir = d.join("cache");
        lingering(OURS, &d, Duration::from_secs(1))();
        let stranger =
            socket::connect(&dir, &endpoint_of(&dir), crate::test_limit(Duration::from_secs(5))).unwrap();
        let wait = Instant::now();
        while runs_in(&dir) {
            assert!(wait.elapsed() < crate::test_limit(Duration::from_secs(10)), "the helper stays");
            std::thread::sleep(Duration::from_millis(20));
        }
        // Gone while the stranger's line is open: not closed by its time running out.
        assert!(open(&stranger));
        let _ = std::fs::remove_dir_all(d);
    }

    /// An app hears out whatever answers its hello only for a hello's length (#1804).
    #[test]
    fn a_long_answer_to_hello_is_not_read_whole() {
        let d = tree("long-hello");
        let (to, mut them) = pair(&d.join("cache"));
        let writer = std::thread::spawn(move || {
            let _ = them.write_all(&vec![b'a'; 2 << 20]);
        });
        let reader = Until { stream: to.try_clone().unwrap(), until: None };
        let mut line = (BufReader::new(reader), to);
        assert!(matches!(
            exchange_within(&mut line, &Request::Status, HELLO_MAX),
            Err(e) if e.kind() == io::ErrorKind::InvalidData
        ));
        drop(line);
        let _ = writer.join();
        let _ = std::fs::remove_dir_all(d);
    }

    /// An app's hello has a deadline for the whole answer, not a wait for each read, so a
    /// helper that sends a byte now and then is given up on all the same (`Until`, tested in
    /// `the_time_to_say_hello_is_a_deadline`); a line that serves has none (#1850).
    #[test]
    fn an_answer_to_hello_has_a_deadline_and_a_line_that_serves_none() {
        let d = tree("hello-until");
        let dir = d.join("cache");
        let lock = std::fs::File::create(dir.join("index.lock")).unwrap();
        lock.try_lock().unwrap();
        let (listener, endpoint) = socket::bind(&dir).unwrap();
        std::fs::write(dir.join("index.addr"), format!("{endpoint}\nfeed\nbeef\n")).unwrap();
        let (first, ..) = dial_line(&dir).unwrap();
        assert!(first.0.get_ref().until.is_some(), "a deadline while it says hello");
        let helper = std::thread::spawn(move || {
            let _ = listener.accept().unwrap();
            let mut s = listener.accept().unwrap();
            let mut hello = String::new();
            BufReader::new(s.try_clone().unwrap()).read_line(&mut hello).unwrap();
            s.write_all(b"{\"re\":\"hello\",\"same\":true,\"proof\":\"beef\"}\n").unwrap();
            s
        });
        let c = Client::with(Some(dir.clone()), &config(&d), |_| {});
        let Hi::Served(line) = c.hello(&dir) else { panic!("served") };
        assert!(line.0.get_ref().until.is_none(), "none once it serves");
        drop((line, helper.join(), first));
        drop(lock);
        let _ = std::fs::remove_dir_all(d);
    }

    /// A helper of before #1850 listens on loopback TCP: a new app says hello to it as a newer
    /// version, so it leaves for this version's helper (#1905). An app of before that is still
    /// open starts it again each time; it is asked a few times, then never: this app goes on by
    /// itself, and the older helper is not made to read everything again and again.
    /// Proved by the requests it is sent, not by a time.
    #[test]
    fn a_helper_on_tcp_is_asked_to_leave_a_few_times_only() {
        let d = tree("on-tcp");
        let dir = d.join("cache");
        let lock = std::fs::File::create(dir.join("index.lock")).unwrap();
        lock.try_lock().unwrap();
        let older = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = older.local_addr().unwrap().port();
        std::fs::write(dir.join("index.addr"), format!("{port}\ntoken0\n")).unwrap();
        let hellos = Arc::new(Mutex::new(Vec::<serde_json::Value>::new()));
        let (heard, at) = (hellos.clone(), dir.clone());
        std::thread::spawn(move || {
            for s in older.incoming().map_while(Result::ok) {
                let mut hello = String::new();
                BufReader::new(&s).read_line(&mut hello).unwrap();
                let mut heard = heard.lock().unwrap();
                heard.push(serde_json::from_str(&hello).unwrap());
                // Gone, and started again at once by the older app: a new token.
                crate::fs::replace(&at.join("index.addr"), format!("{port}\ntoken{}\n", heard.len()).as_bytes(), true).unwrap();
                drop(heard);
                (&s).write_all(b"{\"re\":\"hello\",\"same\":false}\n").unwrap();
            }
        });
        // Looks for a helper again at every turn.
        let c = Client::waiting(OURS, Some(dir.clone()), &config(&d), |_| {}, (Duration::ZERO, ANSWER_WAIT));
        assert!(c.connect().is_none());
        let sent = |i: usize| hellos.lock().unwrap()[i].clone();
        for i in 0..TCP_ASKS {
            assert_eq!(sent(i)["op"], "hello");
            assert_eq!(sent(i)["token"], format!("token{i}"), "each helper once");
            assert_eq!(sent(i)["version"], VERSION, "as a newer app, which it leaves for");
        }
        let _own = c.own();
        for _ in 0..50 {
            assert!(!c.back(&mut None), "looks, and does not ask");
        }
        // Another client of this process counts with it.
        let next = Client::with(Some(dir.clone()), &config(&d), |_| {});
        assert!(next.connect().is_none());
        // Ask names the older app, for asking again would not help.
        assert_eq!(next.in_helper(&Request::Unload, &mut |_| true), Err(crate::t!("ask.helper_older")));
        assert_eq!(hellos.lock().unwrap().len(), TCP_ASKS, "none more");
        // It knows no pause by hand, which is said beside one.
        assert!(older_reads_in(&dir));
        drop((c, lock));
        assert!(!older_reads_in(&dir), "it is gone");
        let _ = std::fs::remove_dir_all(d);
    }

    /// Only a helper that is starting is waited for longer: not one that holds `index.lock` and
    /// cannot be reached (another machine's, on a home on the network), nor one that serves.
    #[test]
    fn only_a_helper_that_is_starting_is_waited_for_longer() {
        let d = tree("unreachable");
        let dir = d.join("cache");
        let lock = std::fs::File::create(dir.join("index.lock")).unwrap();
        lock.try_lock().unwrap();
        std::fs::write(dir.join("index.addr"), "nowhere\nfeed\nbeef\n").unwrap();
        let (patience, more) = (Duration::from_secs(5), Duration::from_secs(6));
        assert!(!given_up(&dir, patience, patience));
        assert!(given_up(&dir, more, patience), "holds the lock only");
        let starting = std::fs::File::create(dir.join("starting.lock")).unwrap();
        starting.try_lock().unwrap();
        assert!(!given_up(&dir, more, patience), "starting");
        assert!(given_up(&dir, STARTING + more, patience), "stuck at it");
        drop((lock, starting));
        // One that serves holds it no more.
        helper(&d, Duration::from_secs(5))();
        let c = Client::with(Some(dir.clone()), &config(&d), |_| {});
        up(&d);
        ready(&c);
        let wait = Instant::now();
        while starts_in(&dir) {
            assert!(wait.elapsed() < crate::test_limit(Duration::from_secs(5)), "still starting");
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(runs_in(&dir));
        drop(c);
        let _ = std::fs::remove_dir_all(d);
    }

    /// Only the name a helper writes is dialled: an `index.addr` naming another file is not.
    #[test]
    fn only_the_helpers_own_endpoint_is_dialled() {
        let d = tree("dial-name");
        for name in ["../index.sock", "/tmp/x.sock", r"\\.\pipe\other", ""] {
            assert!(matches!(
                socket::connect(&d.join("cache"), name, Duration::from_millis(100)),
                Err(e) if e.kind() == io::ErrorKind::InvalidData
            ), "{name}");
        }
        let _ = std::fs::remove_dir_all(d);
    }

    /// A helper that ended without tidying left `index.addr` behind, and something else listens
    /// on its port now: no helper holds the lock, so the app does not say hello there (it would
    /// give away its token and take the stranger's answers for the helper's), and starts a
    /// helper, which puts its own address in place (#959). Not in the moment between that
    /// helper's lock and its removal of the old address, which the test steps around (#1177).
    #[test]
    fn a_stale_address_is_not_dialled_and_a_helper_is_started() {
        let d = tree("stale-addr");
        // What a killed helper left: its address, and a listener there that is not a helper.
        let (stranger, endpoint) = socket::bind(&d.join("cache")).unwrap();
        std::fs::write(d.join("cache/index.addr"), format!("{endpoint}\nfeed\nbeef\n")).unwrap();
        let dialled = Arc::new(AtomicBool::new(false));
        {
            let dialled = dialled.clone();
            std::thread::spawn(move || {
                if stranger.accept().is_ok() {
                    dialled.store(true, Ordering::SeqCst);
                }
            });
        }
        let (start, addr) = (helper(&d, Duration::from_secs(5)), d.join("cache/index.addr"));
        // The helper takes the lock a moment before its address replaces the stale one: an app
        // dialling in that moment reaches the stranger, waits out its hello and finds the helper
        // gone (#1177). The app's next dial comes once the helper's address is in place.
        let (started, spawn) = counting(move || {
            start();
            let (wait, limit) = (Instant::now(), crate::test_limit(Duration::from_secs(10)));
            while std::fs::read_to_string(&addr).map_or(true, |a| a.contains("\nfeed\n")) {
                assert!(wait.elapsed() < limit, "the helper never wrote its address");
                std::thread::sleep(Duration::from_millis(20));
            }
        });
        let c = Client::with(Some(d.join("cache")), &config(&d), spawn);
        ready(&c);
        assert!(c.shared(), "served by the helper it started");
        assert_eq!(started.load(Ordering::SeqCst), 1);
        assert!(!dialled.load(Ordering::SeqCst), "the stranger was never dialled");
        let addr = std::fs::read_to_string(d.join("cache/index.addr")).unwrap();
        assert!(!addr.contains("\nfeed\n"), "the helper's own address");
        // An app of before #1850 reads a port there: it finds none, so it never dials.
        assert!(addr.lines().next().unwrap().parse::<u16>().is_err());
        let _ = std::fs::remove_dir_all(d);
    }

    /// While a helper holds the lock, what answers on the address's port must show its second
    /// token: a stranger that says "same" without it is not taken for the helper.
    #[test]
    fn a_helper_without_the_proof_is_not_used() {
        let d = tree("no-proof");
        let lock = std::fs::File::create(d.join("cache/index.lock")).unwrap();
        lock.try_lock().unwrap();
        let (stranger, endpoint) = socket::bind(&d.join("cache")).unwrap();
        std::fs::write(d.join("cache/index.addr"), format!("{endpoint}\nfeed\nbeef\n")).unwrap();
        let answers = |proof: &'static str| {
            let mut s = stranger.accept().unwrap();
            let mut hello = String::new();
            BufReader::new(s.try_clone().unwrap()).read_line(&mut hello).unwrap();
            assert!(hello.contains("feed"));
            s.write_all(format!("{{\"re\":\"hello\",\"same\":true{proof}}}\n").as_bytes()).unwrap();
        };
        let c = Client::with(Some(d.join("cache")), &config(&d), |_| {});
        std::thread::scope(|s| {
            s.spawn(|| answers(""));
            assert!(matches!(c.hello(&d.join("cache")), Hi::Again), "no proof");
            s.spawn(|| answers(",\"proof\":\"dead\""));
            assert!(matches!(c.hello(&d.join("cache")), Hi::Again), "a wrong proof");
            s.spawn(|| answers(",\"proof\":\"beef\""));
            assert!(matches!(c.hello(&d.join("cache")), Hi::Served(_)), "the right one");
        });
        drop(lock);
        let _ = std::fs::remove_dir_all(d);
    }

    /// A stand-in helper in `dir`: it says hello on every line, counts the Finds it is sent and
    /// never answers one (as a helper loading its model), and answers a search with nothing.
    fn silent_on_find(dir: &Path) -> (std::fs::File, Arc<AtomicUsize>) {
        silent(dir, || None)
    }

    /// `silent_on_find`, with `status` for its status; None closes the line.
    fn silent(dir: &Path, status: impl Fn() -> Option<Status> + Send + Sync + 'static) -> (std::fs::File, Arc<AtomicUsize>) {
        let status = Arc::new(status);
        let lock = std::fs::File::create(dir.join("index.lock")).unwrap();
        lock.try_lock().unwrap();
        let (listener, endpoint) = socket::bind(dir).unwrap();
        std::fs::write(dir.join("index.addr"), format!("{endpoint}\nfeed\nbeef\n")).unwrap();
        let finds = Arc::new(AtomicUsize::new(0));
        let counted = finds.clone();
        std::thread::spawn(move || {
            while let Ok(s) = listener.accept() {
                let (counted, status) = (counted.clone(), status.clone());
                std::thread::spawn(move || {
                    let mut from = BufReader::new(s.try_clone().unwrap());
                    let mut out = s;
                    let mut line = String::new();
                    while from.read_line(&mut line).is_ok_and(|n| n > 0) {
                        let reply = match serde_json::from_str(&line).unwrap() {
                            Request::Hello { .. } => Reply::Hello { same: true, newer: None, proof: Some("beef".into()) },
                            Request::Search { .. } => Reply::Results(Results::default()),
                            Request::Find { .. } => {
                                counted.fetch_add(1, Ordering::SeqCst);
                                // Holds the line until the app closes it.
                                let _ = from.read_line(&mut String::new());
                                return;
                            }
                            Request::Status => match status() {
                                Some(s) => Reply::Status(s),
                                None => return,
                            },
                            _ => return,
                        };
                        // The app may have stopped waiting.
                        let _ = send(&mut out, &reply);
                        line.clear();
                    }
                });
            }
        });
        (lock, finds)
    }

    /// *Read every file again* ends a pause by hand only once a helper has taken it.
    #[test]
    fn a_pause_stays_when_no_helper_takes_read_again() {
        let d = tree("again-pause");
        let dir = d.join("cache");
        // A stand-in that hangs up on all but a few requests: nobody takes this one.
        let other = d.join("other");
        std::fs::create_dir_all(&other).unwrap();
        let _held = silent_on_find(&other);
        let gone = Client::with(Some(other), &config(&d), |_| {});
        gone.pause_reading(Some(0)).unwrap();
        assert_eq!(gone.read_again(), Err(crate::t!("settings.status.text_no_helper")));
        // Nor is Ask told that no file is close to the question, when none was looked at.
        let ask = |c: &Client| c.passages("fuel", None, 1000, false);
        assert_eq!(ask(&gone), Err(crate::t!("find.off_no_helper")));
        assert_eq!(gone.by_hand(), Some(0), "still paused");
        let store = Arc::new(Store::open(&dir.join("search.db")).unwrap());
        // Held still, so nothing is done with the demand before it is looked at.
        store.gate.pause(true);
        let (at, cfg, kept) = (dir.clone(), config(&d), store.clone());
        std::thread::spawn(move || {
            let starting = std::fs::File::create(at.join("starting.lock")).unwrap();
            let names = cfg.clone();
            serve_in(OURS, &at, crate::test_limit(Duration::from_secs(2)), move || Service::start(&names, None), Some((kept, cfg)), &starting).unwrap()
        });
        let c = Client::with(Some(dir), &config(&d), |_| {});
        c.pause_reading(Some(0)).unwrap();
        assert_eq!(c.read_again(), Ok(()));
        assert_eq!(c.by_hand(), None);
        assert_eq!(ask(&c), Ok(vec![]), "looked at, and nothing close");
        store.meaning.store(true, Ordering::Relaxed);
        *store.meaning_error.lock().unwrap() = Some("the server is down".into());
        assert_eq!(ask(&c), Err(crate::find::Off::MeaningError("the server is down".into()).text()));
        assert!(store.gate.hurry.load(Ordering::Relaxed), "at full speed, as Read now");
        drop(c);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A Find the helper takes longer to answer than the app waits is sent once, never again on
    /// a new line, and shown as busy, not as no helper; the names come from a quick search
    /// (#1803). The stand-in never answers, so the short wait decides nothing about speed.
    #[test]
    fn a_late_answer_is_not_asked_for_again() {
        let d = tree("late");
        let dir = d.join("cache");
        let (lock, finds) = silent_on_find(&dir);
        let c = Client::waiting(OURS, Some(dir.clone()), &config(&d), |_| panic!("a helper runs"), (REDIAL, Duration::from_millis(200)));
        let found = c.find("orbit", None, Kind::All, 10, false);
        assert_eq!(finds.load(Ordering::SeqCst), 1, "sent once");
        assert_eq!(found.off, vec![crate::find::Off::Busy]);
        assert!(c.shared(), "the app does not index by itself for a helper that is busy");
        let found = c.find("orbit", None, Kind::All, 10, false);
        assert_eq!((finds.load(Ordering::SeqCst), found.off), (2, vec![crate::find::Off::Busy]), "one more for one more Find");
        drop((c, lock));
        let _ = std::fs::remove_dir_all(d);
    }

    /// A restart asked for while the helper is asked for its status: neither its answer nor the
    /// lack of one brings the state from before back.
    #[test]
    fn an_answer_from_before_a_restart_does_not_undo_it() {
        for answers in [true, false] {
            let d = tree(if answers { "stale" } else { "stale-late" });
            let dir = d.join("cache");
            let ((asked, was_asked), (go, wait)) = (std::sync::mpsc::channel(), std::sync::mpsc::channel::<()>());
            let wait = Mutex::new(wait);
            let ready = || Status { state: State::Ready, meaning_done: 7, ..Status::default() };
            let (lock, _) = silent(&dir, move || {
                let _ = asked.send(());
                let _ = wait.lock().unwrap().recv();
                Some(ready())
            });
            let patience = if answers { crate::test_limit(Duration::from_secs(20)) } else { Duration::from_millis(200) };
            let c = Client::waiting(OURS, Some(dir.clone()), &config(&d), |_| panic!("a helper runs"), (REDIAL, patience));
            *c.status.lock().unwrap() = Some((Instant::now(), ready()));
            std::thread::scope(|s| {
                let asking = s.spawn(|| c.status_now());
                was_asked.recv_timeout(crate::test_limit(Duration::from_secs(20))).unwrap();
                // What `restart` does at once; its new line comes after this answer.
                c.restart_wanted.store(true, Ordering::SeqCst);
                c.restarted();
                if answers {
                    go.send(()).unwrap();
                }
                asking.join().unwrap();
            });
            let known = c.status.lock().unwrap().clone().unwrap().1;
            assert_eq!((known.state, known.meaning_done), (State::Building, 7), "answers: {answers}");
            c.restart_wanted.store(false, Ordering::SeqCst);
            drop((go, c, lock));
            let _ = std::fs::remove_dir_all(d);
        }
    }

    /// With no helper to reach after a restart, the app's own index knows of no file read for
    /// its meaning; the question before another model counts them in the store, and asks without
    /// a number when that cannot be read. Both apps count so, the guide and the flags the same.
    #[test]
    fn another_model_asks_with_no_helper_to_reach() {
        let d = tree("unreached");
        let db = d.join("cache/search.db");
        drop(Store::open(&db).unwrap());
        rusqlite::Connection::open(&db)
            .unwrap()
            .execute_batch(
                "INSERT INTO files(id, path, size, modified, embedded) VALUES (1, 'a', 1, 1, 1), (2, 'b', 1, 1, 1);
                 INSERT INTO chunks(file, n, vector) VALUES (1, 0, x'00'), (2, 0, x'00');
                 INSERT INTO meta(key, value) VALUES ('meaning_model', 'ollama:old');",
            )
            .unwrap();
        let c = Client::waiting(OURS, Some(d.join("cache")), &config(&d), |_| {}, (Duration::from_secs(3600), ANSWER_WAIT));
        let _own = c.own();
        assert_eq!(c.status_now().meaning_done, 0, "nobody to ask");
        let old = SearchConfig { text: true, meaning: true, meaning_engine: "ollama".into(), meaning_url: "http://127.0.0.1:9".into(), meaning_model: "old".into(), ..config(&d) };
        let new = SearchConfig { meaning_model: "new".into(), ..old.clone() };
        let asks = |kept| crate::meaning::change_notice(&old, &new, kept).unwrap();
        let q = asks(c.vectors_kept());
        assert_eq!((q.again, q.why), (true, crate::t!("search.meaning_change_untimed", "n" => 2)));
        assert_eq!(vectors_in(Some(&d.join("cache"))), c.vectors_kept(), "the command line's and the guide's count");
        for f in ["search.db-wal", "search.db-shm"] {
            let _ = std::fs::remove_file(d.join("cache").join(f));
        }
        std::fs::write(&db, "something is there, but it cannot be read".repeat(40)).unwrap();
        assert_eq!(c.vectors_kept(), None);
        assert!(asks(None).again);
        drop(c);
        let _ = std::fs::remove_dir_all(d);
    }

    /// What one end sent before it closed is all there for the other to read afterwards, so an
    /// answer's end survives a helper that leaves right after sending it. Closing alone does
    /// that on Windows; `shutdown` there discards what is unread, so no line that was answered
    /// may end with it.
    #[test]
    fn what_was_sent_before_the_end_closed_is_still_read() {
        let d = tree("closed");
        let answer = |out: &mut Stream| {
            send(out, &Reply::Piece { text: "Kestrel. ".repeat(100) }).unwrap();
            send(out, &Reply::Answered { error: None }).unwrap();
        };
        let read = |from: Stream| {
            let lines: Vec<String> = BufReader::new(from).lines().map(Result::unwrap).collect();
            lines.iter().map(|l| serde_json::from_str(l).unwrap()).collect::<Vec<Reply>>()
        };
        let (app, helper) = pair(&d.join("cache"));
        // Both copies a connection's thread holds; nothing is read before they are gone.
        let mut out = helper.try_clone().unwrap();
        answer(&mut out);
        drop((out, helper));
        assert!(matches!(&read(app)[..], [Reply::Piece { text }, Reply::Answered { error: None }] if text.len() == 900));
        #[cfg(windows)]
        {
            let (app, mut helper) = pair(&d.join("cache"));
            answer(&mut helper);
            helper.shutdown();
            assert!(read(app).is_empty(), "DisconnectNamedPipe discards what is unread");
        }
        let _ = std::fs::remove_dir_all(d);
    }

    /// The helper learns that the app closed its line, without waiting and without taking a
    /// byte the app sent; a Find whose app has gone stops before reading words or meaning.
    #[test]
    fn a_find_whose_app_has_gone_is_dropped() {
        let d = tree("gone");
        let (app, helper) = pair(&d.join("cache"));
        assert!(!helper.closed(), "open");
        (&app).write_all(b"x").unwrap();
        assert!(!helper.closed(), "a byte waiting");
        assert!(!helper.closed(), "and still there");
        let mut byte = [0u8; 1];
        (&helper).read_exact(&mut byte).unwrap();
        drop(app);
        assert!(helper.closed(), "closed");
        let store = Store::open(&d.join("cache/search.db")).unwrap();
        let run = |gone: &dyn Fn() -> bool| {
            crate::find::run(|_, _| Results::default(), Ok(&store), &[], (&[], &[]), "orbit", None, Kind::All, 10, false, gone)
        };
        assert_eq!(run(&|| false).off, vec![crate::find::Off::MeaningOff], "looked through to meaning");
        assert!(run(&|| true).off.is_empty(), "stopped before words and meaning");
        let _ = std::fs::remove_dir_all(d);
    }

    /// The screen's thread never connects: with no helper answering (none started yet, or one
    /// restarted), `status` and `restart` return at once and a thread of their own dials and
    /// starts the helper (#1803). Proved by which thread starts it, not by a time.
    #[test]
    fn the_screens_thread_never_waits_for_a_helper() {
        let d = tree("screen");
        let here = std::thread::current().id();
        let starts = Arc::new(Mutex::new(vec![]));
        let start = helper(&d, Duration::from_secs(5));
        let c = {
            let starts = starts.clone();
            Client::with(Some(d.join("cache")), &config(&d), move |n| {
                starts.lock().unwrap().push(std::thread::current().id());
                if n == 0 {
                    start();
                }
            })
        };
        assert_eq!(c.status().state, State::Building, "said to be on its way");
        ready(&c);
        assert!(c.shared());
        // The line held, as by a Find: restart and status still return at once.
        let held = c.line.lock().unwrap();
        *c.status.lock().unwrap() = Some((Instant::now(), Status { meaning_done: 7, ..c.status() }));
        c.ask_anew();
        assert_eq!(c.status().meaning_done, 7, "to be asked again: what is known still counts");
        c.restart();
        assert_eq!(c.status().state, State::Building, "restarted: on its way again");
        assert_eq!(c.status().meaning_done, 7, "a change of model still asks first");
        // Paused by hand and resumed: said at once, with nobody to ask.
        c.pause_reading(Some(0)).unwrap();
        assert_eq!(c.status().by_hand, Some(0));
        c.pause_reading(None).unwrap();
        assert_eq!(c.status().by_hand, None);
        drop(held);
        ready(&c);
        assert!(c.shared(), "served by the new helper");
        let starts = starts.lock().unwrap();
        assert!(!starts.is_empty() && starts.iter().all(|t| *t != here), "{starts:?}");
        drop(c);
        let _ = std::fs::remove_dir_all(d);
    }

    /// An app that gave up waiting for a helper (one slow to start) and indexes by itself finds
    /// the helper when it comes, uses it from then on, and stops its own index (#969).
    #[test]
    fn an_app_on_its_own_index_finds_a_helper_that_comes_later() {
        let d = tree("later");
        let c = Client::waiting(OURS, Some(d.join("cache")), &config(&d), |_| {}, (Duration::from_millis(50), ANSWER_WAIT));
        // As after a connect that found nobody in time.
        let own = c.own();
        assert!(!c.shared());
        // What was stored stays counted with no helper to ask: not known is never written as none.
        *c.status.lock().unwrap() = Some((Instant::now(), Status { meaning_done: 7, meaning_passages: 9, ..Status::default() }));
        c.ask_anew();
        let st = c.status();
        assert_eq!((st.meaning_done, st.meaning_passages), (7, 9));
        helper(&d, Duration::from_secs(5))();
        up(&d);
        let wait = Instant::now();
        while !c.shared() && wait.elapsed() < crate::test_limit(Duration::from_secs(5)) {
            c.status();
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(c.shared(), "back on the helper");
        assert!(own.stopped.load(Ordering::Relaxed), "its own index stopped");
        ready(&c);
        assert_eq!(c.search("main", None, 10).hits.len(), 1);
        let _ = std::fs::remove_dir_all(d);
    }
}
