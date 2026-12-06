//! Settings → Plugins (#1200): the installed plugins, Install from file, Remove, and which
//! plugin shows which type of file. A build with the `plugins` feature only (#863).

use crate::{Ctx, Res, UiConfig};
use coxswain_core::config::Config;
use coxswain_core::plugins::install::{self, Field, Package};
use coxswain_core::plugins::registry::{self, FileType, Listed};
use serde::Serialize;
use std::path::PathBuf;
use std::sync::Mutex;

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
    fn put(&mut self, t: T) -> u64 {
        self.next += 1;
        self.held = Some((self.next, t));
        self.next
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
    fn cancel(&mut self) {
        self.held = None;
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

/// Settings closed: the search helper starts again when a plugin changed meanwhile.
#[tauri::command]
pub fn plugins_done(ctx: tauri::State<Ctx>) {
    if CHANGED.swap(false, std::sync::atomic::Ordering::Relaxed) {
        ctx.index.restart();
    }
}

#[tauri::command(async)]
pub fn plugins_list(ctx: tauri::State<Ctx>) -> Plugins {
    let cfg = ctx.cfg().plugins.clone();
    let (plugins, errors) = registry::list(&cfg);
    Plugins { plugins, errors, types: registry::file_types(&cfg), folder: install::folder() }
}

#[derive(Serialize)]
pub struct Shown {
    /// What *Install* names to install this package.
    token: u64,
    fields: Vec<Field>,
    /// A separate program: shown with the trust warning.
    program: bool,
    /// The version installed already, if one is.
    old: Option<String>,
}

/// *Install from file*: the package at `path` (its folder or its plugin.toml; `~` and a path
/// relative to `base`, the active pane's folder, as typed) read, checked and loaded, its
/// manifest to show. Nothing is installed yet.
#[tauri::command(async)]
pub fn plugin_show(path: String, base: PathBuf) -> Res<Shown> {
    SHOWN.lock().map_err(|e| e.to_string())?.cancel();
    let pkg = Package::read(&install::resolve(&path, &base))?;
    pkg.load()?;
    let m = &pkg.manifest;
    let old = install::installed(&m.id).map(|r| r.map_or_else(|_| "?".into(), |(o, _)| o.version));
    let (fields, program) = (pkg.shown(), m.kind == coxswain_core::plugins::manifest::Kind::Program);
    let token = SHOWN.lock().map_err(|e| e.to_string())?.put(pkg);
    Ok(Shown { token, fields, program, old })
}

/// *Install* (or *Replace*) of the package `plugin_show` gave `token` for. Returns its folder.
#[tauri::command(async)]
pub fn plugin_install(token: u64, replace: bool) -> Res<PathBuf> {
    let pkg = SHOWN.lock().map_err(|e| e.to_string())?.take(token).ok_or_else(|| coxswain_core::t!("plugin.cancelled"))?;
    let at = pkg.install(replace)?;
    changed();
    Ok(at)
}

/// *Cancel* after *Show what it is*: nothing waits to be installed.
#[tauri::command]
pub fn plugin_cancel() {
    if let Ok(mut s) = SHOWN.lock() {
        s.cancel();
    }
}

#[derive(Serialize)]
pub struct Removed {
    cfg: UiConfig,
    /// Removed, but its choices could not be taken out of config.toml: why.
    warning: Option<String>,
}

/// *Remove*: the plugin's own folder and everything in it, nothing else; then its choices
/// (`registry::forget`), so none comes back for another plugin installed under that id.
#[tauri::command(async)]
pub fn plugin_remove(id: String, ctx: tauri::State<Ctx>) -> Res<Removed> {
    install::remove(&id)?;
    changed();
    let warning = match config_path().and_then(|p| registry::forget(&p, &id)) {
        Ok(cfg) => {
            *ctx.cfg.write().map_err(|e| e.to_string())? = cfg;
            None
        }
        Err(e) => Some(e),
    };
    Ok(Removed { cfg: crate::get_config(ctx)?, warning })
}

fn saved(cfg: Config, ctx: tauri::State<Ctx>) -> Res<UiConfig> {
    *ctx.cfg.write().map_err(|e| e.to_string())? = cfg;
    changed();
    crate::get_config(ctx)
}

fn config_path() -> Res<PathBuf> {
    Config::path().ok_or_else(|| coxswain_core::t!("err.no_config_folder"))
}

/// File types: `ext` shown by `value` (`id/read`, `coxswain`, or "" for no choice).
#[tauri::command(async)]
pub fn plugin_choose(ext: String, value: String, ctx: tauri::State<Ctx>) -> Res<UiConfig> {
    saved(registry::set_choice(&config_path()?, &ext, &value)?, ctx)
}

/// Whether a part of a plugin (`id/read`) also takes files that are text.
#[tauri::command(async)]
pub fn plugin_text(part: String, on: bool, ctx: tauri::State<Ctx>) -> Res<UiConfig> {
    saved(registry::set_text(&config_path()?, &part, on)?, ctx)
}

/// A part of a plugin (`id/read`) turned on or off.
#[tauri::command(async)]
pub fn plugin_part(part: String, on: bool, ctx: tauri::State<Ctx>) -> Res<UiConfig> {
    saved(registry::set_part(&config_path()?, &part, on)?, ctx)
}


/// The plugin that shows the file at `path`, if one does (#1199): the preview asks it of every
/// file the cursor comes to, so it reads the file's first bytes only when a plugin may take it.
#[tauri::command(async)]
pub fn plugin_claims(path: PathBuf) -> Option<String> {
    crate::here(&path).ok()?;
    registry::claim(&path).map(|c| c.manifest.name)
}

/// What the desktop app draws of a plugin's result at most: the rest is counted, not sent.
const ROWS: usize = 200;
const NODES: usize = 2000;
const MOVES: usize = 2000;
const TEXT: usize = 1 << 20;

/// One plugin run at a time; a request for a file the user has left by then is not run.
static RUN: Mutex<()> = Mutex::new(());
static WANTED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// The file at `path` through the plugin that claims it: what the preview draws, cut to what
/// a pane shows (`ROWS`, `NODES`, `MOVES`, `TEXT`, each with how much more there is). `wanted`
/// is the preview's count of files asked for: a run asked for a file the cursor has left since
/// is not started ("stale"). On the blocking pool, one at a time.
#[tauri::command]
pub async fn plugin_preview(path: PathBuf, wanted: u64) -> Res<serde_json::Value> {
    use std::sync::atomic::Ordering;
    WANTED.store(wanted, Ordering::Relaxed);
    crate::blocking(move || {
        let _one = RUN.lock().unwrap_or_else(|e| e.into_inner());
        if WANTED.load(Ordering::Relaxed) != wanted {
            return Err("stale".into());
        }
        shown(&path)
    })
    .await
}

fn shown(path: &std::path::Path) -> Res<serde_json::Value> {
    use coxswain_core::plugins::content::{self, Content};
    use serde_json::json;
    crate::here(path)?;
    let c = registry::claim(path).ok_or_else(|| coxswain_core::t!("plugins.none_claims"))?;
    let named = |e: String| format!("{}: {e}", content::line(&c.manifest.name));
    let p = coxswain_core::plugins::run::preview(path, &c).map_err(|e| named(e.to_string()))?;
    let line = content::line;
    let lines = |v: &[String], n: usize| v.iter().take(n).map(|s| line(s)).collect::<Vec<_>>();
    let content = match &p.content {
        Content::Text(t) => {
            let t = content::shown(t);
            let cut = (0..=TEXT.min(t.len())).rev().find(|&i| t.is_char_boundary(i)).unwrap_or(0);
            json!({ "kind": "text", "text": &t[..cut], "more": t[cut..].lines().count() })
        }
        Content::Table(t) => json!({ "kind": "table", "columns": lines(&t.columns, usize::MAX), "rows": t.rows.iter().take(ROWS).map(|r| lines(r, usize::MAX)).collect::<Vec<_>>(), "total": t.total.unwrap_or(t.rows.len() as u64) }),
        Content::Tree(n) => json!({ "kind": "tree", "nodes": n.iter().take(NODES).map(|n| json!({ "depth": n.depth, "label": line(&n.label), "detail": line(&n.detail) })).collect::<Vec<_>>(), "more": n.len().saturating_sub(NODES) }),
        Content::Picture(pic) => {
            // An SVG is drawn here into a PNG: no SVG a plugin wrote reaches the page.
            let png = content::picture_png(pic).map_err(|e| named(coxswain_core::t!("plugins.svg_bad", "why" => e)))?;
            json!({ "kind": "picture", "url": format!("data:image/png;base64,{}", content::base64(&png)), "alt": line(&pic.alt) })
        }
        // Each position's squares as one base64 string: a list of numbers would be ten times larger.
        Content::Game(g) => json!({ "kind": "game", "fields": g.fields.iter().map(|f| (line(&f.name), line(&f.value))).collect::<Vec<_>>(), "pieces": lines(&g.pieces, usize::MAX), "moves": lines(&g.moves, MOVES), "moves_total": g.moves.len(), "positions": g.positions.iter().map(|b| json!({ "files": b.files, "ranks": b.ranks, "squares": content::base64(&b.squares) })).collect::<Vec<_>>() }),
    };
    Ok(json!({ "plugin": line(&c.manifest.name), "version": c.manifest.version, "title": line(&p.title), "content": content }))
}

#[cfg(test)]
mod tests {
    use super::Pending;

    #[test]
    fn only_the_token_shown_last_installs_and_only_once() {
        let mut p = Pending::new();
        let a = p.put("a");
        let b = p.put("b");
        assert_eq!(p.take(a), None, "an older show is worth nothing");
        assert_eq!(p.take(b), Some("b"));
        assert_eq!(p.take(b), None, "taken once");
        let c = p.put("c");
        p.cancel();
        assert_eq!(p.take(c), None, "cancelled");
        let d = p.put("d");
        assert_eq!(p.take(d + 1), None);
        assert_eq!(p.take(d), Some("d"), "a wrong token leaves it waiting");
    }
}
