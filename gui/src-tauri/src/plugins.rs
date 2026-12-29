//! Settings → Plugins (#1200): the installed plugins, Install from file, Remove, and which
//! plugin shows which type of file. A build with the `plugins` feature only (#863).

use crate::{blocking, with_ctx, Ctx, Res, UiConfig};
use coxswain_core::config::Config;
use coxswain_core::plugins::install::{self, Package};
use coxswain_core::plugins::registry::{self, FileType, Listed};
use serde::Serialize;
use std::path::PathBuf;
use std::sync::{Mutex, RwLock};

#[derive(Serialize)]
pub struct Plugins {
    plugins: Vec<Listed>,
    /// Folders in the plugins' folder that cannot be read as a plugin, and why.
    errors: Vec<String>,
    types: Vec<FileType>,
    folder: Option<PathBuf>,
}

/// The one thing waiting for a yes, with the token it was shown under: what is taken is what
/// was shown, never read again in between, and a later show or a cancel makes an older token
/// worth nothing.
struct Pending<T> {
    next: u64,
    held: Option<(u64, T)>,
}

impl<T> Pending<T> {
    const fn new() -> Pending<T> {
        Pending { next: 0, held: None }
    }
    /// The token `t` waits under, and what waited before it (as `cancel` gives it back).
    fn put(&mut self, t: T) -> (u64, Option<(u64, T)>) {
        self.next += 1;
        (self.next, self.held.replace((self.next, t)))
    }
    /// What `token` was given for; none when another came since or it was cancelled.
    fn take(&mut self, token: u64) -> Option<T> {
        match self.held.take() {
            Some((at, t)) if at == token => Some(t),
            other => {
                self.held = other;
                None
            }
        }
    }
    /// What waited, given back: dropped once the lock is let go, as a package deletes its
    /// compiled code then.
    #[must_use]
    fn cancel(&mut self) -> Option<(u64, T)> {
        self.held.take()
    }
}

/// The package *Install from file* showed, waiting for *Install*.
static SHOWN: Mutex<Pending<Package>> = Mutex::new(Pending::new());

/// A plugin installed, removed or chosen since Settings opened: the search helper starts again
/// once, when Settings closes (`plugins_done`), so Find and Ask read with what shows each type.
static CHANGED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn changed() {
    CHANGED.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// The package shown is let go (its compiled code too, `Package`'s drop).
fn let_go() -> Res<()> {
    let held = SHOWN.lock().map_err(|e| e.to_string())?.cancel();
    drop(held);
    Ok(())
}

/// Settings closed: a package shown and not installed is let go, and the search helper starts
/// again when a plugin changed meanwhile.
#[tauri::command]
pub async fn plugins_done(app: tauri::AppHandle) -> Res<()> {
    with_ctx(app, move |ctx| {
        let _ = let_go();
        if CHANGED.swap(false, std::sync::atomic::Ordering::Relaxed) {
            ctx.index.restart();
        }
        Ok(())
    })
    .await
}

#[tauri::command]
pub async fn plugins_list() -> Res<Plugins> {
    blocking(move || {
        let cfg = registry::now();
        let (plugins, errors) = registry::list(&cfg);
        Ok(Plugins { plugins, errors, types: registry::file_types(&cfg), folder: install::folder() })
    })
    .await
}

#[derive(Serialize)]
pub struct Shown {
    /// What *Install* names to install this package.
    token: u64,
    /// Each field: its id, label, value, and what the installed version says when that differs.
    fields: Vec<(&'static str, String, String, Option<String>)>,
    /// What the user should know before the yes, a sentence each.
    warnings: Vec<String>,
    /// A separate program: shown with the trust warning.
    program: bool,
    /// The version installed already, if one is.
    old: Option<String>,
}

/// *Install from file*: the package at `path` (its folder or its plugin.toml; `~` and a path
/// relative to `base`, the active pane's folder, as typed) read, checked and loaded, its
/// manifest to show. Nothing is installed yet.
#[tauri::command]
pub async fn plugin_show(path: String, base: PathBuf) -> Res<Shown> {
    blocking(move || {
        let_go()?;
        let pkg = Package::read(&install::resolve(&path, &base))?;
        pkg.load()?;
        let install::Asked { old, fields, warnings } = pkg.asked(&registry::now());
        let program = pkg.manifest.kind == coxswain_core::plugins::manifest::Kind::Program;
        let (token, older) = SHOWN.lock().map_err(|e| e.to_string())?.put(pkg);
        drop(older);
        Ok(Shown { token, fields, warnings, program, old })
    })
    .await
}

/// *Install* (or *Replace*) of the package `plugin_show` gave `token` for: where it was put.
#[tauri::command]
pub async fn plugin_install(token: u64, replace: bool) -> Res<PathBuf> {
    blocking(move || {
        let pkg = SHOWN.lock().map_err(|e| e.to_string())?.take(token).ok_or_else(|| coxswain_core::t!("plugin.cancelled"))?;
        let at = pkg.install(replace, Some(&config_path()?))?;
        changed();
        Ok(at)
    })
    .await
}

/// *Cancel* after *Show what it is*: nothing waits to be installed.
#[tauri::command]
pub async fn plugin_cancel() -> Res<()> {
    // Letting the package go forgets its compiled code unless installed: the plugins folder.
    blocking(|| {
        let _ = let_go();
        Ok(())
    })
    .await
}

#[derive(Serialize)]
pub struct Removed {
    cfg: UiConfig,
    /// Removed, but its choices could not be taken out of config.toml: why.
    warning: Option<String>,
}

/// *Remove*: the plugin's own folder and everything in it, nothing else; then its choices
/// (`registry::forget`), so none comes back for another plugin installed under that id.
#[tauri::command]
pub async fn plugin_remove(id: String, app: tauri::AppHandle) -> Res<Removed> {
    with_ctx(app, move |ctx| {
        let language_was = coxswain_core::i18n::language();
        install::remove(&id)?;
        changed();
        let warning = match config_path().and_then(|p| registry::forget(&p, &id)) {
            Ok(cfg) => {
                used(cfg, &ctx.cfg)?;
                None
            }
            Err(e) => Some(e),
        };
        Ok(Removed { cfg: crate::ui_changes(ctx, language_was)?, warning })
    })
    .await
}

/// The config just saved, used from now on: the plugins' choices as they were saved, since
/// `registry::now` takes none from a config.toml with a mistake in it.
fn used(cfg: Config, held: &RwLock<Config>) -> Res<()> {
    registry::set(&cfg.plugins);
    *held.write().map_err(|e| e.to_string())? = cfg;
    Ok(())
}

fn saved(cfg: Config, ctx: &Ctx) -> Res<UiConfig> {
    // A plugin's choices leave the language as it is: the page keeps its texts.
    let language = coxswain_core::i18n::language();
    used(cfg, &ctx.cfg)?;
    changed();
    crate::ui_changes(ctx, language)
}

fn config_path() -> Res<PathBuf> {
    Config::path().ok_or_else(|| coxswain_core::t!("err.no_config_folder"))
}

/// File types: `ext` shown by `value` (`id/read`, `coxswain`, or "" for no choice).
#[tauri::command]
pub async fn plugin_choose(ext: String, value: String, app: tauri::AppHandle) -> Res<UiConfig> {
    with_ctx(app, move |ctx| saved(registry::set_choice(&config_path()?, &ext, &value)?, ctx)).await
}

/// Whether a part of a plugin (`id/read`) also takes files that are text.
#[tauri::command]
pub async fn plugin_text(part: String, on: bool, app: tauri::AppHandle) -> Res<UiConfig> {
    with_ctx(app, move |ctx| saved(registry::set_text(&config_path()?, &part, on)?, ctx)).await
}

/// Whether the program plugin `id` is trusted to run without a sandbox, with the user's rights
/// (the app asked first when `on`).
#[tauri::command]
pub async fn plugin_trust(id: String, on: bool, app: tauri::AppHandle) -> Res<UiConfig> {
    with_ctx(app, move |ctx| saved(registry::set_trust(&config_path()?, &id, on)?, ctx)).await
}

/// A part of a plugin (`id/read`) turned on or off.
#[tauri::command]
pub async fn plugin_part(part: String, on: bool, app: tauri::AppHandle) -> Res<UiConfig> {
    with_ctx(app, move |ctx| saved(registry::set_part(&config_path()?, &part, on)?, ctx)).await
}


/// The plugin that shows the file at `path`, if one does (#1199): the preview asks it of every
/// file the cursor comes to, so it reads the file's first bytes only when a plugin may take it.
#[tauri::command]
pub async fn plugin_claims(path: PathBuf) -> Res<Option<String>> {
    blocking(move || Ok(crate::here(&path).ok().and_then(|()| registry::claim(&path)).map(|c| c.manifest.name))).await
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A mistake elsewhere in config.toml does not keep a choice just saved from being used: a
    /// part turned off is off at once, and a removed plugin's choices do not wait for the next
    /// one of its id.
    #[test]
    fn a_choice_saved_beside_a_mistake_is_used() {
        let path = config_path().unwrap();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "folder_sizes = \"oops\"\n\n[plugins]\ntext = [\"foo/foo\"]\n\n[plugins.types]\nfoo = \"foo/foo\"\n").unwrap();
        let start = Config::load().unwrap();
        let held = RwLock::new(start.clone());
        registry::set(&start.plugins);
        let off = registry::set_part(&path, "foo/foo", false).map(|cfg| used(cfg, &held).map(|()| registry::now()));
        let gone = registry::forget(&path, "foo").map(|cfg| used(cfg, &held).map(|()| registry::now()));
        std::fs::remove_file(&path).unwrap();
        registry::set(&Default::default());
        assert!(!start.refused.is_empty() && start.plugins.types.len() == 1, "{:?}", start.refused);
        let off = off.unwrap().unwrap();
        assert_eq!((off.off, off.text), (vec!["foo/foo".to_string()], vec!["foo/foo".to_string()]));
        let gone = gone.unwrap().unwrap();
        assert!(gone.types.is_empty() && gone.text.is_empty() && gone.off.is_empty(), "{gone:?}");
    }

    #[test]
    fn only_the_token_shown_last_installs_and_only_once() {
        let mut p = Pending::new();
        let a = p.put("a").0;
        let (b, older) = p.put("b");
        assert_eq!(older, Some((a, "a")), "given back to be dropped");
        assert_eq!(p.take(a), None, "an older show is worth nothing");
        assert_eq!(p.take(b), Some("b"));
        assert_eq!(p.take(b), None, "taken once");
        let c = p.put("c").0;
        assert!(p.cancel().is_some());
        assert_eq!(p.take(c), None, "cancelled");
        let d = p.put("d").0;
        assert_eq!(p.take(d + 1), None);
        assert_eq!(p.take(d), Some("d"), "a wrong token leaves it waiting");
    }
}
