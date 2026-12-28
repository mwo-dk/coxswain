//! Which plugin shows which file (#1199, #1200): the installed plugins, the types of file they
//! read, and the user's choice per type (`[plugins]` in config.toml, Settings → Plugins → File
//! types in both apps).
//!
//! Coxswain's own viewers come first: a plugin takes a file only when Coxswain would show it as
//! text (no viewer of its own) and one of the plugin's reads matches it by extension and first
//! bytes, unless the user chose a plugin for that type. A type several plugins read goes to the
//! first by id until the user picks one; a part of a plugin can be turned off.

use super::install;
use super::manifest::{self, Kind, Manifest};
use crate::config::PluginsConfig;
use serde::Serialize;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant, SystemTime};

/// `[plugins] types`'s value for Coxswain's own viewer.
pub const COXSWAIN: &str = "coxswain";

/// The choices in use (`set`): what the apps' config says.
static CHOICES: RwLock<Option<Arc<PluginsConfig>>> = RwLock::new(None);

/// Uses `cfg`'s choices from now on, as `modules::set_off` does for the modules.
pub fn set(cfg: &PluginsConfig) {
    *CHOICES.write().unwrap_or_else(|e| e.into_inner()) = Some(Arc::new(cfg.clone()));
    UNKNOWN.store(false, std::sync::atomic::Ordering::Relaxed);
}

/// The choices could not be read (config.toml did not load): `known` says so until `set`.
static UNKNOWN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The search helper's config.toml did not load: what plugins show is not known.
pub fn set_unknown() {
    UNKNOWN.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// Set by the search helper: `refresh` reads the choices from config.toml again.
static FOLLOW: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The search helper's: the choices come from config.toml, read again as each scan begins
/// (`refresh`), so a choice made by hand, or in an app that quit with Settings open, is used by
/// the next scan, not only after the helper starts again.
pub fn follow_config() {
    FOLLOW.store(true, std::sync::atomic::Ordering::Relaxed);
    refresh();
}

/// After `follow_config`, the choices read from config.toml again (`set`, or `set_unknown`
/// when it does not load or has a mistake); otherwise nothing.
pub fn refresh() {
    if !FOLLOW.load(std::sync::atomic::Ordering::Relaxed) {
        return;
    }
    // A file with a mistake (one being edited) is not taken as it reads: a choice blanked by
    // it would drop what plugins read.
    match crate::config::Config::load() {
        Ok(c) if c.refused.is_empty() => set(&c.plugins),
        _ => set_unknown(),
    }
}

/// Whether what the plugins show is known: the choices were read, and the plugins folder could
/// be listed (it is there and readable, or not there at all). When it is not, the search store
/// leaves what plugins read as it is (`store::plugin_readers` is not run, their files not
/// read again) rather than take every plugin for gone.
pub fn known() -> bool {
    if UNKNOWN.load(std::sync::atomic::Ordering::Relaxed) {
        return false;
    }
    match install::folder() {
        Some(root) => match std::fs::read_dir(&root) {
            Ok(_) => true,
            Err(e) => e.kind() == std::io::ErrorKind::NotFound,
        },
        None => true,
    }
}

fn choices() -> PluginsConfig {
    (*choices_shared()).clone()
}

/// The choices without a copy, for what asks per file (`claim`).
fn choices_shared() -> Arc<PluginsConfig> {
    CHOICES.read().unwrap_or_else(|e| e.into_inner()).clone().unwrap_or_default()
}

/// `[plugins]` as config.toml has it; none when there is no such file, it cannot be read or has
/// a mistake (one being edited): a choice blanked by it would drop what plugins read.
fn saved() -> Option<PluginsConfig> {
    if !crate::config::Config::path()?.exists() {
        return None;
    }
    crate::config::Config::load().ok().filter(|c| c.refused.is_empty()).map(|c| c.plugins)
}

/// The choices, read from config.toml again and used from now on, so that what the other app
/// changed (a plugin replaced, its choices dropped, #1509) is never undone by what this one read
/// before. What was read last when config.toml says nothing.
pub fn now() -> PluginsConfig {
    if let Some(c) = saved() {
        set(&c);
    }
    installed();
    choices()
}

type Installed = Arc<Vec<(Manifest, PathBuf)>>;

/// What the installed list was read from: the plugins folder's time and each plugin folder's,
/// so an install or a remove in the other app is seen too.
type Stamp = Vec<(String, Option<SystemTime>)>;

static CACHE: Mutex<Option<(Stamp, Installed)>> = Mutex::new(None);

/// When the folders were last looked at (`installed`): `claim`, asked per file in a scan, looks
/// again only after `RECHECK`, so a scan lists the plugins folder once, not twice a file (#1933).
static LOOKED: Mutex<Option<Instant>> = Mutex::new(None);

/// How long `claim` trusts the list it has: what another app installs or removes is seen within
/// it.
const RECHECK: Duration = Duration::from_secs(1);

/// How many times the folders were stamped: what the test counts.
#[cfg(test)]
static STAMPS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

fn stamp(root: &Path) -> Stamp {
    #[cfg(test)]
    STAMPS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let time = |p: &Path| std::fs::symlink_metadata(p).and_then(|m| m.modified()).ok();
    let names = |p: &Path| std::fs::read_dir(p).into_iter().flatten().flatten().map(|e| e.path()).collect::<Vec<_>>();
    let mut out = vec![(String::new(), time(root))];
    for id in names(root) {
        out.push((id.display().to_string(), time(&id)));
        // A manifest edited in place changes no folder's time.
        for version in names(&id) {
            let toml = version.join("plugin.toml");
            out.push((toml.display().to_string(), time(&toml)));
        }
    }
    out.sort();
    out
}

/// The installed list is read again at the next claim: after an install or a remove here.
pub fn changed() {
    *CACHE.lock().unwrap_or_else(|e| e.into_inner()) = None;
    *LOOKED.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

/// `installed`, as it was a moment ago when it is not long since the folders were looked at.
fn installed_lately() -> Installed {
    if LOOKED.lock().unwrap_or_else(|e| e.into_inner()).is_some_and(|t| t.elapsed() < RECHECK)
        && let Some((_, list)) = CACHE.lock().unwrap_or_else(|e| e.into_inner()).as_ref()
    {
        return list.clone();
    }
    installed()
}

/// The plugins installed that can run here, by id, read again when their folders changed.
pub(crate) fn installed() -> Installed {
    let Some(root) = install::folder() else { return Installed::default() };
    *LOOKED.lock().unwrap_or_else(|e| e.into_inner()) = Some(Instant::now());
    let now = stamp(&root);
    let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    let old = match cache.take() {
        Some((at, list)) if at == now => {
            *cache = Some((at, list.clone()));
            return list;
        }
        old => old.map(|(_, list)| list).unwrap_or_default(),
    };
    let list: Installed = Arc::new(
        install::list()
            .into_iter()
            .flatten()
            .filter(|(m, _)| m.runs_here())
            .collect(),
    );
    // Replaced by the other app, which took its choices out of config.toml before it did: they
    // are read again. When config.toml cannot say, a plugin that is another now loses them here.
    if let Some(c) = saved() {
        set(&c);
    } else if let Some(cfg) = CHOICES.write().unwrap_or_else(|e| e.into_inner()).as_mut().map(Arc::make_mut) {
        for (m, _) in list.iter() {
            if old.iter().any(|(o, _)| o.id == m.id && !same(o, m)) {
                cfg.types.retain(|_, v| !of(v, &m.id));
                cfg.text.retain(|p| !of(p, &m.id));
            }
        }
    }
    *cache = Some((now, list.clone()));
    list
}

/// Whether `new` is still what the user made their choices for (#1509): the same name, the same
/// publisher, reading the same files with the same companions.
pub(super) fn same(old: &Manifest, new: &Manifest) -> bool {
    (&old.name, &old.publisher, &old.reads) == (&new.name, &new.publisher, &new.reads)
}

/// Whether the part `id/read` is one of the plugin `id`.
fn of(part: &str, id: &str) -> bool {
    part.split_once('/').is_some_and(|(i, _)| i == id)
}

/// Whether the user chose anything for the plugin `id`: a type given to it, a part ticked for
/// text files.
pub(super) fn chose(cfg: &PluginsConfig, id: &str) -> bool {
    cfg.types.values().chain(&cfg.text).any(|p| of(p, id))
}

/// The types of file `new` would show that another plugin shows now, each with that plugin's
/// name, `cfg` the choices that stay: it comes first by its id (`claim`).
pub(super) fn takes_in(installed: &[(Manifest, PathBuf)], new: &Manifest, cfg: &PluginsConfig) -> Vec<(String, String)> {
    let mut after: Vec<_> = installed.iter().filter(|(m, _)| m.id != new.id).cloned().collect();
    after.push((new.clone(), PathBuf::new()));
    after.sort_by(|a, b| a.0.id.cmp(&b.0.id));
    let name = |part: &str| installed.iter().find(|(m, _)| of(part, &m.id)).map(|(m, _)| m.name.clone());
    let before = file_types_in(installed, cfg);
    let mut out: Vec<(String, String)> = file_types_in(&after, cfg)
        .into_iter()
        .filter(|t| !t.by_bytes)
        .filter_map(|t| {
            let b = before.iter().find(|b| b.key == t.key)?;
            let was = [(Some(&b.shown_by), Some(&t.shown_by)), (b.text_by.as_ref(), t.text_by.as_ref())]
                .into_iter()
                .find_map(|(b, t)| b.filter(|b| !of(b, &new.id) && t.is_some_and(|t| of(t, &new.id))))?;
            Some((format!(".{}", t.key), name(was)?))
        })
        .collect();
    // A part told by its first bytes is asked about every type, in the order of the ids.
    let mine = new.reads.iter().filter(|r| r.extensions.is_empty() && !cfg.off.contains(&part(&new.id, &r.id)));
    for r in mine.filter(|r| !installed.iter().any(|(m, _)| m.id == new.id && m.reads.contains(r))) {
        for (m, _, _) in parts_on(installed, cfg).filter(|(m, _, o)| m.id > new.id && r.may_share(o)) {
            let row = (read_label(r), m.name.clone());
            if !out.contains(&row) {
                out.push(row);
            }
        }
    }
    out
}

/// A reader's ending in its store key for a part told by its first bytes alone: never an
/// extension, which is lower-case letters and digits only (`manifest::is_extension`).
pub const BY_BYTES: &str = "*";

/// A plugin's part as a reader of the search store (#1288): its key in the store's `meta`, the
/// manifest's `content` as its version, the ending of the files it may read (none: a part told
/// by its first bytes), and whether it takes that ending's text files too (`all`) or only the
/// files Coxswain finds no text in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reader {
    pub key: String,
    /// The part, `id/read`.
    pub part: String,
    pub content: u32,
    pub end: Option<String>,
    pub all: bool,
}

/// Every reader the installed plugins are now, as `claim` decides: per part that is on and
/// extension it reads, unless Coxswain shows that extension with a viewer of its own or the
/// user chose something else for it; `all` when the type is chosen for the part or the part is
/// ticked for text. A part told by its first bytes alone is one reader of no ending, of files
/// without text only (a ticked one included: what text files start with is not known before
/// they are read).
///
/// `None` when the plugins folder, a plugin's folder or its `plugin.toml` cannot be read: what
/// plugins read is then not known, and the store leaves it as it is (#1288).
pub fn readers() -> Option<Vec<Reader>> {
    if !known() || install::list().iter().any(Result::is_err) {
        return None;
    }
    Some(readers_in(&installed(), &choices()))
}

fn readers_in(installed: &[(Manifest, PathBuf)], cfg: &PluginsConfig) -> Vec<Reader> {
    let mut out = vec![];
    for (m, _, r) in parts_on(installed, cfg) {
        let p = part(&m.id, &r.id);
        let reader = |end: Option<&str>, all: bool| Reader {
            key: format!("readers.plugin.{p}.{}.{}", end.unwrap_or(BY_BYTES), if all { "all" } else { "bin" }),
            part: p.clone(),
            content: m.content,
            end: end.map(String::from),
            all,
        };
        if r.extensions.is_empty() {
            out.push(reader(None, false));
        }
        for e in &r.extensions {
            match chosen(installed, cfg, e) {
                Some(c) if c == p => out.push(reader(Some(e), true)),
                Some(_) => {}
                None if crate::viewers::kind_of(&format!("x.{e}"), false) == "text" => out.push(reader(Some(e), cfg.text.contains(&p))),
                None => {}
            }
        }
    }
    out
}

/// A part of a plugin by its name in `[plugins]`: `id/read`.
pub fn part(id: &str, read: &str) -> String {
    format!("{id}/{read}")
}

/// What takes a file: the plugin, its read, and where it is installed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Claim {
    pub manifest: Manifest,
    pub dir: PathBuf,
    /// The read's id.
    pub read: String,
}

impl Claim {
    pub fn read(&self) -> &manifest::Read {
        self.manifest.reads.iter().find(|r| r.id == self.read).expect("a claim's read is its plugin's")
    }
}

/// The extension a read matches, as `Read::matches` sees it.
fn extension(name: &str) -> String {
    Path::new(name).extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default()
}

/// The parts that are on, each with its plugin, folder and read.
fn parts_on<'a>(installed: &'a [(Manifest, PathBuf)], cfg: &'a PluginsConfig) -> impl Iterator<Item = (&'a Manifest, &'a PathBuf, &'a manifest::Read)> {
    installed
        .iter()
        .flat_map(|(m, dir)| m.reads.iter().map(move |r| (m, dir, r)))
        .filter(|(m, _, r)| !cfg.off.contains(&part(&m.id, &r.id)))
}

/// The user's choice for `ext`, when it still stands: `coxswain`, or a part that is installed,
/// on, and reads that extension. A choice of a plugin gone or a part turned off counts as none,
/// in the claim and in Settings alike.
fn chosen(installed: &[(Manifest, PathBuf)], cfg: &PluginsConfig, ext: &str) -> Option<String> {
    let c = cfg.types.get(ext)?;
    (c == COXSWAIN || parts_on(installed, cfg).any(|(m, _, r)| part(&m.id, &r.id) == *c && r.extensions.iter().any(|e| e == ext))).then(|| c.clone())
}

/// The plugin read that shows the file at `path` on the disk: none when Coxswain shows it
/// itself or no plugin takes it. Coxswain's own viewers come first, its text viewer too: a
/// plugin takes a file Coxswain shows as text only when the file is no text (a zero byte in
/// its start, as `viewers` tells binary files), unless the user chose that plugin for its
/// type. Cheap when no installed plugin reads its extension: nothing of the file is read then.
pub fn claim(path: &Path) -> Option<Claim> {
    let name = path.file_name()?.to_string_lossy().into_owned();
    // A file only in the cloud is not read to be told apart: it would download.
    if crate::cloud::unasked(path) {
        return None;
    }
    claim_in(&installed_lately(), &choices_shared(), &name, || crate::viewers::detect(path), || head(path))
}

/// A file's first bytes: as many as a magic may need, and as `viewers` looks at to tell text.
const HEAD: usize = if manifest::HEAD > 8192 { manifest::HEAD } else { 8192 };

/// Whether the file at `path` is text, as `claim` tells it: its first bytes decode.
pub(crate) fn is_text(path: &Path) -> bool {
    crate::view::decode(&head(path)).is_some()
}

fn head(path: &Path) -> Vec<u8> {
    let mut head = Vec::new();
    // Without waiting on a pipe or a device: only a plain file is read.
    if let Ok(f) = install::open_file(path, false)
        && f.metadata().is_ok_and(|m| m.is_file())
    {
        let _ = f.take(HEAD as u64).read_to_end(&mut head);
    }
    head
}

fn claim_in(installed: &[(Manifest, PathBuf)], cfg: &PluginsConfig, name: &str, own: impl FnOnce() -> &'static str, head: impl FnOnce() -> Vec<u8>) -> Option<Claim> {
    let ext = extension(name);
    let chosen = chosen(installed, cfg, &ext);
    if chosen.as_deref() == Some(COXSWAIN) {
        return None;
    }
    let mut candidates = parts_on(installed, cfg)
        .filter(|(m, _, r)| chosen.as_ref().is_none_or(|c| *c == part(&m.id, &r.id)) && (r.extensions.is_empty() || r.extensions.contains(&ext)))
        .peekable();
    candidates.peek()?;
    if chosen.is_none() && own() != "text" {
        return None;
    }
    let head = head();
    // Text stays Coxswain's, but for a part chosen for its type or ticked to take text too.
    let text = chosen.is_none() && crate::view::decode(&head).is_some();
    candidates.find(|(m, _, r)| (!text || cfg.text.contains(&part(&m.id, &r.id))) && r.matches(name, &head)).map(|(m, dir, r)| Claim { manifest: m.clone(), dir: dir.clone(), read: r.id.clone() })
}

/// An installed plugin as Settings → Plugins lists it.
#[derive(Debug, Clone, Serialize)]
pub struct Listed {
    pub id: String,
    pub name: String,
    pub version: String,
    /// The manifest's fields as the install shows them (`install::shown`): id, label, value.
    pub fields: Vec<install::Field>,
    /// A separate program: unsealed, with the trust warning.
    pub program: bool,
    /// A program the user trusts (`[plugins] trusted`): it runs unsandboxed.
    pub trusted: bool,
    /// A program not trusted that runs in the system's sandbox (`sandbox`); one neither trusted
    /// nor sandboxed does not run.
    pub sandboxed: bool,
    /// Its reads: `id/read`, the name with its extensions, whether it is on, and whether it
    /// also takes files that are text (`[plugins] text`).
    pub parts: Vec<(String, String, bool, bool)>,
    /// The version installed, where it runs from.
    pub dir: PathBuf,
    /// The plugin's own folder, what Remove deletes with everything in it.
    pub folder: PathBuf,
    /// Why it does not run on this system, if it does not.
    pub not_here: Option<String>,
}

/// The read's name with its extensions, or that it is told by its first bytes.
fn read_label(r: &manifest::Read) -> String {
    if r.extensions.is_empty() {
        crate::t!("plugins.by_bytes", "name" => r.name)
    } else {
        format!("{} (.{})", r.name, r.extensions.join(", ."))
    }
}

/// Every installed plugin, by id, and why each one that cannot be read cannot.
pub fn list(cfg: &PluginsConfig) -> (Vec<Listed>, Vec<String>) {
    let (mut out, mut errors) = (vec![], vec![]);
    let trusted = trusted_in(crate::config::Config::path().as_deref());
    for p in install::list() {
        match p {
            Ok((m, dir)) => out.push(Listed {
                id: m.id.clone(),
                name: m.name.clone(),
                version: m.version.clone(),
                fields: install::shown(&m),
                program: m.kind == Kind::Program,
                // As a program is started: config.toml read again, strictly (`trusted_in`).
                trusted: trusts(&trusted, &m, &dir),
                sandboxed: m.kind == Kind::Program && !trusts(&trusted, &m, &dir) && sandbox_ready(),
                parts: m
                    .reads
                    .iter()
                    .map(|r| {
                        let p = part(&m.id, &r.id);
                        let (on, text) = (!cfg.off.contains(&p), cfg.text.contains(&p));
                        (p, read_label(r), on, text)
                    })
                    .collect(),
                not_here: install::not_here(&m),
                folder: dir.parent().map_or_else(|| dir.clone(), Path::to_path_buf),
                dir,
            }),
            Err(e) => errors.push(e),
        }
    }
    (out, errors)
}

/// A type of file a plugin reads, as Settings → Plugins → File types shows it.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct FileType {
    /// Its extension, without the dot; for a read told only by its first bytes, its part
    /// (`id/read`), which has no choice but on or off.
    pub key: String,
    pub by_bytes: bool,
    /// Coxswain's own viewer of it (a kind of `viewers::rules`); none when it shows it as text.
    pub own: Option<&'static str>,
    /// The plugins' parts that read it, on ones only, each with its label: "Plugin (id): read",
    /// so a plugin named like a choice of Coxswain's cannot pass for it.
    pub parts: Vec<(String, String)>,
    /// The user's choice, when it still stands (`chosen`): a part, or `coxswain`.
    pub chosen: Option<String>,
    /// What shows it now: a part, or `coxswain`.
    pub shown_by: String,
    /// Several plugins read it and none was chosen: the first by id shows it.
    pub conflict: bool,
    /// Who gets its files that are text: the part chosen for it, else the first part that is on
    /// and ticked in `[plugins] text`, as the claim tries them; none: Coxswain.
    pub text_by: Option<String>,
}

/// Every type of file the installed plugins read, by extension, then those told by their bytes.
pub fn file_types(cfg: &PluginsConfig) -> Vec<FileType> {
    file_types_in(&installed(), cfg)
}

fn file_types_in(installed: &[(Manifest, PathBuf)], cfg: &PluginsConfig) -> Vec<FileType> {
    use std::collections::BTreeMap;
    let mut by_ext: BTreeMap<String, Vec<(String, String)>> = BTreeMap::new();
    let mut by_bytes = vec![];
    for (m, _, r) in parts_on(installed, cfg) {
        let p = part(&m.id, &r.id);
        let label = format!("{} ({}): {}", m.name, m.id, r.name);
        if r.extensions.is_empty() {
            by_bytes.push(FileType { key: p.clone(), by_bytes: true, own: None, parts: vec![(p.clone(), label.clone())], chosen: None, text_by: cfg.text.contains(&p).then(|| p.clone()), shown_by: p.clone(), conflict: false });
        }
        for e in &r.extensions {
            by_ext.entry(e.clone()).or_default().push((p.clone(), label.clone()));
        }
    }
    let mut out: Vec<FileType> = by_ext
        .into_iter()
        .map(|(ext, parts)| {
            // As the claim has it: Coxswain's own viewer, its text viewer too (for text).
            let own = Some(crate::viewers::kind_of(&format!("x.{ext}"), false)).filter(|k| *k != "text");
            let chosen = chosen(installed, cfg, &ext);
            let shown_by = match (&chosen, own) {
                (Some(c), _) => c.clone(),
                (None, Some(_)) => COXSWAIN.into(),
                (None, None) => parts[0].0.clone(),
            };
            let conflict = chosen.is_none() && own.is_none() && parts.len() > 1;
            let text_by = match &chosen {
                Some(c) if c == COXSWAIN => None,
                Some(c) => Some(c.clone()),
                None => parts.iter().map(|(p, _)| p).find(|p| cfg.text.contains(p)).cloned(),
            };
            FileType { key: ext, by_bytes: false, own, parts, chosen, shown_by, conflict, text_by }
        })
        .collect();
    out.extend(by_bytes);
    out
}

/// Whether `s` names a part, `id/read`, each half an id as the manifest has them.
fn is_part(s: &str) -> bool {
    s.split_once('/').is_some_and(|(id, read)| manifest::is_id(id) && manifest::is_id(read))
}

/// `[plugins] types`: `ext` shown by `value` (a part or `coxswain`), or by what it would be
/// without a choice when `value` is empty. Returns the config as saved.
pub fn set_choice(path: &Path, ext: &str, value: &str) -> Result<crate::config::Config, String> {
    if !manifest::is_extension(ext) || !(value.is_empty() || value == COXSWAIN || is_part(value)) {
        return Err(crate::t!("err.unknown_setting", "name" => format!("plugins.types.{ext}")));
    }
    crate::config::update_config(path, |text| {
        let at = ["plugins", "types", ext];
        let new = if value.is_empty() { crate::config::Config::unset(text, &at)? } else { crate::config::Config::edit(text, &at, value.into())? };
        let cfg = crate::config::Config::parse_saved(text, &new)?;
        Ok((Some(new), cfg))
    })
}

/// `[plugins]` without the plugin `id`, after it is removed: the types given to its parts, its
/// parts in `off` and `text` and its trust, so none of them comes back for another plugin installed
/// later under that id. Returns the config as saved.
pub fn forget(path: &Path, id: &str) -> Result<crate::config::Config, String> {
    let cfg = drop_choices(path, id, true)?.0;
    if cfg.plugins.trusted.iter().any(|t| t.id == id) { set_trusted(path, id, None) } else { Ok(cfg) }
}

/// The plugin `id` no longer trusted, when it was: trust is for the copy the user trusted, so an
/// install drops it. Whether anything changed.
pub(super) fn untrust(path: &Path, id: &str) -> Result<bool, String> {
    let had = std::fs::read_to_string(path).is_ok_and(|t| crate::config::Config::lenient(&t).plugins.trusted.iter().any(|t| t.id == id));
    if had {
        set(&set_trusted(path, id, None)?.plugins);
    }
    Ok(had)
}

/// What gives the plugin `id` files: the types given to its parts and its parts in `text`; with
/// `off` its parts turned off too, which otherwise stay off. Returns the config as saved, and
/// whether there was anything to drop.
pub(super) fn drop_choices(path: &Path, id: &str, off: bool) -> Result<(crate::config::Config, bool), String> {
    let mine = |p: &str| of(p, id);
    crate::config::update_config(path, |text| {
        let p = crate::config::Config::parse_saved(text, text)?.plugins;
        let mut new = text.to_string();
        for (ext, value) in &p.types {
            if mine(value) {
                new = crate::config::Config::unset(&new, &["plugins", "types", ext])?;
            }
        }
        for (key, list) in [("off", &p.off), ("text", &p.text)].into_iter().filter(|(key, _)| off || *key != "off") {
            let kept: Vec<&str> = list.iter().map(String::as_str).filter(|p| !mine(p)).collect();
            if kept.len() != list.len() {
                let at = ["plugins", key];
                new = if kept.is_empty() { crate::config::Config::unset(&new, &at)? } else { crate::config::Config::edit(&new, &at, toml_edit::Value::Array(kept.into_iter().collect()))? };
            }
        }
        let cfg = crate::config::Config::parse_saved(text, &new)?;
        let dropped = new != text;
        Ok((dropped.then_some(new), (cfg, dropped)))
    })
}

/// The SHA-256 of all `r` reads, in hex.
pub(super) fn sha256(mut r: impl std::io::Read) -> std::io::Result<String> {
    use sha2::Digest as _;
    let (mut h, mut buf) = (sha2::Sha256::new(), vec![0u8; 64 * 1024]);
    loop {
        match r.read(&mut buf)? {
            0 => break,
            n => h.update(&buf[..n]),
        }
    }
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// The program plugin installed in `dir` as trust names it: its id and the SHA-256 of its entry
/// (read from `entry`, an opened file), of its `plugin.toml` and of its `web/` folder.
pub(super) fn fingerprint(m: &Manifest, dir: &Path, entry: &std::fs::File) -> std::io::Result<crate::config::Trusted> {
    only_its_files(dir, &m.entry)?;
    let manifest = install::read_plain(&dir.join("plugin.toml"), manifest::MAX_BYTES).map_err(std::io::Error::other)?;
    fingerprint_of(m, dir, &manifest, entry)
}

/// `fingerprint`, of the manifest's bytes as read. The folder must hold nothing but those (a
/// library beside the program would load unhashed). The entry is hashed from its start.
pub(super) fn fingerprint_of(m: &Manifest, dir: &Path, manifest: &[u8], entry: &std::fs::File) -> std::io::Result<crate::config::Trusted> {
    #[cfg(test)]
    HASHED.with(|h| h.set(h.get() + 1));
    only_its_files(dir, &m.entry)?;
    Ok(crate::config::Trusted { id: m.id.clone(), program: kept_hash(entry)?, manifest: sha256(manifest)?, web: web_hash(&dir.join("web"))? })
}

#[cfg(test)]
thread_local! {
    /// How many times this thread hashed a program: what the test counts.
    pub(super) static HASHED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// What tells a file is the one hashed a moment ago: its size, its times (the change time too on
/// Unix, which no program can set back) and where it is.
type FileId = (u64, Option<SystemTime>, i64, u64);

fn file_id(f: &std::fs::File) -> std::io::Result<FileId> {
    let m = f.metadata()?;
    #[cfg(unix)]
    let (changed, ino) = {
        use std::os::unix::fs::MetadataExt as _;
        (m.ctime() * 1_000_000_000 + m.ctime_nsec(), m.ino())
    };
    #[cfg(not(unix))]
    let (changed, ino) = (0, 0);
    Ok((m.len(), m.modified().ok(), changed, ino))
}

/// What `fingerprint_lately` kept: the folder, the manifest's bytes, the entry's id, when, and the hashes.
type Print = (PathBuf, Vec<u8>, FileId, Instant, crate::config::Trusted);

static PRINTS: Mutex<Vec<Print>> = Mutex::new(Vec::new());

/// `fingerprint_of`, not again within `RECHECK` for the same folder, manifest and entry file as
/// the first time: a scan runs the program once per file and would hash it once per file (#1933).
/// A plugin with a `web/` folder is always hashed, its files not being watched here.
pub(super) fn fingerprint_lately(m: &Manifest, dir: &Path, manifest: &[u8], entry: &std::fs::File) -> std::io::Result<crate::config::Trusted> {
    if std::fs::symlink_metadata(dir.join("web")).is_ok() {
        return fingerprint_of(m, dir, manifest, entry);
    }
    let id = file_id(entry)?;
    {
        let mut kept = PRINTS.lock().unwrap_or_else(|e| e.into_inner());
        kept.retain(|k| k.3.elapsed() < RECHECK);
        if let Some(k) = kept.iter().find(|k| k.0 == dir && k.1 == manifest && k.2 == id) {
            return Ok(k.4.clone());
        }
    }
    let t = fingerprint_of(m, dir, manifest, entry)?;
    let mut kept = PRINTS.lock().unwrap_or_else(|e| e.into_inner());
    kept.retain(|k| k.0 != dir);
    kept.push((dir.to_path_buf(), manifest.to_vec(), id, Instant::now(), t.clone()));
    Ok(t)
}

/// Whether `entry` may be a program's entry: on Windows only an `.exe`, as starting it by its
/// path would otherwise try `<entry>.exe` first, a file trust never hashed.
pub(super) fn runnable(entry: &str, windows: bool) -> bool {
    !windows || entry.len() > 4 && entry.get(entry.len() - 4..).is_some_and(|e| e.eq_ignore_ascii_case(".exe"))
}

/// A program's entry opened as a plain file, never through a link.
pub(super) fn open_entry(path: &Path) -> std::io::Result<std::fs::File> {
    let f = install::open_file(path, true)?;
    if !f.metadata()?.is_file() {
        return Err(std::io::Error::other("not a plain file"));
    }
    Ok(f)
}

/// The version folder of a program holds `plugin.toml`, its entry and `web/`, nothing else.
fn only_its_files(dir: &Path, entry: &str) -> std::io::Result<()> {
    match stray(dir, entry)? {
        None => Ok(()),
        Some(name) => Err(std::io::Error::other(format!("{name} beside the program"))),
    }
}

/// The first file or folder in a program's version folder that is none of `plugin.toml`, its
/// entry and `web/`, by name: trust never hashed it.
pub(super) fn stray(dir: &Path, entry: &str) -> std::io::Result<Option<String>> {
    for e in std::fs::read_dir(dir)? {
        let e = e?;
        let (name, kind) = (e.file_name(), e.file_type()?);
        let ok = (name == "plugin.toml" || name == entry) && kind.is_file() || name == "web" && kind.is_dir();
        if !ok {
            return Ok(Some(name.to_string_lossy().into_owned()));
        }
    }
    Ok(None)
}

/// The SHA-256 of `web/`: each file's path in it (sorted, `/` between its parts), length and
/// bytes; of nothing when there is no `web/`. A link in it is refused.
fn web_hash(web: &Path) -> std::io::Result<String> {
    use sha2::Digest as _;
    fn walk(dir: &Path, rel: &str, out: &mut Vec<(String, PathBuf)>) -> std::io::Result<()> {
        for e in std::fs::read_dir(dir)? {
            let e = e?;
            let name = e.file_name().to_string_lossy().into_owned();
            let rel = if rel.is_empty() { name } else { format!("{rel}/{name}") };
            match e.file_type()? {
                t if t.is_dir() => walk(&e.path(), &rel, out)?,
                t if t.is_file() => out.push((rel, e.path())),
                _ => return Err(std::io::Error::other(format!("web/{rel} is not a plain file"))),
            }
        }
        Ok(())
    }
    let mut files = Vec::new();
    match std::fs::symlink_metadata(web) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Ok(m) if m.is_dir() => walk(web, "", &mut files)?,
        _ => return Err(std::io::Error::other("web/ is not a folder")),
    }
    files.sort();
    let mut h = sha2::Sha256::new();
    for (rel, path) in files {
        let f = open_entry(&path)?;
        let len = f.metadata()?.len();
        h.update(rel.as_bytes());
        h.update([0]);
        h.update(len.to_le_bytes());
        h.update(kept_hash(&f)?.as_bytes());
    }
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// The SHA-256 of an opened file, read from its start and left there (a program runs from that
/// same open file, and a `#!` script's interpreter may read it through /dev/fd). Kept for the
/// file as it is (device, inode, size, its times) on a file system whose change time no program
/// can set, so Find and Ask do not hash a large program again for every file they hand it
/// (on FreeBSD, Linux, Android and macOS; elsewhere it is hashed every time).
fn kept_hash(file: &std::fs::File) -> std::io::Result<String> {
    use std::io::Seek as _;
    let hash = |mut f: &std::fs::File| {
        f.seek(std::io::SeekFrom::Start(0))?;
        let h = sha256(f)?;
        f.seek(std::io::SeekFrom::Start(0))?;
        Ok::<_, std::io::Error>(h)
    };
    #[cfg(any(target_os = "linux", target_os = "android", target_os = "freebsd", target_os = "macos"))]
    if ctime_holds(file) {
        use std::os::unix::fs::MetadataExt as _;
        type Key = (u64, u64, u64, i64, i64, i64, i64);
        static KEPT: Mutex<Vec<(Key, String)>> = Mutex::new(Vec::new());
        let m = file.metadata()?;
        let key = (m.dev(), m.ino(), m.size(), m.mtime(), m.mtime_nsec(), m.ctime(), m.ctime_nsec());
        // git's racy rule: a file changed within the clock's grain of now could change again
        // with the same change time, so it is neither kept nor taken from what was kept.
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
        if m.ctime() >= now - RACY_SECS {
            return hash(file);
        }
        if let Some((_, h)) = KEPT.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|(k, _)| *k == key) {
            let mut f = file;
            f.seek(std::io::SeekFrom::Start(0))?;
            return Ok(h.clone());
        }
        let h = hash(file)?;
        let mut kept = KEPT.lock().unwrap_or_else(|e| e.into_inner());
        if kept.len() >= 64 {
            kept.remove(0);
        }
        kept.push((key, h.clone()));
        return Ok(h);
    }
    hash(file)
}

/// How near now a change time is too near to trust it for the hash cache (`kept_hash`).
#[cfg(any(target_os = "linux", target_os = "android", target_os = "freebsd", target_os = "macos"))]
const RACY_SECS: i64 = 2;

/// Whether `file`'s change time is the kernel's own: on a local file system of these, yes; on
/// FAT, exFAT, FUSE or a network share it may be what a driver or server says, so it is hashed
/// again every time.
#[cfg(any(target_os = "linux", target_os = "android", target_os = "freebsd", target_os = "macos"))]
fn ctime_holds(file: &std::fs::File) -> bool {
    use std::os::fd::AsRawFd as _;
    // SAFETY: fstatfs fills the struct it is given, for the file's own descriptor.
    let mut st: libc::statfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::fstatfs(file.as_raw_fd(), &mut st) } != 0 {
        return false;
    }
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        // ext2-4, XFS, Btrfs, tmpfs, F2FS, ZFS, bcachefs.
        const LOCAL: [u32; 7] = [0xEF53, 0x5846_5342, 0x9123_683E, 0x0102_1994, 0xF2F5_2010, 0x2FC1_2FC1, 0xCA45_1A4E];
        LOCAL.contains(&(st.f_type as u32))
    }
    #[cfg(any(target_os = "freebsd", target_os = "macos"))]
    {
        // SAFETY: the name ends with a NUL inside its array.
        let name = unsafe { std::ffi::CStr::from_ptr(st.f_fstypename.as_ptr()) };
        matches!(name.to_bytes(), b"ufs" | b"zfs" | b"tmpfs" | b"apfs" | b"hfs")
    }
}

/// Whether `trusted` names the program plugin `m` as it is installed in `dir` now: a copy whose
/// entry or manifest changed since is not trusted, and its trust warning shows again.
pub fn trusts(trusted: &[crate::config::Trusted], m: &Manifest, dir: &Path) -> bool {
    m.kind == Kind::Program
        && super::sandbox::HAS
        && trusted.iter().any(|t| t.id == m.id)
        && open_entry(&dir.join(&m.entry)).and_then(|f| fingerprint(m, dir, &f)).is_ok_and(|now| trusted.contains(&now))
}

/// Whether an untrusted program runs in the sandbox on this system (`sandbox::ready`).
pub fn sandbox_ready() -> bool {
    super::sandbox::ready().is_ok()
}

/// `[plugins] trusted` as config.toml at `path` has it, or nothing when it is missing, cannot be
/// read or has any mistake: trust fails closed, never on what was read before.
pub fn trusted_in(path: Option<&Path>) -> Vec<crate::config::Trusted> {
    let text = path.and_then(|p| std::fs::read_to_string(p).ok());
    match text.map(|t| crate::config::Config::lenient(&t)) {
        Some(c) if c.refused.is_empty() => c.plugins.trusted,
        _ => vec![],
    }
}

/// `[plugins] trusted`: whether the program plugin `id`, as it is installed now, runs
/// unsandboxed, with the user's rights. Returns the config as saved.
pub fn set_trust(path: &Path, id: &str, trusted: bool) -> Result<crate::config::Config, String> {
    if !manifest::is_id(id) {
        return Err(crate::t!("err.unknown_setting", "name" => "plugins.trusted"));
    }
    let copy = if trusted {
        let (m, dir) = install::installed(id).and_then(Result::ok).filter(|(m, _)| m.kind == Kind::Program).ok_or_else(|| crate::t!("err.unknown_setting", "name" => "plugins.trusted"))?;
        if !super::sandbox::HAS {
            return Err(crate::t!("plugins.untrusted", "name" => m.name));
        }
        if !runnable(&m.entry, cfg!(windows)) {
            return Err(crate::t!("plugin.program_exe", "entry" => super::content::plain_error(&m.entry)));
        }
        if let Some(file) = stray(&dir, &m.entry).map_err(|e| e.to_string())? {
            return Err(crate::t!("plugins.stray", "name" => m.name, "file" => super::content::plain_error(&file)));
        }
        let f = open_entry(&dir.join(&m.entry)).map_err(|e| e.to_string())?;
        Some(fingerprint(&m, &dir, &f).map_err(|e| e.to_string())?)
    } else {
        None
    };
    set_trusted(path, id, copy)
}

/// `[plugins] trusted` with `id` dropped and, when given, `copy` in its place: one inline table
/// a copy (`{ id, program, manifest, web }`), every other key of the file as it was.
pub(super) fn set_trusted(path: &Path, id: &str, copy: Option<crate::config::Trusted>) -> Result<crate::config::Config, String> {
    crate::config::update_config(path, |text| {
        let mut list = crate::config::Config::parse_saved(text, text)?.plugins.trusted;
        list.retain(|t| t.id != id);
        list.extend(copy);
        let at = ["plugins", "trusted"];
        let new = if list.is_empty() {
            crate::config::Config::unset(text, &at)?
        } else {
            let table = |t: &crate::config::Trusted| {
                let mut i = toml_edit::InlineTable::new();
                i.insert("id", t.id.as_str().into());
                i.insert("program", t.program.as_str().into());
                i.insert("manifest", t.manifest.as_str().into());
                i.insert("web", t.web.as_str().into());
                toml_edit::Value::InlineTable(i)
            };
            crate::config::Config::edit(text, &at, toml_edit::Value::Array(list.iter().map(table).collect()))?
        };
        let cfg = crate::config::Config::parse_saved(text, &new)?;
        Ok((Some(new), cfg))
    })
}

/// `[plugins] off`: the part `id/read` turned on or off. Returns the config as saved.
pub fn set_part(path: &Path, part: &str, on: bool) -> Result<crate::config::Config, String> {
    set_listed(path, "off", part, !on)
}

/// `[plugins] text`: whether the part `id/read` also takes files that are text. Returns the
/// config as saved.
pub fn set_text(path: &Path, part: &str, on: bool) -> Result<crate::config::Config, String> {
    set_listed(path, "text", part, on)
}

/// `part` in the list `[plugins] <key>` (`off` or `text`), or not.
fn set_listed(path: &Path, key: &str, part: &str, listed: bool) -> Result<crate::config::Config, String> {
    if !is_part(part) {
        return Err(crate::t!("err.unknown_setting", "name" => format!("plugins.{key}")));
    }
    crate::config::update_config(path, |text| {
        let p = crate::config::Config::parse_saved(text, text)?.plugins;
        let mut off = if key == "off" { p.off } else { p.text };
        off.retain(|p| p != part);
        if listed {
            off.push(part.to_string());
        }
        let at = ["plugins", key];
        let new = if off.is_empty() {
            crate::config::Config::unset(text, &at)?
        } else {
            crate::config::Config::edit(text, &at, toml_edit::Value::Array(off.iter().map(String::as_str).collect()))?
        };
        let cfg = crate::config::Config::parse_saved(text, &new)?;
        Ok((Some(new), cfg))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plugin(id: &str, reads: &str) -> (Manifest, PathBuf) {
        let toml = format!("[plugin]\nid = \"{id}\"\nname = \"{id} reader\"\npublisher = \"Example\"\nversion = \"1.0.0\"\ncontract = \"0.2\"\nkind = \"wasm\"\nentry = \"p.wasm\"\n{reads}");
        (manifest::parse(toml.as_bytes()).unwrap(), PathBuf::from(id))
    }

    const FOO: &str = "[[reads]]\nid = \"foo\"\nname = \"Foo\"\nextensions = [\"foo\", \"pdf\"]\n";
    const MAGIC: &str = "[[reads]]\nid = \"m\"\nname = \"Magic\"\nmagic = [{ offset = 0, bytes = \"464f4f21\" }]\n";

    const SOURCE: &str = "[[reads]]\nid = \"src\"\nname = \"Source\"\nextensions = [\"rs\", \"txt\"]\n";
    const SCRIPT: &str = "[[reads]]\nid = \"sh\"\nname = \"Scripts\"\nmagic = [{ offset = 0, bytes = \"23212f62\" }]\n";
    /// Bytes that are no text: a zero byte at the start.
    const BINARY: &[u8] = b"FOO!\0\0rest";

    #[test]
    fn own_viewers_win_unless_chosen() {
        let all = [plugin("a", FOO), plugin("b", FOO)];
        let none = PluginsConfig::default();
        let got = |cfg: &PluginsConfig, name: &str, own: &'static str| claim_in(&all, cfg, name, || own, || BINARY.to_vec()).map(|c| (c.manifest.id, c.read));
        assert_eq!(got(&none, "x.foo", "text"), Some(("a".into(), "foo".into())), "the first by id");
        assert_eq!(got(&none, "x.pdf", "pdf"), None, "Coxswain reads PDF itself");
        assert_eq!(got(&none, "x.bar", "text"), None);
        let mut cfg = PluginsConfig::default();
        cfg.types.insert("pdf".into(), "b/foo".into());
        cfg.types.insert("foo".into(), COXSWAIN.into());
        assert_eq!(got(&cfg, "x.pdf", "pdf"), Some(("b".into(), "foo".into())), "chosen over Coxswain's own");
        assert_eq!(got(&cfg, "x.foo", "text"), None, "Coxswain chosen");
        let mut cfg = PluginsConfig::default();
        cfg.off.push("a/foo".into());
        assert_eq!(got(&cfg, "x.foo", "text"), Some(("b".into(), "foo".into())), "a part turned off");
    }

    /// #1512: a plugin that sorts first takes a type from one installed, which the install says.
    #[test]
    fn what_a_plugin_takes_from_another_is_named() {
        let all = [plugin("m", FOO), plugin("n", MAGIC)];
        let none = PluginsConfig::default();
        let took = |id: &str, reads: &str, cfg: &PluginsConfig| takes_in(&all, &plugin(id, reads).0, cfg);
        assert_eq!(took("a", FOO, &none), [(".foo".to_string(), "m reader".to_string())], ".pdf is Coxswain's own");
        assert!(took("z", FOO, &none).is_empty(), "it sorts last");
        // The user chose: that holds, whoever sorts first.
        let mut cfg = PluginsConfig::default();
        cfg.types.insert("foo".into(), "m/foo".into());
        assert!(took("a", FOO, &cfg).is_empty());
        // Told by its first bytes, the same ones as another's, or any of a type.
        let by_bytes: Vec<String> = took("a", MAGIC, &none).into_iter().map(|t| t.1).collect();
        assert_eq!(by_bytes, ["m reader", "n reader"]);
        assert_eq!(took("a", SCRIPT, &none).len(), 1, "a file of .foo may start so, one with FOO! cannot");
        assert!(took("n", MAGIC, &none).is_empty(), "it has them already");
    }

    /// #1509: the other app replaced a plugin by one of the same id that is another: what this
    /// app holds of its choices goes, as it went from config.toml. An update keeps them.
    #[test]
    fn choices_held_in_memory_go_with_a_replacement_by_the_other_app() {
        let _one = super::super::tests::INSTALLS.lock().unwrap_or_else(|e| e.into_inner());
        let root = install::folder().unwrap().join("swapped");
        let put = |version: &str, publisher: &str| {
            let _ = std::fs::remove_dir_all(&root);
            let dir = root.join(version);
            std::fs::create_dir_all(&dir).unwrap();
            let toml = format!("[plugin]\nid = \"swapped\"\nname = \"Swapped\"\npublisher = \"{publisher}\"\nversion = \"{version}\"\ncontract = \"0.2\"\nkind = \"wasm\"\nentry = \"p.wasm\"\n{FOO}");
            std::fs::write(dir.join("plugin.toml"), toml).unwrap();
            installed();
        };
        put("1.0.0", "Me");
        let cfg = PluginsConfig { text: vec!["swapped/foo".into(), "x/y".into()], ..Default::default() };
        set(&cfg);
        put("1.1.0", "Me");
        assert_eq!(choices().text, cfg.text, "an update");
        put("1.2.0", "Another");
        assert_eq!(choices().text, ["x/y"]);
        let _ = std::fs::remove_dir_all(&root);
        set(&PluginsConfig::default());
        changed();
    }

    /// #1509: the other app replaced a plugin, dropped its choices in config.toml and its user
    /// made others: this app follows config.toml, whatever it held before.
    #[test]
    fn choices_are_read_again_when_the_plugins_folder_changed() {
        let _one = super::super::tests::INSTALLS.lock().unwrap_or_else(|e| e.into_inner());
        let root = install::folder().unwrap().join("followed");
        let config = crate::config::Config::path().unwrap();
        std::fs::create_dir_all(config.parent().unwrap()).unwrap();
        let put = |version: &str| {
            let _ = std::fs::remove_dir_all(&root);
            let dir = root.join(version);
            std::fs::create_dir_all(&dir).unwrap();
            let toml = format!("[plugin]\nid = \"followed\"\nname = \"Followed\"\npublisher = \"Me\"\nversion = \"{version}\"\ncontract = \"0.2\"\nkind = \"wasm\"\nentry = \"p.wasm\"\n{FOO}");
            std::fs::write(dir.join("plugin.toml"), toml).unwrap();
        };
        put("1.0.0");
        installed();
        let stale = PluginsConfig { text: vec!["followed/foo".into()], ..Default::default() };
        set(&stale);
        std::fs::write(&config, "[plugins]\noff = [\"x/y\"]\n").unwrap();
        put("2.0.0");
        installed();
        let followed = choices();
        // The same when a window asks what is chosen, with no change to the folder.
        std::fs::write(&config, "[plugins]\ntext = [\"x/z\"]\n").unwrap();
        let asked = now();
        // A file with a mistake, or none, says nothing: what was read last stands.
        std::fs::write(&config, "[plugins]\ntext = 3\n").unwrap();
        let mistaken = now();
        std::fs::remove_file(&config).unwrap();
        let none = now();
        let _ = std::fs::remove_dir_all(&root);
        set(&PluginsConfig::default());
        changed();
        assert_eq!((followed.text, followed.off), (vec![], vec!["x/y".to_string()]));
        assert_eq!((&asked.text, asked.off.len()), (&vec!["x/z".to_string()], 0));
        assert_eq!((&mistaken.text, &none.text), (&asked.text, &asked.text));
    }

    #[test]
    fn text_stays_coxswains_unless_a_plugin_is_chosen_for_it() {
        let all = [plugin("s", &format!("{SOURCE}{SCRIPT}"))];
        let none = PluginsConfig::default();
        let text = |name: &str, bytes: &'static [u8], cfg: &PluginsConfig| claim_in(&all, cfg, name, || "text", || bytes.to_vec()).is_some();
        assert!(!text("main.rs", b"fn main() {}\n", &none), "source code is Coxswain's");
        assert!(!text("notes.txt", b"hello\n", &none), "a text file is Coxswain's");
        assert!(!text("run", b"#!/bin/sh\necho hi\n", &none), "a script is Coxswain's, magic or not");
        assert!(text("run", b"#!/b\0\0", &none), "no text: the plugin's");
        let mut cfg = PluginsConfig::default();
        cfg.types.insert("rs".into(), "s/src".into());
        assert!(text("main.rs", b"fn main() {}\n", &cfg), "chosen for .rs: the plugin's");
        assert!(!text("notes.txt", b"hello\n", &cfg), "only .rs was chosen");
        // A text format told by its bytes: its part ticked to take text too.
        let mut cfg = PluginsConfig::default();
        cfg.text.push("s/sh".into());
        assert!(text("run", b"#!/bin/sh\necho hi\n", &cfg), "ticked: the plugin's");
        assert!(!text("main.rs", b"fn main() {}\n", &cfg), "another part: still Coxswain's");
        assert!(!text("run", b"plain words\n", &cfg), "not its magic");
    }

    #[test]
    fn file_types_say_who_gets_the_text_files() {
        let all = [plugin("s", &format!("{SOURCE}{SCRIPT}"))];
        let mut cfg = PluginsConfig::default();
        let row = |cfg: &PluginsConfig, key: &str| file_types_in(&all, cfg).into_iter().find(|t| t.key == key).unwrap();
        assert!(row(&cfg, "rs").text_by.is_none() && row(&cfg, "s/sh").text_by.is_none(), "text stays Coxswain's");
        cfg.text.push("s/sh".into());
        assert_eq!(row(&cfg, "s/sh").text_by.as_deref(), Some("s/sh"));
        cfg.types.insert("rs".into(), "s/src".into());
        assert_eq!(row(&cfg, "rs").text_by.as_deref(), Some("s/src"), "chosen: all its files");
        cfg.types.insert("rs".into(), COXSWAIN.into());
        assert!(row(&cfg, "rs").text_by.is_none());
        // Two parts on .foo, only the second ticked: its text goes to the second, the rest to the
        // first, as the claim does it.
        let two = [plugin("a", FOO), plugin("b", FOO)];
        let cfg = PluginsConfig { text: vec!["b/foo".into()], ..Default::default() };
        let foo = file_types_in(&two, &cfg).into_iter().find(|t| t.key == "foo").unwrap();
        assert_eq!((foo.shown_by.as_str(), foo.text_by.as_deref()), ("a/foo", Some("b/foo")));
        let got = |bytes: &'static [u8]| claim_in(&two, &cfg, "x.foo", || "text", || bytes.to_vec()).map(|c| c.manifest.id);
        assert_eq!(got(b"words\n").as_deref(), Some("b"));
        assert_eq!(got(BINARY).as_deref(), Some("a"));
    }

    #[test]
    fn remove_forgets_the_plugins_choices() {
        let d = crate::pictures::tests::folder("plugin-forget");
        let p = d.join("config.toml");
        std::fs::write(&p, "# mine\n[plugins]\ntypes = { foo = \"a/foo\", bar = \"b/bar\", baz = \"coxswain\" }\noff = [\"a/x\", \"ab/x\"]\ntext = [\"a/foo\"]\n").unwrap();
        let cfg = forget(&p, "a").unwrap().plugins;
        assert_eq!(cfg.types.keys().collect::<Vec<_>>(), ["bar", "baz"]);
        assert_eq!((cfg.off, cfg.text), (vec!["ab/x".to_string()], vec![]));
        assert!(std::fs::read_to_string(&p).unwrap().starts_with("# mine\n"));
        assert!(forget(&p, "nobody").is_ok());
    }

    #[test]
    fn a_stale_choice_counts_as_none_in_the_claim_and_in_settings_alike() {
        let all = [plugin("a", FOO), plugin("b", FOO)];
        for stale in [("pdf", "gone/x"), ("pdf", "b/foo"), ("pdf", "a/other")] {
            let mut cfg = PluginsConfig::default();
            cfg.types.insert(stale.0.into(), stale.1.into());
            // "b/foo" stale by being turned off.
            cfg.off.push("b/foo".into());
            assert!(claim_in(&all, &cfg, "x.pdf", || "pdf", || BINARY.to_vec()).is_none(), "{stale:?}: Coxswain's own PDF viewer");
            let types = file_types_in(&all, &cfg);
            let pdf = types.iter().find(|t| t.key == "pdf").unwrap();
            assert_eq!((pdf.chosen.as_deref(), pdf.shown_by.as_str()), (None, COXSWAIN), "{stale:?}");
        }
    }

    #[test]
    fn magic_is_read_only_when_a_read_may_take_the_file() {
        let all = [plugin("m", MAGIC)];
        let cfg = PluginsConfig::default();
        assert!(claim_in(&all, &cfg, "noext", || "text", || BINARY.to_vec()).is_some());
        assert!(claim_in(&all, &cfg, "noext", || "text", || b"BAR!\0".to_vec()).is_none());
        // Coxswain's own: the bytes are never read.
        assert!(claim_in(&all, &cfg, "x.pdf", || "pdf", || panic!("read")).is_none());
        let foo = [plugin("a", FOO)];
        assert!(claim_in(&foo, &cfg, "x.txt", || panic!("asked"), || panic!("read")).is_none());
    }

    #[test]
    fn file_types_say_what_shows_each_and_the_conflicts() {
        let all = [plugin("a", FOO), plugin("b", &format!("{FOO}{MAGIC}"))];
        let mut cfg = PluginsConfig::default();
        let types = file_types_in(&all, &cfg);
        let foo = types.iter().find(|t| t.key == "foo").unwrap();
        assert_eq!((foo.shown_by.as_str(), foo.conflict, foo.parts.len()), ("a/foo", true, 2));
        assert_eq!(foo.parts[0].1, "a reader (a): Foo", "the id beside the name");
        let pdf = types.iter().find(|t| t.key == "pdf").unwrap();
        assert_eq!((pdf.own, pdf.shown_by.as_str(), pdf.conflict), (Some("pdf"), COXSWAIN, false));
        assert!(types.iter().any(|t| t.by_bytes && t.key == "b/m"));
        cfg.types.insert("foo".into(), "b/foo".into());
        let types = file_types_in(&all, &cfg);
        let foo = types.iter().find(|t| t.key == "foo").unwrap();
        assert_eq!((foo.shown_by.as_str(), foo.conflict), ("b/foo", false));
    }

    #[test]
    fn readers_follow_what_the_claim_gives_each_part() {
        let all = [plugin("a", &format!("{FOO}{MAGIC}"))];
        let keys = |cfg: &PluginsConfig| readers_in(&all, cfg).into_iter().map(|r| r.key).collect::<Vec<_>>();
        let none = PluginsConfig::default();
        // .pdf is Coxswain's; .foo's files without text only; the magic read's too.
        assert_eq!(keys(&none), ["readers.plugin.a/foo.foo.bin", "readers.plugin.a/m.*.bin"]);
        let mut cfg = PluginsConfig::default();
        cfg.types.insert("pdf".into(), "a/foo".into());
        cfg.text.push("a/foo".into());
        assert_eq!(keys(&cfg), ["readers.plugin.a/foo.foo.all", "readers.plugin.a/foo.pdf.all", "readers.plugin.a/m.*.bin"]);
        cfg.off.push("a/m".into());
        cfg.types.insert("foo".into(), COXSWAIN.into());
        assert_eq!(keys(&cfg), ["readers.plugin.a/foo.pdf.all"]);
    }

    #[test]
    fn choices_are_written_and_taken_back() {
        let d = crate::pictures::tests::folder("plugin-choices");
        let p = d.join("config.toml");
        std::fs::write(&p, "# mine\ntheme = \"cyber\"\n").unwrap();
        assert_eq!(set_choice(&p, "foo", "a/foo").unwrap().plugins.types.get("foo").map(String::as_str), Some("a/foo"));
        for (ext, value) in [("../x", "a/foo"), ("Foo", "a/foo"), ("foo", "a"), ("foo", "a/B"), ("foo", "../x"), ("foo", "a/b/c")] {
            assert!(set_choice(&p, ext, value).is_err(), "{ext} {value}");
        }
        assert!(set_part(&p, "a", false).is_err() && set_part(&p, "x\"y/z", false).is_err() && set_text(&p, "a", true).is_err());
        assert_eq!(set_text(&p, "a/sh", true).unwrap().plugins.text, ["a/sh"]);
        assert!(set_text(&p, "a/sh", false).unwrap().plugins.text.is_empty());
        assert_eq!(set_part(&p, "a/foo", false).unwrap().plugins.off, ["a/foo"]);
        assert_eq!(set_part(&p, "b/x", false).unwrap().plugins.off, ["a/foo", "b/x"]);
        assert_eq!(set_part(&p, "a/foo", true).unwrap().plugins.off, ["b/x"]);
        assert!(set_choice(&p, "foo", "").unwrap().plugins.types.is_empty());
        let text = std::fs::read_to_string(&p).unwrap();
        assert!(text.starts_with("# mine\ntheme = \"cyber\"\n"), "{text}");
    }
}
