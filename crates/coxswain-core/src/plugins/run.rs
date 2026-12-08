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
