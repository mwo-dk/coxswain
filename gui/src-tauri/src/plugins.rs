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
const COLUMNS: usize = 64;
const NODES: usize = 2000;
const MOVES: usize = 2000;
const TEXT: usize = 1 << 20;
/// A cell, a tree label or detail, a field's value: cut to this, marked "…".
const CELL: usize = 1024;
/// A picture is sent only up to this: the web view decodes a PNG to 4 bytes a pixel.
const PICTURE_PIXELS: u64 = 16_000_000;
const PICTURE_BYTES: usize = 8 << 20;

/// One plugin run at a time; a run asked for a file the cursor has left by then is not started.
/// A plugin is loaded (compiled, when its code is not kept) before its run takes this: one
/// plugin's compile holds no other plugin's preview.
static RUN: Mutex<()> = Mutex::new(());
/// The file the preview asked for last.
static WANTED: Mutex<Option<PathBuf>> = Mutex::new(None);

/// Whether `path` is still the file asked for last: asked of a run once it holds `RUN`.
fn still_wanted(path: &std::path::Path) -> bool {
    WANTED.lock().unwrap_or_else(|e| e.into_inner()).as_deref() == Some(path)
}

/// The file at `path` through the plugin that claims it: what the preview draws, cut to what
/// a pane shows (`ROWS`, `COLUMNS`, `NODES`, `MOVES`, `TEXT`, `CELL`, each with how much more
/// there is). A run asked for a file the cursor has left since is not started ("stale"). On
/// the blocking pool, one run at a time, each plugin loaded before its turn.
#[tauri::command]
pub async fn plugin_preview(path: PathBuf) -> Res<serde_json::Value> {
    *WANTED.lock().unwrap_or_else(|e| e.into_inner()) = Some(path.clone());
    crate::blocking(move || {
        if !still_wanted(&path) {
            return Err("stale".into());
        }
        // A failure is shown by the run below, which finds it kept.
        if crate::here(&path).is_ok()
            && let Some(c) = registry::claim(&path)
        {
            let _ = coxswain_core::plugins::run::loaded(&c);
        }
        let _one = RUN.lock().unwrap_or_else(|e| e.into_inner());
        if !still_wanted(&path) {
            return Err("stale".into());
        }
        shown(&path)
    })
    .await
}

/// A side of a PNG from its IHDR (`check` made sure there is one).
fn png_side(d: &[u8], at: usize) -> u32 {
    d.get(at..at + 4).map_or(0, |b| u32::from_be_bytes(b.try_into().unwrap_or_default()))
}

/// Whether a plugin's PNG is drawn in the preview: at most `PICTURE_PIXELS` (16 bits a sample
/// counting twice) and `PICTURE_BYTES`, and no animation (an `acTL` before the first `IDAT`,
/// told from the chunk headers without decoding).
fn previewable(d: &[u8]) -> bool {
    let pixels = u64::from(png_side(d, 16)) * u64::from(png_side(d, 20)) * if d.get(24) == Some(&16) { 2 } else { 1 };
    if pixels > PICTURE_PIXELS || d.len() > PICTURE_BYTES {
        return false;
    }
    let mut at = 8usize;
    while let Some(head) = at.checked_add(8).and_then(|end| d.get(at..end)) {
        let len = u32::from_be_bytes(head[..4].try_into().unwrap_or_default()) as usize;
        match &head[4..8] {
            b"acTL" => return false,
            b"IDAT" => return true,
            _ => match at.checked_add(12).and_then(|a| a.checked_add(len)) {
                Some(next) => at = next,
                None => return false,
            },
        }
    }
    // No image data: nothing to draw, the plain line says so.
    false
}

/// `s` as one line, cut to `CELL` bytes with "…".
fn cell(s: &str) -> String {
    let l = coxswain_core::plugins::content::line(s);
    if l.len() <= CELL {
        return l;
    }
    let cut = (0..=CELL).rev().find(|&i| l.is_char_boundary(i)).unwrap_or(0);
    format!("{}…", &l[..cut])
}

fn shown(path: &std::path::Path) -> Res<serde_json::Value> {
    use coxswain_core::plugins::content::{self, Content};
    use serde_json::json;
    crate::here(path)?;
    let c = registry::claim(path).ok_or_else(|| coxswain_core::t!("plugins.none_claims"))?;
    let named = |e: String| format!("{}: {e}", content::line(&c.manifest.name));
    let p = coxswain_core::plugins::run::preview(path, &c).map_err(|e| named(e.to_string()))?;
    let cells = |v: &[String], n: usize| v.iter().take(n).map(|s| cell(s)).collect::<Vec<_>>();
    let content = match &p.content {
        Content::Text(t) => {
            let t = content::shown(t);
            let cut = (0..=TEXT.min(t.len())).rev().find(|&i| t.is_char_boundary(i)).unwrap_or(0);
            json!({ "kind": "text", "text": &t[..cut], "more": t[cut..].lines().count() })
        }
        Content::Table(t) => json!({ "kind": "table", "columns": cells(&t.columns, COLUMNS), "more_columns": t.columns.len().saturating_sub(COLUMNS), "rows": t.rows.iter().take(ROWS).map(|r| cells(r, COLUMNS)).collect::<Vec<_>>(), "total": t.total.unwrap_or(t.rows.len() as u64) }),
        Content::Tree(n) => json!({ "kind": "tree", "nodes": n.iter().take(NODES).map(|n| json!({ "depth": n.depth, "label": cell(&n.label), "detail": cell(&n.detail) })).collect::<Vec<_>>(), "more": n.len().saturating_sub(NODES) }),
        // A PNG only (`check` refuses an SVG for now), its header within the contract's caps; the
        // web view's <img> decodes it, nothing else does. A large one is not sent: decoded, a
        // 64-megapixel picture would hold the web view's 256 MB.
        Content::Picture(pic) => {
            let (w, h) = (png_side(&pic.data, 16), png_side(&pic.data, 20));
            if !previewable(&pic.data) {
                let size = format!("PNG · {} · {w}×{h}", coxswain_core::settings::human(pic.data.len() as u64));
                json!({ "kind": "picture", "too_large": size, "alt": cell(&pic.alt) })
            } else {
                json!({ "kind": "picture", "url": format!("data:image/png;base64,{}", content::base64(&pic.data)), "alt": cell(&pic.alt) })
            }
        }
        // Each position's squares as one base64 string: a list of numbers would be ten times larger.
        Content::Game(g) => json!({ "kind": "game", "fields": g.fields.iter().map(|f| (cell(&f.name), cell(&f.value))).collect::<Vec<_>>(), "pieces": cells(&g.pieces, usize::MAX), "moves": cells(&g.moves, MOVES), "moves_total": g.moves.len(), "positions": g.positions.iter().map(|b| json!({ "files": b.files, "ranks": b.ranks, "squares": content::base64(&b.squares) })).collect::<Vec<_>>() }),
    };
    Ok(json!({ "plugin": cell(&c.manifest.name), "version": c.manifest.version, "title": cell(&p.title), "content": content }))
}

#[cfg(test)]
mod tests {
    use super::Pending;

    /// The comparison a run makes once it holds `RUN`: after two asks, the first is stale.
    #[test]
    fn a_file_asked_for_after_another_makes_the_first_stale() {
        let (a, b) = (std::path::PathBuf::from("/x/a.smp"), std::path::PathBuf::from("/x/b.smp"));
        *super::WANTED.lock().unwrap() = Some(a.clone());
        *super::WANTED.lock().unwrap() = Some(b.clone());
        assert!(!super::still_wanted(&a), "the first is stale");
        assert!(super::still_wanted(&b));
        assert_eq!(super::cell(&"x".repeat(2000)).len(), super::CELL + "…".len());
    }

    /// A PNG's header, chunks and size decide whether the preview draws it.
    #[test]
    fn a_large_deep_or_animated_png_is_not_drawn() {
        let png = |w: u32, h: u32, depth: u8, chunks: &[&[u8; 4]]| {
            let mut d = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
            d.extend(w.to_be_bytes());
            d.extend(h.to_be_bytes());
            d.extend([depth, 2, 0, 0, 0, 0, 0, 0, 0]);
            for c in chunks {
                d.extend([0, 0, 0, 0]);
                d.extend(*c);
                d.extend([0, 0, 0, 0]);
            }
            d
        };
        assert!(super::previewable(&png(4000, 4000, 8, &[b"IDAT", b"IEND"])));
        assert!(!super::previewable(&png(4001, 4000, 8, &[b"IDAT"])), "past 16 megapixels");
        assert!(!super::previewable(&png(3000, 3000, 16, &[b"IDAT"])), "16 bits a sample count twice");
        assert!(!super::previewable(&png(10, 10, 8, &[b"tEXt", b"acTL", b"IDAT"])), "animated");
        assert!(super::previewable(&png(10, 10, 8, &[b"IDAT", b"acTL"])), "an acTL after the image data is no animation");
        assert!(!super::previewable(&png(10, 10, 8, &[b"IEND"])), "no image data");
        assert!(!super::previewable(&png(10, 10, 8, &[])), "no image data, no end");
    }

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
