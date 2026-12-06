//! A file shown through the plugin that claims it (#1199), in both apps: the plugin compiled
//! once per installed version and kept, the file and its companions opened by Coxswain and
//! handed in, the call run on the caller's thread (each app calls it off its UI thread), and
//! the typed result as the apps draw it: plain lines for the terminal app, a picture as a
//! `data:` address for the desktop app's `<img>`.

use super::content::Preview;
use super::registry::Claim;
use super::{Error, Limits, Plugin, install};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// What tells an installed plugin's build apart: its id, version, and its entry file's size
/// and time, so a plugin installed again under the same version is compiled again.
type Key = (String, String, u64, Option<std::time::SystemTime>);

/// The plugins compiled so far, or why one did not compile: a preview does not compile one
/// again, nor try again one that failed, until it is installed anew.
type Loaded = Result<Arc<Plugin>, Error>;
static LOADED: Mutex<Vec<(Key, Loaded)>> = Mutex::new(Vec::new());

/// The plugin `id` installed or removed: its compiled code goes.
pub fn forget(id: &str) {
    LOADED.lock().unwrap_or_else(|e| e.into_inner()).retain(|(k, _)| k.0 != id);
}

fn loaded(c: &Claim) -> Result<Arc<Plugin>, Error> {
    let m = &c.manifest;
    let meta = std::fs::symlink_metadata(c.dir.join(&m.entry)).map_err(|e| Error::Io(e.to_string()))?;
    let key: Key = (m.id.clone(), m.version.clone(), meta.len(), meta.modified().ok());
    let mut all = LOADED.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, p)) = all.iter().find(|(k, _)| *k == key) {
        return p.clone();
    }
    // Compiled with the lock held: two previews of one plugin at once compile it once. A failure
    // (one that does not compile, or an entry that could not be read) is kept too, until the
    // plugin is installed again or the app starts again.
    let p = install::entry(m, &c.dir).map_err(Error::Io).and_then(|wasm| Plugin::load(&wasm, &Limits::default())).map(Arc::new);
    all.retain(|(k, _)| k.0 != key.0);
    all.push((key, p.clone()));
    p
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

/// Per plugin id, its failures (out of time, fuel or memory, a trap) in this scan.
static FAILED: Mutex<Vec<(String, u32)>> = Mutex::new(Vec::new());

/// A scan begins: every plugin gets files again.
pub fn scan_started() {
    FAILED.lock().unwrap_or_else(|e| e.into_inner()).clear();
}

/// A file's text through a plugin, for the search store.
#[derive(Debug, PartialEq, Eq)]
pub enum Text {
    /// Its text, or none (the plugin found none, said it cannot read it, broke the contract,
    /// or the file is larger than `max`).
    Read(Option<String>),
    /// The plugin failed `FAILURES` times this scan: the file stays unread, for a later scan.
    /// `first` the first file so left, when the store says why.
    Left { first: bool },
}

/// The text of the file at `path`, `size` bytes, for Find and Ask through the plugin `c` claims
/// it with, in the search helper's limits: none for a file over `max` (`text_max_size`).
pub fn text(path: &Path, c: &Claim, size: u64, max: u64) -> Text {
    let id = &c.manifest.id;
    let failures = |f: &Vec<(String, u32)>| f.iter().find(|(i, _)| i == id).map_or(0, |(_, n)| *n);
    if failures(&FAILED.lock().unwrap_or_else(|e| e.into_inner())) >= FAILURES {
        return Text::Left { first: false };
    }
    if size > max {
        return Text::Read(None);
    }
    let got = loaded(c).and_then(|plugin| {
        let shown = install::open_shown(path).map_err(Error::Io)?;
        let (more, _missing) = install::companions(path, c.read());
        plugin.preview(&c.read, std::iter::once(shown).chain(more).collect(), &helper_limits())
    });
    match got {
        Ok(p) => Text::Read(Some(p.text)),
        Err(Error::TimedOut | Error::OutOfFuel | Error::OutOfMemory | Error::Trap(_)) => {
            let mut f = FAILED.lock().unwrap_or_else(|e| e.into_inner());
            let n = match f.iter_mut().find(|(i, _)| i == id) {
                Some((_, n)) => {
                    *n += 1;
                    *n
                }
                None => {
                    f.push((id.clone(), 1));
                    1
                }
            };
            if n >= FAILURES { Text::Left { first: n == FAILURES } } else { Text::Read(None) }
        }
        Err(_) => Text::Read(None),
    }
}
