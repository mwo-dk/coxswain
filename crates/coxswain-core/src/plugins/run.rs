//! A file shown through the plugin that claims it (#1199), in both apps: the plugin compiled
//! once per installed version and kept, the file and its companions opened by Coxswain and
//! handed in, the call run on the caller's thread (each app calls it off its UI thread), and
//! the typed result as the apps draw it: plain lines for the terminal app, a picture as a
//! `data:` address for the desktop app's `<img>`.

use super::content::Preview;
use super::registry::Claim;
use super::{Error, Limits, Plugin, install};
use std::path::{Path, PathBuf};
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
    LOADED
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .retain(|e| e.key.0 != id);
}

impl Entry {
    /// A failure that may pass, kept `RETRY`: its slot is made anew for one more try.
    fn renew(&mut self, now: Instant) {
        if matches!(self.slot.get(), Some(Err(Error::Again(_))))
            && now.saturating_duration_since(self.since) >= RETRY
            && self.tries < TRIES
        {
            self.slot = Slot::default();
            self.since = now;
            self.tries += 1;
        }
    }
}

fn loaded(c: &Claim) -> Result<Arc<Plugin>, Error> {
    let m = &c.manifest;
    let meta =
        std::fs::symlink_metadata(c.dir.join(&m.entry)).map_err(|e| Error::Io(e.to_string()))?;
    let key: Key = (
        m.id.clone(),
        m.version.clone(),
        meta.len(),
        meta.modified().ok(),
    );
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
                all.push(Entry {
                    key,
                    slot: slot.clone(),
                    since: Instant::now(),
                    tries: 1,
                });
                slot
            }
        }
    };
    // Loaded once per slot (from the code compiled at install, #1201, or compiled again when
    // that is gone): two previews of one plugin at once load it once. A failure (one that does
    // not compile, or an entry that could not be read) is kept too, until the plugin is
    // installed again or the app starts again; one that may pass, until `RETRY`.
    let got = slot
        .get_or_init(|| {
            install::entry(m, &c.dir)
                .map_err(Error::Io)
                .and_then(|wasm| Plugin::load_cached(&wasm, &Limits::default()))
                .map(Arc::new)
        })
        .clone();
    if matches!(got, Err(Error::Again(_))) {
        // `RETRY` counts from the failure, not from when the try began (a long wait and compile).
        if let Some(e) = LOADED
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter_mut()
            .find(|e| Arc::ptr_eq(&e.slot, &slot))
        {
            e.since = e.since.max(Instant::now());
        }
    }
    got
}

/// The preview of the file at `path` by the plugin read `c` claims it with.
pub fn preview(path: &Path, c: &Claim) -> Result<Preview, Error> {
    let plugin = loaded(c)?;
    let shown = install::open_shown(path).map_err(Error::Io)?;
    let (more, _missing) = install::companions(path, c.read());
    plugin.preview(
        &c.read,
        std::iter::once(shown).chain(more).collect(),
        &Limits::default(),
    )
}

/// The preview as plain lines in a file of its own (`content::lines`), for the terminal app's
/// viewer, which pages through it.
pub fn text_copy(path: &Path, p: &Preview) -> std::io::Result<PathBuf> {
    let name = format!(
        "{}.txt",
        path.file_name().unwrap_or_default().to_string_lossy()
    );
    crate::archive::peek_write(path, &name, super::content::lines(p).as_bytes())
}

/// What a plugin may use for Find and Ask in the search helper: less than a preview, as it runs
/// on file after file in the background.
fn helper_limits() -> Limits {
    Limits {
        memory: 64 * 1024 * 1024,
        fuel: 1_000_000_000,
        deadline: std::time::Duration::from_secs(2),
        ..Limits::default()
    }
}

/// Failures a plugin may have in one scan before it gets no more files in it.
pub const FAILURES: u32 = 5;

thread_local! {
    /// Per plugin id, its failed or slow calls in this scan. A thread's own: the search helper
    /// scans one store on one thread, so no store's scan counts another's.
    static FAILED: std::cell::RefCell<Vec<(String, u32)>> = const { std::cell::RefCell::new(Vec::new()) };
}

thread_local! {
    /// What plugins show was known when this thread's scan began (`registry::known`).
    static KNOWN: std::cell::Cell<bool> = const { std::cell::Cell::new(true) };
}

/// A scan begins on this thread: every plugin gets files again, and what plugins read is
/// asked once for the scan (`registry::readers`). Returns that, `None` when it is not known.
pub fn scan_started() -> Option<Vec<super::registry::Reader>> {
    FAILED.with(|f| f.borrow_mut().clear());
    let readers = super::registry::readers();
    KNOWN.with(|k| k.set(readers.is_some()));
    readers
}

/// Whether this thread's scan knows what plugins show: when not, no plugin is run.
pub fn scan_knows() -> bool {
    KNOWN.with(|k| k.get())
}

/// A file's text through a plugin, for the search store.
#[derive(Debug, PartialEq, Eq)]
pub enum Text {
    /// Its text, or none (the plugin found none or failed).
    Read(Option<String>),
    /// The plugin failed `FAILURES` times this scan: the file stays unread, for a later scan.
    /// `first` the first file so left, when the store says why.
    Left { first: bool },
}

/// The text of the file at `path` for Find and Ask through the plugin `c` claims it with, in
/// the search helper's limits. Every call that fails or takes more than half its deadline
/// counts against the plugin, except a plugin's own refusal of a file (`Error::Plugin`) or a
/// file that cannot be read (`Error::Io`) when quick; at `FAILURES` in a scan it gets no more
/// files; a plugin that cannot be loaded gets none. The clock starts once the plugin is
/// compiled, so its first file is not slow for that.
pub fn text(path: &Path, c: &Claim) -> Text {
    let id = &c.manifest.id;
    let failures = || {
        FAILED.with(|f| {
            f.borrow()
                .iter()
                .find(|(i, _)| i == id)
                .map_or(0, |(_, n)| *n)
        })
    };
    if failures() >= FAILURES {
        return Text::Left { first: false };
    }
    let limits = helper_limits();
    let Ok(plugin) = loaded(c) else {
        // The plugin itself cannot run (it did not compile, its entry cannot be read): no file
        // of this scan goes through it, each is left for a later scan.
        FAILED.with(|f| {
            let mut f = f.borrow_mut();
            f.retain(|(i, _)| i != id);
            f.push((id.clone(), FAILURES));
        });
        return Text::Left { first: true };
    };
    let began = std::time::Instant::now();
    let got = install::open_shown(path)
        .map_err(Error::Io)
        .and_then(|shown| {
            let (more, _missing) = install::companions(path, c.read());
            plugin.preview(
                &c.read,
                std::iter::once(shown).chain(more).collect(),
                &limits,
            )
        });
    let slow = began.elapsed() > limits.deadline / 2;
    let counts = match &got {
        Ok(_) | Err(Error::Plugin(_) | Error::Io(_)) => slow,
        Err(_) => true,
    };
    if !counts {
        return Text::Read(got.ok().map(|p| p.text));
    }
    let n = FAILED.with(|f| {
        let mut f = f.borrow_mut();
        match f.iter_mut().find(|(i, _)| i == id) {
            Some((_, n)) => {
                *n += 1;
                *n
            }
            None => {
                f.push((id.clone(), 1));
                1
            }
        }
    });
    if n >= FAILURES {
        Text::Left {
            first: n == FAILURES,
        }
    } else {
        Text::Read(got.ok().map(|p| p.text))
    }
}

#[cfg(test)]
#[test]
fn a_failure_that_may_pass_is_tried_again_after_a_while_and_a_few_times_only() {
    let since = Instant::now();
    let entry = |e: Error, tries| {
        let slot = Slot::default();
        let _ = slot.set(Err(e));
        Entry {
            key: (String::new(), String::new(), 0, None),
            slot,
            since,
            tries,
        }
    };
    let again = || Error::Again("compiling took longer than 60 s".into());
    let tried = |mut e: Entry, ago: Duration| {
        e.renew(since + ago);
        e.slot.get().is_none()
    };
    assert!(tried(entry(again(), 1), RETRY));
    assert!(!tried(entry(again(), 1), RETRY / 2), "not yet");
    assert!(!tried(entry(again(), TRIES), RETRY), "tried enough");
    assert!(
        !tried(entry(Error::Load("not a component".into()), 1), RETRY),
        "a failure that stays"
    );
}
