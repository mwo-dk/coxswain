//! The plugins compiled once per installed version and kept (#1199), for the preview sessions
//! of both apps (`session`), and a file's text for Find and Ask through the plugin that claims
//! it, in the search helper's limits.

use super::registry::Claim;
use super::{Error, Limits, Plugin, install};
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// What tells an installed plugin's build apart: its id, version, and its entry file's size
/// and time, so a plugin installed again under the same version is compiled again.
type Key = (String, String, u64, Option<std::time::SystemTime>);

/// The plugins compiled so far, or why one did not compile: a preview does not compile one
/// again, nor try again one that failed, until it is installed anew. Each plugin has a slot of
/// its own, filled without `LOADED` held: a compile in the child (up to its deadline) makes
/// only the previews of that plugin wait. A failure that may pass (`Error::Again`: the compile
/// ran out of time, the compiler could not start) is tried again after `RETRY`, `TRIES` times.
type Loaded = Result<Arc<Plugin>, Error>;
type Slot = Arc<OnceLock<Loaded>>;
struct Entry {
    key: Key,
    slot: Slot,
    since: Instant,
    tries: u8,
}
static LOADED: Mutex<Vec<Entry>> = Mutex::new(Vec::new());
const RETRY: Duration = Duration::from_secs(10 * 60);
const TRIES: u8 = 3;

/// The plugin `id` installed or removed: its compiled code goes.
pub fn forget(id: &str) {
    LOADED.lock().unwrap_or_else(|e| e.into_inner()).retain(|e| e.key.0 != id);
}

impl Entry {
    /// A failure that may pass, kept `RETRY`: its slot is made anew for one more try.
    fn renew(&mut self, now: Instant) {
        if matches!(self.slot.get(), Some(Err(Error::Again(_)))) && now.saturating_duration_since(self.since) >= RETRY && self.tries < TRIES {
            self.slot = Slot::default();
            self.since = now;
            self.tries += 1;
        }
    }
}

/// The plugin `c` names, loaded (compiled first when its code is not kept): the desktop app
/// loads it before it takes its turn to run, so one plugin's compile holds no other's preview.
pub fn loaded(c: &Claim) -> Result<Arc<Plugin>, Error> {
    let m = &c.manifest;
    let meta = std::fs::symlink_metadata(c.dir.join(&m.entry)).map_err(|e| Error::Io(e.to_string()))?;
    let key: Key = (m.id.clone(), m.version.clone(), meta.len(), meta.modified().ok());
    let slot = {
        let mut all = LOADED.lock().unwrap_or_else(|e| e.into_inner());
        match all.iter_mut().find(|e| e.key == key) {
            Some(e) => {
                e.renew(Instant::now());
                e.slot.clone()
            }
            None => {
                let slot = Slot::default();
                all.retain(|e| e.key.0 != key.0);
                all.push(Entry { key, slot: slot.clone(), since: Instant::now(), tries: 1 });
                slot
            }
        }
    };
    // Loaded once per slot (from the code compiled at install, #1201, or compiled again when
    // that is gone): two previews of one plugin at once load it once. A failure (one that does
    // not compile, or an entry that could not be read) is kept too, until the plugin is
    // installed again or the app starts again; one that may pass, until `RETRY`.
    let got = slot.get_or_init(|| install::entry(m, &c.dir).map_err(Error::Io).and_then(|wasm| Plugin::load_cached(&wasm, &Limits::default())).map(Arc::new)).clone();
    if matches!(got, Err(Error::Again(_))) {
        // `RETRY` counts from the failure, not from when the try began (a long wait and compile).
        if let Some(e) = LOADED.lock().unwrap_or_else(|e| e.into_inner()).iter_mut().find(|e| Arc::ptr_eq(&e.slot, &slot)) {
            e.since = e.since.max(Instant::now());
        }
    }
    got
}

/// What a plugin may use for Find and Ask in the search helper: less than a preview, as it runs
/// on file after file in the background.
pub(super) fn helper_limits() -> Limits {
    Limits { memory: 64 * 1024 * 1024, fuel: 1_000_000_000, deadline: std::time::Duration::from_secs(2), ..Limits::default() }
}

/// Failures a plugin may have in one scan before it gets no more files in it.
pub const FAILURES: u32 = 5;

/// The time a plugin's slow calls (over `SLOW`) may take in one scan together before it gets no
/// more files in it: a plugin that takes a little under its deadline on every file counts no
/// failure.
pub const BUDGET: std::time::Duration = std::time::Duration::from_secs(30);
/// A call that takes longer than this spends `BUDGET`; a quicker one does not.
pub const SLOW: std::time::Duration = std::time::Duration::from_millis(500);
const _: () = assert!(BUDGET.as_secs() == 30, "the store's note (`store::NOTED`) and the docs say 30 seconds");

/// Why a plugin gets no more files in this scan, said once per scan in the store's errors.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Why {
    /// It failed `FAILURES` times.
    Failed,
    /// Its calls took `BUDGET` together.
    Time,
    /// It could not be loaded: the reason.
    Load(String),
}

/// One plugin's calls in this scan.
#[derive(Default)]
struct Count {
    id: String,
    failed: u32,
    spent: Duration,
    /// It could not be loaded: why.
    load: Option<String>,
    /// Its `Why` was given once.
    said: bool,
}

thread_local! {
    /// Per plugin id, its calls in this scan. A thread's own: the search helper scans one store
    /// on one thread, so no store's scan counts another's.
    static COUNTS: std::cell::RefCell<Vec<Count>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// The plugin `id`'s count in this scan, made when it has none.
fn counted<T>(id: &str, f: impl FnOnce(&mut Count) -> T) -> T {
    COUNTS.with(|c| {
        let mut c = c.borrow_mut();
        let at = match c.iter().position(|n| n.id == id) {
            Some(at) => at,
            None => {
                c.push(Count { id: id.to_string(), ..Count::default() });
                c.len() - 1
            }
        };
        f(&mut c[at])
    })
}

/// Whether the plugin `id` gets no more files in this scan: `Some` with why the first time it
/// is asked (`None` after), for the store to say once.
fn gone(id: &str) -> Option<Option<Why>> {
    counted(id, |c| {
        let why = if let Some(e) = &c.load {
            Why::Load(e.clone())
        } else if c.failed >= FAILURES {
            Why::Failed
        } else if c.spent >= BUDGET {
            Why::Time
        } else {
            return None;
        };
        let first = !c.said;
        c.said = true;
        Some(first.then_some(why))
    })
}

thread_local! {
    /// What plugins show was known when this thread's scan began (`registry::known`).
    static KNOWN: std::cell::Cell<bool> = const { std::cell::Cell::new(true) };
    /// Some plugin reads files in this thread's scan: their reads are watched for a Stop.
    static SOME: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// This scan's `text_exclude` and `text_max_size`, which a companion obeys as the file does
    /// (#1300). Until a scan begins, no companion is handed in.
    static RULE: std::cell::RefCell<(Vec<String>, u64)> = const { std::cell::RefCell::new((Vec::new(), 0)) };
}

/// A scan begins on this thread under `cfg`: what the apps chose for plugins is read again
/// (`registry::refresh`), every plugin gets files again, and what plugins read is asked once
/// for the scan (`registry::readers`). Returns that, `None` when it is not known.
pub fn scan_started(cfg: &crate::config::SearchConfig) -> Option<Vec<super::registry::Reader>> {
    super::registry::refresh();
    COUNTS.with(|c| c.borrow_mut().clear());
    RULE.with(|r| *r.borrow_mut() = (cfg.text_exclude.clone(), cfg.text_max_size));
    let readers = super::registry::readers();
    KNOWN.with(|k| k.set(readers.is_some()));
    SOME.with(|k| k.set(readers.as_ref().is_some_and(|r| !r.is_empty())));
    readers
}

/// Whether this thread's scan knows what plugins show: when not, no plugin is run.
pub fn scan_knows() -> bool {
    KNOWN.with(|k| k.get())
}

/// Whether some plugin reads files in this thread's scan: the store then reads each file with
/// its Stop watched, so a Stop ends a plugin's calls, all its parts, at their next tick.
pub fn scan_reads_some() -> bool {
    SOME.with(|k| k.get())
}

/// A file's text through a plugin, for the search store.
#[derive(Debug, PartialEq, Eq)]
pub enum Text {
    /// Its text, or none (the plugin found none or failed).
    Read(Option<String>),
    /// The plugin gets no more files this scan: the file stays unread, for a later scan. `why`
    /// with the first file so left, when the store says why.
    Left { why: Option<Why> },
}

/// The text of the file at `path` for Find and Ask through the plugin `c` claims it with, in
/// the search helper's limits. A call that fails counts against the plugin, except a plugin's
/// own refusal of a file (`Error::Plugin`) or a file that cannot be read (`Error::Io`) when
/// quick; a call that gives text never does, however long it took. At `FAILURES` in a scan, or
/// once its calls took `BUDGET` together, it gets no more files; a plugin that cannot be loaded
/// gets none. The clock starts once the plugin is compiled, so its first file is not slow for
/// that. A companion `text_exclude` leaves out, or larger than `text_max_size`, is missing.
pub fn text(path: &Path, c: &Claim) -> Text {
    let id = &c.manifest.id;
    if let Some(why) = gone(id) {
        return Text::Left { why };
    }
    let limits = helper_limits();
    // A program the user does not trust is as one that cannot be loaded: its files wait.
    let got = if c.manifest.kind == super::manifest::Kind::Program { super::program::Program::of(c).map(Err).map_err(Error::Plugin) } else { loaded(c).map(Ok) };
    let plugin = match got {
        Ok(p) => p,
        // The plugin itself cannot run (it did not compile, its entry cannot be read): no file
        // of this scan goes through it, each is left for a later scan.
        Err(e) => {
            counted(id, |n| n.load = Some(e.to_string()));
            return Text::Left { why: gone(id).flatten() };
        }
    };
    // The clock starts once the file is known plain: a slow disk is not the plugin's time.
    let files = install::open_shown(path).map(|_| {
        let files = crate::preview::Files::path(path);
        for p in text_companions(path, c.read()) {
            files.add(crate::preview::Source::Path(p));
        }
        files
    });
    // The thread's Stop (the store's, while it reads a file a plugin shows) stops every part.
    let stop = crate::stop::flag();
    let began = Instant::now();
    let got = files.map_err(Error::Io).and_then(|files| read_text(&plugin, c, files, &limits, &stop));
    let spent = began.elapsed();
    // Stopped: no failure of the plugin's; the file waits, unread, for a later scan.
    if stop.load(std::sync::atomic::Ordering::Relaxed) {
        return Text::Left { why: None };
    }
    let failed = match &got {
        Ok(_) => false,
        Err(Error::Plugin(_) | Error::Io(_)) => spent > limits.deadline / 2,
        Err(_) => true,
    };
    counted(id, |n| {
        // Only slow calls spend the budget: a plugin quick on many files reads them all.
        if spent > SLOW {
            n.spent += spent;
        }
        n.failed += u32::from(failed);
    });
    // A failure that ends its files: this one waits with the rest. Text it gave is kept.
    if failed && let Some(why) = gone(id) {
        return Text::Left { why };
    }
    Text::Read(got.ok())
}

/// The text through `parallel` when the plugin cuts the file (#1202), else through a text
/// session; either ended by `stop` at its next tick, from the instances' start on.
fn read_text(plugin: &Result<Arc<Plugin>, super::program::Program>, c: &Claim, files: crate::preview::Files, limits: &Limits, stop: &Arc<std::sync::atomic::AtomicBool>) -> Result<String, Error> {
    let runs = match plugin {
        Ok(p) => {
            #[cfg(not(any(target_os = "openbsd", target_os = "netbsd")))]
            if let Some((text, _)) = super::parallel::text(p, &c.read, &files, limits, super::parallel::threads(), Some(stop))? {
                return Ok(text);
            }
            super::session::Runs::Wasm(p)
        }
        // A program reads its file in one session: `parallel` is the sealed plugins' alone.
        Err(q) => super::session::Runs::Program(q),
    };
    #[cfg(not(any(target_os = "openbsd", target_os = "netbsd")))]
    let mut live = super::Live::open_text_stopped(runs, c, files, limits, std::slice::from_ref(stop))?;
    #[cfg(any(target_os = "openbsd", target_os = "netbsd"))]
    let mut live = {
        let _ = stop;
        super::Live::open_text_with(runs, c, files, limits)?
    };
    live.all_text()
}

/// The companions `read` names for `path`, as this scan's `text_exclude` and `text_max_size`
/// let them be handed in (#1300): a file Find and Ask never read is never read as another's.
fn text_companions(path: &Path, read: &super::manifest::Read) -> Vec<std::path::PathBuf> {
    let (exclude, max) = RULE.with(|r| r.borrow().clone());
    // Both in lower case: on a file system blind to case, `server.key` opens `server.KEY`, which
    // `*.KEY` leaves out. Leaving out a little more is the safe side.
    let exclude: Vec<String> = exclude.iter().map(|x| x.to_lowercase()).collect();
    let left_out = |p: &Path| crate::store::left_out_name(&p.to_string_lossy().to_lowercase(), &exclude);
    install::companions(path, read, max, left_out).0
}

#[cfg(test)]
#[test]
fn a_companion_obeys_text_exclude_and_text_max_size_as_the_file_does() {
    let dir = std::env::temp_dir().join(format!("coxswain-plugin-companions-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let crt = dir.join("server.crt");
    std::fs::write(&crt, "certificate").unwrap();
    std::fs::write(dir.join("server.key"), "secret key").unwrap();
    let read = super::manifest::Read { id: "crt".into(), name: "Certificates".into(), extensions: vec!["crt".into()], magic: vec![], companions: vec!["key".into()] };
    let with = |text_exclude: &[&str], text_max_size: u64| {
        let cfg = crate::config::SearchConfig { text_exclude: text_exclude.iter().map(|s| s.to_string()).collect(), text_max_size, ..Default::default() };
        RULE.with(|r| *r.borrow_mut() = (cfg.text_exclude.clone(), cfg.text_max_size));
        text_companions(&crt, &read).len()
    };
    assert_eq!(with(&[], 1 << 20), 1, "handed in");
    assert_eq!(with(&["*.key"], 1 << 20), 0, "left out by name");
    assert_eq!(with(&["*.KEY"], 1 << 20), 0, "whatever the case: the file system may be blind to it");
    assert_eq!(with(&["*.log"], 9), 0, "larger than text_max_size");
    assert_eq!(with(&["*.log"], 10), 1, "as large as it may be");
    RULE.with(|r| *r.borrow_mut() = (Vec::new(), 0));
    assert_eq!(text_companions(&crt, &read).len(), 0, "no scan begun: none");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[cfg(test)]
#[test]
fn a_plugin_gets_no_more_files_after_its_failures_or_its_time_and_says_why_once() {
    let spend = |id: &str, spent: Duration, failed: bool| {
        counted(id, |n| {
            n.spent += if spent > SLOW { spent } else { Duration::ZERO };
            n.failed += u32::from(failed);
        })
    };
    COUNTS.with(|c| c.borrow_mut().clear());
    for _ in 1..FAILURES {
        spend("f", Duration::ZERO, true);
    }
    assert_eq!(gone("f"), None, "one failure short");
    spend("f", Duration::ZERO, true);
    assert_eq!(gone("f"), Some(Some(Why::Failed)));
    assert_eq!(gone("f"), Some(None), "said once");
    // Slow calls that gave text: no failure, yet they spend the scan's time.
    let n = BUDGET.as_millis() / 990;
    for _ in 0..n {
        spend("t", Duration::from_millis(990), false);
    }
    assert_eq!(gone("t"), None, "{n} calls of 0.99 s");
    spend("t", Duration::from_millis(990), false);
    assert_eq!(gone("t"), Some(Some(Why::Time)));
    for _ in 0..10_000 {
        spend("q", SLOW, false);
    }
    assert_eq!(gone("q"), None, "quick calls spend nothing, however many");
    counted("l", |n| n.load = Some("x".into()));
    assert_eq!(gone("l"), Some(Some(Why::Load("x".into()))));
    COUNTS.with(|c| c.borrow_mut().clear());
    assert_eq!((gone("f"), gone("t"), gone("l")), (None, None, None), "a new scan");
}

#[cfg(test)]
#[test]
fn a_failure_that_may_pass_is_tried_again_after_a_while_and_a_few_times_only() {
    let since = Instant::now();
    let entry = |e: Error, tries| {
        let slot = Slot::default();
        let _ = slot.set(Err(e));
        Entry { key: (String::new(), String::new(), 0, None), slot, since, tries }
    };
    let again = || Error::Again("compiling took longer than 60 s".into());
    let tried = |mut e: Entry, ago: Duration| {
        e.renew(since + ago);
        e.slot.get().is_none()
    };
    assert!(tried(entry(again(), 1), RETRY));
    assert!(!tried(entry(again(), 1), RETRY / 2), "not yet");
    assert!(!tried(entry(again(), TRIES), RETRY), "tried enough");
    assert!(!tried(entry(Error::Load("not a component".into()), 1), RETRY), "a failure that stays");
}
