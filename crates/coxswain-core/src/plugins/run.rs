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

/// What tells an installed plugin's build apart: its id, version, and its entry file's size
/// and time, so a plugin installed again under the same version is compiled again.
type Key = (String, String, u64, Option<std::time::SystemTime>);

/// The plugins compiled so far, or why one did not compile: a preview does not compile one
/// again, nor try again one that failed, until it is installed anew. Each plugin has a slot of
/// its own, filled without `LOADED` held: a compile in the child (up to its deadline) makes
/// only the previews of that plugin wait.
type Loaded = Result<Arc<Plugin>, Error>;
type Slot = Arc<OnceLock<Loaded>>;
static LOADED: Mutex<Vec<(Key, Slot)>> = Mutex::new(Vec::new());

/// The plugin `id` installed or removed: its compiled code goes.
pub fn forget(id: &str) {
    LOADED.lock().unwrap_or_else(|e| e.into_inner()).retain(|(k, _)| k.0 != id);
}

fn loaded(c: &Claim) -> Result<Arc<Plugin>, Error> {
    let m = &c.manifest;
    let meta = std::fs::symlink_metadata(c.dir.join(&m.entry)).map_err(|e| Error::Io(e.to_string()))?;
    let key: Key = (m.id.clone(), m.version.clone(), meta.len(), meta.modified().ok());
    let slot = {
        let mut all = LOADED.lock().unwrap_or_else(|e| e.into_inner());
        match all.iter().find(|(k, _)| *k == key) {
            Some((_, s)) => s.clone(),
            None => {
                let s = Slot::default();
                all.retain(|(k, _)| k.0 != key.0);
                all.push((key, s.clone()));
                s
            }
        }
    };
    // Loaded once per slot (from the code compiled at install, #1201, or compiled again when
    // that is gone): two previews of one plugin at once load it once. A failure (one that does
    // not compile, or an entry that could not be read) is kept too, until the plugin is
    // installed again or the app starts again.
    slot.get_or_init(|| install::entry(m, &c.dir).map_err(Error::Io).and_then(|wasm| Plugin::load_cached(&wasm, &Limits::default())).map(Arc::new)).clone()
}

/// The preview of the file at `path` by the plugin read `c` claims it with.
pub fn preview(path: &Path, c: &Claim) -> Result<Preview, Error> {
    let plugin = loaded(c)?;
    let shown = install::open_shown(path).map_err(Error::Io)?;
    let (more, _missing) = install::companions(path, c.read());
    plugin.preview(&c.read, std::iter::once(shown).chain(more).collect(), &Limits::default())
}

/// The preview as plain lines in a file of its own (`content::lines`), for the terminal app's
/// viewer, which pages through it.
pub fn text_copy(path: &Path, p: &Preview) -> std::io::Result<PathBuf> {
    let name = format!("{}.txt", path.file_name().unwrap_or_default().to_string_lossy());
    crate::archive::peek_write(path, &name, super::content::lines(p).as_bytes())
}

/// What a plugin may use for Find and Ask in the search helper: less than a preview, as it runs
/// on file after file in the background.
fn helper_limits() -> Limits {
    Limits { memory: 64 * 1024 * 1024, fuel: 1_000_000_000, deadline: std::time::Duration::from_secs(2), ..Limits::default() }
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
    let failures = || FAILED.with(|f| f.borrow().iter().find(|(i, _)| i == id).map_or(0, |(_, n)| *n));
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
    let got = install::open_shown(path).map_err(Error::Io).and_then(|shown| {
        let (more, _missing) = install::companions(path, c.read());
        plugin.preview(&c.read, std::iter::once(shown).chain(more).collect(), &limits)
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
        Text::Left { first: n == FAILURES }
    } else {
        Text::Read(got.ok().map(|p| p.text))
    }
}
