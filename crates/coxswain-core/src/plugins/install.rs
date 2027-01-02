//! Plugins installed by hand (#1195) into a per-user folder, and run on files without the UI
//! (`coxswain --plugin test`, #1196).
//!
//! A package is a folder holding `plugin.toml` and the entry file it names, or the same as one
//! `.zip` (#1223). It is a trust boundary: both files must be plain files (no links), within
//! their sizes, the manifest must pass its parser, the plugin must name this system, and a
//! WebAssembly entry must load in the host (so an import outside the contract is refused now,
//! not at first use). Only those two files are copied; nothing else in the folder is read. A
//! `.zip` is read whole into memory (at most `MAX_ZIP`) and every entry's name and kind checked
//! before anything in it is unpacked; then only those two are unpacked, each counted against its
//! cap while it is. Nothing leaves the machine.
//!
//! Installed plugins live in `<data>/coxswain/plugins/<id>/<version>/`. An install is written to
//! a folder of its own beside them and moved into place; one already there is replaced only when
//! asked. Remove deletes only that plugin's own folder. One at a time: each holds `.lock` there.

use super::manifest::{self, Kind, Manifest, Permission};
use super::{Limits, Plugin, Usage, registry};
use crate::config::PluginsConfig;
use crate::t;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const MANIFEST: &str = "plugin.toml";
/// A `.zip` package at most: the entry's cap (`Limits::default().wasm_bytes`, 64 MiB, stored
/// unpacked at worst) and room for the manifest and a few small files.
const MAX_ZIP: usize = 65 * 1024 * 1024;
/// Entries a `.zip` package may hold: its two files, a folder above them, a licence, a readme.
const MAX_ENTRIES: usize = 64;

/// Where installed plugins are kept.
// `crate::dirs` is the sanctioned way (tests get a home of their own); clippy sees the `dirs`
// crate's function it re-exports outside tests.
#[allow(clippy::disallowed_methods)]
pub fn folder() -> Option<PathBuf> {
    crate::dirs::data_dir().map(|d| d.join("coxswain").join("plugins"))
}

/// A package read and checked, ready to install or run.
pub struct Package {
    pub manifest: Manifest,
    toml: Vec<u8>,
    entry: Vec<u8>,
    /// The files of its `web/` folder, by their path inside it: only for a plugin that gives a
    /// web view.
    web: Vec<(String, Vec<u8>)>,
    /// `load` compiled and kept its code, and it is not installed: dropping it drops that code.
    compiled: AtomicBool,
}

/// Shown and not installed, whatever way it was let go (Cancel, Esc, another package shown,
/// Settings closed): its compiled code is not kept (#1336).
impl Drop for Package {
    fn drop(&mut self) {
        if *self.compiled.get_mut() {
            self.forget_compiled();
        }
    }
}

/// A `web/` folder holds at most this many files, this many bytes in all, this deep.
const WEB_FILES: usize = 48;
const WEB_BYTES: usize = 16 * 1024 * 1024;
const WEB_DEPTH: usize = 4;
const WEB: &str = "web";

/// The files of `dir`'s `web/` folder, for a manifest that names the web kind: plain files and
/// folders only (no link), each name as sound as a `.zip`'s must be, within `WEB_FILES`,
/// `WEB_BYTES` and `WEB_DEPTH`. None for a plugin without a web view: its `web/` is not read.
fn read_web(m: &Manifest, dir: &Path) -> Result<Vec<(String, Vec<u8>)>, String> {
    if !m.kinds.contains(&crate::preview::Kind::Web) {
        return Ok(Vec::new());
    }
    let root = dir.join(WEB);
    if !fs::symlink_metadata(&root).is_ok_and(|d| d.is_dir()) {
        return Err(t!("plugin.web_missing"));
    }
    let mut out = Vec::new();
    let mut bytes = 0usize;
    let mut todo = vec![(root, String::new(), 0usize)];
    while let Some((folder, inside, depth)) = todo.pop() {
        let mut entries: Vec<_> = fs::read_dir(&folder).map_err(io(&folder))?.collect::<Result<_, _>>().map_err(io(&folder))?;
        entries.sort_by_key(|e| e.file_name());
        for e in entries {
            let name = e.file_name().to_string_lossy().into_owned();
            let rel = if inside.is_empty() { name } else { format!("{inside}/{name}") };
            let path = e.path();
            let meta = fs::symlink_metadata(&path).map_err(io(&path))?;
            if !zip_name_ok(&rel.to_ascii_lowercase()) {
                return Err(t!("plugin.not_plain", "path" => plain(&path)));
            }
            if meta.is_dir() && depth + 1 < WEB_DEPTH {
                todo.push((path, rel, depth + 1));
            } else if meta.is_file() {
                if out.len() == WEB_FILES {
                    return Err(t!("plugin.web_too_many", "files" => WEB_FILES, "size" => crate::settings::human(WEB_BYTES as u64)));
                }
                let b = read_plain(&path, WEB_BYTES - bytes)?;
                bytes += b.len();
                out.push((rel, b));
            } else {
                return Err(t!("plugin.not_plain", "path" => plain(&path)));
            }
        }
    }
    Ok(out)
}

/// A path as a message shows it: a package's own file names may hold anything (#1512).
fn plain(path: &Path) -> String {
    super::content::plain_error(&path.display().to_string())
}

/// A plain file (no link, no folder) of at most `max` bytes.
pub(super) fn read_plain(path: &Path, max: usize) -> Result<Vec<u8>, String> {
    let shown = plain(path);
    let cannot = |e: std::io::Error| t!("plugin.cannot_read", "path" => shown, "error" => e);
    let meta = fs::symlink_metadata(path).map_err(cannot)?;
    if !meta.is_file() {
        return Err(t!("plugin.not_plain", "path" => shown));
    }
    let too_large =
        || t!("plugin.too_large", "path" => shown, "size" => crate::settings::human(max as u64));
    if meta.len() > max as u64 {
        return Err(too_large());
    }
    // Opened without following a link, and checked again on the handle: a file swapped for a
    // link or a pipe after the check above is refused, not read.
    let f = open_file(path, true).map_err(cannot)?;
    if !f.metadata().map_err(cannot)?.is_file() {
        return Err(t!("plugin.not_plain", "path" => shown));
    }
    // Grown past `max` since the check above: refused as too large.
    crate::fs::read_capped(f, max as u64).map_err(|e| match e.kind() {
        std::io::ErrorKind::InvalidData => too_large(),
        _ => cannot(e),
    })
}

/// Opens a file to read without blocking on a pipe or a device (its type is checked on the
/// handle after), and, with `no_link`, without following a link.
pub(crate) fn open_file(path: &Path, no_link: bool) -> std::io::Result<fs::File> {
    let mut o = fs::OpenOptions::new();
    o.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        let link = if no_link { libc::O_NOFOLLOW } else { 0 };
        o.custom_flags(libc::O_NONBLOCK | link);
    }
    // Windows: a link (a reparse point) is opened as itself, not followed, and refused below.
    #[cfg(windows)]
    if no_link {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        o.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    #[cfg(not(any(unix, windows)))]
    let _ = no_link;
    let f = o.open(path)?;
    if no_link && is_link(&f.metadata()?) {
        return Err(std::io::Error::other("a link"));
    }
    Ok(f)
}

/// Whether `m` is a link: on Windows any reparse point (a symbolic link, a junction, an app
/// execution alias or another kind), not only those Rust names links.
pub(crate) fn is_link(m: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        if std::os::windows::fs::MetadataExt::file_attributes(m) & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return true;
        }
    }
    m.file_type().is_symlink()
}

/// Why a plugin does not run here, or none (#863 decision 16).
pub fn not_here(m: &Manifest) -> Option<String> {
    if m.runs_here() {
        // No separate program runs on a system without a sandbox for them, trusted or not.
        return (m.kind == Kind::Program && !super::sandbox::HAS).then(|| t!("plugins.untrusted", "name" => m.name));
    }
    let systems = m
        .systems
        .as_ref()
        .map_or_else(|| t!("plugin.every_system"), |s| s.join(", "));
    let made_for = if m.kind == Kind::Program {
        format!("{systems} ({})", m.arch.join(", "))
    } else {
        systems
    };
    let here = if m.kind == Kind::Program {
        format!("{} ({})", std::env::consts::OS, std::env::consts::ARCH)
    } else {
        std::env::consts::OS.to_string()
    };
    Some(t!("plugin.not_here", "systems" => made_for, "system" => here))
}

/// The package folder `path` names: itself, or the folder of its `plugin.toml`.
fn package_dir(path: &Path) -> &Path {
    if path.file_name().is_some_and(|n| n == MANIFEST) {
        // A bare `plugin.toml` has the empty path as its parent.
        path.parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."))
    } else {
        path
    }
}

impl Package {
    /// The package in `path`: a folder, its `plugin.toml`, or a `.zip` holding them.
    pub fn read(path: &Path) -> Result<Package, String> {
        if path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("zip"))
        {
            return read_zip(path);
        }
        let dir = package_dir(path);
        if !dir.is_dir() || fs::symlink_metadata(dir.join(MANIFEST)).is_err() {
            return Err(t!("plugin.not_package", "path" => plain(path)));
        }
        let toml = read_plain(&dir.join(MANIFEST), manifest::MAX_BYTES)?;
        let manifest = parsed(&toml)?;
        let entry = entry(&manifest, dir)?;
        let web = read_web(&manifest, dir)?;
        Ok(Package {
            manifest,
            toml,
            entry,
            web,
            compiled: AtomicBool::new(false),
        })
    }

    /// The folder the package read from `path` sits in (its `web/` beside its manifest); for a
    /// `.zip`, the `.zip` itself, whose `web/` is unpacked only when it is installed.
    pub fn folder(&self, path: &Path) -> PathBuf {
        package_dir(path).to_path_buf()
    }

    /// Checks what installing and running need: this system, and the entry loading in the host
    /// (a program's is not run until a preview, or a test, asks for it).
    pub fn load(&self) -> Result<Loaded, String> {
        if let Some(why) = not_here(&self.manifest) {
            return Err(why);
        }
        if self.manifest.kind == Kind::Program {
            // A `.bat` or `.cmd` would run through cmd.exe, with its quoting (#1203).
            if !super::registry::runnable(&self.manifest.entry, cfg!(windows)) {
                return Err(t!("plugin.program_exe", "entry" => shown_entry(&self.manifest.entry)));
            }
            return Ok(Loaded::Program);
        }
        // Compiled now, once, and kept (#1201): first use waits for nothing.
        let plugin = Plugin::load_cached(&self.entry, &Limits::default()).map_err(|e| e.to_string())?;
        self.compiled.store(true, Ordering::Relaxed);
        Ok(Loaded::Wasm(plugin))
    }

    /// What is shown before the yes, `cfg` the choices in use.
    pub fn asked(&self, cfg: &PluginsConfig) -> Asked {
        match folder() {
            Some(root) => self.asked_in(&root, cfg),
            None => asked(&self.manifest, None, cfg, &registry::installed()),
        }
    }

    /// `asked` with the plugins in `root`. A copy an install stopped halfway left aside is put
    /// back first, or the question would be *Install?* and the answer that it is installed.
    fn asked_in(&self, root: &Path, cfg: &PluginsConfig) -> Asked {
        if fs::symlink_metadata(aside(root, &self.manifest.id)).is_ok()
            && let Ok(_alone) = alone(root, LOCK_WAIT)
        {
            // What cannot be put back, the install says.
            let _ = mend(root, &self.manifest.id);
        }
        asked(&self.manifest, installed_in(root, &self.manifest.id), cfg, &registry::installed())
    }

    /// Deletes the code compiled for this package when no installed plugin has the same entry:
    /// after an install declined, or a test of a package that is not installed. Dropping the
    /// package does it too; the command line, which exits without dropping, calls it.
    pub fn forget_compiled(&self) {
        forget_unless_installed(&self.entry);
    }

    /// Installs it, replacing an installed one of the same id only when `replace`. Call `load`
    /// first. The code compiled for it is kept only when it is installed; a replaced version's
    /// goes. What the user chose for the plugin of this id (`config`, config.toml) is dropped
    /// first when this is not what they chose it for (`registry::same`): a config.toml that
    /// cannot be changed stops the install.
    pub fn install(&self, replace: bool, config: Option<&Path>) -> Result<PathBuf, String> {
        let root = folder().ok_or_else(|| t!("plugin.no_folder"))?;
        let old = installed_in(&root, &self.manifest.id)
            .and_then(Result::ok)
            .and_then(|(m, dir)| entry(&m, &dir).ok());
        let done = install_in(&root, self, replace, |old| {
            // Trust is for the copy trusted: a program installed again is trusted again by hand.
            if let Some(config) = config {
                registry::untrust(config, &self.manifest.id)?;
            }
            if old.is_some_and(|o| registry::same(o, &self.manifest)) {
                return Ok(());
            }
            if let Some(config) = config {
                let (cfg, dropped) = registry::drop_choices(config, &self.manifest.id, false)?;
                if dropped {
                    registry::set(&cfg.plugins);
                }
            }
            Ok(())
        });
        match &done {
            Err(_) => self.forget_compiled(),
            Ok(_) => {
                self.compiled.store(false, Ordering::Relaxed);
                if let Some(old) = old.filter(|o| *o != self.entry) {
                    forget_unless_installed(&old);
                }
            }
        }
        registry::changed();
        super::run::forget(&self.manifest.id);
        // (Choices dropped and the install failed after: they stay dropped, in memory as in
        // config.toml; the old version is there without them.)
        done
    }
}

/// A package that passed `Package::load`: a WebAssembly plugin compiled, or a program, which
/// runs from its folder.
pub enum Loaded {
    Wasm(Plugin),
    Program,
}

/// What installing a package would do, shown before the yes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asked {
    /// The version installed now, `?` when its folder cannot be read.
    pub old: Option<String>,
    /// The manifest (`shown`), each field with what the installed version says when that differs.
    pub fields: Vec<(&'static str, String, String, Option<String>)>,
    /// What the user should know first, a sentence each.
    pub warnings: Vec<String>,
}

fn asked(new: &Manifest, installed: Option<Result<(Manifest, PathBuf), String>>, cfg: &PluginsConfig, others: &[(Manifest, PathBuf)]) -> Asked {
    let old = installed.as_ref().map(|r| r.as_ref().ok().map(|(m, _)| m));
    let was = old.flatten().map(shown).unwrap_or_default();
    let fields = shown(new)
        .into_iter()
        .map(|(id, label, value)| {
            let was = was.iter().find(|w| w.0 == id).map(|w| w.2.clone()).filter(|w| *w != value);
            (id, label, value, was)
        })
        .collect();
    let mut warnings = Vec::new();
    if new.kind == Kind::Program {
        warnings.push(if !super::sandbox::HAS { t!("plugins.untrusted", "name" => new.name) } else if super::registry::sandbox_ready() { t!("plugin.program_sandboxed") } else { t!("plugin.program_trust") });
    }
    if [&new.id, &new.name, &new.publisher].into_iter().chain(new.reads.iter().map(|r| &r.name)).any(|s| names_coxswain(s)) {
        warnings.push(t!("plugin.not_coxswain"));
    }
    let mut stay = cfg.clone();
    if !old.flatten().is_some_and(|o| registry::same(o, new)) && registry::chose(cfg, &new.id) {
        warnings.push(t!("plugin.choices_go"));
        stay.types.retain(|_, p| !p.starts_with(&format!("{}/", new.id)));
        stay.text.retain(|p| !p.starts_with(&format!("{}/", new.id)));
    }
    let mut takes = registry::takes_in(others, new, &stay);
    takes.sort_by(|a, b| a.1.cmp(&b.1));
    for of in takes.chunk_by(|a, b| a.1 == b.1) {
        let types: Vec<&str> = of.iter().map(|t| t.0.as_str()).collect();
        warnings.push(t!("plugin.takes", "types" => types.join(", "), "plugin" => shown_entry(&of[0].1)));
    }
    Asked { old: old.map(|o| o.map_or_else(|| "?".into(), |m| m.version.clone())), fields, warnings }
}

/// Whether a text reads as Coxswain's own name, whatever its case, spaces and marks, or letters
/// of other scripts that look the same.
fn names_coxswain(s: &str) -> bool {
    use unicode_normalization::UnicodeNormalization;
    let read: String = s
        .nfkd()
        .flat_map(char::to_lowercase)
        .filter_map(|c| match c {
            '0' | 'о' | 'ο' | 'օ' => Some('o'),
            'с' | 'ϲ' => Some('c'),
            'х' | 'χ' => Some('x'),
            '5' | 'ѕ' => Some('s'),
            'ԝ' | 'ա' => Some('w'),
            'а' | 'α' => Some('a'),
            '1' | 'l' | '|' | '!' | 'і' | 'ι' | 'ı' => Some('i'),
            'ո' => Some('n'),
            c => c.is_alphanumeric().then_some(c),
        })
        .collect();
    read.contains("coxswain")
}

/// Deletes the code compiled for the entry `wasm` when no installed plugin has it.
fn forget_unless_installed(wasm: &[u8]) {
    let installed = list().into_iter().flatten().any(|(m, dir)| entry(&m, &dir).is_ok_and(|e| e == wasm));
    if !installed {
        #[cfg(wasmtime)]
        super::cache::forget(wasm);
    }
}

/// The manifest in `toml`.
fn parsed(toml: &[u8]) -> Result<Manifest, String> {
    manifest::parse(toml).map_err(|r| r.to_string())
}

/// A name inside a package `.zip` that could be a path in any folder on any system: printable
/// ASCII only (so a case-blind comparison is exact), what the archives code calls sound, and no
/// `\`, `:`, `<>"|?*`, part ending in `.` or a space, or device name on any system, so a
/// package made on one system is judged the same on every other.
fn zip_name_ok(name: &str) -> bool {
    name.bytes().all(|b| (b' '..=b'~').contains(&b))
        && crate::archive::sound(name)
        && !name.contains(['\\', ':', '<', '>', '"', '|', '?', '*'])
        && !name
            .split('/')
            .any(|p| p.ends_with(['.', ' ']) || crate::archive::device(p))
}

/// A name from inside a package as a message shows it: plain, and set apart (Unicode isolation).
fn shown_entry(name: &str) -> String {
    format!("\u{2068}{}\u{2069}", super::content::plain_error(name))
}

/// The package in the `.zip` at `path`. The zip must be laid out plainly (`zip_dir::plain_layout`:
/// nothing before it or after its end record, no zip64), and its central directory is walked an
/// entry at a time (`zip_dir`): a zip that reader is unsure of (a name that is no UTF-8, a Unicode
/// path field, more directory than its count says) is refused, never handed to the `zip` crate,
/// which keeps one of two entries of the same name. Every entry is checked before one is
/// unpacked: at most `MAX_ENTRIES` (folders too), each a plain file or folder by its type bits
/// whatever system wrote it (no link, device or pipe), not locked, with a sound ASCII name given
/// once (case-blind, as a case-blind disk would hold it), no file the folder of another.
/// `plugin.toml` is at the top or in one folder there, and its entry beside it. Only those two
/// are unpacked, each after its local header is found to agree with the directory, and with its
/// cap counted while it is (a size the archive states falsely gains nothing).
fn read_zip(path: &Path) -> Result<Package, String> {
    use crate::zip_dir::{self, Central};
    use std::collections::HashSet;
    let shown = plain(path);
    let refused = |why: String| t!("plugin.zip_refused", "path" => shown, "why" => why);
    let unreadable = |e: std::io::Error| {
        refused(if zip_dir::is_unsure(&e) {
            t!("plugin.zip_unusual")
        } else {
            t!("plugin.zip_unreadable", "error" => e)
        })
    };
    let mut file = std::io::Cursor::new(read_plain(path, MAX_ZIP)?);
    let Some(directory) = zip_dir::plain_layout(&mut file).map_err(unreadable)? else {
        return Err(refused(t!("plugin.zip_unusual")));
    };
    let mut files: Vec<(String, usize)> = Vec::new();
    let mut all: Vec<(String, Central)> = Vec::new();
    let mut seen = HashSet::new();
    let mut wrong = None;
    zip_dir::entries(&mut file, &mut |c| {
        let name = c
            .name
            .strip_suffix('/')
            .unwrap_or(&c.name)
            .to_ascii_lowercase();
        let n = shown_entry(&c.name);
        let kind = c.unix_type();
        wrong = if all.len() == MAX_ENTRIES {
            Some(t!("plugin.zip_entries", "max" => MAX_ENTRIES))
        } else if !zip_name_ok(&name) {
            Some(t!("plugin.zip_name", "name" => n))
        } else if c.encrypted() {
            Some(t!("plugin.zip_locked", "name" => n))
        } else if c.link() || kind.is_some_and(|m| !matches!(m, 0 | 0o100000 | 0o040000)) {
            Some(t!("plugin.zip_not_plain", "name" => n))
        } else if kind.is_some_and(|m| m != 0 && (m == 0o040000) != c.dir()) {
            Some(t!("plugin.zip_folder_file", "name" => n))
        } else if !seen.insert(name.clone()) {
            Some(t!("plugin.zip_twice", "name" => n))
        } else {
            None
        };
        if !c.dir() {
            files.push((c.name.clone(), all.len()));
        }
        all.push((name, c));
        wrong.is_none()
    })
    .map_err(unreadable)?;
    if let Some(why) = wrong {
        return Err(refused(why));
    }
    // The local records, in their order, fill the file from its start to the directory with no
    // gap and no overlap, each agreeing with the directory: no bytes another tool could read as
    // other entries.
    let mut records = Vec::with_capacity(all.len());
    let mut data_at = Vec::with_capacity(all.len());
    for (_, c) in &all {
        if c.stored_later() {
            return Err(refused(
                t!("plugin.zip_stored_later", "name" => shown_entry(&c.name)),
            ));
        }
        match c.local_record(&mut file).map_err(unreadable)? {
            Some((data, end)) => {
                records.push((c.at, end));
                data_at.push(data);
            }
            None => {
                return Err(refused(
                    t!("plugin.zip_headers", "name" => shown_entry(&c.name)),
                ));
            }
        }
    }
    records.sort_unstable();
    let mut at = 0;
    for (start, end) in records {
        if start != at {
            return Err(refused(t!("plugin.zip_unusual")));
        }
        at = end;
    }
    if at != directory {
        return Err(refused(t!("plugin.zip_unusual")));
    }
    // A file that is also the folder of another entry: one of them cannot be unpacked.
    for (name, _) in &all {
        let mut at = 0;
        while let Some(i) = name[at..].find('/') {
            let parent = &name[..at + i];
            if files.iter().any(|(f, _)| f.eq_ignore_ascii_case(parent)) {
                return Err(refused(
                    t!("plugin.zip_twice", "name" => shown_entry(parent)),
                ));
            }
            at += i + 1;
        }
    }
    let mut tomls = files.iter().filter(|(n, _)| {
        n == MANIFEST
            || n.strip_suffix(MANIFEST)
                .is_some_and(|d| d.ends_with('/') && d.matches('/').count() == 1)
    });
    let (toml_name, toml_at) = match (tomls.next(), tomls.next()) {
        (Some(t), None) => t,
        (None, _) => return Err(refused(t!("plugin.zip_no_manifest"))),
        (Some(_), Some(_)) => return Err(refused(t!("plugin.zip_manifests"))),
    };
    let folder = &toml_name[..toml_name.len() - MANIFEST.len()];
    // Unpacked here from the bytes in memory, not by the zip crate: stored bytes are exactly
    // their size; a deflate stream must end at exactly its packed bytes, giving exactly its size
    // and its CRC, so nothing is read past the record the checks above saw.
    let bytes = file.into_inner();
    let unpack = |i: usize, max: usize| -> Result<Vec<u8>, String> {
        let c = &all[i].1;
        let inner = format!("{shown}: {}", shown_entry(&c.name));
        let too_large = || t!("plugin.too_large", "path" => inner, "size" => crate::settings::human(max as u64));
        if c.size > max as u64 {
            return Err(too_large());
        }
        let start = data_at[i] as usize;
        let packed = &bytes[start..start + c.packed as usize];
        let (method, crc) = c.method_and_crc();
        let mut out = Vec::new();
        let whole = match method {
            0 => {
                out.extend_from_slice(packed);
                true
            }
            8 => {
                let mut d = flate2::read::DeflateDecoder::new(packed);
                (&mut d)
                    .take(max as u64 + 1)
                    .read_to_end(&mut out)
                    .map_err(|e| refused(t!("plugin.zip_unreadable", "error" => e)))?;
                if out.len() > max {
                    return Err(too_large());
                }
                d.total_in() == c.packed
            }
            m => {
                let e = format!("compression method not supported: {m}");
                return Err(refused(t!("plugin.zip_unreadable", "error" => e)));
            }
        };
        let mut sum = flate2::Crc::new();
        sum.update(&out);
        if !whole || out.len() as u64 != c.size || sum.sum() != crc {
            return Err(refused(
                t!("plugin.zip_headers", "name" => shown_entry(&c.name)),
            ));
        }
        Ok(out)
    };
    let toml = unpack(*toml_at, manifest::MAX_BYTES)?;
    let manifest = parsed(&toml)?;
    let entry_name = format!("{folder}{}", manifest.entry);
    let Some((_, entry_at)) = files.iter().find(|(n, _)| *n == entry_name) else {
        return Err(refused(t!("plugin.zip_no_entry", "name" => manifest.entry)));
    };
    let entry = unpack(*entry_at, Limits::default().wasm_bytes)?;
    // The web view's files, unpacked by the same checks, within the same caps as from a folder.
    let mut web = Vec::new();
    if manifest.kinds.contains(&crate::preview::Kind::Web) {
        let inside = format!("{folder}{WEB}/");
        let mut bytes = 0usize;
        for (name, at) in files.iter().filter(|(n, _)| n.starts_with(&inside)) {
            let rel = &name[inside.len()..];
            if web.len() == WEB_FILES || rel.matches('/').count() >= WEB_DEPTH {
                return Err(t!("plugin.web_too_many", "files" => WEB_FILES, "size" => crate::settings::human(WEB_BYTES as u64)));
            }
            let b = unpack(*at, WEB_BYTES - bytes)?;
            bytes += b.len();
            web.push((rel.to_string(), b));
        }
        if web.is_empty() {
            return Err(t!("plugin.web_missing"));
        }
    }
    Ok(Package {
        manifest,
        toml,
        entry,
        web,
        compiled: AtomicBool::new(false),
    })
}

/// One line of a manifest as shown: a stable id (`kind`, `reads` …, what the apps key and order
/// by), its label in the user's language, its value.
pub type Field = (&'static str, String, String);

/// The manifest as the install shows it, one `(id, label, value)` a line. The publisher is what
/// the package says, never verified; texts are shown as the parser let them through (no
/// control, direction or invisible characters).
pub fn shown(m: &Manifest) -> Vec<Field> {
    let none = || t!("plugin.none");
    vec![
        ("name", t!("plugin.field_name"), m.name.clone()),
        ("id", t!("plugin.field_id"), m.id.clone()),
        ("publisher", t!("plugin.field_publisher"), m.publisher.clone()),
        ("version", t!("plugin.field_version"), m.version.clone()),
        (
            "kind",
            t!("plugin.field_kind"),
            match m.kind {
                Kind::Program if super::registry::sandbox_ready() => t!("plugin.kind_program_sandboxed"),
                Kind::Program if super::sandbox::HAS => t!("plugin.kind_program"),
                Kind::Program => t!("plugins.program_short"),
                _ => t!("plugin.kind_wasm"),
            },
        ),
        (
            "views",
            t!("plugin.field_views"),
            if m.desktop_only() {
                crate::preview::Label::DesktopOnly.text()
            } else if m.kinds.contains(&crate::preview::Kind::Web) {
                t!("plugin.views_both")
            } else {
                t!("plugin.views_blocks")
            },
        ),
        (
            "edits",
            t!("plugin.field_edits"),
            if m.edits { crate::preview::Label::MayPropose.text() } else { t!("plugin.edits_none") },
        ),
        (
            "systems",
            t!("plugin.field_systems"),
            m.systems
                .as_ref()
                .map_or_else(|| t!("plugin.every_system"), |s| s.join(", ")),
        ),
        (
            "permissions",
            t!("plugin.field_permissions"),
            if m.permissions.is_empty() {
                none()
            } else {
                m.permissions
                    .iter()
                    .map(|p| match p {
                        Permission::Cache => t!("plugin.permission_cache"),
                    })
                    .collect::<Vec<_>>()
                    .join(", ")
            },
        ),
        (
            "reads",
            t!("plugin.field_reads"),
            m.reads
                .iter()
                .map(|r| {
                    if r.extensions.is_empty() {
                        r.name.clone()
                    } else {
                        format!("{} (.{})", r.name, r.extensions.join(", ."))
                    }
                })
                .collect::<Vec<_>>()
                .join("; "),
        ),
        ("companions", t!("plugin.field_companions"), {
            let c: Vec<String> = m
                .reads
                .iter()
                .flat_map(|r| r.companions.iter().map(|e| format!("*.{e}")))
                .collect();
            if c.is_empty() { none() } else { c.join(", ") }
        }),
    ]
}

fn io(path: &Path) -> impl Fn(std::io::Error) -> String + '_ {
    move |e| t!("plugin.cannot_write", "path" => plain(path), "error" => e)
}

/// A folder of ours (not a link): removed; anything else there is left alone.
fn remove_own(dir: &Path) -> Result<(), String> {
    match fs::symlink_metadata(dir) {
        Ok(m) if m.is_dir() => {
            forget_programs(dir)?;
            fs::remove_dir_all(dir).map_err(io(dir))
        }
        Ok(_) => Err(t!("plugin.not_folder", "path" => plain(dir))),
        Err(_) => Ok(()),
    }
}

/// On Windows the AppContainers of the programs in `dir` and in its version folders, with their
/// copies in the AppContainers' own folders, removed first, their sessions in this Coxswain
/// stopped; or what is left, named. Elsewhere nothing.
fn forget_programs(dir: &Path) -> Result<(), String> {
    #[cfg(windows)]
    for d in std::iter::once(dir.to_path_buf()).chain(fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path())) {
        super::sandbox::windows::forget(&d).map_err(|(left, e)| io(&left)(e))?;
    }
    #[cfg(not(windows))]
    let _ = dir;
    Ok(())
}

/// The lock both apps take around an install and a remove. Its name is no plugin's id.
const LOCK: &str = ".lock";
/// How long one waits for another, which takes a moment.
const LOCK_WAIT: Duration = Duration::from_secs(5);

/// The plugins folder for this install or remove alone (#1337): held until dropped. None on a
/// system or a file system that cannot lock. Asked for again and again, never blocked on, so a
/// network share whose locks hang holds nothing up for longer than `wait`.
fn alone(root: &Path, wait: Duration) -> Result<Option<crate::fs::Held>, String> {
    let Ok(f) = fs::OpenOptions::new().create(true).truncate(false).write(true).open(root.join(LOCK)) else {
        return Ok(None);
    };
    let started = Instant::now();
    loop {
        match f.try_lock() {
            // Let go by an unlock, not only by closing (`fs::Held`).
            Ok(()) => return Ok(Some(crate::fs::Held(f))),
            Err(fs::TryLockError::WouldBlock) if started.elapsed() < wait => std::thread::sleep(Duration::from_millis(20)),
            Err(fs::TryLockError::WouldBlock) => return Err(t!("plugin.busy")),
            Err(_) => return Ok(None),
        }
    }
}

/// Installs `p` in `root`. `before` is called with the installed version's manifest (none when
/// there is none, or it cannot be read) once the new one is whole on the disk and before it is
/// moved into place; its error stops the install.
fn install_in(root: &Path, p: &Package, replace: bool, before: impl FnOnce(Option<&Manifest>) -> Result<(), String>) -> Result<PathBuf, String> {
    fs::create_dir_all(root).map_err(io(root))?;
    let _alone = alone(root, LOCK_WAIT)?;
    place(root, p, replace, before)
}

/// Where a replace keeps the old copy until the new one is in place. No plugin's id starts with
/// '.', so it never meets an installed one.
fn aside(root: &Path, id: &str) -> PathBuf {
    root.join(format!(".old-{id}"))
}

/// `from`, a plugin's folder, renamed to `to`: one just written may still be read by a virus scanner.
fn renamed(from: &Path, to: &Path) -> std::io::Result<()> {
    crate::fs::while_held(crate::fs::LONG, || fs::rename(from, to))
}

/// A replace stopped halfway: the old copy whose place is empty is put back. Under the lock.
fn mend(root: &Path, id: &str) -> Result<(), String> {
    let (old, dest) = (aside(root, id), root.join(id));
    if fs::symlink_metadata(&dest).is_err() && fs::symlink_metadata(&old).is_ok_and(|m| m.is_dir()) {
        renamed(&old, &dest).map_err(io(&dest))?;
    }
    Ok(())
}

/// `install_in`, the folder its own.
fn place(root: &Path, p: &Package, replace: bool, before: impl FnOnce(Option<&Manifest>) -> Result<(), String>) -> Result<PathBuf, String> {
    let m = &p.manifest;
    mend(root, &m.id)?;
    let dest = root.join(&m.id);
    let installed = fs::symlink_metadata(&dest).ok();
    if installed.as_ref().is_some_and(|d| !d.is_dir()) {
        return Err(t!("plugin.not_folder", "path" => plain(&dest)));
    }
    if installed.is_some() && !replace {
        let version = installed_in(root, &m.id)
            .and_then(Result::ok)
            .map(|(m, _)| m.version)
            .unwrap_or_default();
        return Err(t!("plugin.installed_already", "id" => m.id, "version" => version));
    }
    // Fixed names, so a run stopped halfway is mended by the next (`mend`).
    let new = root.join(format!(".new-{}", m.id));
    let old = aside(root, &m.id);
    remove_own(&old)?;
    remove_own(&new)?;
    let write = || -> Result<(), String> {
        let v = new.join(&m.version);
        fs::create_dir_all(&v).map_err(io(&v))?;
        let web = p.web.iter().map(|(n, b)| (format!("{WEB}/{n}"), b));
        for (name, bytes) in [(MANIFEST.to_string(), &p.toml), (m.entry.clone(), &p.entry)].into_iter().chain(web) {
            let f = name.split('/').fold(v.clone(), |p, s| p.join(s));
            if let Some(d) = f.parent() {
                fs::create_dir_all(d).map_err(io(d))?;
            }
            // On the disk before the old copy is deleted. A program's entry runs: the user's to
            // read and run, nobody else's.
            let mut o = fs::OpenOptions::new();
            o.write(true).create_new(true);
            #[cfg(unix)]
            if m.kind == Kind::Program && name == m.entry {
                std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o700);
            }
            o.open(&f)
                .and_then(|mut file| {
                    std::io::Write::write_all(&mut file, bytes)?;
                    file.sync_all()
                })
                .map_err(io(&f))?;
        }
        Ok(())
    };
    let was = installed_in(root, &m.id).and_then(Result::ok).map(|(m, _)| m);
    if let Err(e) = write().and_then(|()| before(was.as_ref())) {
        let _ = remove_own(&new);
        return Err(e);
    }
    if installed.is_some() {
        // The AppContainers are named by their folders' paths: those of `dest`'s version folders
        // go now, as they would not be found once moved aside.
        if let Err(e) = forget_programs(&dest) {
            let _ = remove_own(&new);
            return Err(e);
        }
        if let Err(e) = renamed(&dest, &old) {
            let _ = remove_own(&new);
            return Err(io(&dest)(e));
        }
        if let Err(e) = renamed(&new, &dest) {
            let _ = remove_own(&new);
            return Err(match renamed(&old, &dest) {
                Ok(()) => io(&dest)(e),
                // The old copy is kept where the next install puts it back.
                Err(_) => io(&old)(e),
            });
        }
        let _ = remove_own(&old);
    } else if let Err(e) = renamed(&new, &dest) {
        let _ = remove_own(&new);
        return Err(io(&dest)(e));
    }
    Ok(dest.join(&m.version))
}

/// The installed plugin `id`: its manifest and folder, or why it cannot be read; none when it
/// is not installed.
pub fn installed(id: &str) -> Option<Result<(Manifest, PathBuf), String>> {
    installed_in(&folder()?, id)
}

fn installed_in(root: &Path, id: &str) -> Option<Result<(Manifest, PathBuf), String>> {
    if !manifest::is_id(id) {
        return None;
    }
    let dir = root.join(id);
    if !fs::symlink_metadata(&dir).ok()?.is_dir() {
        return Some(Err(t!("plugin.not_folder", "path" => plain(&dir))));
    }
    let not_ours = || t!("plugin.not_folder", "path" => plain(&dir));
    let Some(version) = fs::read_dir(&dir).ok().and_then(|d| {
        d.flatten()
            .find(|e| e.file_type().is_ok_and(|t| t.is_dir()))
    }) else {
        return Some(Err(not_ours()));
    };
    let v = version.path();
    let m = read_plain(&v.join(MANIFEST), manifest::MAX_BYTES)
        .and_then(|b| manifest::parse(&b).map_err(|r| r.to_string()));
    // A folder copied by hand must still be what its names say, or remove could not find it.
    Some(m.and_then(|m| {
        if m.id == id && version.file_name() == m.version.as_str() {
            Ok((m, v))
        } else {
            Err(not_ours())
        }
    }))
}

/// Every installed plugin, by id, or why one cannot be read.
pub fn list() -> Vec<Result<(Manifest, PathBuf), String>> {
    folder().map(|r| list_in(&r)).unwrap_or_default()
}

fn list_in(root: &Path) -> Vec<Result<(Manifest, PathBuf), String>> {
    let mut ids: Vec<String> = fs::read_dir(root)
        .into_iter()
        .flatten()
        .flatten()
        // A file of no plugin's name (`desktop.ini`, `Thumbs.db`) is no plugin, nor a broken one.
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()) || e.file_name().to_str().is_some_and(manifest::is_id))
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| !n.starts_with('.'))
        .collect();
    ids.sort();
    ids.iter()
        .filter_map(|id| {
            installed_in(root, id).or_else(|| {
                Some(Err(
                    t!("plugin.not_folder", "path" => plain(&root.join(id))),
                ))
            })
        })
        .collect()
}

/// Removes the installed plugin `id`: its own folder, nothing else.
pub fn remove(id: &str) -> Result<(), String> {
    // Its compiled code goes with it (#1201).
    let entry = installed(id)
        .and_then(Result::ok)
        .and_then(|(m, dir)| entry(&m, &dir).ok());
    let done = remove_in(&folder().ok_or_else(|| t!("plugin.no_folder"))?, id);
    if let (Ok(()), Some(wasm)) = (&done, entry) {
        forget_unless_installed(&wasm);
    }
    super::registry::changed();
    super::run::forget(id);
    done
}

/// What the user typed as a package's path, as a path: `~` the home folder, a relative path
/// from `base` (the active pane's folder), surrounding spaces and quotes taken off.
// `crate::dirs` is the sanctioned way (tests get a home of their own), as in `folder`.
#[allow(clippy::disallowed_methods)]
pub fn resolve(typed: &str, base: &Path) -> PathBuf {
    let t = typed.trim().trim_matches(|c| c == '"' || c == '\'');
    let p = match (t.strip_prefix('~'), crate::dirs::home_dir()) {
        (Some(""), Some(h)) => h,
        (Some(rest), Some(h)) if rest.starts_with(['/', std::path::MAIN_SEPARATOR]) => h.join(&rest[1..]),
        _ => PathBuf::from(t),
    };
    if p.is_absolute() { p } else { base.join(p) }
}

fn remove_in(root: &Path, id: &str) -> Result<(), String> {
    let dir = root.join(id);
    if !manifest::is_id(id) || fs::symlink_metadata(&dir).is_err() {
        return Err(t!("plugin.not_installed", "id" => id));
    }
    let _alone = alone(root, LOCK_WAIT)?;
    // First what an install could not clean up: an old copy left aside would be put back as this
    // plugin by its next install. One that cannot go leaves the plugin there, to try again.
    remove_own(&aside(root, id))?;
    remove_own(&root.join(format!(".new-{id}")))?;
    remove_own(&dir)
}

/// One file run through a plugin by `coxswain --plugin test`.
pub struct Tried {
    /// The read it matched (its id), none when no read takes it.
    pub read: Option<String>,
    /// Companions the read names that are not there; the plugin gets the ones before the first.
    pub missing: Vec<String>,
    /// What it showed, a few plain lines an app.
    pub shown: Vec<String>,
    /// Every call that failed, and why: none when the contract is kept.
    pub failed: Vec<String>,
    /// The most one call used.
    pub usage: Usage,
}

/// The companions `read` names for `file`, opened in its order up to the first that is not
/// there (that one and those after it are named in the second list). Opened without following
/// a link: a companion is a file of its own beside the one shown, never one elsewhere. One that
/// `left_out` names, or larger than `max` bytes, is missing too: for Find and Ask, a companion
/// obeys `text_exclude` and `text_max_size` as the file does (#1300).
pub fn companions(file: &Path, read: &manifest::Read, max: u64, left_out: impl Fn(&Path) -> bool) -> (Vec<PathBuf>, Vec<String>) {
    let (mut files, mut missing) = (Vec::new(), Vec::new());
    for ext in &read.companions {
        let c = file.with_extension(ext);
        // Only in the cloud: missing, as it is never downloaded for a plugin. Left out: never
        // opened.
        let away = left_out(&c) || crate::cloud::unasked(&c) || crate::cloud::keep_out(&c);
        // Asked before it is opened: opening may be what downloads it. The session opens it
        // again the same way (`wasm::State::file`), a plain file and no link.
        match (!away).then(|| open_file(&c, true).ok()).flatten() {
            // Its size as opened, not as named: the file handed in is the one measured.
            Some(f) if missing.is_empty() && f.metadata().is_ok_and(|m| m.is_file() && m.len() <= max) => files.push(c),
            _ => missing.push(c.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()),
        }
    }
    (files, missing)
}

/// The file shown, opened as the preview hands it in: without waiting on a pipe or a device, a
/// plain file only.
pub fn open_shown(file: &Path) -> Result<fs::File, String> {
    let f = open_file(file, false).map_err(|e| format!("{}: {e}", plain(file)))?;
    if !f.metadata().is_ok_and(|m| m.is_file()) {
        return Err(t!("plugin.not_plain", "path" => plain(file)));
    }
    Ok(f)
}

/// An installed plugin's entry file, read as the install checked it: a plain file within the
/// size a plugin may have.
pub fn entry(m: &Manifest, dir: &Path) -> Result<Vec<u8>, String> {
    read_plain(&dir.join(&m.entry), Limits::default().wasm_bytes)
}

/// Runs `plugin` (installed in, or read from, `dir`) on `file` as both apps would: the first of
/// the manifest's reads that takes it (by extension and magic), its companions after it; a
/// session for each app the plugin gives a view to, its first view and the first part of each
/// large block fetched, then its text for Find and Ask.
pub fn try_file(m: &Manifest, dir: &Path, plugin: &Loaded, file: &Path, limits: &Limits) -> Tried {
    let mut tried = Tried { read: None, missing: Vec::new(), shown: Vec::new(), failed: Vec::new(), usage: Usage::default() };
    // A program runs from a folder: a `.zip` is unpacked only when it is installed.
    let program = match plugin {
        Loaded::Program if !dir.is_dir() => Err(t!("plugin.program_zip")),
        Loaded::Program => super::program::Program::new(m, dir).map(Some),
        Loaded::Wasm(_) => Ok(None),
    };
    let runs = match (plugin, &program) {
        (_, Err(e)) => {
            tried.failed.push(e.clone());
            return tried;
        }
        (_, Ok(Some(p))) => super::session::Runs::Program(p),
        (Loaded::Wasm(p), _) => super::session::Runs::Wasm(p),
        (Loaded::Program, Ok(None)) => unreachable!("a program is opened above"),
    };
    let f = match open_shown(file) {
        Ok(f) => f,
        Err(e) => {
            tried.failed.push(e);
            return tried;
        }
    };
    let mut head = Vec::new();
    if let Err(e) = (&f).take(manifest::HEAD as u64).read_to_end(&mut head) {
        tried.failed.push(e.to_string());
        return tried;
    }
    let name = file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let Some(read) = m.reads.iter().find(|r| r.matches(&name, &head)) else {
        tried.failed.push(t!("plugin.test_no_read"));
        return tried;
    };
    tried.read = Some(read.id.clone());
    let (more, missing) = companions(file, read, u64::MAX, |_| false);
    tried.missing = missing;
    let files = || {
        let files = crate::preview::Files::path(file);
        for p in &more {
            files.add(crate::preview::Source::Path(p.clone()));
        }
        files
    };
    let claim = super::registry::Claim { manifest: m.clone(), dir: dir.to_path_buf(), read: read.id.clone() };
    super::session::try_session(runs, &claim, files, limits, &mut tried);
    // Its AppContainer and copy go with the test (Windows), unless another Coxswain runs it.
    #[cfg(windows)]
    if matches!(plugin, Loaded::Program) {
        let _ = super::sandbox::windows::forget(dir);
    }
    tried
}

#[cfg(test)]
#[path = "install_tests.rs"]
mod tests;
