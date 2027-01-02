//! Coxswain GUI: Tauri commands over coxswain-core. The Svelte side owns all UI state except what
//! persists (session, favorites, tags, notes), which lives in `coxswain_core::state`.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

// OpenBSD's malloc makes threads wait on its locks, so the threaded readers (the games table, the
// position index) gained little from more threads there (#1090). C libraries (GTK, SQLite) keep
// the system's malloc: mimalloc does not override it.
#[cfg(target_os = "openbsd")]
#[global_allocator]
static ALLOCATOR: mimalloc::MiMalloc = mimalloc::MiMalloc;

use coxswain_core::config::{color_to_rgb, Action, Config, Glyphs, GuiConfig};
use coxswain_core::fs::{self as bfs, Entry, SortKey};
use coxswain_core::icons::{self, Icon};
use coxswain_core::helper::{self, Client};
use coxswain_core::index::State;
use coxswain_core::rename::{self, Flags, Planned};
use coxswain_core::undo::{History, Kind as UndoKind, Op, Record};
use coxswain_core::state::{AppState, FavoriteGroup};
use coxswain_core::git;
use coxswain_core::history;
use serde::Serialize;
use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use tauri::{Emitter, Manager};

mod asset;
#[cfg(any(target_os = "macos", test))]
mod quit_gate;
mod attrs;
mod blocks;
mod folders_sync;
#[cfg(feature = "games")]
mod chess;
mod compare;
#[cfg(feature = "plugins")]
mod plugins;
mod convert;
mod ebook;
mod preview;
mod replace;
mod runs;
mod work;
mod remote;
mod page_scripts;
mod plugin_page;
mod sealed;
mod sealed_check;
#[cfg(any(target_os = "linux", target_os = "dragonfly", target_os = "freebsd", target_os = "openbsd", target_os = "netbsd"))]
mod media_limits;
mod names;
mod tabs;
mod viruses;

pub struct Ctx {
    /// Replaced when Settings are saved.
    cfg: std::sync::RwLock<Config>,
    index: Arc<Client>,
    start: [PathBuf; 2],
    /// `start` was named on the command line, not taken from where the app was started.
    start_named: bool,
    /// `--duplicates <folders>`: open the duplicate finder on these folders at start.
    duplicates: Option<Vec<PathBuf>>,
    /// `--settings[=section]`: open the Settings window at start, at that section ("" for the top).
    open_settings: Option<String>,
    state: Mutex<AppState>,
    /// The first start: the first-run guide opens.
    guide: bool,
    /// Folders shown in the panes, watched so they reread themselves: those asked for, and
    /// those of them watched (`fs::watch_dirs`).
    asked: Mutex<Vec<PathBuf>>,
    watched: Mutex<Vec<PathBuf>>,
    watcher: Mutex<Option<coxswain_core::DirWatcher>>,
    /// What Coxswain last put on the clipboard, and whether it was a cut.
    clip: Mutex<(Vec<PathBuf>, bool)>,
    /// The running duplicate scan's progress, if any.
    dupes: Mutex<Option<Arc<coxswain_core::dupes::Progress>>>,
    /// Space: the walk running, if any, and the tree it made last.
    space_walk: Mutex<Option<Arc<coxswain_core::space::Progress>>>,
    space: Arc<Mutex<SpaceTree>>,
    sizer: Arc<coxswain_core::sizes::Sizer>,
    /// The model download for search by meaning, while one runs or has failed.
    meaning: runs::Downloads,
    /// The download of a built-in chat model (its `ask_model`), while one runs or has failed.
    chat: runs::Downloads,
    /// The stop flag of each tab's background measuring.
    measuring: Mutex<std::collections::HashMap<String, Arc<std::sync::atomic::AtomicBool>>>,
    /// Which Ask may still write its answer; a new question or Stop moves it on.
    asking: Arc<std::sync::atomic::AtomicU64>,
    /// What Ctrl+Z undoes, the newest last; for this run.
    pub(crate) undo: Mutex<History>,
    /// The Stop of the file operations started since the last Stop: the one running and those
    /// waiting their turn, which a Stop keeps from starting. Replaced by each Stop.
    job_stop: Mutex<Arc<std::sync::atomic::AtomicBool>>,
    /// File operations run one at a time, in the order they were asked for.
    job_turn: tauri::async_runtime::Mutex<()>,
    /// The app, set at start: what tells the window that sizes changed.
    app: std::sync::OnceLock<tauri::AppHandle>,
    /// Pick mode (`--pick`): what is asked for, and the stream the paths go to (the original
    /// standard output; none with `--pick=FILE`).
    pick: Option<coxswain_core::pick::Request>,
    pick_out: Mutex<Option<std::fs::File>>,
}

/// Pick mode: something was chosen, so the exit status is 0, not cancelled's 1.
static PICKED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

impl Ctx {
    /// Keep what can be undone of an operation, done now: the folders it changed are measured again.
    pub(crate) fn remember(&self, rec: Record) {
        self.changed(&rec.touched());
        if let Ok(mut h) = self.undo.lock() {
            h.push(rec);
        }
    }

    /// These were added, removed or written by an operation that has ended: every folder they
    /// are in loses its remembered size, here and in the window (`sizes-changed`), which
    /// measures those again. A measure taken while it ran would show a size halfway.
    fn changed(&self, paths: &[PathBuf]) {
        paths.iter().for_each(|p| self.sizer.forget(p));
        if let Some(app) = self.app.get() {
            let _ = app.emit("sizes-changed", paths);
        }
    }

    pub fn cfg(&self) -> std::sync::RwLockReadGuard<'_, Config> {
        self.cfg.read().unwrap_or_else(|e| e.into_inner())
    }

    /// Change the persisted state and save it right away (the file is small).
    fn edit<T>(&self, f: impl FnOnce(&mut AppState) -> T) -> Res<T> {
        self.edit_if(|st| (f(st), true))
    }

    /// The state as the file has it now (what the terminal app wrote since too), unchanged.
    fn fresh(&self) -> Res<AppState> {
        self.edit_if(|st| (st.clone(), false))
    }

    /// `edit`, saved only when `f` says it changed something. What others wrote since (the
    /// terminal app, a reset of the hints) is read first, and they wait while this one writes
    /// (`state::write_lock`), so it is not saved over.
    fn edit_if<T>(&self, f: impl FnOnce(&mut AppState) -> (T, bool)) -> Res<T> {
        let mut st = self.state.lock().map_err(|e| e.to_string())?;
        let _held = coxswain_core::state::write_lock();
        st.reload();
        let (out, changed) = f(&mut st);
        if changed {
            st.save().map_err(|e| format!("saving state: {e}"))?;
        }
        Ok(out)
    }
}

type Res<T> = Result<T, String>;

// A command without `async` runs on the main thread, the webview's: everything that reads or
// writes the disk, the clipboard or the config is `async` and runs on the async runtime
// instead, so a slow disk never freezes the window. Its slow part (a disk read, a process to
// wait for) goes through `blocking`, so it does not hold one of the runtime's few workers.
// What needs the main thread (`set_title`, `start_drag`) and what only reads memory stays plain.

#[derive(Serialize)]
struct UiStyle {
    fg: Option<String>,
    bg: Option<String>,
    bold: bool,
}

type UiTheme = BTreeMap<&'static str, UiStyle>;

#[derive(Serialize)]
struct UiConfig {
    /// Canonical key string (as `Key` displays it) -> action name.
    keymap: BTreeMap<String, &'static str>,
    /// Action name -> (label, first key).
    actions: BTreeMap<&'static str, (String, String)>,
    /// The key Find names for its scope (`Config::handy_key`).
    find_key: String,
    /// F2's scripts folder (`<config>/scripts`), there or not.
    scripts_dir: Option<PathBuf>,
    /// Group headings with their actions, in the order F1 and F9 list them.
    groups: Vec<(String, Vec<&'static str>)>,
    /// Every theme, by name, so the GUI can switch live.
    themes: BTreeMap<String, UiTheme>,
    /// Each theme's look (shapes and chrome, see `Theme::look`), by name.
    looks: BTreeMap<String, String>,
    /// Which themes draw the tube (`Theme::crt`), by name.
    crt: BTreeMap<String, bool>,
    glyphs: Glyphs,
    show_hidden: bool,
    folder_sizes: bool,
    confirm_delete: bool,
    /// Pick mode's question for the status line, in the language in use.
    pick_ask: String,
    /// The language in use (resolved from `language`) and whether it is written right to left;
    /// its texts are `strings`.
    language: &'static str,
    rtl: bool,
    /// The config file's raw values, for the Settings window, by option name.
    settings: serde_json::Map<String, serde_json::Value>,
    /// What can leave the machine (`settings::outbound`).
    outbound: Vec<coxswain_core::settings::Out>,
    /// The server search by meaning and Ask use (`settings::server_url`).
    server_url: String,
    /// The host the text of the user's files goes to for meaning, and the one Ask's questions go
    /// to, when not this machine: a server elsewhere, or the cloud an Ollama here sends a model on to.
    meaning_leaves: Option<String>,
    ask_leaves: Option<String>,
    /// The host the built-in models are downloaded from, and what to know beside *Model mirror*.
    hub_host: String,
    mirror_note: Option<String>,
    /// The search level the settings make (none for a mix), and each level's costs.
    level: Option<coxswain_core::settings::Level>,
    levels: Vec<(coxswain_core::settings::Level, Vec<coxswain_core::settings::Badge>)>,
    /// Each option's cost badges with the settings as they are, by option name.
    badges: std::collections::BTreeMap<&'static str, Vec<coxswain_core::settings::Badge>>,
    gui: GuiConfig,
    /// Settings → Modules: each module, its line and whether it is on.
    modules: Vec<coxswain_core::modules::Row>,
    /// The first-run guide's keys.
    guide_keys: Vec<(String, String)>,
    /// Step 1's line on the action menu and right-clicks.
    guide_menu: String,
    guide_features: String,
    /// The guide's steps by number, in order: the images step only with a container tool.
    guide_steps: Vec<usize>,
    /// Ask's chat model as the user sees it: a built-in one by its name.
    ask_name: String,
    /// The language's texts: in every whole config, and in a reply to a change only when the
    /// change took the language (`ui_changes`): the page keeps them, about 1 MB with German.
    #[serde(skip_serializing_if = "Option::is_none")]
    strings: Option<std::collections::HashMap<String, serde_json::Value>>,
    /// Why video and sound cannot play in the preview here, if they cannot: a sentence in the
    /// language in use, so sent with its texts (null when they can play).
    #[serde(skip_serializing_if = "Option::is_none")]
    media_missing: Option<Option<String>>,
    /// What stays as it is while the app runs: in the whole config (`get_config`) only.
    #[serde(flatten)]
    fixed: Option<UiFixed>,
}

/// The part of `UiConfig` no setting changes, nor the language: tables, endings, where things
/// are. Sent
/// once; the page keeps it.
#[derive(Serialize)]
#[cfg_attr(test, derive(Default))]
struct UiFixed {
    /// The built-in themes, in the order Settings shows them: (name, `theme.group.*` key).
    builtin_themes: Vec<(&'static str, &'static str)>,
    start: [PathBuf; 2],
    start_named: bool,
    duplicates: Option<Vec<PathBuf>>,
    /// Pick mode: what is asked for, its status line, and the actions it refuses.
    pick: Option<coxswain_core::pick::Request>,
    /// The key of Show all (`pick::SHOW_ALL_KEY`).
    pick_key: &'static str,
    pick_refused: Vec<&'static str>,
    /// Start with Settings open, at this section ("" for the top).
    open_settings: Option<String>,
    /// Every language Coxswain has, by region; where to help improve a new translation.
    languages: &'static [coxswain_core::i18n::Language],
    improve_url: &'static str,
    /// What Settings shows: every option with its area and costs, and every name it can be
    /// opened at.
    options: &'static [coxswain_core::settings::Opt],
    sections: Vec<(&'static str, coxswain_core::settings::Area, Option<&'static str>)>,
    /// The server the update check asks, whether or not it is on.
    update_host: String,
    /// Where things are kept.
    paths: Vec<(&'static str, Option<PathBuf>)>,
    config_path: Option<PathBuf>,
    home: PathBuf,
    sep: char,
    version: &'static str,
    /// The most of a song or video read into memory where the web view plays none from the
    /// app's own addresses (`notices::MEDIA_IN_MEMORY`, `Media.svelte`): on Linux and the BSDs
    /// with a WebKitGTK older than 2.54; `None` elsewhere, where nothing is asked.
    media_in_memory: Option<u64>,
    /// The formats Pack offers.
    pack_formats: &'static [coxswain_core::archive::PackFormat],
    /// Every archive ending, and those of archives that take a password (`archive::endings`).
    archive_endings: (Vec<&'static str>, Vec<&'static str>),
    /// Every ending a disk image may have (`disk_image::endings`): `.vhd` and `.img` are checked
    /// by the preview (`preview::archive`) before they are taken for one.
    disk_endings: Vec<&'static str>,
    /// The endings of the old pictures the core reads (`pictures::endings`), without the dot.
    picture_endings: Vec<&'static str>,
    /// What ffmpeg and ImageMagick take (`media`), by kind: `video`, `video_other`, `audio`,
    /// `audio_other`, `heif`, `magick`, `raw`, and `pictures` (what *Convert or edit pictures* takes).
    media_endings: BTreeMap<&'static str, Vec<&'static str>>,
    /// What *Convert video or audio* and *Convert or edit pictures* offer, in their order, as
    /// `media::Op::id`s; `clip:…` and `resize:…` ask for their values.
    media_ops: [Vec<String>; 5],
    /// Geodata's endings (`geo::endings`): `vector`, and `raster` (TIFF, geodata when GDAL says so).
    geo_endings: BTreeMap<&'static str, Vec<&'static str>>,
    /// The endings whose preview a tool makes (`preview_tools::endings`): *Preview with…* takes them.
    ptool_endings: Vec<&'static str>,
    /// Which viewer shows a file (`viewers::rules`), evaluated by `previewKind`.
    viewer_rules: &'static [coxswain_core::viewers::Rule],
    /// What each kind's viewer needs of a file inside an archive (`viewers::reads`).
    viewer_reads: BTreeMap<&'static str, coxswain_core::viewers::Read>,
    /// The module that shows each kind (`modules::of`); a kind of none is always shown.
    viewer_modules: BTreeMap<&'static str, &'static str>,
    /// Open the first-run guide at start; its themes.
    guide: bool,
    guide_themes: [&'static str; 5],
    /// The line that installs each search tool and the icon font here, where Coxswain knows one
    /// (a preview tool's comes with its engines, `preview_engines`).
    installs: BTreeMap<&'static str, Option<String>>,
    /// The trash gives back what went into it, so Ctrl+Z undoes a move to the trash.
    trash_restores: bool,
    /// The endings of recordings whose speech can be transcribed (`transcribe::FORMATS`).
    speech_endings: &'static [&'static str],
    /// Built with plugins (`plugins` feature, #863): Settings shows its Plugins area.
    plugins: bool,
}

impl UiFixed {
    /// Its paths as the page gets them (`names`): one that is no text would keep the whole config
    /// from being sent.
    fn marked(mut self) -> Self {
        let pick = self.pick.iter_mut().flat_map(|r| r.start.iter_mut().chain(&mut r.out));
        let kept = self.paths.iter_mut().filter_map(|(_, p)| p.as_mut());
        for p in self.start.iter_mut().chain(self.duplicates.iter_mut().flatten()).chain(pick).chain(kept).chain(&mut self.config_path).chain([&mut self.home]) {
            *p = names::path(p);
        }
        self
    }
}

fn css(c: &str) -> Option<String> {
    color_to_rgb(c).map(|(r, g, b)| format!("#{r:02x}{g:02x}{b:02x}"))
}

/// The config the page uses, the settings and texts included.
#[tauri::command]
async fn get_config(app: tauri::AppHandle) -> Res<UiConfig> {
    // What is installed is looked up along PATH, the plugins in config.toml: the disk.
    with_ctx(app, ui_config).await
}

/// The whole config: what changes with the settings, the texts and what stays as it is.
fn ui_config(ctx: &Ctx) -> Res<UiConfig> {
    ui_reply(ctx, None)
}

/// The reply to a change of the settings (a save, a preview tool, a plugin's choices): what
/// changes with them, and the texts only when the language is no longer `language_was`. The
/// page keeps the rest from `get_config` (`withChanges` in `app.svelte.js`).
pub(crate) fn ui_changes(ctx: &Ctx, language_was: &str) -> Res<UiConfig> {
    ui_reply(ctx, Some(language_was))
}

fn ui_reply(ctx: &Ctx, language_was: Option<&str>) -> Res<UiConfig> {
    // A copy: a save must not wait while the reply is made.
    let cfg = ctx.cfg().clone();
    // Every way the config is read again ends here: the core's gate follows the page's.
    coxswain_core::modules::set_off(&cfg.modules.off);
    // From config.toml, not `cfg`: the other app may have dropped choices since it was read.
    // None installed: config.toml is not read a second time at each start and each change.
    #[cfg(feature = "plugins")]
    if coxswain_core::plugins::registry::any() {
        coxswain_core::plugins::registry::now();
    }
    ui_from(&cfg, ctx.pick.as_ref(), coxswain_core::i18n::language(), language_was, || UiFixed {
        builtin_themes: coxswain_core::config::Theme::BUILTIN.iter().map(|(name, group, _)| (*name, *group)).collect(),
        start: ctx.start.clone(),
        start_named: ctx.start_named,
        duplicates: ctx.duplicates.clone(),
        pick: ctx.pick.clone(),
        pick_key: coxswain_core::pick::SHOW_ALL_KEY,
        pick_refused: Action::ALL.iter().filter(|a| coxswain_core::pick::changes_files(**a)).map(|a| a.name()).collect(),
        open_settings: ctx.open_settings.clone(),
        languages: coxswain_core::i18n::LANGUAGES,
        improve_url: coxswain_core::i18n::IMPROVE_URL,
        options: coxswain_core::settings::OPTIONS,
        sections: coxswain_core::settings::sections(),
        update_host: coxswain_core::update::host(),
        paths: Config::paths(),
        config_path: Config::path(),
        home: coxswain_core::dirs::home_dir().unwrap_or_default(),
        sep: std::path::MAIN_SEPARATOR,
        version: coxswain_core::update::VERSION,
        media_in_memory: page_plays_blobs().then_some(coxswain_core::notices::MEDIA_IN_MEMORY),
        pack_formats: coxswain_core::archive::PACK_FORMATS,
        archive_endings: coxswain_core::archive::endings(),
        disk_endings: coxswain_core::disk_image::endings(),
        picture_endings: coxswain_core::pictures::endings(),
        media_endings: coxswain_core::media::endings(),
        media_ops: coxswain_core::media::Program::ALL.map(|p| coxswain_core::media::Op::menu(p).iter().map(|o| o.id()).collect()),
        geo_endings: coxswain_core::geo::endings(),
        ptool_endings: coxswain_core::preview_tools::endings(),
        viewer_rules: coxswain_core::viewers::rules(),
        viewer_reads: coxswain_core::viewers::reads_by_kind(),
        viewer_modules: coxswain_core::modules::MODULES.iter().flat_map(|m| m.kinds.iter().map(|k| (*k, m.id))).collect(),
        guide: ctx.guide && ctx.pick.is_none(),
        guide_themes: coxswain_core::guide::THEMES,
        trash_restores: coxswain_core::undo::trash_restores(),
        speech_endings: coxswain_core::transcribe::FORMATS,
        plugins: cfg!(feature = "plugins"),
        installs: ["tesseract", "pdftoppm", "soffice", "gs"].into_iter().map(|p| (p, coxswain_core::tools::install(p))).collect(),
    })
}

/// The page's config from `cfg` in `language`; `fixed` makes what stays as it is, asked for only
/// in the whole config (no `language_was`).
fn ui_from(cfg: &Config, pick: Option<&coxswain_core::pick::Request>, language: &'static str, language_was: Option<&str>, fixed: impl FnOnce() -> UiFixed) -> Res<UiConfig> {
    let server_url = coxswain_core::settings::server_url(&cfg.search);
    let themes = cfg
        .themes
        .iter()
        .map(|(name, t)| {
            let slots = t.slots().into_iter().map(|(n, s)| (n, UiStyle { fg: css(&s.fg), bg: css(&s.bg), bold: s.bold })).collect();
            (name.clone(), slots)
        })
        .collect();
    Ok(UiConfig {
        keymap: cfg.keymap()?.into_iter().map(|(k, a)| (k.to_string(), a.name())).collect(),
        scripts_dir: coxswain_core::user_menu::scripts_dir(),
        find_key: cfg.handy_key(Action::Search).unwrap_or("").to_string(),
        actions: Action::ALL.iter().map(|&a| (a.name(), (a.label(), cfg.key_for(a).unwrap_or("").to_string()))).collect(),
        groups: coxswain_core::config::Group::ALL.iter().map(|g| (g.label(), g.actions().map(Action::name).collect())).collect(),
        themes,
        looks: cfg.themes.iter().map(|(name, t)| (name.clone(), t.look.clone())).collect(),
        crt: cfg.themes.iter().map(|(name, t)| (name.clone(), t.crt)).collect(),
        glyphs: cfg.glyphs(),
        show_hidden: cfg.show_hidden,
        folder_sizes: cfg.folder_sizes,
        confirm_delete: cfg.confirm_delete,
        pick_ask: pick.map(|r| r.ask()).unwrap_or_default(),
        language,
        rtl: coxswain_core::i18n::is_rtl(language),
        settings: coxswain_core::settings::values(&cfg, true),
        outbound: coxswain_core::settings::outbound(&cfg),
        meaning_leaves: coxswain_core::settings::leaves_to(&cfg.search, "meaning_url"),
        ask_leaves: coxswain_core::settings::leaves_to(&cfg.search, "ask_model").or_else(|| coxswain_core::settings::leaves_to(&cfg.search, "ask_code_model")),
        server_url,
        hub_host: coxswain_core::meaning::hub_host_of(&cfg.search),
        mirror_note: coxswain_core::meaning::mirror_note(&cfg.search),
        level: coxswain_core::settings::level(&cfg.search),
        levels: coxswain_core::settings::Level::ALL.iter().map(|l| (*l, l.badges(&cfg.search))).collect(),
        badges: coxswain_core::settings::OPTIONS.iter().map(|o| (o.name, o.badges(&cfg.search))).collect(),
        gui: cfg.gui.clone(),
        modules: coxswain_core::modules::rows(&cfg.modules.off),
        guide_keys: coxswain_core::guide::keys(&cfg),
        guide_menu: coxswain_core::guide::menu_line(&cfg),
        guide_features: coxswain_core::guide::features_line(&cfg),
        guide_steps: coxswain_core::guide::plan(&cfg),
        ask_name: coxswain_core::chat::shown(&cfg.search.ask_model),
        strings: texts(language, language_was),
        fixed: language_was.is_none().then(|| fixed().marked()),
        media_missing: (language_was != Some(language)).then(coxswain_core::tools::media_missing),
    })
}

/// The catalogue of `language`, unless the page has it: it got it in `language_was`.
fn texts(language: &'static str, language_was: Option<&str>) -> Option<std::collections::HashMap<String, serde_json::Value>> {
    (language_was != Some(language)).then(|| coxswain_core::i18n::catalogue(language))
}

// ---------------------------------------------------------------- settings

/// Write the changed settings into config.toml, keeping its comments and layout, then use
/// the new config at once. Returns what changed of the UI config (`ui_changes`: the texts only
/// in a new language).
#[tauri::command]
async fn save_settings(changes: serde_json::Map<String, serde_json::Value>, app: tauri::AppHandle) -> Res<UiConfig> {
    with_ctx(app, move |ctx| {
        let language_was = coxswain_core::i18n::language();
        let cfg = coxswain_core::settings::save(&changes)?;
        // An open games session follows the save (notation, engine).
        blocks::config_saved(&cfg);
        *ctx.cfg.write().map_err(|e| e.to_string())? = cfg;
        // The helper reads its options when it starts: a helper with the new ones takes over.
        if changes.keys().any(|k| coxswain_core::settings::find(k).is_some_and(|o| o.restarts_helper())) {
            ctx.index.restart();
        }
        ui_changes(ctx, language_was)
    })
    .await
}

/// Settings → Previews → Preview tools: how `kind` is made ("local", "container", "off"; ""
/// follows How previews are made), written into config.toml and used at once.
#[tauri::command]
async fn set_preview_tool(kind: String, choice: String, app: tauri::AppHandle) -> Res<UiConfig> {
    with_ctx(app, move |ctx| {
        let path = coxswain_core::config::Config::path().ok_or_else(|| coxswain_core::t!("err.no_config_folder"))?;
        let language_was = coxswain_core::i18n::language();
        let cfg = coxswain_core::preview_tools::set_choice(&path, &kind, &choice)?;
        *ctx.cfg.write().map_err(|e| e.to_string())? = cfg;
        ui_changes(ctx, language_was)
    })
    .await
}

/// Settings → Previews → Chess engines: the known engines, each found or not (only looked
/// for, never run), with the line that installs it.
#[tauri::command]
async fn chess_engines(ctx: tauri::State<'_, Ctx>) -> Res<Vec<coxswain_core::chess::play::Listed>> {
    // Each engine is looked for along PATH: the disk.
    let cfg = ctx.cfg().clone();
    blocking(move || Ok(coxswain_core::chess::play::listed(&cfg))).await
}

/// What *Test engine* read last: the options the next changes are checked against.
static ENGINE_INFO: std::sync::Mutex<Option<coxswain_core::chess::play::EngineInfo>> = std::sync::Mutex::new(None);

/// *Test engine*: runs the chosen engine, reads its name and options, and stops it.
#[tauri::command]
async fn chess_engine_test(ctx: tauri::State<'_, Ctx>) -> Res<coxswain_core::chess::play::EngineInfo> {
    let cfg = ctx.cfg().clone();
    blocking(move || {
        let info = coxswain_core::chess::play::info(&cfg)?;
        *ENGINE_INFO.lock().unwrap_or_else(|e| e.into_inner()) = Some(info.clone());
        Ok(info)
    })
    .await
}

/// One of the tested engine's options set (`value` null: back to the engine's default), or
/// with `reset` all of them; checked, written into config.toml under `[chess.engines]` and
/// used at once. The engine's options as they are now.
#[tauri::command]
async fn chess_engine_set(name: String, value: Option<serde_json::Value>, reset: bool, app: tauri::AppHandle) -> Res<coxswain_core::chess::play::EngineInfo> {
    with_ctx(app, move |ctx| {
        use coxswain_core::chess::play;
        let path = coxswain_core::config::Config::path().ok_or_else(|| coxswain_core::t!("err.no_config_folder"))?;
        let mut held = ENGINE_INFO.lock().unwrap_or_else(|e| e.into_inner());
        let info = held.as_mut().ok_or_else(|| coxswain_core::t!("chess.engine_test_first"))?;
        let cfg = if reset { play::reset_options(&path, &info.key)? } else { play::set_option(&path, info, &name, value.as_ref())? };
        info.refresh(&cfg.chess);
        *ctx.cfg.write().map_err(|e| e.to_string())? = cfg;
        Ok(info.clone())
    })
    .await
}

/// config.toml opened at the table of the chess engine `key`'s options, in the editor.
#[tauri::command]
async fn chess_engine_config(key: String) -> Res<(PathBuf, usize)> {
    blocking(move || coxswain_core::config::Config::prepare_chess_engine(&key)).await
}

/// Settings → Finding files: one line for each part of search, with its next step.
#[tauri::command]
async fn search_status(ctx: tauri::State<'_, Ctx>) -> Res<Vec<coxswain_core::settings::Line>> {
    let (index, cfg, images) = (ctx.index.clone(), ctx.cfg().search.clone(), ctx.cfg().preview.images.clone());
    blocking(move || Ok(coxswain_core::settings::status(&cfg, &index.status(), index.shared(), &coxswain_core::setup::poor(&cfg, false), &images))).await
}

/// What choosing a search level changes; none when the setup guide has to choose a model first.
#[tauri::command]
async fn search_level(level: coxswain_core::settings::Level, ctx: tauri::State<'_, Ctx>) -> Res<Option<serde_json::Map<String, serde_json::Value>>> {
    // Whether the model is installed is looked up in its folder: the disk.
    let search = ctx.cfg().search.clone();
    blocking(move || Ok(coxswain_core::settings::level_changes(level, &search, coxswain_core::meaning::installed_for(&search)))).await
}

// ---------------------------------------------------------------- action menu and hints

/// The entry under the cursor, sent with the page's subject when nothing is marked.
#[derive(serde::Deserialize)]
struct Cursor {
    path: PathBuf,
    is_dir: bool,
}

/// The action menu's subject: `counted`, with marks that were counted while their disk did not
/// answer counted again (`marks`).
fn menu_subject(subject: coxswain_core::menu::Subject, cursor: Option<Cursor>, marks: impl FnOnce() -> Option<coxswain_core::menu::Subject>) -> coxswain_core::menu::Subject {
    let again = subject.by_name && subject.marked > 0 && cursor.is_none();
    match again.then(marks).flatten() {
        Some(now) => subject.with_counts(now),
        None => counted(subject, cursor),
    }
}

/// The page's subject (where it is, the marked entries' counts), with the entry under the cursor
/// counted here as marked ones are (`Subject::counting`): a disk image, a Polyglot book or a
/// model's blob is known by its bytes, so this runs on a blocking thread.
fn counted(subject: coxswain_core::menu::Subject, cursor: Option<Cursor>) -> coxswain_core::menu::Subject {
    match cursor {
        Some(c) => subject.counting(&[&Entry { path: c.path, is_dir: c.is_dir, ..Default::default() }]),
        None => subject,
    }
}

/// The action menu for what is under the cursor: each heading with its actions' names.
#[tauri::command]
async fn action_menu(tab: u64, subject: coxswain_core::menu::Subject, cursor: Option<Cursor>, app: tauri::AppHandle) -> Res<Vec<(String, Vec<&'static str>)>> {
    let tabs = app.clone();
    with_ctx(app, move |ctx| {
        let mut subject = menu_subject(subject, cursor, || tabs.state::<tabs::Tabs>().marked_subject(tab));
        subject.jump = ctx.cfg().type_to_jump(true);
        Ok(coxswain_core::menu::actions(&subject, true).into_iter().map(|(g, v)| (g.label(), v.into_iter().map(Action::name).collect())).collect())
    })
    .await
}

/// The hint for what is under the cursor: its id and text, and the subject as counted, which the
/// page sends back as `last` with the id of the hint on show.
#[tauri::command]
async fn hint(
    subject: coxswain_core::menu::Subject,
    cursor: Option<Cursor>,
    last: Option<(coxswain_core::menu::Subject, String)>,
    app: tauri::AppHandle,
) -> Res<(Option<(&'static str, String)>, coxswain_core::menu::Subject)> {
    with_ctx(app, move |ctx| {
        let subject = counted(subject, cursor);
        // The counts in memory, shared with `hint_once`: state.json is read and written only when
        // one changes (or another app wrote it), not each time the cursor moves.
        let h = coxswain_core::menu::hint(&subject, &ctx.cfg(), last.as_ref().map(|(s, id)| (s, id.as_str())));
        Ok((h, subject))
    })
    .await
}

/// Whether the hint `id` that shows in place (Find's scope) is still to be shown; counted.
#[tauri::command]
async fn hint_once(id: String, app: tauri::AppHandle) -> Res<bool> {
    with_ctx(app, move |ctx| Ok(coxswain_core::menu::once(&id, &ctx.cfg()))).await
}

/// An action ran, from its key or (`via_menu`) from F9 or the action menu: the hint that names
/// its key once it was only ever run from the menu; counted.
#[tauri::command]
async fn action_ran(action: String, via_menu: bool, can_show: bool, app: tauri::AppHandle) -> Res<Option<String>> {
    let Some(a) = coxswain_core::config::Action::ALL.iter().copied().find(|a| a.name() == action) else { return Ok(None) };
    with_ctx(app, move |ctx| Ok(coxswain_core::menu::ran(a, via_menu, can_show, &ctx.cfg()))).await
}

/// F1 → Features: every feature with its keys and questions, filtered by `query`.
#[tauri::command]
async fn features(query: String, app: tauri::AppHandle) -> Res<Vec<coxswain_core::features::Entry>> {
    with_ctx(app, move |ctx| Ok(coxswain_core::features::list(&ctx.cfg(), &query, true))).await
}

/// Settings → *Find a setting*: the options that hold every word of `query` (label,
/// explanation, config.toml key; case and accents aside), with their area and group, as the
/// terminal app finds them.
#[tauri::command]
fn settings_find(query: String) -> Vec<serde_json::Value> {
    coxswain_core::settings::search(&query)
        .into_iter()
        .map(|o| serde_json::json!({ "name": o.name, "area": o.area, "group": o.group().map(|g| g.label()).unwrap_or_default() }))
        .collect()
}

/// "Show me": the feature's docs page on GitHub, in the browser. Only on that click: nothing
/// else in Features reaches the network.
#[tauri::command]
async fn open_docs(id: String) -> Res<String> {
    let url = coxswain_core::features::find(&id).ok_or_else(|| format!("no feature {id}"))?.url();
    let at = url.clone();
    tauri::async_runtime::spawn_blocking(move || bfs::open_default(Path::new(&at)).map_err(|e| e.to_string())).await.map_err(|e| e.to_string())??;
    Ok(url)
}

/// The full guide built in (`manual`): the page to open, the feature's (`feature`) or the index.
/// None when this build has no guide: the page is opened on GitHub in the browser instead.
#[tauri::command]
async fn manual_open(feature: Option<String>) -> Res<Option<String>> {
    use coxswain_core::manual;
    if manual::built() {
        return Ok(Some(feature.and_then(|id| manual::feature(&id)).unwrap_or_else(|| manual::INDEX.to_string())));
    }
    let url = match feature.and_then(|id| coxswain_core::features::find(&id)) {
        Some(f) => f.url(),
        None => format!("{}{}", manual::GITHUB, manual::INDEX),
    };
    tauri::async_runtime::spawn_blocking(move || bfs::open_default(Path::new(&url)).map_err(|e| e.to_string())).await.map_err(|e| e.to_string())??;
    Ok(None)
}

/// The guide's pages in reading order.
#[tauri::command]
fn manual_contents() -> &'static [coxswain_core::manual::Page] {
    coxswain_core::manual::contents()
}

/// A page of the guide: its title and its Markdown, by section.
#[tauri::command]
fn manual_page(path: String) -> Res<serde_json::Value> {
    use coxswain_core::manual;
    manual::text(&path).ok_or_else(|| format!("no page {path}"))?;
    Ok(serde_json::json!({ "path": path, "title": manual::title(&path), "sections": manual::sections(&path) }))
}

/// Where a link on the page `from` goes: a page of the guide, or an address for the browser.
#[tauri::command]
fn manual_follow(from: String, href: String) -> Option<coxswain_core::manual::Link> {
    coxswain_core::manual::follow(&from, &href)
}

/// The lines of the guide that hold every word of `query`.
#[tauri::command(async)]
fn manual_search(query: String) -> Vec<coxswain_core::manual::Hit> {
    coxswain_core::manual::search(&query)
}

/// Who would translate a guide page (*Translate this page*), and why there is none, said once.
#[tauri::command]
async fn manual_translator(app: tauri::AppHandle) -> Res<serde_json::Value> {
    with_ctx(app, move |ctx| {
        let cfg = ctx.cfg().search.clone();
        Ok(serde_json::json!({ "who": coxswain_core::manual::translator(&cfg), "off": coxswain_core::manual::translate_off_notice(&cfg) }))
    })
    .await
}

/// The page's translation into the app's language, made before: each section's.
#[tauri::command]
async fn manual_cached(path: String, app: tauri::AppHandle) -> Res<Option<Vec<String>>> {
    with_ctx(app, move |ctx| {
        // The config's lock let go before the cache is read.
        let model = coxswain_core::manual::model(&ctx.cfg().search);
        Ok(model.and_then(|model| coxswain_core::manual::cached(&path, coxswain_core::i18n::language(), &model)))
    })
    .await
}

/// Bumped to stop the translation being made.
static TRANSLATING: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// The page translated into the app's language by Ask's model, a section's number and its text
/// so far to `on_text` as it comes; every section once done (then kept), none when stopped. A server elsewhere
/// only when it is `sure`, the one the user said yes to sending this page to (#1330).
#[tauri::command]
async fn manual_translate(path: String, sure: Option<String>, on_text: tauri::ipc::Channel<(usize, String)>, ctx: tauri::State<'_, Ctx>) -> Res<Option<Vec<String>>> {
    use coxswain_core::manual::Translator;
    use std::sync::atomic::Ordering;
    let cfg = ctx.cfg().search.clone();
    match coxswain_core::manual::translator(&cfg) {
        Translator::Off => return Err(coxswain_core::t!("manual.translate_off")),
        Translator::Away { host, .. } if sure.as_deref() != Some(&host) => return Err(coxswain_core::manual::send_question(&host, false)),
        _ => {}
    }
    let me = TRANSLATING.fetch_add(1, Ordering::SeqCst) + 1;
    let index = ctx.index.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let lang = coxswain_core::i18n::language();
        coxswain_core::manual::translate(&cfg, &index, &path, lang, |i, so_far| TRANSLATING.load(Ordering::SeqCst) == me && (so_far.is_empty() || on_text.send((i, so_far.to_string())).is_ok()))
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Stop the translation being made.
#[tauri::command]
fn manual_translate_stop() {
    TRANSLATING.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
}

/// A feature tip if one is due (`coxswain_core::tips`): only once it is saved as shown.
#[tauri::command]
async fn tip_next(app: tauri::AppHandle) -> Res<Option<coxswain_core::tips::Tip>> {
    with_ctx(app, move |ctx| {
        let cfg = ctx.cfg().clone();
        ctx.edit_if(|st| {
            let tip = coxswain_core::tips::next(&cfg, st, true, coxswain_core::tips::now());
            let shown = tip.is_some();
            (tip, shown)
        })
    })
    .await
}

/// The tip shown last, for Settings → Overview.
#[tauri::command]
async fn tip_latest(app: tauri::AppHandle) -> Res<Option<coxswain_core::tips::Tip>> {
    with_ctx(app, move |ctx| {
        let cfg = ctx.cfg().clone();
        Ok(coxswain_core::tips::latest(&cfg, &ctx.fresh()?, true, coxswain_core::tips::now()))
    })
    .await
}

/// The silenced tips: id and the feature's title.
#[tauri::command]
async fn tips_silenced(app: tauri::AppHandle) -> Res<Vec<(String, String)>> {
    with_ctx(app, move |ctx| Ok(coxswain_core::tips::silenced(&ctx.fresh()?))).await
}

#[tauri::command]
async fn hints_reset(app: tauri::AppHandle) -> Res<()> {
    with_ctx(app, move |ctx| {
        coxswain_core::menu::forget();
        ctx.edit(|st| st.hints_shown.clear())
    })
    .await
}

// ---------------------------------------------------------------- listing

#[derive(Serialize)]
struct Item {
    #[serde(flatten)]
    entry: Entry,
    icon: Icon,
    #[serde(skip_serializing_if = "Option::is_none")]
    tag: Option<String>,
}

/// What a listing says of its folder, besides the entries.
#[derive(Serialize)]
struct Meta {
    dir: PathBuf,
    has_notes: bool,
    /// The archive the folder is inside, and whether something in it is locked.
    archive: Option<PathBuf>,
    locked: bool,
    /// That archive is a disk image: read-only.
    disk_image: bool,
    /// Inside an archive inside another: read-only, looked into from a copy in the cache.
    nested: bool,
    /// That archive is a container image: its first tag (`container_image::title`).
    image: Option<String>,
    /// The history the folder is in.
    history: Option<HistoryInfo>,
    /// The ZFS snapshot the folder is in, or the list of snapshots it is.
    snapshot: Option<coxswain_core::zfs::At>,
    /// The package whose files the folder lists.
    package: Option<String>,
    /// The folder is the system's bin (`bin`).
    bin: bool,
    /// The folder is in cloud storage (`storage`): read-only, previewed from fetched copies.
    storage: bool,
    /// In cloud storage, a folder listed only in part: what the status line says.
    storage_cut: Option<String>,
    /// Files in it may belong to an installed package (`bsd::packages_here`).
    packages: bool,
    /// In a model store's folder: the model each entry is (`local_models::names`).
    #[serde(skip_serializing_if = "Option::is_none")]
    models: Option<std::collections::HashMap<String, String>>,
}

/// A history being looked into: the file or folder it is of, and the commit looked into.
#[derive(Serialize)]
struct HistoryInfo {
    target: PathBuf,
    /// The folder on disk it leads back to: the target, or the folder holding it.
    base: PathBuf,
    commit: Option<history::Commit>,
    /// A history's commits, the branches or the worktrees (what the list above a commit is).
    view: history::View,
    /// HEAD's commits, every branch's, or those against the upstream.
    scope: history::Scope,
    /// It has scopes to switch between (git's only).
    scoped: bool,
    /// Against the upstream: which, how far ahead and behind, and the last fetch.
    upstream: Option<String>,
}

/// A folder's entries, sorted, and what the listing says of it.
async fn read_listing(dir: PathBuf, show_hidden: bool, sort: SortKey, reverse: bool, ctx: &Ctx) -> Res<(Vec<Entry>, Meta)> {
    // Reading the folder (an archive's, a history's: git) blocks: not on the runtime's workers.
    let (entries, meta) = tauri::async_runtime::spawn_blocking(move || {
        let (mut entries, inside) = bfs::list_lean(&dir, show_hidden).map_err(|e| format!("{}: {e}", dir.display()))?;
        // Gone into an archive: the user asked for it, so its files may be previewed.
        if let Some((archive, _)) = &inside {
            coxswain_core::cloud::ask_for(archive);
        }
        // By size, folders as they are measured are sorted again (the page's `resortSoon`).
        bfs::sort_in(&dir, &mut entries, sort, reverse, &Default::default());
        // By last commit: as the walk git did is known; else by name now, and the page sorts
        // again when `git_last` answers.
        if sort == SortKey::Commit
            && let Some(lasts) = history::last_changes_cached(&dir)
        {
            history::sort_by_last(&mut entries, &lasts, reverse);
        }
        let in_history = history::split(&dir).filter(|_| !dir.is_dir()).map(|at| HistoryInfo { commit: at.commit.as_deref().and_then(|c| history::show(&at.base, c).ok()), upstream: (at.scope == history::Scope::Upstream && at.commit.is_none()).then(|| history::upstream_line(&at.base)).flatten(), scoped: history::scoped(&at.base), target: at.target, base: at.base, view: at.view, scope: at.scope });
        let snapshot = coxswain_core::zfs::at(&dir);
        let package = coxswain_core::bsd::split(&dir).and_then(|f| coxswain_core::bsd::package_of(&f));
        // What the listing says of the folder reads the disk too (an archive's head, a
        // container image's title, the packages and models here).
        let (archive, locked) = inside.map_or((None, false), |(a, locked)| (Some(a), locked));
        let disk_image = archive.as_deref().is_some_and(coxswain_core::archive::read_only);
        let nested = archive.is_some() && coxswain_core::archive::nested_dir(&dir);
        let image = archive.as_deref().filter(|a| coxswain_core::archive::is_image(a)).and_then(coxswain_core::container_image::title);
        let meta = Meta { nested, image, has_notes: false, packages: coxswain_core::bsd::packages_here(&dir), models: coxswain_core::local_models::names(&dir).map(|n| (*n).clone()), bin: coxswain_core::bin::is_bin(&dir), storage: coxswain_core::storage::inside(&dir), storage_cut: coxswain_core::storage::cut(&dir), dir, archive, locked, disk_image, history: in_history, snapshot, package };
        Ok::<_, String>((entries, meta))
    })
    .await
    .map_err(|e| e.to_string())??;
    let mut meta = meta;
    meta.has_notes = ctx.state.lock().map_err(|e| e.to_string())?.notes.contains_key(&meta.dir);
    Ok((entries, meta))
}

/// The stop of the blame or function history being read: a new one stops the one before.
static GIT_LINES: Mutex<Option<Arc<std::sync::atomic::AtomicBool>>> = Mutex::new(None);

fn git_lines_stop() -> Arc<std::sync::atomic::AtomicBool> {
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    if let Some(old) = GIT_LINES.lock().unwrap_or_else(|e| e.into_inner()).replace(stop.clone()) {
        old.store(true, std::sync::atomic::Ordering::Relaxed);
    }
    stop
}

/// Who changed each line of the file at `path` (`blame::blame`).
#[tauri::command]
async fn git_blame(path: PathBuf) -> Res<coxswain_core::blame::Blame> {
    let stop = git_lines_stop();
    tauri::async_runtime::spawn_blocking(move || coxswain_core::blame::blame(&path, &stop).map_err(|e| e.to_string())).await.map_err(|e| e.to_string())?
}

/// The commits that changed the function at `line` (from 0), or lines `line..=to`.
#[tauri::command]
async fn git_line_history(path: PathBuf, text: Option<String>, line: usize, to: usize) -> Res<coxswain_core::blame::History> {
    let stop = git_lines_stop();
    tauri::async_runtime::spawn_blocking(move || {
        let text = match text {
            Some(t) => t,
            // A file too big to blame is followed by its lines alone.
            None if std::fs::metadata(&path).is_ok_and(|m| m.len() > 32 << 20) => String::new(),
            None => String::from_utf8_lossy(&std::fs::read(&path).map_err(|e| e.to_string())?).into_owned(),
        };
        coxswain_core::blame::line_history(&path, &text, line, to, &stop).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Esc while blame or a history is read: it stops.
#[tauri::command]
fn git_lines_cancel() {
    if let Some(s) = GIT_LINES.lock().unwrap_or_else(|e| e.into_inner()).take() {
        s.store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

/// Whether the folder is in a repository blame can ask.
#[tauri::command]
async fn git_lines_here(dir: PathBuf) -> Res<bool> {
    blocking(move || Ok(coxswain_core::blame::in_repository(&dir))).await
}

/// What a folder holds, for its preview: only the counts, not the panel's listing.
#[tauri::command]
async fn dir_summary(dir: PathBuf, show_hidden: bool) -> Res<bfs::Summary> {
    tauri::async_runtime::spawn_blocking(move || bfs::summary(&dir, show_hidden).map_err(|e| format!("{}: {e}", dir.display()))).await.map_err(|e| e.to_string())?
}

/// The entries as the page gets them: with their icon and tag, and without the path when it
/// is `prefix` and the name (see `tabs::Rows::prefix`). A name that is no text comes marked, so
/// that it is never taken for the file it looks like (`names`).
fn to_page(dir: &Path, entries: Vec<Entry>, tag: impl Fn(&Path) -> Option<String>, plain: Option<&Glyphs>) -> (String, Vec<Item>) {
    let joined = dir.join("x").to_string_lossy().into_owned();
    let prefix = joined.strip_suffix('x').unwrap_or_default().to_string();
    let items = entries
        .into_iter()
        .map(|mut e| {
            let tag = tag(&e.path);
            let icon = icons::entry(&e.name, e.is_dir, e.is_symlink, plain);
            if names::odd(&e.path) {
                e.name.push('\0');
            }
            e.path = names::path(&e.path);
            e.origin = names::path(&e.origin);
            if e.path.to_str().and_then(|p| p.strip_prefix(prefix.as_str())) == Some(e.name.as_str()) {
                e.path = PathBuf::new();
            }
            Item { icon, tag, entry: e }
        })
        .collect();
    (prefix, items)
}

#[derive(Serialize)]
struct GitLast {
    /// The commit the map is for: HEAD, or the commit looked into.
    head: String,
    /// `None` when `head` is what the page said it had: the map it has holds.
    lasts: Option<std::sync::Arc<history::Lasts>>,
}

/// The graph column's rows for the commits `from..to` of the history listed at `dir` (`..` is
/// none): worked out as far as the window in view, from what the listing read.
#[tauri::command]
fn history_graph(dir: PathBuf, from: usize, to: usize) -> Vec<coxswain_core::graph::Row> {
    history::graph(&dir, from, to)
}

/// The last commit of each entry of `dir` (a work tree's folder or a history's), as git's one
/// walk over the folder finds it. `None` outside a repository or when switched off.
#[tauri::command]
async fn git_last(dir: PathBuf, have: Option<String>, ctx: tauri::State<'_, Ctx>) -> Res<Option<GitLast>> {
    if !ctx.cfg().git.last_commit {
        return Ok(None);
    }
    tauri::async_runtime::spawn_blocking(move || history::last_changes_since(&dir, have.as_deref(), false).map(|(head, lasts)| GitLast { head, lasts })).await.map_err(|e| e.to_string())
}

#[derive(Serialize)]
struct GitInfo {
    root: PathBuf,
    prompt: String,
    branch: String,
    /// What keeps it: `git`, `jj`, `hg`, `svn`, `cvs`.
    system: &'static str,
    /// File name (direct children of the directory) -> status.
    files: BTreeMap<String, git::FileStatus>,
    /// The status of every entry not in `files`: the folder's own, when it is untracked or
    /// ignored (then so is everything in it).
    all: Option<git::FileStatus>,
    /// The sidebar's repositories, in the order of `[gui] repos_order` (`AppState::repos`).
    recent: Vec<coxswain_core::state::Repo>,
    /// Its system fetches without updating (`remote::fetches`): Fetch is offered.
    fetches: bool,
}

#[tauri::command]
async fn git_status(dir: PathBuf, ctx: tauri::State<'_, Ctx>) -> Res<Option<GitInfo>> {
    // `git status` on a big repository takes a while: not on the async runtime's workers.
    let d = dir.clone();
    let Some(s) = tauri::async_runtime::spawn_blocking(move || git::Status::read(&d)).await.map_err(|e| e.to_string())? else { return Ok(None) };
    let (files, all) = children(&s, &dir);
    // Every listing comes through here: the state file is written only when the repo moves up.
    let moved = ctx.state.lock().map_err(|e| e.to_string())?.recent_repos.first() != Some(&s.root);
    let by_name = ctx.cfg().gui.repos_order != "used";
    let recent = if moved {
        ctx.edit_if(|st| {
            let changed = st.touch_repo(&s.root);
            (st.repos(by_name), changed)
        })?
    } else {
        ctx.state.lock().map_err(|e| e.to_string())?.repos(by_name)
    };
    Ok(Some(GitInfo { prompt: s.prompt(&ctx.cfg().glyphs()), branch: s.summary.branch.clone(), fetches: coxswain_core::remote::fetches(s.summary.system), system: s.summary.system, root: s.root, files, all, recent }))
}

/// What the git line's tooltip and a repository folder's tooltip show, one fact a line: read
/// when hovered, never per listing. `dir` is a repository's own folder, or it has none.
#[tauri::command]
async fn git_facts(dir: PathBuf, ctx: tauri::State<'_, Ctx>) -> Res<Option<Vec<String>>> {
    let g = ctx.cfg().glyphs();
    blocking(move || Ok(git::facts(&dir, &g).map(|f| f.lines()))).await
}

/// Switch to the branch `entry` of the list of branches `dir`: git's message, or why it refused.
#[tauri::command]
async fn git_switch(dir: PathBuf, entry: String) -> Res<String> {
    blocking(move || coxswain_core::branches::switch(&dir, &entry).map_err(|e| e.to_string())).await
}

/// The branch an entry of the list of branches names.
#[tauri::command]
fn branch_name(entry: String) -> String {
    coxswain_core::branches::name_of(&entry)
}

/// A new branch `name`, switched to: from the branch `from` of the list of branches `dir`, or
/// from the current commit of the repository `dir` is in.
#[tauri::command]
async fn git_new_branch(dir: PathBuf, name: String, from: Option<String>) -> Res<String> {
    blocking(move || coxswain_core::branches::create(&dir, &name, from.as_deref()).map_err(|e| e.to_string())).await
}

/// Commit, push, pull and the rest: the repository `dir` is in, in the user's own git tool. A
/// terminal one opens in a terminal window. What the status line says, or why it could not.
#[tauri::command]
async fn git_tool(dir: PathBuf, ctx: tauri::State<'_, Ctx>) -> Res<String> {
    let (tool, term) = (ctx.cfg().git.tool.clone(), ctx.cfg().terminal.clone().unwrap_or_default());
    blocking(move || {
        let h = coxswain_core::handoff::handoff(&tool, &term, &dir, false)?;
        coxswain_core::handoff::spawn(&h).map_err(|e| e.to_string())?;
        Ok(coxswain_core::handoff::opened(&h))
    })
    .await
}

/// The git config as git uses it in `dir`, read now: the repository's name (none outside one)
/// and every key with its value, scope and file, secrets hidden (`git_config`). Read-only.
#[tauri::command]
async fn git_config(dir: PathBuf, ctx: tauri::State<'_, Ctx>) -> Res<(Option<String>, Vec<coxswain_core::git_config::Entry>, bool)> {
    let cfg = ctx.cfg().clone();
    blocking(move || {
        let entries = coxswain_core::git_config::read(&dir)?;
        // How a hidden secret is shown: said the first few times one is there.
        let hint = entries.iter().any(|e| e.hidden.is_some()) && coxswain_core::menu::once("git_config_show", &cfg);
        Ok((coxswain_core::git_config::repo_name(&dir), entries, hint))
    })
    .await
}

/// Which viewer shows the file at `path` (`viewers::detect`): its name, and its first bytes
/// where a name is not enough (a `.h5` holding a Keras model, a `.dot` that is a Word template).
#[tauri::command]
async fn viewer_detect(path: PathBuf) -> Res<&'static str> {
    blocking(move || {
        here(&path)?;
        Ok(coxswain_core::viewers::detect(&path))
    })
    .await
}

/// A file of the module `module`, which is off, is shown as text: the first time for that
/// module, what to say (which module would show it, and `key` that opens Settings).
#[tauri::command]
async fn module_notice(module: String, key: String) -> Res<Option<String>> {
    blocking(move || Ok(coxswain_core::modules::find(&module).and_then(|m| coxswain_core::modules::notice_once(m, &key)))).await
}

/// A status line's error in plain words (`fs::plain`).
#[tauri::command]
fn plain_error(raw: String) -> String {
    coxswain_core::fs::plain(&raw)
}

/// The git tools installed here, in the order they are tried: for Settings.
#[tauri::command]
async fn git_tools() -> Res<Vec<&'static str>> {
    blocking(move || Ok(coxswain_core::handoff::installed())).await
}

/// For Settings: what *Open a terminal here* opens when none is named (none: nothing would), and
/// the terminals installed here, by name and label.
#[tauri::command]
async fn terminals() -> Res<(Option<String>, Vec<(&'static str, &'static str)>)> {
    blocking(move || Ok(coxswain_core::terminals::for_settings())).await
}

/// The statuses of `dir`'s entries, from git's alone: the folder is not read again.
fn children(s: &git::Status, dir: &Path) -> (BTreeMap<String, git::FileStatus>, Option<git::FileStatus>) {
    let files = s.files.iter().filter(|(p, _)| p.parent() == Some(dir)).filter_map(|(p, st)| Some((names::name(p.file_name()?), *st))).collect();
    let all = s.get(dir).filter(|st| matches!(st.kind, git::Kind::Untracked | git::Kind::Ignored));
    (files, all)
}

// ---------------------------------------------------------------- ZFS and FreeBSD

/// The ZFS dataset `dir` is on, for the footer: none off ZFS.
#[tauri::command]
async fn zfs_facts(dir: PathBuf) -> Res<Option<coxswain_core::zfs::Facts>> {
    blocking(move || Ok(coxswain_core::zfs::facts(&dir))).await
}

/// The health of the disk `dir` is on, for Space's *Disk health*: read when Space opens, never
/// in the background (`health::read`); none when no file system holds it.
#[tauri::command]
async fn disk_health(dir: PathBuf) -> Res<Option<coxswain_core::health::Health>> {
    blocking(move || Ok(coxswain_core::health::read(&dir))).await
}

/// The boot environments and the jails, for the sidebar (FreeBSD).
#[tauri::command]
async fn bsd_places() -> Res<Vec<coxswain_core::bsd::Place>> {
    blocking(|| Ok(coxswain_core::bsd::places())).await
}

/// The cloud accounts on this machine, for the sidebar. Read again with the disks: a cloud
/// mounted meanwhile shows up. None while a hung cloud mount keeps the last look from coming
/// back, so the 30 s refresh does not pile up threads stuck on it.
#[tauri::command]
async fn clouds() -> Res<Vec<coxswain_core::bsd::Place>> {
    blocking(|| Ok(coxswain_core::clouds::places_within(std::time::Duration::from_secs(5)).unwrap_or_default())).await
}

/// The bin's row in the sidebar: its count and size (`bin::Summary`), and its text.
#[derive(Serialize)]
struct BinRow {
    #[serde(flatten)]
    summary: coxswain_core::bin::Summary,
    text: String,
}

#[tauri::command]
async fn bin_summary() -> Res<BinRow> {
    blocking(|| {
        let summary = coxswain_core::bin::summary();
        Ok(BinRow { text: coxswain_core::bin::summary_text(&summary), summary })
    })
    .await
}

/// The question before restoring, deleting for good or emptying: count, size, no undo; and
/// the bins it counted (`asked`), which the answer's command is given back.
#[derive(Serialize)]
struct BinQuestion {
    text: String,
    asked: coxswain_core::bin::Asked,
}

#[tauri::command]
async fn bin_question(op: coxswain_core::bin::Op, paths: Vec<PathBuf>) -> Res<Option<BinQuestion>> {
    blocking(move || Ok(coxswain_core::bin::question(op, &paths).map(|(text, asked)| BinQuestion { text, asked }))).await
}

#[tauri::command]
async fn bin_restore(paths: Vec<PathBuf>, free_name: bool, asked: coxswain_core::bin::Asked) -> Res<coxswain_core::bin::Done> {
    blocking(move || Ok(coxswain_core::bin::restore(&paths, free_name, &asked))).await
}

#[tauri::command]
async fn bin_delete(paths: Vec<PathBuf>, asked: coxswain_core::bin::Asked) -> Res<coxswain_core::bin::Done> {
    blocking(move || Ok(coxswain_core::bin::delete(&paths, &asked))).await
}

#[tauri::command]
async fn bin_empty(asked: coxswain_core::bin::Asked) -> Res<coxswain_core::bin::Done> {
    blocking(move || Ok(coxswain_core::bin::empty(&asked))).await
}

/// The bin in a Finder window: a Mac without Full Disk Access.
#[tauri::command]
async fn bin_finder() -> Res<()> {
    blocking(|| coxswain_core::bin::run_finder(false)).await
}

// ---------------------------------------------------------------- sidebar

#[derive(Serialize)]
struct Place {
    name: String,
    path: PathBuf,
    icon: &'static str,
}

#[tauri::command]
async fn places() -> Res<Vec<Place>> {
    // Whether each is a folder asks the disk, which may be a hung mount.
    blocking(|| Ok(places_found())).await
}

fn places_found() -> Vec<Place> {
    let p = |name: &str, dir: Option<PathBuf>, icon: &'static str| dir.filter(|d| d.is_dir()).map(|path| Place { name: coxswain_core::t!(name), path, icon });
    [
        p("place.home", coxswain_core::dirs::home_dir(), "\u{f015}"),
        p("place.desktop", dirs::desktop_dir(), "\u{f108}"),
        p("place.documents", dirs::document_dir(), "\u{f0219}"),
        p("place.downloads", dirs::download_dir(), "\u{f019}"),
        p("place.pictures", dirs::picture_dir(), "\u{f03e}"),
        p("place.music", dirs::audio_dir(), "\u{f001}"),
        p("place.videos", dirs::video_dir(), "\u{f03d}"),
    ]
    .into_iter()
    .flatten()
    // Some desktops point Desktop etc. at $HOME; list each folder once.
    .fold(Vec::<Place>::new(), |mut v, x| {
        if !v.iter().any(|y| y.path == x.path) {
            v.push(x);
        }
        v
    })
}

#[derive(Serialize)]
struct Disk {
    label: String,
    device: String,
    mount: PathBuf,
    total: u64,
    free: u64,
    removable: bool,
}

/// The mounted disks and their free space. The window asks again every so often, so the
/// work runs on a blocking thread: a slow network mount must not hold up other commands.
#[tauri::command]
async fn disks() -> Res<Vec<Disk>> {
    tauri::async_runtime::spawn_blocking(read_disks).await.map_err(|e| e.to_string())
}

fn read_disks() -> Vec<Disk> {
    coxswain_core::machine::drives().into_iter().map(|d| Disk { label: d.label, device: d.device, mount: d.mount, total: d.total, free: d.free, removable: d.removable }).collect()
}

/// Before a history opens: the Subversion or CVS server it would be read from, when the user
/// has not said yes to it yet (the question is asked), else none.
#[tauri::command]
async fn history_server(path: PathBuf) -> Res<Option<coxswain_core::wc::Ask>> {
    tauri::async_runtime::spawn_blocking(move || coxswain_core::wc::ask_first(&path)).await.map_err(|e| e.to_string())
}

/// Yes to a server: its history may be read from now on (`AppState::history_servers`).
#[tauri::command]
async fn history_allow(server: String, app: tauri::AppHandle) -> Res<()> {
    with_ctx(app, move |ctx| {
        ctx.edit(|st| {
            if !st.history_servers.contains(&server) {
                st.history_servers.push(server);
            }
            coxswain_core::wc::allow(&st.history_servers);
        })
    })
    .await
}

/// Settings → Privacy: a server forgotten, asked about again next time.
#[tauri::command]
async fn history_forget(server: String, app: tauri::AppHandle) -> Res<()> {
    with_ctx(app, move |ctx| {
        ctx.edit(|st| {
            st.history_servers.retain(|s| *s != server);
            coxswain_core::wc::allow(&st.history_servers);
        })
    })
    .await
}

#[tauri::command]
async fn get_state(app: tauri::AppHandle) -> Res<AppState> {
    // The state's lock is held while a save writes state.json: wait for it off the workers.
    with_ctx(app, |ctx| ctx.state.lock().map(|s| s.clone()).map_err(|e| e.to_string())).await
}

/// The sidebar's repositories, in the order of `[gui] repos_order`.
#[tauri::command]
async fn repos(app: tauri::AppHandle) -> Res<Vec<coxswain_core::state::Repo>> {
    with_ctx(app, |ctx| {
        let by_name = ctx.cfg().gui.repos_order != "used";
        Ok(ctx.state.lock().map_err(|e| e.to_string())?.repos(by_name))
    })
    .await
}

/// Pins or unpins a repository of the sidebar's list, or with `remove` takes it out: the list then.
#[tauri::command]
async fn repo_edit(path: PathBuf, pin: bool, remove: bool, app: tauri::AppHandle) -> Res<Vec<coxswain_core::state::Repo>> {
    with_ctx(app, move |ctx| {
        let by_name = ctx.cfg().gui.repos_order != "used";
        ctx.edit_if(|st| {
            let changed = if remove { st.remove_repo(&path) } else { st.pin_repo(&path, pin) };
            (st.repos(by_name), changed)
        })
    })
    .await
}

#[tauri::command]
async fn save_session(session: serde_json::Value, app: tauri::AppHandle) -> Res<()> {
    with_ctx(app, move |ctx| ctx.edit(|st| st.session = session)).await
}

#[tauri::command]
async fn save_favorites(favorites: Vec<FavoriteGroup>, app: tauri::AppHandle) -> Res<()> {
    with_ctx(app, move |ctx| ctx.edit(|st| st.favorites = favorites)).await
}

#[tauri::command]
async fn set_tags(paths: Vec<PathBuf>, color: String, app: tauri::AppHandle) -> Res<()> {
    with_ctx(app, move |ctx| ctx.edit(|st| paths.iter().for_each(|p| st.set_tag(p, &color)))).await
}

#[tauri::command]
async fn set_note(dir: PathBuf, text: String, app: tauri::AppHandle) -> Res<()> {
    with_ctx(app, move |ctx| ctx.edit(|st| st.set_note(&dir, &text))).await
}

#[tauri::command]
async fn get_note(dir: PathBuf, app: tauri::AppHandle) -> Res<String> {
    with_ctx(app, move |ctx| Ok(ctx.state.lock().map_err(|e| e.to_string())?.notes.get(&dir).cloned().unwrap_or_default())).await
}

// ---------------------------------------------------------------- search & ops

/// How the search helper is doing, for Settings.
#[derive(Serialize)]
struct IndexStatus {
    /// *Paused until …*, while reading is paused by hand.
    by_hand_text: Option<String>,
    #[serde(flatten)]
    status: coxswain_core::helper::Status,
    /// Where the store is kept.
    path: Option<PathBuf>,
    /// Whether the helper answers: without it there is no text search.
    shared: bool,
    /// Whether the helper starts with the session.
    service: bool,
    /// "Built-in model · on the GPU (Metal)", or on the CPU and why.
    meaning_runs_text: Option<String>,
    /// What can leave the machine, with what the helper fetches now (`outbound_now`).
    outbound: Vec<coxswain_core::settings::Out>,
}

#[tauri::command]
async fn index_status(ctx: tauri::State<'_, Ctx>) -> Res<IndexStatus> {
    let (index, cfg) = (ctx.index.clone(), ctx.cfg().clone());
    tauri::async_runtime::spawn_blocking(move || {
        let status = index.status();
        let outbound = coxswain_core::settings::outbound_now(&cfg, &status);
        let meaning_runs_text = status.meaning_runs.as_ref().map(|r| coxswain_core::t!("settings.meaning_runs", "where" => r.text()));
        let by_hand_text = status.by_hand.map(coxswain_core::gentle::pause::text);
        IndexStatus { by_hand_text, status, path: coxswain_core::store::Store::path(), shared: index.shared(), service: coxswain_core::service::installed(), meaning_runs_text, outbound }
    })
    .await
    .map_err(|e| e.to_string())
}

/// What Settings → What's new lists: the notices not dismissed and the versions not read (their
/// count is on the Settings button), and the window's title: the version and the kinds of
/// search on.
#[derive(Serialize)]
struct Notices {
    notices: Vec<coxswain_core::notices::Notice>,
    unread: Vec<String>,
    title: String,
}

#[tauri::command]
async fn notices(ctx: tauri::State<'_, Ctx>) -> Res<Notices> {
    let (index, cfg) = (ctx.index.clone(), ctx.cfg().clone());
    let status = tauri::async_runtime::spawn_blocking(move || index.status()).await.map_err(|e| e.to_string())?;
    let st = ctx.edit_if(|st| {
        let changed = coxswain_core::notices::name_old_tip(st);
        (st.clone(), changed)
    });
    let st = st.or_else(|_| ctx.fresh())?;
    Ok(Notices {
        notices: coxswain_core::notices::all(&cfg, &status, &st, false),
        unread: coxswain_core::notices::unread(&st).into_iter().map(|c| c.version).collect(),
        title: coxswain_core::t!("title.window", "version" => coxswain_core::update::VERSION),
    })
}

/// Whether the app's page plays a `blob:` at all: on Linux and the BSDs with a WebKitGTK older
/// than 2.54, or without the limit (`media_limits::page_plays_blobs`); never elsewhere, whose
/// policy has no `blob:` for media.
pub(crate) fn page_plays_blobs() -> bool {
    #[cfg(any(target_os = "linux", target_os = "dragonfly", target_os = "freebsd", target_os = "openbsd", target_os = "netbsd"))]
    return media_limits::page_plays_blobs();
    #[cfg(not(any(target_os = "linux", target_os = "dragonfly", target_os = "freebsd", target_os = "openbsd", target_os = "netbsd")))]
    false
}

/// The page found that its web view plays no video or sound from the app's own addresses
/// (`schemesPlay`): each is read into memory to play, and *What's new* says so once.
#[tauri::command]
fn media_from_memory() {
    coxswain_core::notices::media_from_memory();
}

/// Every version's changes, newest first, for Settings → What's new.
#[tauri::command]
fn changes() -> Vec<coxswain_core::notices::Change> {
    coxswain_core::notices::changes()
}

/// What's new has been looked at: the versions up to this one are read.
#[tauri::command]
async fn read_changes(app: tauri::AppHandle) -> Res<()> {
    with_ctx(app, move |ctx| ctx.edit(coxswain_core::notices::read)).await
}

/// macOS: the page asks about unsaved text before the app closes (`mac_menu`): the window is
/// shown, and a quit the system asked for (the Dock, a logout) waits for the answer.
#[tauri::command]
fn quit_asking(app: tauri::AppHandle) {
    #[cfg(target_os = "macos")]
    mac_menu::asking(&app);
    #[cfg(not(target_os = "macos"))]
    let _ = app;
}

/// macOS: the question was answered with Cancel, so a quit the system asked for is called off.
#[tauri::command]
fn quit_cancelled() {
    #[cfg(target_os = "macos")]
    mac_menu::cancelled();
}

/// The window's title. On Linux the title bar that GTK draws keeps the title it was made
/// with, so it is told too.
#[tauri::command]
fn set_title(title: String, window: tauri::WebviewWindow) -> Res<()> {
    window.set_title(&title).map_err(|e| e.to_string())?;
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let w = window.clone();
        window
            .run_on_main_thread(move || {
                use gtk::prelude::{BinExt, Cast, GtkWindowExt, HeaderBarExt};
                // On Wayland tao puts its header bar inside an event box.
                let Some(top) = w.gtk_window().ok().and_then(|g| g.titlebar()) else { return };
                let bar = match top.clone().downcast::<gtk::EventBox>() {
                    Ok(event_box) => event_box.child().and_then(|c| c.downcast::<gtk::HeaderBar>().ok()),
                    Err(_) => top.downcast::<gtk::HeaderBar>().ok(),
                };
                if let Some(bar) = bar {
                    bar.set_title(Some(&title));
                }
            })
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// The first-run guide was closed: it does not open by itself again.
#[tauri::command]
async fn guide_seen(app: tauri::AppHandle) -> Res<()> {
    with_ctx(app, move |ctx| ctx.edit(coxswain_core::guide::seen)).await
}

/// Whether a Nerd Font is installed (None: it cannot be told), for the first-run guide.
#[tauri::command]
async fn nerd_font() -> Res<Option<bool>> {
    blocking(move || Ok(coxswain_core::tools::nerd_font())).await
}

/// A line of text on the system clipboard: an install command.
#[tauri::command(async)]
fn copy_text(text: String) -> Res<()> {
    use clipboard_rs::Clipboard;
    os_clipboard().ok_or_else(|| coxswain_core::t!("err.no_clipboard"))?.set_text(text).map_err(|e| e.to_string())
}

/// What was silenced (a feature tip, model advice) is shown again (Settings).
#[tauri::command]
async fn show_tip_again(id: String, app: tauri::AppHandle) -> Res<()> {
    with_ctx(app, move |ctx| ctx.edit(|st| coxswain_core::notices::unsilence(st, &id))).await
}

#[tauri::command]
async fn dismiss_notice(id: String, seen: Option<bool>, app: tauri::AppHandle) -> Res<()> {
    with_ctx(app, move |ctx| {
        // Show me (`seen`) puts a tip's notice away, and leaves the tip.
        let id = if seen == Some(true) { coxswain_core::notices::seen_id(&id) } else { id };
        ctx.edit(|st| coxswain_core::notices::dismiss(st, &id))
    })
    .await
}

/// Search by meaning, for Settings: the model there or not, its size, a download under way
/// (bytes done, bytes in all) or the error that stopped it.
#[derive(Serialize)]
struct MeaningStatus {
    installed: bool,
    size: u64,
    /// Where the built-in model is, or would be.
    folder: Option<PathBuf>,
    downloading: Option<(u64, u64)>,
    error: Option<String>,
    /// What to type for a model from Hugging Face, and what choosing one costs.
    hub_hint: String,
    default_size: u64,
    named: Vec<String>,
    /// The same for a Whisper model.
    whisper_hint: String,
}

/// The model's files are looked at on a blocking thread, the download's lock not held meanwhile.
#[tauri::command]
async fn meaning_status(ctx: tauri::State<'_, Ctx>) -> Res<MeaningStatus> {
    let (downloading, error) = (ctx.meaning.now().map(|(_, done, total)| (done, total)), ctx.meaning.error());
    let cfg = ctx.cfg().search.clone();
    blocking(move || {
        Ok(MeaningStatus {
            installed: coxswain_core::meaning::installed_for(&cfg),
            size: coxswain_core::meaning::size_for(&cfg),
            folder: coxswain_core::meaning::folder_for(&cfg),
            downloading,
            error,
            hub_hint: coxswain_core::hub_models::embedding_hint(&cfg),
            default_size: coxswain_core::meaning::size(),
            named: coxswain_core::meaning::named_downloads(),
            whisper_hint: coxswain_core::hub_models::whisper_hint(&cfg),
        })
    })
    .await
}

/// A built-in chat model, for Settings and the setup.
#[derive(Serialize)]
struct ChatModel {
    /// Its `ask_model`.
    key: String,
    name: String,
    size: u64,
    /// GB of memory it needs.
    ram: u64,
    installed: bool,
    /// The one for this machine.
    suggested: bool,
    /// How quickly it answers on this processor; None on a Mac's GPU.
    estimate: Option<String>,
}

/// The built-in chat models, a download under way (which, bytes done, bytes in all) or the
/// error that stopped it, and where they would run.
#[derive(Serialize)]
struct ChatStatus {
    models: Vec<ChatModel>,
    downloading: Option<(String, u64, u64)>,
    error: Option<String>,
    runs: String,
    /// The model to preselect when Ask has none: a server's on the graphics card, else built in.
    preselected: String,
    /// Every chat model Ask can take, by place: the server's and the built-in ones.
    groups: Vec<coxswain_core::setup::AskGroup>,
    /// The same for the model for code questions, and why one is recommended here or none.
    code_groups: Vec<coxswain_core::setup::AskGroup>,
    code_why: String,
    /// Whether Ask's context fits the server's model: the line and the value **Use …** sets.
    context: coxswain_core::setup::ContextAdvice,
    /// What to type for a model from Hugging Face, and where it comes from and goes.
    hub_hint: String,
}

/// The probes (memory, the model servers, the files) run on a blocking thread.
#[tauri::command]
async fn chat_status(ctx: tauri::State<'_, Ctx>) -> Res<ChatStatus> {
    use coxswain_core::chat;
    static RAM: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    let (downloading, error) = (ctx.chat.now(), ctx.chat.error());
    let cfg = ctx.cfg().search.clone();
    blocking(move || {
        // The first time on a processor: the probe, under a second, then kept.
        let cpu_only = cfg.meaning_device == "cpu";
        let ram = *RAM.get_or_init(coxswain_core::setup::ram_gb);
        let suggested = chat::suggest(ram, cpu_only);
        let look = coxswain_core::setup::look(false);
        let models = chat::fitting(ram)
            .map(|m| ChatModel { key: m.key(), name: m.name.to_string(), size: m.size(), ram: m.ram, installed: m.installed(), suggested: suggested.is_some_and(|s| std::ptr::eq(m, s)), estimate: chat::estimate(m, cpu_only, true).map(|e| e.text()) })
            .collect();
        Ok(ChatStatus {
            models,
            downloading,
            error,
            runs: coxswain_core::setup::builtin_runs(&cfg, None),
            preselected: coxswain_core::setup::recommend_ask(&cfg, look.as_deref()),
            groups: coxswain_core::setup::ask_choices(&cfg, look.as_deref()),
            code_groups: coxswain_core::setup::code_choices(&cfg, look.as_deref()),
            code_why: coxswain_core::setup::code_advice(&cfg, look.as_deref()).why,
            context: coxswain_core::setup::context_advice(&cfg, look.as_deref()),
            hub_hint: coxswain_core::chat_hub::hint(&cfg),
        })
    })
    .await
}

/// The built-in models on the disk, for Settings → Finding files → Built-in models.
#[tauri::command]
async fn models_list(ctx: tauri::State<'_, Ctx>) -> Res<Vec<coxswain_core::models::Entry>> {
    let (index, cfg) = (ctx.index.clone(), ctx.cfg().search.clone());
    blocking(move || Ok(coxswain_core::models::list(&cfg, &index.loaded()))).await
}

/// Settings → Privacy and updates → Disk use: every place Coxswain keeps things; with `images`
/// also the container images (which asks podman or docker).
#[tauri::command]
async fn disk_list(images: bool, ctx: tauri::State<'_, Ctx>) -> Res<Vec<coxswain_core::disk::Item>> {
    let (index, cfg) = (ctx.index.clone(), ctx.cfg().clone());
    blocking(move || Ok(coxswain_core::disk::items(&cfg, &index.loaded(), images))).await
}

/// Clear the row `id` of Disk use (a model goes through `models_action`), or with `id` empty
/// everything that can be built again, the models not in use and what is outside as ticked.
/// What was done, in words.
#[tauri::command]
async fn disk_clear(id: String, models: bool, outside: bool, ctx: tauri::State<'_, Ctx>) -> Res<String> {
    use coxswain_core::disk;
    let (index, cfg) = (ctx.index.clone(), ctx.cfg().clone());
    blocking(move || {
        let items = disk::items(&cfg, &index.loaded(), outside || id.starts_with("image:"));
        if id.is_empty() {
            let (freed, failed) = disk::clear_all(&items, models, outside, &cfg, &index);
            return if failed.is_empty() { Ok(coxswain_core::t!("disk.cleared_all", "size" => coxswain_core::settings::human(freed))) } else { Err(failed.join(" · ")) };
        }
        let i = items.iter().find(|i| i.id == id).ok_or_else(|| coxswain_core::t!("models.no_such", "name" => id.as_str()))?;
        disk::clear(i, &cfg, &index).map(|n| disk::cleared(&i.name, n))
    })
    .await
}

/// The preview of Coxswain's own `index.bin` or `search.db`, here or a copy; `None` for any
/// other file.
#[tauri::command]
async fn own_store(path: PathBuf) -> Res<Option<coxswain_core::disk::Report>> {
    blocking(move || Ok(coxswain_core::disk::describe(&path))).await
}

/// "unload" the built-in chat model; "delete" the model `id` (the one in use only when `said`,
/// what the page showed before the yes, says what follows; the settings that follow are saved:
/// the page hears `config-changed`); "unused": delete all not in
/// use. What was done, in words.
#[tauri::command]
async fn models_action(what: String, id: String, said: Option<String>, app: tauri::AppHandle, ctx: tauri::State<'_, Ctx>) -> Res<String> {
    use coxswain_core::models;
    let (index, cfg) = (ctx.index.clone(), ctx.cfg().search.clone());
    let all = blocking({
        let (index, cfg) = (index.clone(), cfg.clone());
        move || Ok(models::list(&cfg, &index.loaded()))
    })
    .await?;
    let human = coxswain_core::settings::human;
    match what.as_str() {
        // A newer version of a model named from Hugging Face, beside the one there.
        "update" => {
            let e = all.into_iter().find(|e| e.id == id).ok_or_else(|| coxswain_core::t!("models.no_such", "name" => id))?;
            let key = models::named_of(&e).map(|m| m.key()).unwrap_or_default();
            // One download at a time: the one under way keeps its progress and its Cancel.
            let Some(p) = ctx.chat.begin(&key) else { return Ok(String::new()) };
            // Its error is this command's answer, not kept to be shown again.
            let said = blocking(move || models::update(&e, &p)).await;
            index.unload();
            said
        }
        "unload" => {
            let now = blocking(move || Ok(index.unload())).await?;
            Ok(models::unloaded_text(all.iter().find(|e| e.id == id).map_or(id.as_str(), |e| e.name.as_str()), now))
        }
        "unused" => {
            let gone: Vec<models::Entry> = all.into_iter().filter(|e| !e.in_use).collect();
            blocking(move || {
                for e in &gone {
                    models::delete(e, &index).map_err(|err| format!("{}: {err}", e.folder.display()))?;
                }
                Ok(coxswain_core::t!("models.deleted_all", "n" => gone.len(), "size" => human(gone.iter().map(|e| e.bytes).sum())))
            })
            .await
        }
        _ => {
            let e = all.into_iter().find(|e| e.id == id).ok_or_else(|| coxswain_core::t!("models.no_such", "name" => id))?;
            if let Some(why) = e.ask_first(said.as_deref().unwrap_or_default()) {
                return Err(why);
            }
            let instead = blocking({
                let (cfg, e) = (cfg.clone(), e.clone());
                move || Ok(models::instead(&cfg, &e))
            })
            .await?;
            if let Some(i) = &instead {
                save_settings(i.changes.clone(), app.clone()).await?;
                let _ = app.emit("config-changed", ());
            }
            let said = blocking({
                let e = e.clone();
                move || models::delete(&e, &index).map_err(|err| format!("{}: {err}", e.folder.display()))
            })
            .await
            .map(|()| coxswain_core::t!("models.deleted", "model" => e.name.as_str(), "size" => human(e.bytes)))?;
            Ok(instead.map_or(said.clone(), |i| format!("{said} {}", i.after)))
        }
    }
}

/// The GGUF files of the Hugging Face repository `repo` the built-in models can take, with
/// their sizes, smallest first: Settings → Ask → *A model from Hugging Face*. Asked only when
/// the user lists them.
#[tauri::command]
async fn hub_files(repo: String) -> Res<Vec<(String, u64)>> {
    blocking(move || {
        let name = coxswain_core::chat_hub::Name::parse(&repo)?;
        Ok(coxswain_core::chat_hub::gguf_files(&name.repo)?.into_iter().map(|f| (format!("{}{}/{}", coxswain_core::chat::PREFIX, name.repo, f.name), f.size)).collect())
    })
    .await
}

/// "download" the built-in chat model `model`, then make it Ask's (the page hears
/// `config-changed`); "cancel" the download (`models_action` deletes it).
#[tauri::command]
async fn chat_action(what: String, model: String, app: tauri::AppHandle, ctx: tauri::State<'_, Ctx>) -> Res<()> {
    let m = coxswain_core::chat::of(&model).ok_or_else(|| coxswain_core::chat_hub::Name::parse(&model).err().unwrap_or_else(|| format!("no built-in model {model}")))?.into_owned();
    // Saved as the model's own key: a pasted address of a file becomes `builtin:owner/repo/file`.
    let model = m.key();
    let use_it = move |app: &tauri::AppHandle, value: &str| -> Res<()> {
        let cfg = coxswain_core::settings::save(serde_json::json!({ "ask_model": value }).as_object().expect("an object"))?;
        *app.state::<Ctx>().cfg.write().map_err(|e| e.to_string())? = cfg;
        let _ = app.emit("config-changed", ());
        Ok(())
    };
    match what.as_str() {
        "download" => {
            // One download at a time: the one under way keeps its progress and its Cancel.
            let Some(p) = ctx.chat.begin(&model) else { return Ok(()) };
            std::thread::spawn(move || {
                let done = m.download(&p).map_err(|e| e.to_string()).and_then(|()| use_it(&app, &model));
                p.end(&done);
            });
        }
        "cancel" => ctx.chat.cancel(),
        _ => return Err(format!("no such action: {what}")),
    }
    Ok(())
}

/// The models a server offers, for Settings: Ollama's pulled ones, or an OpenAI server's list;
/// with `chat`, only those that can answer (for Ask). An error when it does not answer.
#[tauri::command]
async fn meaning_models(engine: String, url: String, chat: Option<bool>, ctx: tauri::State<'_, Ctx>) -> Res<Vec<String>> {
    use coxswain_core::meaning;
    // The key goes only to the server it is saved for.
    let search = ctx.cfg().search.clone();
    let key = coxswain_core::setup::key_for(&url, &if chat == Some(true) { meaning::chat_view(&search) } else { search });
    let list = if chat == Some(true) { meaning::chat_models } else { meaning::server_models };
    tauri::async_runtime::spawn_blocking(move || list(engine == "openai", &url, key.as_deref())).await.map_err(|e| e.to_string())?
}

/// What saving `changes` means for the vectors (`meaning::change_notice`), said before it is done;
/// None when nothing is read again and the files' text goes nowhere new.
#[tauri::command]
async fn meaning_change(changes: serde_json::Map<String, serde_json::Value>, ctx: tauri::State<'_, Ctx>) -> Res<Option<coxswain_core::meaning::Change>> {
    let (old, index) = (ctx.cfg().search.clone(), ctx.index.clone());
    blocking(move || {
        let text = Config::path().and_then(|p| std::fs::read_to_string(p).ok()).unwrap_or_default();
        let new = coxswain_core::settings::apply(&text, &changes).and_then(|t| Config::parse_saved(&text, &t))?.search;
        Ok(if coxswain_core::meaning::may_ask(&old, &new) { coxswain_core::meaning::change_notice(&old, &new, index.vectors_kept()) } else { None })
    })
    .await
}

/// What changing what is kept of long files (`long_files`, `long_files_everything`,
/// `long_files_sample`) as `changes` say costs, said before it is saved; None when it stays.
#[tauri::command]
async fn long_files_change(changes: serde_json::Map<String, serde_json::Value>, ctx: tauri::State<'_, Ctx>) -> Res<Option<String>> {
    let (cfg, index) = (ctx.cfg().clone(), ctx.index.clone());
    let text = coxswain_core::config::Config::path().and_then(|p| std::fs::read_to_string(p).ok()).unwrap_or_default();
    let new = coxswain_core::settings::apply(&text, &changes).and_then(|t| coxswain_core::config::Config::parse_saved(&text, &t))?;
    tauri::async_runtime::spawn_blocking(move || {
        let measured = index.status().meaning_ms_per_passage;
        coxswain_core::long_files::change_notice(&cfg.search, &new.search, measured, |r| index.long_files_cost(r, None))
            // The changes of commits: their room and time said first, or what turning them off frees.
            .or_else(|| coxswain_core::store::changes_notice(&cfg.search, &new.search))
    })
    .await
    .map_err(|e| e.to_string())
}

/// *Long files: sample or everything…* on the folder `dir`: its choices, each with what it
/// would cost and the settings it writes (`save_settings`).
#[tauri::command]
async fn long_files_choices(dir: PathBuf, ctx: tauri::State<'_, Ctx>) -> Res<Vec<coxswain_core::long_files::Choice>> {
    let (cfg, index) = (ctx.cfg().search.clone(), ctx.index.clone());
    tauri::async_runtime::spawn_blocking(move || {
        let measured = index.status().meaning_ms_per_passage;
        coxswain_core::long_files::choices(&cfg, &dir, measured, |r| index.long_files_cost(r, Some(&dir)))
    })
    .await
    .map_err(|e| e.to_string())
}

/// Why Ask's chat model cannot answer (one that only makes vectors, one the server does not
/// have), or None. `try_it` sends an OpenAI server a one-word question, when it is saved.
#[tauri::command]
async fn ask_check(try_it: bool, ctx: tauri::State<'_, Ctx>) -> Res<Option<String>> {
    let cfg = ctx.cfg().search.clone();
    tauri::async_runtime::spawn_blocking(move || coxswain_core::meaning::chat_problem(&cfg, try_it)).await.map_err(|e| e.to_string())
}

/// Ask Ollama to pull `model`; the progress is the download's, in `meaning_status`.
#[tauri::command]
fn meaning_pull(model: String, url: String, kind: Option<coxswain_core::setup::Kind>, ctx: tauri::State<Ctx>) -> Res<()> {
    use coxswain_core::setup;
    // One download at a time: the one under way keeps its progress and its Cancel.
    let Some(p) = ctx.meaning.begin(&model) else { return Ok(()) };
    let index = ctx.index.clone();
    // Ollama unless the setup names another server (Lemonade pulls too).
    let server = setup::Found { kind: kind.unwrap_or(setup::Kind::Ollama), url, engine: String::new(), models: vec![] };
    std::thread::spawn(move || {
        let done = setup::pull(&server, &model, &p);
        p.end(&done);
        index.restart();
    });
    Ok(())
}

/// What the guided setup of search by meaning shows first: the model servers on this machine
/// and what their models can do, the machine, and what suits it.
#[derive(Serialize)]
struct SetupLook {
    found: Vec<FoundView>,
    machine: coxswain_core::setup::Machine,
    advice: coxswain_core::setup::Advice,
    /// The index in `found` of the server recommended.
    best: Option<usize>,
    /// Where the built-in model runs: "on the GPU (Metal)", "on the CPU".
    builtin_runs: String,
    /// Whether the guide runs models on `machine`'s GPU (`Machine::gpu_for_models`).
    gpu_for_models: bool,
    /// What answers at `ask_url`, the server Ask chats with when it is not the vectors'.
    ask: Option<FoundView>,
}

#[tauri::command]
async fn setup_probe(ctx: tauri::State<'_, Ctx>) -> Res<SetupLook> {
    use coxswain_core::setup;
    let (index, cfg) = (ctx.index.clone(), ctx.cfg().search.clone());
    blocking(move || {
        let found = setup::probe();
        let machine = setup::machine(&found);
        let advice = setup::advise(&machine, &found);
        let gpu_for_models = machine.gpu_for_models();
        let best = setup::best(&found, &advice).and_then(|b| found.iter().position(|f| f.url == b.url));
        let runs = index.status().meaning_runs.filter(|_| cfg.meaning && cfg.meaning_engine == "builtin");
        let found = found.into_iter().map(FoundView::from).collect();
        let ask = setup::ask_found(&cfg).map(FoundView::from);
        Ok(SetupLook { found, machine, advice, best, builtin_runs: setup::builtin_runs(&cfg, runs.as_ref()), gpu_for_models, ask })
    })
    .await
}

/// A server on another machine, named in the setup: what answers there.
#[tauri::command]
async fn setup_probe_url(url: String, ctx: tauri::State<'_, Ctx>) -> Res<Option<FoundView>> {
    let search = ctx.cfg().search.clone();
    blocking(move || Ok(coxswain_core::setup::probe_url(&url, &search).map(FoundView::from))).await
}

/// A server that answered, with its host and whether it is this machine, as Settings says them.
#[derive(Serialize)]
struct FoundView {
    #[serde(flatten)]
    found: coxswain_core::setup::Found,
    host: String,
    local: bool,
}

impl From<coxswain_core::setup::Found> for FoundView {
    fn from(found: coxswain_core::setup::Found) -> Self {
        let (host, local) = (coxswain_core::settings::host(&found.url).to_string(), coxswain_core::settings::is_local(&found.url));
        FoundView { found, host, local }
    }
}

/// The test question to Ask's chat model: milliseconds to its first word.
#[tauri::command]
async fn setup_try(ctx: tauri::State<'_, Ctx>) -> Res<u64> {
    let cfg = ctx.cfg().search.clone();
    blocking(move || coxswain_core::setup::try_ask(&cfg).map(|d| d.as_millis() as u64)).await
}

/// The speed test of search by meaning: its report.
#[tauri::command]
async fn meaning_bench(ctx: tauri::State<'_, Ctx>) -> Res<String> {
    let (index, cfg) = (ctx.index.clone(), ctx.cfg().search.clone());
    blocking(move || coxswain_core::meaning::bench_report(&cfg, Some(&index.status()))).await
}

/// Whether `server` runs the chat model on the processor while a graphics card is there.
#[tauri::command]
async fn setup_speed(server: coxswain_core::setup::Found, ctx: tauri::State<'_, Ctx>) -> Res<Option<String>> {
    let model = ctx.cfg().search.ask_model.clone();
    blocking(move || {
        let machine = coxswain_core::setup::machine(std::slice::from_ref(&server));
        Ok(coxswain_core::setup::speed_problem(&server, &machine, &model))
    })
    .await
}

/// What downloading the model for search by meaning typed takes, and from where, to say before
/// anything is fetched; none when it is downloaded already. Without a name, the one the settings
/// name, whose download is gone.
#[tauri::command]
async fn meaning_named_notice(repo: Option<String>, ctx: tauri::State<'_, Ctx>) -> Res<Option<String>> {
    let key = ctx.cfg().search.meaning_builtin.clone();
    blocking(move || match repo {
        Some(repo) => coxswain_core::hub_models::embedding_download_notice(&repo),
        None => coxswain_core::hub_models::embedding_again_notice(&key),
    })
    .await
}

/// Download a model for search by meaning from Hugging Face by the name typed, beside what is
/// there, and give back the name the settings hold it by (`owner/repository@revision`). It
/// changes no setting: choosing it is the change that says first what is read again
/// (`meaning_change`).
#[tauri::command]
async fn meaning_named(repo: String, ctx: tauri::State<'_, Ctx>) -> Res<String> {
    // One download at a time: the one under way keeps its progress and its Cancel.
    let Some(p) = (if ctx.chat.now().is_none() { ctx.meaning.begin(&repo) } else { None }) else {
        return Err(coxswain_core::t!("models.hub_refused", "file" => repo.as_str(), "why" => coxswain_core::t!("models.why_busy")));
    };
    blocking(move || {
        let done = coxswain_core::hub_models::embedding_key(&repo, &p);
        p.end(&done);
        done
    })
    .await
}

/// "download": fetch the model, then turn search by meaning on with it, and search inside files
/// (the page hears `config-changed`); "cancel" the download;
/// "off": turn it off (`models_action` deletes the model). The helper starts again with the
/// new setting.
#[tauri::command]
async fn meaning_action(what: String, app: tauri::AppHandle, ctx: tauri::State<'_, Ctx>) -> Res<()> {
    let set = |on: bool| -> Res<()> {
        let cfg = Config::save_value(&["search", "meaning"], on.into())?;
        *app.state::<Ctx>().cfg.write().map_err(|e| e.to_string())? = cfg;
        Ok(())
    };
    match what.as_str() {
        "download" => {
            // One download at a time: the one under way keeps its progress and its Cancel.
            if ctx.chat.now().is_some() {
                return Ok(());
            }
            let Some(p) = ctx.meaning.begin("builtin") else { return Ok(()) };
            let (app, index) = (app.clone(), ctx.index.clone());
            std::thread::spawn(move || {
                let ctx = app.state::<Ctx>();
                let cfg = ctx.cfg().search.clone();
                let done = coxswain_core::meaning::download_for(&cfg, &p).map_err(|e| e.to_string()).and_then(|()| {
                    // A server chosen meanwhile, and said yes to, stays.
                    let now = ctx.cfg().search.clone();
                    if (&now.meaning_engine, &now.meaning_url, &now.meaning_model, &now.meaning_builtin) != (&cfg.meaning_engine, &cfg.meaning_url, &cfg.meaning_model, &cfg.meaning_builtin) {
                        return Ok(());
                    }
                    let on = serde_json::json!({ "meaning_engine": "builtin", "search_meaning": true, "search_text": true });
                    let cfg = coxswain_core::settings::save(on.as_object().expect("an object"))?;
                    *ctx.cfg.write().map_err(|e| e.to_string())? = cfg;
                    let _ = app.emit("config-changed", ());
                    Ok(())
                });
                p.end(&done);
                index.restart();
            });
            return Ok(());
        }
        "cancel" => {
            ctx.meaning.cancel();
            return Ok(());
        }
        "off" => set(false)?,
        _ => return Err(format!("no such action: {what}")),
    }
    let index = ctx.index.clone();
    tauri::async_runtime::spawn_blocking(move || index.restart()).await.map_err(|e| e.to_string())
}

/// Start the search helper with the session, or stop doing so; the helper running now makes
/// way for the right one.
#[tauri::command]
async fn index_service(on: bool, ctx: tauri::State<'_, Ctx>) -> Res<()> {
    let index = ctx.index.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let done = if on { coxswain_core::tools::this_app().and_then(|exe| coxswain_core::service::install(&exe)) } else { coxswain_core::service::uninstall() };
        index.restart();
        done.map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

/// "now": read the backlog at full speed; "read_again": every file's meaning again; "forget": empty the store; "restart": a helper
/// with the settings as they are now.
#[tauri::command]
async fn index_action(what: String, ctx: tauri::State<'_, Ctx>) -> Res<()> {
    use coxswain_core::gentle::pause::For;
    let index = ctx.index.clone();
    tauri::async_runtime::spawn_blocking(move || {
        match what.as_str() {
        "now" => index.index_now(),
        "forget" => index.forget(),
        "resume_reading" => return index.pause_reading(None).map_err(|e| e.to_string()),
        "pause_hour" => return index.pause_reading(Some(For::Hour.until())).map_err(|e| e.to_string()),
        "pause_tomorrow" => return index.pause_reading(Some(For::Tomorrow.until())).map_err(|e| e.to_string()),
        "pause_resumed" => return index.pause_reading(Some(For::Resumed.until())).map_err(|e| e.to_string()),
        "pause" => index.transcribe_pause(true, false),
        "resume" => index.transcribe_pause(false, false),
        "stop_transcribing" => index.transcribe_pause(false, true),
        "retry_pulls" => index.retry_pulls(),
        "read_again" => return index.read_again(),
        _ => index.restart(),
        }
        Ok(())
    })
    .await
    .map_err(|e| e.to_string())?
}

/// *Transcribe speech*'s question: the recordings among `paths` (folders gone through), and
/// what to ask; or, with transcribing off, why.
#[derive(Serialize)]
struct TranscribePlan {
    files: Vec<PathBuf>,
    text: String,
    off: bool,
}

#[tauri::command]
async fn transcribe_plan(paths: Vec<PathBuf>, ctx: tauri::State<'_, Ctx>) -> Res<TranscribePlan> {
    let (cfg, index) = (ctx.cfg().clone(), ctx.index.clone());
    if !cfg.search.whisper || !cfg.search.text {
        return Ok(TranscribePlan { files: vec![], text: coxswain_core::t!("whisper.off"), off: true });
    }
    blocking(move || {
        let survey = coxswain_core::transcribe::survey(&paths);
        let rate = index.status().transcripts.and_then(|t| t.rate);
        let text = if survey.files.is_empty() { coxswain_core::t!("whisper.none") } else { coxswain_core::transcribe::plan_text(&cfg, &survey, rate) };
        Ok(TranscribePlan { files: survey.files, text, off: false })
    })
    .await
}

/// Hand `files` to the helper to transcribe: how many it took.
#[tauri::command]
async fn transcribe(files: Vec<PathBuf>, ctx: tauri::State<'_, Ctx>) -> Res<usize> {
    let index = ctx.index.clone();
    blocking(move || index.transcribe(&files).ok_or_else(|| coxswain_core::t!("whisper.no_helper"))).await
}

/// The transcript of a recording, done or under way, for the preview.
#[tauri::command]
async fn transcript(path: PathBuf, ctx: tauri::State<'_, Ctx>) -> Res<Option<coxswain_core::transcribe::Transcript>> {
    let index = ctx.index.clone();
    blocking(move || Ok(index.transcript(&path))).await
}

/// Whether `name` names a Whisper model file in a repository on Hugging Face
/// (`owner/repository/file.bin`), else why not. Nothing is asked of the Hub.
#[tauri::command]
fn whisper_name(name: String) -> Res<()> {
    coxswain_core::hub_models::whisper_name(&name).map(|_| ())
}

/// The Whisper models to choose from, each with its size and whether it suits this machine.
#[tauri::command]
async fn whisper_models(ctx: tauri::State<'_, Ctx>) -> Res<Vec<(String, String)>> {
    let cfg = ctx.cfg().clone();
    blocking(move || Ok(coxswain_core::transcribe::choices(&cfg))).await
}

/// What Find shows: its rows, where the cursor starts, what can be searched (the footer), and
/// why Ask cannot be asked yet.
#[derive(Serialize)]
struct FindOut {
    /// `find::Row`s; a row that says what is missing has its `text`, its `step` and the
    /// `dismiss` id that sends it away for good.
    rows: Vec<serde_json::Value>,
    start: usize,
    footer: String,
    ask: Option<coxswain_core::find::Off>,
    /// The names are still being counted: Find asks again.
    building: bool,
}

/// The GUI lists every hit it gets as a row, so it takes fewer than the TUI, which only draws
/// what fits on screen. A group's count still counts them all.
const GUI_MAX_HITS: usize = 500;

/// Find: `query` under the kind `chip`, below `scope` when given. `ask_problem`: why the chat
/// model cannot answer, as `ask_check` said.
#[tauri::command]
async fn find(query: String, scope: Option<PathBuf>, chip: coxswain_core::find::Kind, ask_problem: Option<String>, ctx: tauri::State<'_, Ctx>) -> Res<FindOut> {
    use coxswain_core::find::{self, Kind, Off};
    // A CPU-bound scan (rayon, all cores), so off the async runtime's worker threads.
    let (index, cfg) = (ctx.index.clone(), ctx.cfg().search.clone());
    let dismissed = ctx.state.lock().map_err(|e| e.to_string())?.notices_dismissed.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let kind = find::parse(&query).0.unwrap_or(chip);
        let rows = if kind == Kind::All { find::ALL_ROWS } else { cfg.max_results.min(GUI_MAX_HITS) };
        let found = index.find(&query, scope.as_deref(), chip, rows, find::away_shown(&dismissed));
        let ask = find::ask_ready(&cfg).and_then(|_| ask_problem.map_or(Ok(()), |p| Err(Off::AskModel(p))));
        let poor = coxswain_core::setup::poor(&cfg, false);
        let rows = find::rows(&query, chip, &found, ask.clone(), &poor, |id| dismissed.iter().any(|d| d == id));
        let status = index.status();
        let start = find::start(&query, &rows);
        let rows = rows
            .iter()
            .map(|r| {
                let mut r = r.clone();
                if let find::Row::Hit { hit, .. } = &mut r {
                    hit.path = names::path(&hit.path);
                }
                let mut v = serde_json::to_value(&r).unwrap_or_default();
                match &r {
                    find::Row::Ask { off: Some(off) } | find::Row::Off { off, .. } => {
                        v["text"] = off.text().into();
                        v["step"] = off.step().into();
                        v["dismiss"] = off.dismiss_id().into();
                    }
                    find::Row::Slow { poor } => v["dismiss"] = poor.id.clone().into(),
                    find::Row::Away { disks, hidden } => v["text"] = find::away_text(disks, *hidden).into(),
                    find::Row::Hit { hit, .. } => {
                        if let Some(away) = &hit.away {
                            v["hit"]["mark"] = away.mark().into();
                        }
                    }
                    _ => {}
                }
                v
            })
            .collect();
        FindOut { start, rows, footer: find::footer(&status), ask: ask.err(), building: status.state == State::Building }
    })
    .await
    .map_err(|e| e.to_string())
}

/// Enter on Find's line of disks that are not plugged in: their hits hidden, or shown again.
#[tauri::command]
async fn find_away(app: tauri::AppHandle) -> Res<()> {
    with_ctx(app, move |ctx| ctx.edit(coxswain_core::find::toggle_away)).await
}

/// Where a hit of Find or a source of Ask opens: on a disk that is not plugged in, where the
/// disk is mounted now, or the error "Plug in BACKUP1 to open this file".
#[tauri::command]
async fn hit_place(path: PathBuf, away: Option<coxswain_core::store::Away>) -> Res<PathBuf> {
    blocking(move || coxswain_core::find::place(&coxswain_core::index::Hit { path, away, ..Default::default() })).await
}

/// "Read this folder too": `dir` added to the folders whose text is read; the helper starts again.
#[tauri::command]
async fn find_read_too(dir: PathBuf, app: tauri::AppHandle, ctx: tauri::State<'_, Ctx>) -> Res<UiConfig> {
    let roots = coxswain_core::find::read_too(&ctx.cfg().search, &dir);
    let mut changes = serde_json::Map::new();
    changes.insert("text_roots".into(), serde_json::to_value(roots).map_err(|e| e.to_string())?);
    let cfg = save_settings(changes, app).await?;
    let index = ctx.index.clone();
    tauri::async_runtime::spawn_blocking(move || index.restart()).await.map_err(|e| e.to_string())?;
    Ok(cfg)
}

/// What an Ask sends while it runs: first the numbered sources, then the answer piece by piece.
#[derive(Clone, Serialize)]
#[serde(tag = "k", rename_all = "snake_case")]
enum AskEvent {
    /// `away`: each source's disk when it is not plugged in, with its mark.
    Sources { paths: Vec<PathBuf>, similar: Vec<usize>, read: String, away: Vec<Option<(coxswain_core::store::Away, String)>> },
    /// The answer's next words, and how it now reads (`answer::Answer::push`): the blocks from a
    /// number on.
    Piece { text: String, view: Option<(usize, Vec<coxswain_core::answer::Block>)> },
}

impl AskEvent {
    /// The sources, their paths as the page gets them (`names`): one that is no text would keep
    /// all of them from being sent.
    fn sources(paths: &[PathBuf], similar: Vec<usize>, read: String, away: Vec<Option<(coxswain_core::store::Away, String)>>) -> Self {
        AskEvent::Sources { paths: paths.iter().map(|p| names::path(p)).collect(), similar, read, away }
    }
}

/// Ask: `question` answered by the user's chat model from the closest excerpts (an overview of
/// the folder too, `here` without a scope, for a question about it as a whole), with the
/// questions and answers `earlier` in this Find file. Nothing is kept.
#[tauri::command]
async fn ask(question: String, earlier: Vec<(String, String)>, scope: Option<PathBuf>, here: PathBuf, on_event: tauri::ipc::Channel<AskEvent>, ctx: tauri::State<'_, Ctx>) -> Res<()> {
    use std::sync::atomic::Ordering;
    let (index, cfg, asking) = (ctx.index.clone(), ctx.cfg().search.clone(), ctx.asking.clone());
    let away = coxswain_core::find::away_shown(&ctx.state.lock().map_err(|e| e.to_string())?.notices_dismissed);
    let me = asking.fetch_add(1, Ordering::SeqCst) + 1;
    tauri::async_runtime::spawn_blocking(move || {
        // The chat model loads while the sources are looked up.
        coxswain_core::meaning::warm(&cfg);
        let (sources, similar, failed) = coxswain_core::ask::sources(|q, s, b| index.passages(q, s, b, away), &cfg, &earlier, &question, scope.as_deref(), &here)?;
        let paths: Vec<PathBuf> = sources.iter().map(|(p, _)| p.clone()).collect();
        let away = index.away(&paths).into_iter().map(|a| a.map(|a| { let mark = a.mark(); (a, mark) })).collect();
        let _ = on_event.send(AskEvent::sources(&paths, similar, coxswain_core::ask::read(&sources, failed.as_deref()), away));
        // Stopped while searching: the model is not asked (a request it would work on alone).
        if asking.load(Ordering::SeqCst) != me {
            return Ok(());
        }
        let mut reading = coxswain_core::answer::Answer::default();
        let done = index.answer(&cfg, &earlier, &question, &sources, |text| {
            asking.load(Ordering::SeqCst) == me && (text.is_empty() || on_event.send(AskEvent::Piece { text: text.to_string(), view: reading.push(text) }).is_ok())
        });
        // What was held back while more could come.
        if asking.load(Ordering::SeqCst) == me {
            let _ = on_event.send(AskEvent::Piece { text: String::new(), view: Some(reading.finish()) });
        }
        done
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Stop the answer being written.
#[tauri::command]
fn ask_stop(ctx: tauri::State<Ctx>) {
    ctx.asking.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
}

fn resolve(base: &Path, s: &str) -> PathBuf {
    let p = bfs::resolve(base, s);
    coxswain_core::fs::canonical(&p).unwrap_or(p)
}

#[tauri::command]
async fn resolve_path(base: PathBuf, input: String) -> Res<PathBuf> {
    blocking(move || Ok(resolve(&base, &input))).await
}

/// What an Add box under Settings → Finding files → Folders adds (`settings::folder_to_add`).
#[tauri::command]
async fn folder_to_add(panel: PathBuf, input: String) -> Res<Option<PathBuf>> {
    blocking(move || Ok(coxswain_core::settings::folder_to_add(&panel, &input))).await
}

/// How far the file operation under way is, for its progress bar: the item it is on, of how
/// many, its name, how many wait their turn behind it, and whether Stop was pressed.
#[derive(Clone, Default, serde::Serialize)]
struct JobProgress {
    at: usize,
    all: usize,
    name: String,
    waiting: usize,
    stopping: bool,
    /// Inside the item it is on, where that is known (an extract): how far (0 to 1), and the
    /// line that says it ("1.2 GB of 4.5 GB · 80.0 MB/s · 2 min left").
    part: Option<f64>,
    bytes: Option<String>,
    #[serde(skip)]
    stop: Arc<std::sync::atomic::AtomicBool>,
    #[serde(skip)]
    counted: Arc<coxswain_core::undo::Bytes>,
}

static JOB: Mutex<Option<JobProgress>> = Mutex::new(None);
static WAITING: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// `op` on `paths` (to `dst`), as both apps run it, on a blocking thread: a big copy must not
/// hold one of the async runtime's few workers. One at a time: one asked for while another runs
/// waits its turn. The folders it changes are forgotten while it runs and measured again after,
/// what can be undone goes into the history, and failures come back as one message. Stopped
/// (`job_stop`), the line that says how far it got; one that waited is not started.
async fn job(ctx: &Ctx, op: Op, paths: Vec<PathBuf>, dst: PathBuf, password: Option<String>) -> Res<Option<String>> {
    let touched = op.touches(&paths, &dst);
    let (failed, stopped, ()) = job_of(ctx, op, paths, touched, move |paths, stop, counted, at| (coxswain_core::undo::run_counted(op, paths, &dst, password.as_deref(), stop, counted, at), ())).await?;
    // One line for each item that failed: the page counts them for the title. Stopped as well,
    // the failures are said; stopped alone, how far it got.
    let errors: Vec<String> = failed.iter().map(|(p, e)| format!("{}: {e}", p.display())).collect();
    if errors.is_empty() { Ok(stopped) } else { Err(errors.join("\n")) }
}

/// `job` for the work `run` on `paths`, which changes the folders `touched`: what failed, each
/// with why in one line; the line of a stop; and what else `run` gives.
async fn job_of<T: Default + Send + 'static>(
    ctx: &Ctx,
    op: Op,
    paths: Vec<PathBuf>,
    touched: Vec<PathBuf>,
    run: impl FnOnce(&[PathBuf], &Arc<std::sync::atomic::AtomicBool>, &Arc<coxswain_core::undo::Bytes>, &mut dyn FnMut(usize)) -> (coxswain_core::undo::Ran, T) + Send + 'static,
) -> Res<(Vec<(PathBuf, String)>, Option<String>, T)> {
    use std::sync::atomic::Ordering;
    let stop = ctx.job_stop.lock().map_err(|e| e.to_string())?.clone();
    WAITING.fetch_add(1, Ordering::SeqCst);
    let turn = ctx.job_turn.lock().await;
    WAITING.fetch_sub(1, Ordering::SeqCst);
    if stop.load(Ordering::SeqCst) {
        return Ok((vec![], Some(coxswain_core::undo::stopped_line(op, 0, paths.len())), T::default()));
    }
    touched.iter().for_each(|p| ctx.sizer.forget(p));
    let names: Vec<String> = paths.iter().map(|p| p.file_name().unwrap_or_default().to_string_lossy().into_owned()).collect();
    let counted = Arc::new(coxswain_core::undo::Bytes::default());
    *JOB.lock().map_err(|e| e.to_string())? = Some(JobProgress { all: paths.len(), name: names.first().cloned().unwrap_or_default(), stop: stop.clone(), counted: counted.clone(), ..Default::default() });
    let ran = tauri::async_runtime::spawn_blocking(move || {
        run(&paths, &stop, &counted, &mut |i| {
            if let Some(p) = JOB.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
                (p.at, p.name) = (i, names.get(i).cloned().unwrap_or_default());
            }
        })
    })
    .await;
    *JOB.lock().unwrap_or_else(|e| e.into_inner()) = None;
    drop(turn);
    let (ran, more) = ran.map_err(|e| e.to_string())?;
    ctx.changed(&touched);
    ctx.remember(ran.rec);
    Ok((ran.failed.into_iter().map(|(p, e)| (p, e.to_string().replace('\n', " "))).collect(), ran.stopped, more))
}

/// The file operation under way, for its progress bar; `None` when none runs.
#[tauri::command]
fn job_progress() -> Option<JobProgress> {
    let mut p = JOB.lock().unwrap_or_else(|e| e.into_inner()).clone()?;
    p.waiting = WAITING.load(std::sync::atomic::Ordering::SeqCst);
    p.stopping = p.stop.load(std::sync::atomic::Ordering::SeqCst);
    p.part = p.counted.now().map(|(done, all)| done as f64 / all as f64);
    p.bytes = p.counted.line();
    Some(p)
}

/// Stop: the file operation under way stops (the file it is on removed, what is done kept),
/// and those waiting their turn are not started. Operations asked for after it run.
#[tauri::command]
fn job_stop(ctx: tauri::State<Ctx>) -> Res<()> {
    let mut stop = ctx.job_stop.lock().map_err(|e| e.to_string())?;
    stop.store(true, std::sync::atomic::Ordering::SeqCst);
    *stop = Arc::default();
    Ok(())
}

/// Run `op` on every source, as an operation that can be undone (on a blocking thread, like
/// `job`): what can be of it goes into the history; failures come back as one message.
async fn each_undo(ctx: &Ctx, kind: UndoKind, paths: Vec<PathBuf>, op: impl Fn(&mut Record, &Path) -> std::io::Result<()> + Send + 'static) -> Res<()> {
    let (rec, r) = tauri::async_runtime::spawn_blocking(move || {
        let mut rec = Record::new(kind);
        let errors: Vec<String> = paths.iter().filter_map(|p| op(&mut rec, p).err().map(|e| format!("{}: {e}", p.display()))).collect();
        (rec, if errors.is_empty() { Ok(()) } else { Err(errors.join("\n")) })
    })
    .await
    .map_err(|e| e.to_string())?;
    ctx.remember(rec);
    r
}

/// `f` on a blocking thread, its answer back here.
async fn blocking<T: Send + 'static>(f: impl FnOnce() -> Res<T> + Send + 'static) -> Res<T> {
    tauri::async_runtime::spawn_blocking(f).await.map_err(|e| e.to_string())?
}

/// `f` with the app's context on a blocking thread (`blocking`), its answer back here.
async fn with_ctx<T: Send + 'static>(app: tauri::AppHandle, f: impl FnOnce(&Ctx) -> Res<T> + Send + 'static) -> Res<T> {
    blocking(move || f(&app.state::<Ctx>())).await
}

#[tauri::command]
async fn copy(paths: Vec<PathBuf>, base: PathBuf, dest: String, password: Option<String>, ctx: tauri::State<'_, Ctx>) -> Res<Option<String>> {
    // The password of a locked archive, held for this copy only.
    job(&ctx, Op::Copy, paths, resolve(&base, &dest), password).await
}

#[tauri::command]
async fn rename(paths: Vec<PathBuf>, base: PathBuf, dest: String, password: Option<String>, ctx: tauri::State<'_, Ctx>) -> Res<Option<String>> {
    job(&ctx, Op::Move, paths, resolve(&base, &dest), password).await
}

/// How deleting `paths` goes (as in the terminal app): for good inside an archive or where the
/// trash cannot take them, and then asked even when deleting is not confirmed.
#[tauri::command]
async fn delete_plan(paths: Vec<PathBuf>, forever: bool, inside: bool) -> Res<bfs::DeletePlan> {
    blocking(move || Ok(bfs::delete_plan(&paths, forever, inside))).await
}

/// To the trash, or gone for good with `forever` (as `delete_plan` says). Inside a locked 7z,
/// `password` opens it.
#[tauri::command]
async fn delete(paths: Vec<PathBuf>, forever: bool, password: Option<String>, ctx: tauri::State<'_, Ctx>) -> Res<Option<String>> {
    job(&ctx, if forever { Op::Forever } else { Op::Trash }, paths, PathBuf::new(), password).await
}

/// Why F8 left `paths` out of their disk's bin when folders on the way are open to other users:
/// `[why, fix label or null, the paths kept out]`, or null (`fs::open_way`, #1264).
#[tauri::command]
async fn bin_open_way(paths: Vec<PathBuf>) -> Res<Option<(String, Option<String>, Vec<PathBuf>)>> {
    blocking(move || Ok(bfs::open_way(&paths))).await
}

/// The fix `bin_open_way` offers: those folders closed to other users (`chmod go-w`); the page
/// then moves `paths` to the bin again.
#[tauri::command]
async fn bin_close_way(paths: Vec<PathBuf>) -> Res<()> {
    blocking(move || bfs::close_on_way(&paths).map_err(|e| e.to_string())).await
}

/// Async, as inside an archive the archive is written anew.
#[tauri::command]
async fn mkdir(base: PathBuf, name: String, password: Option<String>, ctx: tauri::State<'_, Ctx>) -> Res<PathBuf> {
    let d = resolve(&base, &name);
    job(&ctx, Op::Mkdir, vec![d.clone()], PathBuf::new(), password).await?;
    Ok(d)
}

/// Bytes and file count of a folder when it is cheap (measured lately, or in the store), never
/// walked: for "..". The store's answer is a round trip to the helper, so off the main thread.
#[tauri::command]
async fn dir_size_known(path: PathBuf, ctx: tauri::State<'_, Ctx>) -> Res<Option<(u64, u64)>> {
    let sizer = ctx.sizer.clone();
    tauri::async_runtime::spawn_blocking(move || sizer.known_only(&path)).await.map_err(|e| e.to_string())
}

/// Bytes and file count of each folder. With `tab` it is that tab's background measuring: the
/// run before it stops, and a size measured a short while ago is taken as it is. Without, the
/// user asked, and gets a fresh measure. A folder that was stopped is left out.
#[tauri::command]
async fn dir_sizes(paths: Vec<PathBuf>, tab: Option<String>, ctx: tauri::State<'_, Ctx>) -> Res<BTreeMap<PathBuf, (u64, u64)>> {
    use std::sync::atomic::{AtomicBool, Ordering};
    let (sizer, stop) = (ctx.sizer.clone(), Arc::new(AtomicBool::new(false)));
    match tab {
        Some(tab) => {
            if let Some(before) = ctx.measuring.lock().map_err(|e| e.to_string())?.insert(tab, stop.clone()) {
                before.store(true, Ordering::Relaxed);
            }
        }
        None => paths.iter().for_each(|p| sizer.forget(p)),
    }
    tauri::async_runtime::spawn_blocking(move || paths.into_iter().filter_map(|p| sizer.measure(&p, &stop).map(|s| (p, s))).collect())
        .await
        .map_err(|e| e.to_string())
}

/// A planned rename, with both names as the list shows them (a newline as `␊`).
#[derive(Serialize)]
struct PlannedShown {
    #[serde(flatten)]
    plan: Planned,
    from_shown: String,
    to_shown: String,
}

#[tauri::command]
async fn rename_plan(dir: PathBuf, selected: Vec<String>, pattern: String, replacement: String, flags: Flags) -> Res<Vec<PlannedShown>> {
    blocking(move || {
        let existing: Vec<String> = std::fs::read_dir(&dir)
            .map_err(|e| e.to_string())?
            .flatten()
            .map(|d| d.file_name().to_string_lossy().into_owned())
            .collect();
        let plan = rename::plan(&selected, &existing, &pattern, &replacement, flags)?;
        Ok(plan.into_iter().map(|p| PlannedShown { from_shown: rename::shown(&p.from), to_shown: rename::shown(&p.to), plan: p }).collect())
    })
    .await
}

/// A name as the Rename field shows it: a control character as its picture.
#[tauri::command]
fn rename_shown(name: String) -> String {
    rename::shown(&name)
}

/// The new name typed over `name` in the Rename field, or `None` when the text is as shown.
#[tauri::command]
fn rename_typed(name: String, typed: String) -> Option<String> {
    rename::typed(&name, &typed)
}

#[tauri::command]
async fn rename_apply(dir: PathBuf, plan: Vec<Planned>, ctx: tauri::State<'_, Ctx>) -> Res<()> {
    let (dir, plan) = blocking(move || rename::apply(&dir, &plan).map(|()| (dir, plan))).await?;
    let mut rec = Record::new(UndoKind::Rename);
    plan.iter().filter(|p| p.from != p.to).for_each(|p| rec.done(&dir.join(&p.from), &dir.join(&p.to)));
    ctx.remember(rec);
    Ok(())
}

/// Ctrl+Z: undo the newest operation. What it was, a line for each item left as it is, and
/// what is back where it was (the cursor goes there).
#[tauri::command]
async fn undo(ctx: tauri::State<'_, Ctx>) -> Res<coxswain_core::undo::Undone> {
    // One after the other, from before the pop: what this one is refused goes back before the next
    // looks, which may be an older change of the same file.
    static UNDOING: tauri::async_runtime::Mutex<()> = tauri::async_runtime::Mutex::const_new(());
    let _one = UNDOING.lock().await;
    let rec = ctx.undo.lock().map_err(|e| e.to_string())?.pop().ok_or_else(|| coxswain_core::t!("undo.nothing"))?;
    // In turn with the file operations: never under a copy or a move that runs.
    let _turn = ctx.job_turn.lock().await;
    // Stop stops it, a wait for a bin another Coxswain is busy in too.
    let stop = ctx.job_stop.lock().map_err(|e| e.to_string())?.clone();
    *JOB.lock().map_err(|e| e.to_string())? = Some(JobProgress { all: 1, name: rec.label(), stop: stop.clone(), ..Default::default() });
    let u = blocking(move || Ok(rec.undo_until(&stop, |_| {}))).await;
    *JOB.lock().unwrap_or_else(|e| e.into_inner()) = None;
    let mut u = u?;
    ctx.undo.lock().map_err(|e| e.to_string())?.undone(&mut u);
    ctx.changed(&u.touched);
    u.back.iter_mut().chain(&mut u.touched).for_each(|p| *p = names::path(p));
    Ok(u)
}

/// What Ctrl+Z would undo, and how many operations were kept so far (a new one: the page says
/// how to undo it).
#[tauri::command]
fn undo_next(ctx: tauri::State<Ctx>) -> (u64, Option<String>) {
    ctx.undo.lock().map(|h| (h.pushed, h.next())).unwrap_or_default()
}

/// The opener is watched for a moment, so "no application" comes back as an error.
#[tauri::command]
async fn open_path(path: PathBuf, ctx: tauri::State<'_, Ctx>) -> Res<()> {
    // A picker opens web and mail links, never a file: that would start a program on it.
    if ctx.pick.is_some() && !is_link(&path) {
        return Err(coxswain_core::t!("pick.refused"));
    }
    open_default(path).await
}

/// A web or mail address, not a file.
fn is_link(path: &Path) -> bool {
    let s = path.to_string_lossy().to_ascii_lowercase();
    ["https://", "http://", "mailto:"].iter().any(|p| s.starts_with(p))
}

async fn open_default(path: PathBuf) -> Res<()> {
    tauri::async_runtime::spawn_blocking(move || bfs::open_default(&path).map_err(|e| e.to_string())).await.map_err(|e| e.to_string())?
}

/// *Suggest a better translation*: a new GitHub issue for `language` in the browser. Nothing is
/// sent from here: the browser opens a page the user fills in and submits, or not.
#[tauri::command]
async fn suggest_translation(language: String) -> Res<()> {
    open_default(PathBuf::from(coxswain_core::i18n::suggest_url(coxswain_core::i18n::resolve(&language)))).await
}

/// `editor` from the config, else the desktop default. An editor that is not there fails at
/// once, and the shell's word for it is the error.
#[tauri::command]
async fn edit_path(path: PathBuf, ctx: tauri::State<'_, Ctx>) -> Res<()> {
    let editor = ctx.cfg().editor.clone();
    edit_at(path, None, editor).await
}

/// The built-in editor (Shift+F4): `path` read for editing (`edit::open`).
#[tauri::command]
async fn edit_open(path: PathBuf) -> Res<coxswain_core::edit::Doc> {
    blocking(move || {
        here(&path)?;
        coxswain_core::edit::open(&path)
    })
    .await
}

/// The built-in editor's text saved as the file was read; `"changed"` when the file changed on
/// the disk since `stamp` (none: saved over it whatever). The new stamp.
#[tauri::command]
async fn edit_save(path: PathBuf, text: String, encoding: coxswain_core::edit::Encoding, crlf: bool, stamp: Option<coxswain_core::edit::Stamp>) -> Res<coxswain_core::edit::Stamp> {
    use coxswain_core::edit::SaveError;
    blocking(move || {
        coxswain_core::edit::save(&path, &text, encoding, crlf, stamp.as_ref()).map_err(|e| match e {
            SaveError::Changed => "changed".to_string(),
            e => e.to_string(),
        })
    })
    .await
}

/// Lines of a hex dump, 16 bytes each: 64 KB. The UI says as much.
const HEX_LINES: usize = 4096;

/// Up to `max` bytes as text for the preview; binary files come back hex-dumped. On a
/// blocking thread: a slow share must not hold one of the runtime's workers.
#[tauri::command]
async fn read_text(path: PathBuf, max: usize) -> Res<(String, bool, bool)> {
    blocking(move || {
        here(&path)?;
        read_text_of(&path, max)
    })
    .await
}

fn read_text_of(path: &Path, max: usize) -> Res<(String, bool, bool)> {
    let (buf, truncated) = if !path.exists() && coxswain_core::archive::split(path).is_some() {
        // Inside an archive: its first part as it is unpacked, no copy on the disk.
        coxswain_core::archive::head(path, max as u64).map_err(|e| e.to_string())?
    } else {
        let mut buf = vec![];
        // A plain file only: a FIFO named `x.txt` would park this thread for ever (#1817).
        let f = coxswain_core::fs::open_regular(path).map_err(|e| e.to_string())?;
        let len = f.metadata().map(|m| m.len()).unwrap_or(0);
        f.take(max as u64).read_to_end(&mut buf).map_err(|e| e.to_string())?;
        let more = len > buf.len() as u64;
        (buf, more)
    };
    let len = if truncated { u64::MAX } else { buf.len() as u64 };
    // UTF-8, UTF-16 by its mark, else Latin-1; no text: a hex dump of the first 64 KB, four
    // thousand lines are plenty to see what a file is.
    match coxswain_core::view::decode(&buf) {
        Some(text) => Ok((text, truncated, false)),
        None => Ok((coxswain_core::view::hex(&buf, HEX_LINES).join("\n"), len > (HEX_LINES * 16) as u64, true)),
    }
}

/// The grammar a file's text is highlighted with (`code::language`): by its name, then what
/// `head`, the start of its text, says.
#[tauri::command]
fn code_language(path: String, head: String) -> Option<&'static str> {
    coxswain_core::code::language(&path, &head)
}

// ---------------------------------------------------------------- archives

/// A preview reads only what is on the disk, or a file the user asked to download: never a file
/// only in the cloud by itself, whatever the page asks.
pub(crate) fn here(path: &Path) -> Res<()> {
    if coxswain_core::cloud::unasked(path) { Err(format!("{}: {}", path.display(), coxswain_core::t!("cloud.online_only"))) } else { Ok(()) }
}

/// Where cloud storage is shown, and how many stores config.toml names; none when it names none.
#[tauri::command]
fn storage_place() -> Option<(PathBuf, usize)> {
    let n = coxswain_core::storage::named();
    coxswain_core::storage::path().filter(|_| n > 0).map(|p| (p, n))
}

/// The user pressed *Download and preview*: the previews may read (and download) this file.
#[tauri::command]
fn cloud_fetch(path: PathBuf) {
    coxswain_core::cloud::ask_for(&path);
}

#[tauri::command]
async fn extract(paths: Vec<PathBuf>, base: PathBuf, dest: String, password: Option<String>, ctx: tauri::State<'_, Ctx>) -> Res<Option<String>> {
    job(&ctx, Op::Extract, paths, resolve(&base, &dest), password).await
}

/// What Enter does on the entry at `path` (`enter::enter`), and what the status bar says of it.
#[derive(Serialize)]
struct EnterOn {
    enter: coxswain_core::enter::Enter,
    label: Option<String>,
    /// Inside an archive, a name whose bytes may say it is games (`enter::may_be_games`).
    maybe_games: bool,
}

#[tauri::command]
async fn enter_on(path: PathBuf, is_dir: bool, inside: bool) -> Res<EnterOn> {
    blocking(move || {
        use coxswain_core::enter;
        let place = if inside { enter::Place::Archive } else { enter::Place::Disk };
        let e = enter::enter(&path, is_dir, place);
        Ok(EnterOn { enter: e, label: enter::key_line(&path, is_dir, place), maybe_games: inside && !is_dir && enter::may_be_games(&path) })
    })
    .await
}

// ---------------------------------------------------------------- pick mode

/// Pick mode, Enter or a double-click: `marked` and `cursor` are (path, is a folder), as
/// `pick::Request::judge` takes them; `show_all`: the Show all switch. True: the page opens the
/// entry as usual. Chosen: the paths are written and the app exits with 0.
#[tauri::command]
async fn pick_choose(marked: Vec<(PathBuf, bool)>, cursor: Option<(PathBuf, bool)>, goes_in: bool, show_all: bool, app: tauri::AppHandle) -> Res<bool> {
    with_ctx(app, move |ctx| {
        let Some(req) = &ctx.pick else { return Err("not in pick mode".into()) };
        let req = coxswain_core::pick::Request { show_all, ..req.clone() };
        match req.judge(&marked, cursor, goes_in) {
            coxswain_core::pick::Verdict::Enter => Ok(true),
            coxswain_core::pick::Verdict::Refuse(why) => Err(coxswain_core::t!(why)),
            coxswain_core::pick::Verdict::Choose(paths) => {
                let paths = paths.iter().map(|p| coxswain_core::pick::on_disk(p)).collect::<std::io::Result<Vec<_>>>().map_err(|e| e.to_string())?;
                picked(ctx, &paths).map(|()| false)
            }
        }
    })
    .await
}

/// Pick mode with `--save`: `name` in the folder `dir`; `replace`: the question whether the
/// file there may be replaced was said yes to. The name of a file that is there comes back, for
/// that question; chosen, the path is written and the app exits with 0.
#[tauri::command]
async fn pick_save(dir: PathBuf, name: String, replace: bool, app: tauri::AppHandle) -> Res<Option<String>> {
    with_ctx(app, move |ctx| {
        let Some(req) = &ctx.pick else { return Err("not in pick mode".into()) };
        match req.save_to(&dir, &name, replace) {
            coxswain_core::pick::Save::Choose(path) => picked(ctx, &[path]).map(|()| None),
            coxswain_core::pick::Save::Ask(path) => Ok(Some(path.file_name().unwrap_or_default().to_string_lossy().into_owned())),
            coxswain_core::pick::Save::Refuse(why) => Err(coxswain_core::t!(why)),
        }
    })
    .await
}

/// The paths chosen go to the file or the original standard output, and the app ends with 0.
/// Once only: a second Enter while the window closes writes nothing more.
fn picked(ctx: &Ctx, paths: &[PathBuf]) -> Res<()> {
    let Some(req) = &ctx.pick else { return Err("not in pick mode".into()) };
    let mut out = ctx.pick_out.lock().map_err(|e| e.to_string())?;
    if PICKED.load(std::sync::atomic::Ordering::SeqCst) {
        return Ok(());
    }
    match out.as_mut() {
        Some(f) => req.write(paths, f),
        None => req.write(paths, &mut std::io::sink()),
    }
    .map_err(|e| e.to_string())?;
    PICKED.store(true, std::sync::atomic::Ordering::SeqCst);
    // The caller's pipe is closed now, so `$(coxswain-gui --pick)` has its answer at once.
    *out = None;
    if let Some(app) = ctx.app.get() {
        app.exit(0);
    }
    Ok(())
}

/// What pick mode refuses from the page, whatever reaches it (a key, a menu, a drop, the
/// command line): every command that writes, moves or deletes files, runs a program on them,
/// or writes settings or the session. A picker only chooses.
const PICK_REFUSES: &[&str] = &[
    "copy", "rename", "delete", "dupes_bin", "mkdir", "archive_unpack_beside", "cloud_fetch", "rename_apply", "replace_apply", "attrs_apply", "sync_apply", "undo", "edit_open", "edit_save", "edit_path", "compare_take", "compare_save", "compare_undo",
    "open_keys", "open_config_at", "scripts_folder", "run_command", "run_script", "add_user_command", "extract", "pack", "set_flags", "set_permissions", "paste", "start_drag", "set_tags", "set_note",
    "save_session", "save_favorites", "repo_edit", "git_switch", "git_new_branch", "git_tool", "remote_run", "bin_restore", "bin_delete", "bin_empty",
    "chess_engine_set", "chess_engine_test", "chess_engine_config", "ebook_run", "searchable_run", "viruses_run", "viruses_act", "media_run", "export_run", "sums_make", "split_file", "join_parts", "transcribe",
    "save_settings", "set_preview_tool", "disk_clear", "models_action", "index_action", "meaning_action", "chat_action", "index_service", "meaning_pull", "pull_image", "image_update", "remove_image", "clear_preview_cache", "suggest_translation",
    "preview_with", "bin_close_way", "bin_finder", "find_read_too", "plugin_install", "plugin_remove", "plugin_trust", "plugin_choose", "plugin_part", "plugin_text",
];

/// The password of the locked archive `path` is in (or is), kept in memory for this run.
#[tauri::command]
async fn archive_password(path: PathBuf, password: String) -> Res<()> {
    blocking(move || {
        if let Some((archive, _)) = coxswain_core::archive::split(&path).or_else(|| coxswain_core::archive::is_archive(&path).then(|| (path.clone(), String::new()))) {
            coxswain_core::archive::remember(&archive, &password);
        }
        Ok(())
    })
    .await
}

/// Whether a password was given for the archive `path` is in: one that still fails was wrong.
#[tauri::command]
async fn archive_has_password(path: PathBuf) -> Res<bool> {
    // Which archive `path` is in is found on the disk.
    blocking(move || Ok(coxswain_core::archive::split(&path).is_some_and(|(a, _)| coxswain_core::archive::has_password(&a)))).await
}

/// A copy of a file inside an archive, to preview: see `archive::peek`.
#[tauri::command]
async fn archive_peek(path: PathBuf) -> Res<PathBuf> {
    blocking(move || {
        here(&path)?;
        // A file in a history: as it was at that commit.
        // An object in cloud storage: fetched, up to `[storage] preview_mb`.
        let peek = if coxswain_core::storage::inside(&path) { coxswain_core::storage::peek } else if history::is_history(&path) { history::peek } else { coxswain_core::archive::peek };
        peek(&path).map_err(|e| e.to_string())
    })
    .await
}

/// A game database too large to look at inside its archive: where it would be unpacked beside
/// the archive, and its size (`archive::beside`); `None` for any other file.
#[tauri::command]
async fn archive_beside(path: PathBuf) -> Option<(coxswain_core::archive::Beside, bool)> {
    tauri::async_runtime::spawn_blocking(move || coxswain_core::archive::beside(&path).map(|b| {
        let whole = b.unpacked();
        (b, whole)
    }))
    .await
    .ok()
    .flatten()
}

/// The files of `beside` copied out of their archive into its folder (made first), as Copy
/// copies them (its progress, Stop, Undo); the ones there whole already are left.
#[tauri::command]
async fn archive_unpack_beside(beside: coxswain_core::archive::Beside, ctx: tauri::State<'_, Ctx>) -> Res<Option<String>> {
    if beside.files.is_empty() || beside.files.len() != beside.sizes.len() {
        return Err("nothing to unpack".into());
    }
    let folder = beside.folder.clone();
    // The folder made, and which files are not there whole yet: the disk.
    let paths = blocking(move || {
        std::fs::create_dir_all(&beside.folder).map_err(|e| e.to_string())?;
        Ok(beside.missing())
    })
    .await?;
    job(&ctx, Op::Copy, paths, folder, None).await
}

/// A new archive at `dest` (.zip, .7z, .tar, .tar.gz, ..., by its name) with `paths` in it,
/// locked with `password` if one is given (a 7z's names too with `hide_names`). The password
/// is kept in memory for this run only.
#[tauri::command]
async fn pack(paths: Vec<PathBuf>, base: PathBuf, dest: String, password: Option<String>, hide_names: bool, ctx: tauri::State<'_, Ctx>) -> Res<Option<String>> {
    let to = resolve(&base, &dest);
    let stopped = job(&ctx, Op::Pack { hide_names }, paths, to, password).await?;
    // The format is suggested next time, in both apps.
    ctx.edit_if(|st| ((), coxswain_core::archive::remember_format(st, &dest)))?;
    Ok(stopped)
}

/// What the pack dialog, or a copy into an archive, says when the disk may be short of room:
/// the archive (`dest`, named relative to `base`) is written beside itself first.
#[tauri::command]
async fn pack_room(paths: Vec<PathBuf>, base: PathBuf, dest: String) -> Option<String> {
    let to = resolve(&base, &dest);
    let archive = coxswain_core::archive::split(&to).map_or(to, |(a, _)| a);
    tauri::async_runtime::spawn_blocking(move || coxswain_core::archive::short_of_room(&archive, &paths)).await.ok().flatten()
}

// ---------------------------------------------------------------- properties

/// On a blocking thread: a folder's size is a walk of it, and the facts run `zfs` and `pkg`.
#[tauri::command]
async fn properties(path: PathBuf, ctx: tauri::State<'_, Ctx>) -> Res<bfs::Props> {
    let cfg = ctx.cfg().preview.clone();
    blocking(move || bfs::properties(&path).map(|p| coxswain_core::media::with_facts(p, &cfg, &path)).map_err(|e| format!("{}: {e}", path.display()))).await
}

/// The user flags named in `on` set on `path`, the others cleared (FreeBSD, macOS).
#[tauri::command]
async fn set_flags(path: PathBuf, on: Vec<String>) -> Res<()> {
    blocking(move || coxswain_core::flags::set_user(&path, &on.iter().map(String::as_str).collect::<Vec<_>>()).map_err(|e| e.to_string())).await
}

/// Unix permission bits when `mode` is given, else the read-only flag.
#[tauri::command]
async fn set_permissions(path: PathBuf, mode: Option<u32>, readonly: bool) -> Res<()> {
    blocking(move || {
        let mut perms = std::fs::metadata(&path).map_err(|e| e.to_string())?.permissions();
        match mode {
            #[cfg(unix)]
            Some(m) => std::os::unix::fs::PermissionsExt::set_mode(&mut perms, m & 0o7777),
            _ => perms.set_readonly(readonly),
        }
        std::fs::set_permissions(&path, perms).map_err(|e| e.to_string())
    })
    .await
}

// ---------------------------------------------------------------- clipboard

// Linux and BSD file managers exchange percent-encoded `file://` URIs; macOS and Windows take paths.
fn to_clip(p: &Path) -> String {
    if cfg!(any(windows, target_os = "macos")) {
        return p.to_string_lossy().into_owned();
    }
    let mut s = String::from("file://");
    for &b in p.as_os_str().as_encoded_bytes() {
        if b.is_ascii_alphanumeric() || b"/-_.~".contains(&b) {
            s.push(b as char);
        } else {
            s += &format!("%{b:02X}");
        }
    }
    s
}

fn from_clip(s: &str) -> PathBuf {
    let Some(rest) = s.strip_prefix("file://") else { return PathBuf::from(s) };
    let bytes = coxswain_core::fs::percent_decode(rest.as_bytes());
    // Its very bytes: read as text, a name that is none would be another file's.
    #[cfg(unix)]
    let name = <std::ffi::OsString as std::os::unix::ffi::OsStringExt>::from_vec(bytes);
    #[cfg(not(unix))]
    let name = String::from_utf8_lossy(&bytes).into_owned();
    PathBuf::from(name)
}

fn os_clipboard() -> Option<clipboard_rs::ClipboardContext> {
    clipboard_rs::ClipboardContext::new().ok()
}

/// Put files on the system clipboard (other file managers can paste them); a cut is
/// remembered here, since there is no portable way to mark one.
#[tauri::command(async)]
fn clip_set(paths: Vec<PathBuf>, cut: bool, ctx: tauri::State<Ctx>) -> Res<()> {
    use clipboard_rs::Clipboard;
    if let Some(c) = os_clipboard() {
        // Best effort: without a system clipboard, paste inside Coxswain still works.
        let _ = c.set_files(paths.iter().map(|p| to_clip(p)).collect());
    }
    *ctx.clip.lock().map_err(|e| e.to_string())? = (paths, cut);
    Ok(())
}

/// The name `p` is pasted under. One that is no text is refused: it would come out changed.
fn paste_name(p: &Path) -> std::io::Result<&str> {
    p.file_name().unwrap_or_default().to_str().ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidInput, coxswain_core::t!("err.odd_path")))
}

/// Paste into `dir`: files from the system clipboard, else what Coxswain copied. Moves when
/// Coxswain cut exactly those files. A name that is taken becomes `name (2)`.
#[tauri::command]
async fn paste(dir: PathBuf, ctx: tauri::State<'_, Ctx>) -> Res<(usize, bool)> {
    use clipboard_rs::Clipboard;
    let os: Vec<PathBuf> = os_clipboard().and_then(|c| c.get_files().ok()).unwrap_or_default().iter().map(|s| from_clip(s)).collect();
    // A program that put a name there as its bytes, not in `%` codes: it came changed, as in a drop.
    let os = blocking(move || {
        let text: Vec<PathBuf> = os.iter().filter(|p| p.to_str().is_some()).cloned().collect();
        coxswain_core::drag::sure(&text).map(|()| os)
    })
    .await?;
    let (paths, cut) = {
        let mut clip = ctx.clip.lock().map_err(|e| e.to_string())?;
        let cut = clip.1 && (os.is_empty() || os == clip.0);
        let paths = if os.is_empty() { clip.0.clone() } else { os };
        if paths.is_empty() {
            return Err(coxswain_core::t!("err.clipboard_no_files"));
        }
        if cut {
            // A cut pastes once.
            *clip = (vec![], false);
        }
        (paths, cut)
    };
    // ponytail: text copied elsewhere after a Coxswain copy still pastes Coxswain's files on
    // clipboards that report "no files" as empty; track the clipboard owner if that confuses.
    let (n, sizer) = (paths.len(), ctx.sizer.clone());
    each_undo(&ctx, if cut { UndoKind::Move } else { UndoKind::Copy }, paths, move |rec, p| {
        if cut && p.parent() == Some(dir.as_path()) {
            return Ok(()); // cut and pasted in place
        }
        let to = bfs::free_name(&dir, paste_name(p)?);
        sizer.forget(&to);
        if cut {
            sizer.forget(p);
        }
        rec.run(p, &to, None)
    })
    .await?;
    Ok((n, cut))
}

// ---------------------------------------------------------------- drag out, watching

/// A native drag of `paths`, so they can be dropped on other applications (and back on
/// Coxswain): what is only inside an archive or a git history is copied out first
/// (`drag::out`). `image`: the drag image, a PNG the page drew at `scale`. Returns the paths
/// dragged, which a drop back on a pane is known by.
#[tauri::command]
async fn start_drag(paths: Vec<PathBuf>, image: Vec<u8>, scale: i32, window: tauri::Window) -> Res<Vec<PathBuf>> {
    let real = blocking(move || coxswain_core::drag::out(&paths).map_err(|e| e.to_string())).await?;
    let dragged = real.clone();
    let (tx, rx) = std::sync::mpsc::channel();
    window
        .app_handle()
        .clone()
        .run_on_main_thread(move || {
            let _ = tx.send(native_drag(&window, dragged, image, scale));
        })
        .map_err(|e| e.to_string())?;
    let started = tauri::async_runtime::spawn_blocking(move || rx.recv().unwrap_or(false)).await.map_err(|e| e.to_string())?;
    // The button let go while the files were being copied out: they are ready for the next drag.
    if !started {
        return Err(coxswain_core::t!("drag.again"));
    }
    Ok(real)
}

/// GTK's own drag (the `drag` crate's GTK backend ended it before the other application had
/// asked for the files, so drops on other applications got nothing). Copy only: another file
/// manager must not move our files away by its own rules; a drop on a pane asks or goes by the
/// keys held (`drop_keys`).
#[cfg(all(unix, not(target_os = "macos")))]
fn native_drag(window: &tauri::Window, paths: Vec<PathBuf>, image: Vec<u8>, scale: i32) -> bool {
    use gtk::{gdk, gdk_pixbuf, glib, prelude::*};
    use std::{cell::RefCell, rc::Rc};
    let Ok(w) = window.gtk_window() else { return false };
    // Started when the button is still down, or the drag would hang on the pointer.
    let held = w.window().zip(w.display().default_seat().and_then(|s| s.pointer())).is_some_and(|(gw, p)| gw.device_position(&p).3.contains(gdk::ModifierType::BUTTON1_MASK));
    if !held {
        return false;
    }
    let uris: Vec<String> = paths.iter().filter_map(|p| glib::filename_to_uri(p, None).ok()).map(String::from).collect();
    let targets = gtk::TargetList::new(&[]);
    targets.add_uri_targets(0);
    let get = w.connect_drag_data_get(move |_, _, data, _, _| {
        data.set_uris(&uris.iter().map(String::as_str).collect::<Vec<_>>());
    });
    let Some(ctx) = w.drag_begin_with_coordinates(&targets, gdk::DragAction::COPY, 1, None, -1, -1) else {
        w.disconnect(get);
        return false;
    };
    let loader = gdk_pixbuf::PixbufLoader::new();
    if loader.write(&image).and_then(|()| loader.close()).is_ok()
        && let Some(surface) = loader.pixbuf().and_then(|pb| pb.create_surface(scale.max(1), w.window().as_ref()))
    {
        ctx.drag_set_icon_surface(&surface);
    }
    // The files are handed over after the drop: the handlers go when the drag has ended.
    let ids = Rc::new(RefCell::new(vec![get]));
    let end = w.connect_drag_end({
        let ids = ids.clone();
        move |w, _| ids.take().into_iter().for_each(|id| w.disconnect(id))
    });
    ids.borrow_mut().push(end);
    true
}

#[cfg(not(all(unix, not(target_os = "macos"))))]
fn native_drag(window: &tauri::Window, paths: Vec<PathBuf>, image: Vec<u8>, _scale: i32) -> bool {
    drag::start_drag(window, drag::DragItem::Files(paths), drag::Image::Raw(image), |_, _| {}, drag::Options::default()).is_ok()
}

/// Whether the files of a drop are surely the ones dropped (`drag::sure`), else why not.
#[tauri::command]
async fn drop_sure(paths: Vec<PathBuf>) -> Res<()> {
    blocking(move || coxswain_core::drag::sure(&paths)).await
}

/// The keys held at a drop on a pane: copy (Ctrl; Option on macOS) or move (Shift; Command on
/// macOS), as `drag::by_keys` reads them.
#[tauri::command]
async fn drop_keys(window: tauri::Window) -> Res<(bool, bool)> {
    let (tx, rx) = std::sync::mpsc::channel();
    window
        .app_handle()
        .clone()
        .run_on_main_thread(move || {
            let _ = tx.send(held_keys(&window));
        })
        .map_err(|e| e.to_string())?;
    tauri::async_runtime::spawn_blocking(move || rx.recv().unwrap_or_default()).await.map_err(|e| e.to_string())
}

#[cfg(all(unix, not(target_os = "macos")))]
fn held_keys(window: &tauri::Window) -> (bool, bool) {
    use gtk::{gdk, prelude::*};
    let Ok(w) = window.gtk_window() else { return (false, false) };
    let m = gdk::Keymap::for_display(&w.display()).map_or(0, |k| k.modifier_state());
    let m = gdk::ModifierType::from_bits_truncate(m);
    (m.contains(gdk::ModifierType::CONTROL_MASK), m.contains(gdk::ModifierType::SHIFT_MASK))
}

#[cfg(target_os = "macos")]
fn held_keys(_: &tauri::Window) -> (bool, bool) {
    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGEventSourceFlagsState(state: i32) -> u64;
    }
    // The combined session state; Option and Command.
    let f = unsafe { CGEventSourceFlagsState(0) };
    (f & 0x0008_0000 != 0, f & 0x0010_0000 != 0)
}

#[cfg(windows)]
fn held_keys(_: &tauri::Window) -> (bool, bool) {
    #[link(name = "user32")]
    unsafe extern "system" {
        fn GetAsyncKeyState(key: i32) -> i16;
    }
    // VK_CONTROL, VK_SHIFT; the high bit is set while held.
    let down = |k| unsafe { GetAsyncKeyState(k) } < 0;
    (down(0x11), down(0x10))
}

/// Watch exactly these folders (not their subfolders).
#[tauri::command]
async fn watch_dirs(dirs: Vec<PathBuf>, seq: u64, app: tauri::AppHandle) -> Res<()> {
    // `is_dir` and a watch for each folder: the disk. Only the newest call's folders are
    // watched, by the page's number (calls may start in any order here): an older one that
    // comes to the lock after it changes nothing.
    static NEWEST: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = seq;
    NEWEST.fetch_max(n, std::sync::atomic::Ordering::SeqCst);
    blocking(move || {
        let ctx = app.state::<Ctx>();
        let mut watched = ctx.watched.lock().map_err(|e| e.to_string())?;
        if NEWEST.load(std::sync::atomic::Ordering::SeqCst) != n {
            return Ok(());
        }
        let mut w = ctx.watcher.lock().map_err(|e| e.to_string())?;
        let Some(w) = w.as_mut() else { return Ok(()) };
        *ctx.asked.lock().map_err(|e| e.to_string())? = dirs.clone();
        *watched = coxswain_core::fs::watch_dirs(w, &watched, &dirs, &[]);
        Ok(())
    })
    .await
}

/// Emit `dir-changed` with the watched folders that changed, once 250 ms pass without a change,
/// and at most every 2 s while changes keep coming (`fs::Settle`, as the terminal app does).
fn start_watcher(app: &tauri::AppHandle) -> Option<coxswain_core::DirWatcher> {
    use notify::Watcher;
    use std::sync::mpsc::RecvTimeoutError;
    let (tx, rx) = std::sync::mpsc::channel::<notify::Result<notify::Event>>();
    let watcher = coxswain_core::DirWatcher::new(tx, notify::Config::default()).ok()?;
    let app = app.clone();
    std::thread::spawn(move || {
        let mut settle = coxswain_core::fs::Settle::default();
        loop {
            let first = match rx.recv_timeout(std::time::Duration::from_millis(250)) {
                Ok(e) => Some(e),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => break,
            };
            let events = first.into_iter().chain(rx.try_iter());
            let now = std::time::Instant::now();
            settle.add(events.flatten().filter(|e| !e.kind.is_access()).flat_map(|e| e.paths).collect(), now);
            let paths = settle.take(now);
            if paths.is_empty() {
                continue;
            }
            let ctx = app.state::<Ctx>();
            paths.iter().for_each(|p| ctx.sizer.forget(p));
            // A folder removed and made again is watched again, and one not watched yet is tried.
            // Locked in `watch_dirs`'s order, `asked` last, so a call meanwhile is not undone.
            let asked = {
                let (Ok(mut watched), Ok(mut w), Ok(asked)) = (ctx.watched.lock(), ctx.watcher.lock(), ctx.asked.lock()) else { continue };
                if let Some(w) = w.as_mut() {
                    *watched = coxswain_core::fs::watch_dirs(w, &watched, &asked, &paths);
                }
                asked.clone()
            };
            let changed = coxswain_core::fs::changed_dirs(&asked, &paths);
            if !changed.is_empty() {
                let _ = app.emit("dir-changed", changed);
            }
        }
    });
    Some(watcher)
}

// ---------------------------------------------------------------- duplicates

/// Scan for duplicate files and folders; one scan at a time. Poll `dupes_progress` meanwhile.
#[tauri::command]
async fn dupes_scan(options: coxswain_core::dupes::Options, ctx: tauri::State<'_, Ctx>) -> Res<coxswain_core::dupes::Report> {
    let p = Arc::new(coxswain_core::dupes::Progress::default());
    *ctx.dupes.lock().map_err(|e| e.to_string())? = Some(p.clone());
    let report = tauri::async_runtime::spawn_blocking(move || names::text_only(coxswain_core::dupes::scan(&options, &p))).await.map_err(|e| e.to_string());
    let cancelled = ctx.dupes.lock().map_err(|e| e.to_string())?.take().is_some_and(|p| p.cancel.load(std::sync::atomic::Ordering::Relaxed));
    if cancelled { Err(coxswain_core::t!("err.cancelled")) } else { report }
}

#[derive(Serialize)]
struct DupesProgress {
    phase: u64,
    files: u64,
    done: u64,
    total: u64,
    bytes: u64,
}

#[tauri::command]
fn dupes_progress(ctx: tauri::State<Ctx>) -> Option<DupesProgress> {
    use std::sync::atomic::Ordering::Relaxed;
    let p = ctx.dupes.lock().ok()?.clone()?;
    Some(DupesProgress { phase: p.phase.load(Relaxed), files: p.files.load(Relaxed), done: p.done.load(Relaxed), total: p.total.load(Relaxed), bytes: p.bytes.load(Relaxed) })
}

/// What `dupes_bin` did: what is gone from its place, what was left alone with why, and how far
/// it got when stopped.
#[derive(Serialize)]
struct DupesBinned {
    gone: Vec<PathBuf>,
    left: Vec<(PathBuf, String)>,
    stopped: Option<String>,
}

/// The `marked` copies of `groups` to the bin, each compared in full with a copy that stays
/// right before (`dupes::bin`): a file operation, with its progress, Stop and Undo.
#[tauri::command]
async fn dupes_bin(groups: Vec<Vec<PathBuf>>, marked: Vec<PathBuf>, ctx: tauri::State<'_, Ctx>) -> Res<DupesBinned> {
    let touched = Op::Trash.touches(&marked, Path::new(""));
    let (left, stopped, gone) = job_of(&ctx, Op::Trash, marked, touched, move |marked, stop, counted, at| coxswain_core::dupes::bin(&groups, marked, stop, counted, at)).await?;
    Ok(DupesBinned { gone, left, stopped })
}

#[tauri::command]
fn dupes_cancel(ctx: tauri::State<Ctx>) {
    if let Some(p) = ctx.dupes.lock().ok().and_then(|g| g.clone()) {
        p.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

// ---------------------------------------------------------------- space

/// Space's tree, and the lists of the folder last shown (its id, bytes by type, largest files):
/// worked out once per folder, not again for each resize.
#[derive(Default)]
pub struct SpaceTree {
    tree: Option<coxswain_core::space::Tree>,
    lists: Option<(u32, Arc<Vec<coxswain_core::space::TypeRow>>, Arc<Largest>)>,
}

/// The largest files: id, bytes, path, and the model a store's blob is (`space::Tree::label`).
type Largest = Vec<(u32, u64, PathBuf, Option<String>)>;

/// Walk `dir` for Space, keeping every file's size; one walk at a time, `space_progress`
/// meanwhile. The tree stays here for `space_view` until `space_close`. What it holds in all,
/// the files only in the cloud, and how long it took.
#[tauri::command]
async fn space_scan(dir: PathBuf, ctx: tauri::State<'_, Ctx>) -> Res<(u64, u64, u64, f64)> {
    use coxswain_core::space::{Progress, Tree, ROOT};
    let p = Arc::new(Progress::default());
    if let Some(old) = ctx.space_walk.lock().map_err(|e| e.to_string())?.replace(p.clone()) {
        old.stop.store(true, std::sync::atomic::Ordering::Relaxed);
    }
    let started = std::time::Instant::now();
    let walk = p.clone();
    let tree = tauri::async_runtime::spawn_blocking(move || Tree::scan(&dir, &walk)).await.map_err(|e| e.to_string())?;
    // Only the newest walk keeps its tree: an older one stopped late must not replace it.
    {
        let mut running = ctx.space_walk.lock().map_err(|e| e.to_string())?;
        if !running.as_ref().is_some_and(|r| Arc::ptr_eq(r, &p)) {
            return Err(coxswain_core::t!("err.cancelled"));
        }
        *running = None;
    }
    let tree = tree.ok_or_else(|| coxswain_core::t!("err.cancelled"))?;
    let (n, online) = (tree.node(ROOT), tree.online);
    let out = (n.size, n.files as u64, online, started.elapsed().as_secs_f64());
    *ctx.space.lock().map_err(|e| e.to_string())? = SpaceTree { tree: Some(tree), lists: None };
    Ok(out)
}

/// Files and bytes the walk has measured so far.
#[tauri::command]
fn space_progress(ctx: tauri::State<Ctx>) -> Option<(u64, u64)> {
    Some(ctx.space_walk.lock().ok()?.as_ref()?.now())
}

#[tauri::command]
fn space_cancel(ctx: tauri::State<Ctx>) {
    if let Some(p) = ctx.space_walk.lock().ok().and_then(|g| g.clone()) {
        p.stop.store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

/// Space closed: its tree is let go (a whole disk's can be large).
#[tauri::command]
async fn space_close(ctx: tauri::State<'_, Ctx>) -> Res<()> {
    space_cancel(ctx.clone());
    let space = ctx.space.clone();
    blocking(move || {
        let old = std::mem::take(&mut *space.lock().map_err(|e| e.to_string())?);
        drop(old);
        Ok(())
    })
    .await
}

/// A rectangle of the map as the window draws it: its type's row in `types` (-1 for folders
/// and small blocks), and the name and size of one big enough to carry a label.
#[derive(Serialize)]
struct SpaceTile {
    #[serde(flatten)]
    tile: coxswain_core::space::Tile,
    ty: i32,
    name: Option<String>,
    size: u64,
}

#[derive(Serialize)]
struct SpaceView {
    path: PathBuf,
    size: u64,
    files: u32,
    /// From the top down to the folder shown: (id, name).
    crumbs: Vec<(u32, String)>,
    tiles: Vec<SpaceTile>,
    types: Arc<Vec<coxswain_core::space::TypeRow>>,
    /// The largest files: id, size, path.
    largest: Arc<Largest>,
    /// Each family's colour, by its id.
    colours: BTreeMap<&'static str, &'static str>,
}

/// The treemap of the folder `zoom` (an id of the tree; 0 the top) in `w` × `h` pixels, with
/// its bytes by type and its largest files.
#[tauri::command]
async fn space_view(zoom: u32, w: f32, h: f32, ctx: tauri::State<'_, Ctx>) -> Res<SpaceView> {
    use coxswain_core::space::{Kind, Opts, Rect, ROOT};
    let space = ctx.space.clone();
    blocking(move || {
        let mut guard = space.lock().map_err(|e| e.to_string())?;
        let SpaceTree { tree, lists } = &mut *guard;
        let t = tree.as_ref().ok_or("no space tree")?;
        let zoom = if t.alive(zoom) { zoom } else { ROOT };
        let (types, largest) = match lists {
            Some((z, ty, l)) if *z == zoom => (ty.clone(), l.clone()),
            _ => {
                let ty = Arc::new(t.types(zoom));
                let l: Arc<Largest> = Arc::new(t.largest(zoom, 100).into_iter().map(|i| (i, t.node(i).size, names::path(&t.path(i)), Some(t.label(i)).filter(|l| *l != t.node(i).label()).map(|l| l.into_owned()))).collect());
                *lists = Some((zoom, ty.clone(), l.clone()));
                (ty, l)
            }
        };
        let row: std::collections::HashMap<&str, i32> = types.iter().enumerate().map(|(i, r)| (r.ext.as_str(), i as i32)).collect();
        // Rectangles under about 10 × 10 pixels go into their folder's block of small files,
        // which also bounds what a flat folder of a million files sends.
        let opts = Opts { pad: 2.0, head: 18.0, min_area: 100.0 };
        let tiles = t
            .layout(zoom, Rect { x: 0.0, y: 0.0, w, h }, &opts)
            .into_iter()
            .map(|tile| {
                let n = t.node(tile.id);
                let r = tile.rect;
                let labelled = match tile.kind {
                    // The window shows it only where it fits whole (or nearly).
                    Kind::File => r.w >= 40.0 && r.h >= 16.0,
                    Kind::Folder => r.w >= opts.head * 4.0 && r.h >= opts.head * 3.0,
                    Kind::Mount => r.w >= 48.0 && r.h >= 16.0,
                    Kind::Small => false,
                };
                SpaceTile {
                    ty: if tile.kind == Kind::File { row.get(t.ext(tile.id).as_str()).copied().unwrap_or(-1) } else { -1 },
                    name: labelled.then(|| t.label(tile.id).into_owned()),
                    size: n.size,
                    tile,
                }
            })
            .collect();
        let mut crumbs: Vec<(u32, String)> = vec![];
        let mut at = zoom;
        loop {
            let name = if at == ROOT { t.root.display().to_string() } else { t.label(at).into_owned() };
            crumbs.push((at, name));
            if at == ROOT {
                break;
            }
            at = t.node(at).parent;
        }
        crumbs.reverse();
        let n = t.node(zoom);
        Ok(SpaceView {
            path: names::path(&t.path(zoom)),
            size: n.size,
            files: n.files,
            crumbs,
            tiles,
            largest,
            types,
            colours: coxswain_core::space::Family::ALL.iter().map(|f| (f.id(), f.colour())).collect(),
        })
    })
    .await
}

/// What the window shows of one rectangle: its path, and whether it is a folder.
#[tauri::command]
async fn space_info(id: u32, ctx: tauri::State<'_, Ctx>) -> Res<Option<(PathBuf, bool)>> {
    let space = ctx.space.clone();
    blocking(move || {
        let g = space.lock().map_err(|e| e.to_string())?;
        Ok(g.tree.as_ref().filter(|t| t.alive(id)).map(|t| (names::path(&t.path(id)), t.node(id).dir)))
    })
    .await
}

/// The folder one level below `zoom` on the way to `id`: what a zoom in shows.
#[tauri::command]
async fn space_toward(zoom: u32, id: u32, ctx: tauri::State<'_, Ctx>) -> Res<Option<u32>> {
    let space = ctx.space.clone();
    blocking(move || {
        let g = space.lock().map_err(|e| e.to_string())?;
        Ok(g.tree.as_ref().filter(|t| t.alive(id) && t.alive(zoom)).and_then(|t| t.toward(zoom, id).filter(|&n| t.node(n).dir).or((id != zoom && t.node(id).dir).then_some(id))))
    })
    .await
}

/// These went (a delete from Space): out of the tree, which shows the rest. The bytes and
/// files left in all.
#[tauri::command]
async fn space_gone(paths: Vec<PathBuf>, ctx: tauri::State<'_, Ctx>) -> Res<Option<(u64, u32)>> {
    let space = ctx.space.clone();
    blocking(move || {
        let mut g = space.lock().map_err(|e| e.to_string())?;
        g.lists = None;
        let Some(t) = g.tree.as_mut() else { return Ok(None) };
        for p in paths.iter().filter(|p| std::fs::symlink_metadata(p).is_err()) {
            t.remove(p);
        }
        let n = t.node(coxswain_core::space::ROOT);
        Ok(Some((n.size, n.files)))
    })
    .await
}

// ---------------------------------------------------------------- commands & scripts

/// The most a command run from the command line or F2 prints that is kept: the rest is cut,
/// and the command ended there.
const RUN_CAP: usize = 4 << 20;

/// The stops of the commands running (Esc or Stop sets them all: `run_stop`).
static RUNS: Mutex<Vec<Arc<std::sync::atomic::AtomicBool>>> = Mutex::new(Vec::new());

fn output(c: std::process::Command, dir: &Path) -> Res<String> {
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    RUNS.lock().unwrap_or_else(|e| e.into_inner()).push(stop.clone());
    let ran = coxswain_core::tools::run_stoppable(c, dir, RUN_CAP, &stop);
    RUNS.lock().unwrap_or_else(|e| e.into_inner()).retain(|s| !Arc::ptr_eq(s, &stop));
    let ran = ran.map_err(|e| e.to_string())?;
    let mut text = String::from_utf8_lossy(&ran.out).into_owned();
    text += &String::from_utf8_lossy(&ran.err);
    if ran.cut {
        text += &format!("\n[{}]", coxswain_core::t!("run.cut", "size" => coxswain_core::settings::human(RUN_CAP as u64)));
    } else if ran.stopped {
        text += &format!("\n[{}]", coxswain_core::t!("run.stopped"));
    } else if let Some(status) = ran.status.filter(|s| !s.success()) {
        text += &format!("\n[{status}]");
    }
    Ok(text)
}

/// Esc or Stop while a command from the command line or F2 runs: it is ended (its own process).
#[tauri::command]
fn run_stop() {
    for s in RUNS.lock().unwrap_or_else(|e| e.into_inner()).iter() {
        s.store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

/// Run the command line the user typed in `dir`, by `sh` (the names the page puts in are quoted
/// for it), and return what it printed. `cd` is handled by the UI.
#[tauri::command]
async fn run_command(cmd: String, dir: PathBuf) -> Res<String> {
    blocking(move || output(coxswain_core::tools::Line::from(cmd).command(), &dir)).await
}

#[derive(Serialize)]
struct Script {
    key: String,
    label: String,
    /// Index into `user_menu::entries`, or a script file, or neither: "Add your own command".
    user: Option<usize>,
    path: Option<PathBuf>,
    /// Show the output even when there is none.
    wait: bool,
}

/// F2 in `dir` with `file` under the cursor: the user menu's entries that fit there, then the
/// executables in `<config>/coxswain/scripts/`, then "Add your own command".
#[tauri::command]
async fn scripts(dir: PathBuf, file: Option<PathBuf>, app: tauri::AppHandle) -> Res<Vec<Script>> {
    with_ctx(app, move |ctx| {
        // Read again: an entry just added in the editor shows at once.
        if let (Ok(new), Ok(mut cfg)) = (Config::load(), ctx.cfg.write()) {
            cfg.user_menu = new.user_menu;
        }
        // A copy: which entries fit asks the disk, and a save must not wait for a hung mount.
        let cfg = ctx.cfg().clone();
        let mut out: Vec<Script> = coxswain_core::user_menu::entries(&cfg, &dir, file.as_deref())
            .into_iter()
            .enumerate()
            .map(|(i, u)| Script { key: u.key, label: u.label, user: Some(i), path: None, wait: u.wait })
            .collect();
        for p in coxswain_core::user_menu::scripts() {
            let label = coxswain_core::user_menu::script_label(&p);
            out.push(Script { key: String::new(), label, user: None, path: Some(names::path(&p)), wait: true });
        }
        let key = if out.iter().any(|s| s.key == "+") { "" } else { "+" };
        out.push(Script { key: key.into(), label: coxswain_core::t!("usermenu.add"), user: None, path: None, wait: false });
        Ok(out)
    })
    .await
}

/// The user-menu entry at `user`, expanded; none unless it is still the one labelled `label`
/// (the list's entries move when the folder changes: `when` reads it).
fn user_line(user: usize, label: &str, dir: &Path, file: Option<&Path>, selected: &[PathBuf], ctx: &Ctx) -> Res<coxswain_core::tools::Line> {
    // A copy, as in `scripts`: a save must not wait for a hung mount.
    let cfg = ctx.cfg().clone();
    let list = coxswain_core::user_menu::entries(&cfg, dir, file);
    let entry = list.get(user).filter(|u| u.label == label).ok_or_else(|| coxswain_core::t!("err.no_such_command"))?;
    Ok(entry.expand(dir, file, selected)?)
}

/// The command to show before the user-menu entry `user` runs, when it may give a file's name
/// to a program that reads it as code (#1871); none when it runs at once.
#[tauri::command]
async fn user_ask(user: usize, label: String, dir: PathBuf, file: Option<PathBuf>, selected: Vec<PathBuf>, app: tauri::AppHandle) -> Res<Option<String>> {
    with_ctx(app, move |ctx| {
        let line = user_line(user, &label, &dir, file.as_deref(), &selected, ctx)?;
        Ok(line.ask.then(|| coxswain_core::menu_rule::shown(&line)))
    })
    .await
}

/// Whether the user-menu entry `line` may run: when the page showed a command, only if it is
/// still this one (whether this one asks or not: the list may have moved under the dialog);
/// with none shown, only an entry that runs at once.
fn shown_matches(line: &coxswain_core::tools::Line, shown: Option<&str>) -> bool {
    match shown {
        Some(s) => s == coxswain_core::menu_rule::shown(&line),
        None => !line.ask,
    }
}

/// Run a user-menu entry (expanded) or a script file with the selection as arguments. An entry
/// that asks first (`user_ask`) runs only when `shown` is the command it showed, expanded again
/// here: should the folder change while the dialog is open (a file becomes a folder, `.git`
/// comes or goes), the list's entries move, and another entry must not run in its place.
#[tauri::command]
async fn run_script(user: Option<usize>, label: Option<String>, path: Option<PathBuf>, dir: PathBuf, file: Option<PathBuf>, selected: Vec<PathBuf>, shown: Option<String>, app: tauri::AppHandle) -> Res<String> {
    if let Some(i) = user {
        return with_ctx(app, move |ctx| {
            let line = user_line(i, label.as_deref().unwrap_or_default(), &dir, file.as_deref(), &selected, ctx)?;
            if !shown_matches(&line, shown.as_deref()) {
                return Err(coxswain_core::t!("usermenu.ask").into());
            }
            output(line.command(), &dir)
        })
        .await;
    }
    let script = path.ok_or_else(|| coxswain_core::t!("err.nothing_to_run"))?;
    blocking(move || output(coxswain_core::user_menu::script_line(&script, file.as_deref(), &selected)?.command(), &dir)).await
}

/// Settings → Keys: config.toml at `[keys]` (an example written there first when it has none),
/// in `editor` at that line, or with the desktop's default when no editor is set.
#[tauri::command]
async fn open_keys(ctx: tauri::State<'_, Ctx>) -> Res<()> {
    let (path, line) = blocking(Config::prepare_keys).await?;
    let editor = ctx.cfg().editor.clone();
    edit_at(path, Some(line), editor).await
}

/// A notice of a mistake in config.toml: the file in `editor` at its `line`, or with the
/// desktop's default when no editor is set.
#[tauri::command]
async fn open_config_at(line: usize, ctx: tauri::State<'_, Ctx>) -> Res<()> {
    let path = Config::path().ok_or_else(|| coxswain_core::t!("err.no_config_folder"))?;
    let editor = ctx.cfg().editor.clone();
    edit_at(path, Some(line), editor).await
}

/// `path` in `editor` (at `line`), or with the desktop's default when no editor is set.
async fn edit_at(path: PathBuf, line: Option<usize>, editor: Option<String>) -> Res<()> {
    let Some(ed) = editor else { return open_default(path).await };
    let line = coxswain_core::config::edit_command(&ed, &path, line);
    tauri::async_runtime::spawn_blocking(move || coxswain_core::tools::spawn_watched(line.command(), std::time::Duration::from_secs(1)).map_err(|e| e.to_string())).await.map_err(|e| e.to_string())?
}

/// F2's scripts folder, made when it is not there yet, for Settings → Keys to open.
#[tauri::command]
async fn scripts_folder() -> Res<PathBuf> {
    blocking(coxswain_core::user_menu::scripts_folder).await
}

/// F2's "Add your own command": config.toml in `editor` at `[[user_menu]]` (an example
/// written there first), or with the desktop's default when no editor is set.
#[tauri::command]
async fn add_user_command(ctx: tauri::State<'_, Ctx>) -> Res<()> {
    let (path, line) = blocking(coxswain_core::user_menu::prepare).await?;
    let editor = ctx.cfg().editor.clone();
    edit_at(path, Some(line), editor).await
}

/// A newer release, if the (daily, cached) check found one, and the command that upgrades this
/// copy. The network call runs outside the state lock so other commands are not held up.
#[tauri::command]
async fn check_update(ctx: tauri::State<'_, Ctx>) -> Res<Option<(String, Option<coxswain_core::update::Upgrade>)>> {
    use coxswain_core::update;
    if !ctx.cfg().check_updates {
        return Ok(None);
    }
    let due = update::due(&*ctx.state.lock().map_err(|e| e.to_string())?);
    if due {
        // Up to 5 s on the network: not on the async runtime's workers.
        if let Some(latest) = tauri::async_runtime::spawn_blocking(update::fetch_latest).await.map_err(|e| e.to_string())? {
            ctx.edit(|st| update::record(st, latest))?;
        }
    }
    let v = update::available(&*ctx.state.lock().map_err(|e| e.to_string())?);
    let hint = update::hint(&*ctx.state.lock().map_err(|e| e.to_string())?);
    Ok(v.map(|v| (v, hint)))
}

/// Whether the webview may go to `url`: the app's own pages and files, never the web. A link
/// in a preview is opened outside instead (`open_path`); a page in the sandboxed frame that
/// tries to load another stays where it is. WebKit asks this for every frame, so a PDF's frame
/// needs `asset://localhost` and a sealed view's frame `sealed://localhost` (any address a frame
/// tries beyond these is refused, so what it read cannot leave the machine by a page it loads;
/// on WebView2, which does not ask for frames, the app's policy's `frame-src` holds it); WebView2 asks it only for the window itself, which never shows a
/// file, so `asset.localhost` is not let in. A file the window did reach runs no script: the
/// protocol serves no page and sandboxes all but a real PDF (`asset::respond`).
fn local(url: &tauri::Url) -> bool {
    match url.scheme() {
        "tauri" => true,
        // A new frame's empty page and an inline one: they keep the policy of the page that made
        // them and fetch nothing. No page of the app goes to a `data:` or `blob:` document, so no
        // frame may: such a document could start without the sealed view's policy.
        "about" => matches!(url.path(), "blank" | "srcdoc"),
        "asset" => url.host_str() == Some("localhost"),
        // A sealed view's own addresses, only while it is open.
        "sealed" => url.host_str() == Some("localhost") && sealed::is_open(url.path()),
        "http" | "https" => matches!(url.host_str(), Some("tauri.localhost" | "ipc.localhost")) || (cfg!(debug_assertions) && url.host_str() == Some("localhost")),
        _ => false,
    }
}

const USAGE: &str = "coxswain-gui [LEFT] [RIGHT]   a folder, or a file to open its folder with the cursor on it
  --pick[=FILE] [--folder] [--multiple] [--save NAME] [--filter EXT,EXT] [--start DIR] [--title TEXT]
                            let another program choose files or folders, or a name to save
                            under: the paths go to FILE or to standard output, one per line;
                            exit 0 when chosen, 1 when cancelled
  --settings[=AREA|OPTION]  start with Settings open: overview, search, previews, modules,
                            games, looks, behaviour, keys, privacy, or an option such as
                            show_hidden
  --duplicates [FOLDER …]   start with Find duplicates scanning these folders (default: this one)
  --version
  --help
The terminal app, coxswain, has the rest: coxswain --help";

/// The page's commands, with those `PICK_REFUSES` names answered "The picker only chooses" in
/// pick mode, whatever part of the page sent them.
fn refuse_in_pick_mode<R: tauri::Runtime>(picking: bool, handler: impl Fn(tauri::ipc::Invoke<R>) -> bool + Send + Sync + 'static) -> impl Fn(tauri::ipc::Invoke<R>) -> bool + Send + Sync + 'static {
    move |invoke| {
        // Only the app's own page calls the app: never a page run with its own scripts in a
        // window of its own (`page_scripts`), whatever got into it. Its top frame is a sealed
        // address, which Tauri counts as the app's own, so its access lists would not stop it.
        if invoke.message.webview().label() != "main" {
            invoke.resolver.reject("not the app's page");
            return true;
        }
        if let tauri::ipc::InvokeBody::Json(args) = invoke.message.payload()
            && let Some(why) = names::refused(invoke.message.command(), args)
        {
            invoke.resolver.reject(why);
            return true;
        }
        if picking && PICK_REFUSES.contains(&invoke.message.command()) {
            invoke.resolver.reject(coxswain_core::t!("pick.refused"));
            return true;
        }
        handler(invoke)
    }
}

fn main() {
    // A run started only to compile a plugin (#1201) does that and nothing else.
    #[cfg(feature = "plugins")]
    coxswain_core::plugins::start();
    // A run started only to run an SQL query (#1563) does that and nothing else.
    coxswain_core::sql::start();
    coxswain_core::sizes::deep_stacks();
    coxswain_core::tools::flatpak_tmp();
    // Started by an app, not by hand: hold the file name index for all of them. No window.
    if std::env::args_os().nth(1).is_some_and(|a| a == helper::ARG) {
        return drop(helper::serve());
    }
    // As the terminal app has them: they print, and need no window.
    match std::env::args_os().nth(1).as_deref().and_then(|a| a.to_str()) {
        Some("--version" | "-V") => return println!("coxswain-gui {}", coxswain_core::update::VERSION),
        Some("--help" | "-h") => return println!("{USAGE}"),
        _ => {}
    }
    // What video and sound in the web views may reach, set before WebKit starts.
    #[cfg(any(target_os = "linux", target_os = "dragonfly", target_os = "freebsd", target_os = "openbsd", target_os = "netbsd"))]
    media_limits::limit();
    coxswain_core::fs::lock_down();
    // A picker writes nothing of Coxswain's own, from here on (the migration below neither).
    if std::env::args_os().nth(1).is_some_and(|a| a.to_str().is_some_and(|a| a == "--pick" || a.starts_with("--pick="))) {
        coxswain_core::pick::keep_own_files();
    }
    // A config.toml of 1.x gets the names of 2.0, once.
    if let Err(e) = coxswain_core::migrate::on_start() {
        eprintln!("coxswain: {e}");
    }
    // A mistake in config.toml costs only its setting, and a notice names its line; only a
    // file that cannot be read at all leaves every default.
    let cfg = Config::load().unwrap_or_else(|e| {
        eprintln!("coxswain: {e}; using defaults");
        Config::default()
    });
    // After the settings, whose load reads and (on macOS) wipes the secrets they name by a
    // variable before Coxswain starts a thread of its own: what a write of an archive cut short by a crash
    // left beside it.
    std::thread::spawn(coxswain_core::spill::at_start);
    coxswain_core::i18n::set_language(coxswain_core::i18n::resolve(&cfg.language));
    coxswain_core::disk_image::set_open(cfg.archive.disk_images);
    coxswain_core::storage::configure(&cfg.storage);
    coxswain_core::modules::set_off(&cfg.modules.off);
    #[cfg(feature = "plugins")]
    coxswain_core::plugins::registry::set(&cfg.plugins);
    // Over ssh, or on a console: GTK cannot start, and would say so with a panic.
    #[cfg(all(unix, not(target_os = "macos")))]
    if ["DISPLAY", "WAYLAND_DISPLAY", "GDK_BACKEND"].iter().all(|v| std::env::var_os(v).is_none_or(|x| x.is_empty())) {
        eprintln!("coxswain-gui: {}", coxswain_core::t!("cli.no_display"));
        std::process::exit(1);
    }
    // Launched from the Dock, a macOS app gets the bare system PATH, so docker, podman,
    // pandoc and the rest of Homebrew are invisible.
    if cfg!(target_os = "macos") {
        coxswain_core::tools::login_path();
    }
    // Launched from a desktop menu the cwd is usually `/`; home is a better start.
    let home = coxswain_core::dirs::home_dir().unwrap_or_default();
    let cwd = std::env::current_dir().ok().filter(|d| d.parent().is_some()).unwrap_or(home);
    // A folder's name need not be Unicode; the options are.
    let mut args: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    let folder = |a: &std::ffi::OsStr| match a.to_str() {
        Some(s) => resolve(&cwd, s),
        None => cwd.join(a),
    };
    // `coxswain-gui --settings[=section] [folders…]`: start with the Settings window open, at
    // that section (`search`).
    let open_settings = args.first().and_then(|a| a.to_str()?.strip_prefix("--settings")).filter(|r| r.is_empty() || r.starts_with('=')).map(|r| r.trim_start_matches('=').to_string());
    if open_settings.is_some() {
        args.remove(0);
    }
    // `coxswain-gui --duplicates [folders…]`: the folders (default: the current one) are scanned for
    // duplicates at start instead of being opened in the panes.
    let duplicates = args.first().is_some_and(|a| a == "--duplicates").then(|| {
        let roots: Vec<PathBuf> = args.drain(..).skip(1).map(|a| folder(&a)).collect();
        if roots.is_empty() { vec![cwd.clone()] } else { roots }
    });
    // `coxswain-gui --pick[=FILE] [--folder] [--multiple] [--save NAME] [--filter …] [--start DIR]
    // [--title TEXT]`: one window that only chooses, as the terminal app's `--pick`.
    let pick = args.first().and_then(|a| a.to_str()?.strip_prefix("--pick")).filter(|r| r.is_empty() || r.starts_with('=')).map(|r| r.trim_start_matches('=').to_string());
    let pick = pick.map(|out| {
        let rest: Vec<String> = args.drain(..).skip(1).map(|a| {
            a.into_string().unwrap_or_else(|a| {
                eprintln!("coxswain-gui: {}: {}", a.display(), coxswain_core::t!("err.odd_path"));
                std::process::exit(2)
            })
        }).collect();
        let req = coxswain_core::pick::Request::parse(Some(&out), &rest).and_then(|mut r| {
            r.out = r.out.map(|o| folder(o.as_os_str()));
            match r.start.take().map(|s| folder(s.as_os_str())) {
                Some(s) if !s.is_dir() => Err(coxswain_core::t!("cli.no_folder", "path" => s.display())),
                s => Ok(coxswain_core::pick::Request { start: s, ..r }),
            }
        });
        req.unwrap_or_else(|e| {
            eprintln!("coxswain-gui: {e}");
            std::process::exit(2)
        })
    });
    // Only the paths go to standard output: it becomes the null device for everything else
    // (and every program started), and the stream it was is kept for the paths.
    let pick_out = pick.as_ref().filter(|r| r.out.is_none()).map(|_| {
        let null = std::fs::OpenOptions::new().write(true).open(if cfg!(windows) { "NUL" } else { "/dev/null" });
        null.and_then(coxswain_core::pick::take_stdout).unwrap_or_else(|e| {
            eprintln!("coxswain-gui: {e}");
            std::process::exit(2)
        })
    });
    let start = pick.as_ref().and_then(|r| r.start.clone());
    let dir = |i: usize| start.clone().or_else(|| args.get(i).map(|a| folder(a))).unwrap_or_else(|| cwd.clone());
    let index = Client::start(&cfg.search);
    let ctx = Ctx {
        sizer: Arc::new(coxswain_core::sizes::Sizer::new(Some(index.clone()))),
        index,
        start: [dir(0), dir(1)],
        start_named: !args.is_empty(),
        duplicates,
        open_settings,
        guide: AppState::load().guide_due(),
        state: Mutex::new({
            // A first start of this version is remembered, so the next update is told of.
            let (st, _) = AppState::edit_if(|st| {
                let changed = coxswain_core::notices::started(st);
                (st.clone(), changed)
            });
            // The servers a Subversion or CVS history may be read from.
            coxswain_core::wc::allow(&st.history_servers);
            st
        }),
        cfg: std::sync::RwLock::new(cfg),
        asked: Mutex::default(),
        watched: Mutex::default(),
        watcher: Mutex::default(),
        clip: Mutex::default(),
        dupes: Mutex::default(),
        space_walk: Mutex::default(),
        space: Arc::default(),
        meaning: Default::default(),
        chat: Default::default(),
        measuring: Mutex::default(),
        asking: Arc::default(),
        undo: Mutex::default(),
        job_stop: Mutex::default(),
        job_turn: tauri::async_runtime::Mutex::new(()),
        app: std::sync::OnceLock::new(),
        pick,
        pick_out: Mutex::new(pick_out),
    };
    let picking = ctx.pick.is_some();
    sealed_check::start();
    let mut context = tauri::generate_context!();
    // The app's page plays a `blob:` only where WebKitGTK needs one
    // (`media_limits::page_plays_blobs`).
    #[cfg(any(target_os = "linux", target_os = "dragonfly", target_os = "freebsd", target_os = "openbsd", target_os = "netbsd"))]
    if !media_limits::page_plays_blobs()
        && let Some(csp) = context.config_mut().app.security.csp.as_mut()
    {
        *csp = tauri::utils::config::Csp::Policy(media_limits::without_blob_media(&csp.to_string()));
    }
    // The built-in files, shared with the sealed views' protocol, which looks them up by exact path.
    let assets: Arc<dyn tauri::Assets<tauri::Wry>> = Arc::from(context.set_assets(Box::new(sealed::NoAssets)));
    context.set_assets(Box::new(sealed::Shared(assets.clone())));
    // The invoke key reaches the app's own page only, never a frame in it (`sealed::top_frame_ipc`).
    let builder = tauri::Builder::default().invoke_system(sealed::top_frame_ipc());
    #[cfg(target_os = "macos")]
    let builder = builder.menu(mac_menu::menu).on_menu_event(mac_menu::on_event);
    builder
        .manage(ctx)
        .manage(tabs::Tabs::default())
        // Files for the page come through our own `asset:`, which keeps cloud files in the cloud.
        .register_asynchronous_uri_scheme_protocol("asset", |_, req, responder| {
            tauri::async_runtime::spawn_blocking(move || responder.respond(asset::respond(&req, coxswain_core::cloud::unasked)));
        })
        // The sealed web views (Netron, draw.io): each session's own files, and nothing else.
        .register_asynchronous_uri_scheme_protocol(sealed::SCHEME, move |_, req, responder| {
            let assets = assets.clone();
            tauri::async_runtime::spawn_blocking(move || responder.respond(sealed::respond(&req, |p| sealed::bundled(assets.as_ref(), p), coxswain_core::cloud::unasked)));
        })
        .setup(|app| {
            *app.state::<Ctx>().watcher.lock().expect("fresh lock") = start_watcher(app.handle());
            let _ = app.state::<Ctx>().app.set(app.handle().clone());
            convert::keep(app.handle().clone());
            // The window from the config, made here so that it gets its navigation guard.
            let window = app.config().app.windows.first().cloned().ok_or("no window in the config")?;
            // No download is ever started from a page: a frame (a sealed view above all) cannot
            // write a file into Downloads by a link or a page it goes to.
            let builder = tauri::WebviewWindowBuilder::from_config(app.handle(), &window)?.on_navigation(local).on_download(|_, _| false);
            let window = sealed::no_network(builder).build()?;
            sealed::no_webrtc(&window);
            // The app's window gone: a page's scripts never outlive it (the app would stay up
            // with no window of its own, running a stranger's page).
            let app_handle = app.handle().clone();
            window.on_window_event(move |e| {
                if matches!(e, tauri::WindowEvent::Destroyed) {
                    page_scripts::stop(&app_handle);
                }
            });
            Ok(())
        })
        .invoke_handler(refuse_in_pick_mode(picking, tauri::generate_handler![
            get_config, action_menu, hint, enter_on, hint_once, action_ran, hints_reset, notices, dismiss_notice, show_tip_again, find_away, hit_place, changes, read_changes, set_title, quit_asking, quit_cancelled, index_status, index_action, index_service, meaning_status, meaning_action, chat_status, chat_action, hub_files, meaning_models, meaning_pull, tabs::tab_list, tabs::tab_rows, tabs::tab_sort, tabs::tab_find, tabs::tab_quick, tabs::tab_mark, tabs::tab_pick, tabs::tab_drop, tabs::tab_reset, dir_summary, zfs_facts, disk_health, bsd_places, clouds, git_status, git_facts, git_last, history_graph, history_server, history_allow, history_forget, git_switch, branch_name, git_new_branch, git_tool, git_tools, terminals, git_config, places, disks, get_state, repos, repo_edit, save_session, save_favorites, set_tags, set_note, get_note, bin_summary, bin_question, bin_restore, bin_delete, bin_empty, bin_finder,
            find, find_read_too, ask, ask_stop, ask_check, meaning_change, meaning_named, setup_probe, setup_probe_url, setup_try, setup_speed, meaning_bench, resolve_path, folder_to_add, copy, rename, delete_plan, delete, bin_open_way, bin_close_way, mkdir, dir_sizes, dir_size_known, rename_plan, rename_shown, rename_typed, rename_apply, replace::replace_plan, replace::replace_apply, replace::replace_progress, replace::replace_stop, attrs::attrs_plan, attrs::attrs_apply, attrs::attrs_progress, attrs::attrs_stop, folders_sync::sync_check, folders_sync::sync_plan, folders_sync::sync_apply, folders_sync::sync_progress, folders_sync::sync_stop, undo, undo_next, open_path, suggest_translation, edit_path, edit_open, edit_save, compare::compare_open, compare::compare_close, compare::compare_state, compare::compare_rows, compare::compare_hex, compare::compare_next, compare::compare_next_stop, compare::compare_take, compare::compare_undo, compare::compare_save, compare::folders_open, compare::folders_close, compare::folders_state, compare::folders_states, compare::folders_diff_only, compare::folders_ahead, open_keys, open_config_at, scripts_folder,
            tip_next, tip_latest, tips_silenced,
            plain_error, meaning_named_notice, viewer_detect, module_notice, git_blame, git_line_history, git_lines_cancel, git_lines_here,
            read_text, code_language, run_command, run_stop, scripts, run_script, user_ask, add_user_command, check_update, extract, pack, archive_password, archive_has_password, archive_peek, archive_beside, archive_unpack_beside, asset::inside_forget, media_from_memory, sealed::sealed_open, sealed::sealed_beside, sealed::sealed_close, page_scripts::page_scripts, page_scripts::page_scripts_stop, page_scripts::page_scripts_running, plugin_page::plugin_page_show, plugin_page::plugin_page_place, plugin_page::plugin_page_reply, plugin_page::plugin_page_focus, plugin_page::plugin_page_stop, sealed_check::sealed_check_plugin_pages, sealed_check::sealed_check_keys, sealed_check::sealed_check, sealed_check::sealed_check_done, sealed_check::sealed_check_titles, sealed_check::sealed_check_page_windows, sealed_check::sealed_check_ipc, cloud_fetch, storage_place, properties, set_flags, set_permissions,
            clip_set, paste, start_drag, drop_keys, drop_sure, watch_dirs, #[cfg(feature = "games")] chess::chess_looks, #[cfg(feature = "games")] chess::chess_hit, #[cfg(feature = "games")] chess::chess_is_book, #[cfg(feature = "games")] chess::chess_streams, #[cfg(feature = "games")] chess::chess_sniffed, #[cfg(feature = "games")] chess::chess_memory, chess_engines, chess_engine_test, chess_engine_set, chess_engine_config, #[cfg(feature = "plugins")] plugins::plugins_list, #[cfg(feature = "plugins")] plugins::plugin_show, #[cfg(feature = "plugins")] plugins::plugin_install, #[cfg(feature = "plugins")] plugins::plugin_cancel, #[cfg(feature = "plugins")] plugins::plugin_remove, #[cfg(feature = "plugins")] plugins::plugin_choose, #[cfg(feature = "plugins")] plugins::plugin_part, #[cfg(feature = "plugins")] plugins::plugin_claims, #[cfg(feature = "plugins")] plugins::plugin_text, #[cfg(feature = "plugins")] plugins::plugins_done, blocks::preview_open, blocks::preview_event, blocks::preview_fetch, blocks::preview_decide, blocks::preview_close, blocks::preview_output, preview::git_diff, preview::file_facts, preview::web_link, preview::old_picture, preview::module_names, convert::preview_cache, convert::clear_preview_cache, #[cfg(feature = "plugins")] plugins::plugin_trust,
            job_progress, job_stop, pack_room, convert::preview_tools, convert::preview_with, long_files_change, long_files_choices, convert::preview_sample, set_preview_tool, ebook::ebook_plan, ebook::ebook_run, ebook::ebook_progress, ebook::ebook_stop, convert::pull_image, convert::image_update, convert::remove_image, convert::pull_stop, convert::searchable_plan, convert::searchable_run, convert::searchable_progress, convert::searchable_stop, convert::pdf_scanned, viruses::viruses_plan, viruses::viruses_run, viruses::viruses_progress, viruses::viruses_stop, viruses::viruses_act, viruses::viruses_facts, convert::media_thumbnail, convert::media_plan, convert::media_run, convert::media_progress, convert::media_stop, convert::export_plan, convert::export_run, convert::export_progress, convert::export_stop, convert::drawio_xml, convert::drawio_thumbnail, convert::gpx_map, dupes_scan,
            blocks::preview_web,
            dupes_progress, dupes_cancel, dupes_bin, space_scan, space_progress, space_cancel, space_view, space_info, space_toward, space_gone, space_close, save_settings, search_status, search_level, guide_seen, nerd_font, copy_text, features, settings_find, open_docs, manual_open, manual_contents, manual_page, manual_follow, manual_search, manual_translator, manual_cached, manual_translate, manual_translate_stop, models_list, models_action, disk_list, disk_clear, own_store, work::sums_algos, work::sums_make, work::sums_verify, work::work_progress, work::work_stop, transcribe_plan, transcribe, transcript, whisper_models, whisper_name, work::split_sizes, work::split_size, work::split_file, work::join_plan, work::join_parts, remote::remote_run, remote::remote_progress, remote::remote_stop, pick_choose, pick_save,
        ]))
        .build(context)
        .expect("error while running Coxswain")
        // The last window closed: a Make PDF searchable run, a conversion or Convert e-book is stopped
        // and waited for, so its container is killed and its scratch folder removed; a file
        // operation too, at the file it is on, so none is left half copied.
        .run(move |app, event| {
            #[cfg(target_os = "macos")]
            if let tauri::RunEvent::Ready = event {
                mac_menu::ask_before_terminate(app);
            }
            #[cfg(target_os = "macos")]
            if let tauri::RunEvent::ExitRequested { api, .. } = &event
                && mac_menu::exit_requested()
            {
                // AppKit's terminate ends the app (RunEvent::Exit still runs): tao's own stop
                // would end only AppKit's wait, which could tell a logout it was cancelled.
                api.prevent_exit();
            }
            if let tauri::RunEvent::Exit = event {
                if let Some(ctx) = app.try_state::<Ctx>() {
                    // A restart a Settings change asked for just before quitting still reaches
                    // the helper.
                    ctx.index.flush();
                    let _ = job_stop(ctx);
                }
                convert::SEARCHABLE.end();
                convert::MEDIA.end();
                ebook::RUN.end();
                runs::wait(|| JOB.lock().unwrap_or_else(|e| e.into_inner()).is_none());
                coxswain_core::archive::clean_up();
                coxswain_core::drag::done();
                work::WORK.end();
                convert::EXPORT.end();
                viruses::SCAN.end();
                coxswain_core::spill::at_exit();
                // Pick mode closed without a choice (Cancel, Esc, the window's close): 1.
                if picking && !PICKED.load(std::sync::atomic::Ordering::SeqCst) {
                    std::process::exit(1);
                }
            }
        });
}

/// macOS: Tauri's own menu with an app menu of ours. Its Quit (**Cmd+Q**) is `NSApp
/// terminate:`, which ends the process past the window's close request, so unsaved text in
/// the editor or Compare was never asked about and the session not written (#981). Our Quit
/// closes the window as its close button does, through the same question (`onCloseRequested`).
#[cfg(target_os = "macos")]
mod mac_menu {
    use tauri::menu::{AboutMetadata, Menu, MenuEvent, MenuItem, PredefinedMenuItem, Submenu};
    use objc2::runtime::{AnyClass, AnyObject, Bool, Imp, Sel};
    use objc2::{class, ffi, msg_send, sel};
    use crate::quit_gate::{Answer, Gate};
    use std::ffi::c_void;
    use std::sync::{Mutex, OnceLock};
    use std::time::Duration;
    use tauri::{AppHandle, Manager, Wry};

    const QUIT: &str = "coxswain-quit";

    /// The app menu as Tauri's default (About, Services, Hide, Hide Others), with Quit of ours,
    /// in place of the default's first menu.
    pub fn menu(app: &AppHandle) -> tauri::Result<Menu<Wry>> {
        let menu = Menu::default(app)?;
        let info = app.package_info();
        let about = AboutMetadata {
            name: Some(info.name.clone()),
            version: Some(info.version.to_string()),
            copyright: app.config().bundle.copyright.clone(),
            authors: app.config().bundle.publisher.clone().map(|p| vec![p]),
            ..Default::default()
        };
        let own = Submenu::with_items(
            app,
            info.name.clone(),
            true,
            &[
                &PredefinedMenuItem::about(app, None, Some(about))?,
                &PredefinedMenuItem::separator(app)?,
                &PredefinedMenuItem::services(app, None)?,
                &PredefinedMenuItem::separator(app)?,
                &PredefinedMenuItem::hide(app, None)?,
                &PredefinedMenuItem::hide_others(app, None)?,
                &PredefinedMenuItem::separator(app)?,
                // English, as the predefined items around it are.
                &MenuItem::with_id(app, QUIT, format!("Quit {}", info.name), true, Some("Cmd+Q"))?,
            ],
        )?;
        menu.remove_at(0)?;
        menu.insert(&own, 0)?;
        Ok(menu)
    }

    /// Quit: every window closed as by its close button; the last one closed ends the app. A
    /// hidden (Cmd+H) or minimised window is shown first, so a question about unsaved text is seen.
    fn quit_all(app: &AppHandle) {
        for w in app.webview_windows().values() {
            let _ = w.unminimize();
            let _ = w.show();
            let _ = w.set_focus();
            let _ = w.close();
        }
    }

    /// The Quit item of the app menu.
    pub fn on_event(app: &AppHandle, event: MenuEvent) {
        if event.id() == QUIT {
            quit_all(app);
        }
    }

    static APP: OnceLock<AppHandle> = OnceLock::new();
    /// The system's quit under way, if any (`quit_gate`).
    static GATE: Mutex<Gate> = Mutex::new(Gate::new());
    /// A quit the page does not answer (a hung web view) is allowed after this long.
    const PAGE_WAITS: Duration = Duration::from_secs(30);

    fn gate() -> std::sync::MutexGuard<'static, Gate> {
        GATE.lock().unwrap_or_else(|e| e.into_inner())
    }

    unsafe extern "C" {
        static _dispatch_main_q: c_void;
        fn dispatch_async_f(queue: *const c_void, context: *mut c_void, work: extern "C" fn(*mut c_void));
    }

    extern "C" fn reply_now(yes: *mut c_void) {
        // SAFETY: on the main thread (the main queue); `replyToApplicationShouldTerminate:` takes a BOOL.
        unsafe {
            let ns_app: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
            let _: () = msg_send![ns_app, replyToApplicationShouldTerminate: Bool::new(!yes.is_null())];
        }
    }

    /// Tells AppKit the answer to a `terminate:` that was put off (`NSTerminateLater`). It is sent
    /// from the main queue, after the callback it is asked in: AppKit may end the app before the
    /// reply returns, and tao's `applicationWillTerminate:` takes the lock that callback holds.
    fn reply(yes: bool) {
        // SAFETY: the context is a flag, not a pointer; the main queue is libdispatch's own.
        unsafe { dispatch_async_f(&raw const _dispatch_main_q, usize::from(yes) as *mut c_void, reply_now) }
    }

    /// `applicationShouldTerminate:`, which tao's delegate does not answer: Quit in the Dock menu,
    /// AppleScript `quit`, and logging out, shutting down or restarting all send `terminate:`,
    /// which ends the process past the close request. The reply is Later (2): the windows are
    /// closed as by their close button, and the page, which saves the session first, asks about
    /// unsaved text (`quit_asking` shows the window then). The reply is sent when the last window
    /// is gone (`exit_requested`: Yes), when the question is cancelled (`cancelled`: No), or
    /// after `PAGE_WAITS` when the page said nothing (Yes). With no window it is Now (1).
    extern "C-unwind" fn should_terminate(_this: &AnyObject, _cmd: Sel, _sender: *mut AnyObject) -> usize {
        let Some(app) = APP.get() else { return 1 };
        let windows = app.webview_windows();
        let answer = gate().should_terminate(windows.len());
        match answer {
            Answer::Now => 1,
            Answer::Later(round) => {
                if let Some(round) = round {
                    for w in windows.values() {
                        let _ = w.close();
                    }
                    std::thread::spawn(move || {
                        std::thread::sleep(PAGE_WAITS);
                        let yes = gate().timed_out(round);
                        if let Some(yes) = yes {
                            eprintln!("quit: the page did not answer in {} s, quitting", PAGE_WAITS.as_secs());
                            reply(yes);
                        }
                    });
                }
                2
            }
        }
    }

    /// The page shows its question about unsaved text: the windows are shown, and the wait for
    /// the page ends.
    pub fn asking(app: &AppHandle) {
        gate().asking();
        for w in app.webview_windows().values() {
            let _ = w.unminimize();
            let _ = w.show();
            let _ = w.set_focus();
        }
    }

    /// The question was answered with Cancel: the system's quit (a logout too) is called off.
    pub fn cancelled() {
        let no = gate().cancelled();
        if let Some(no) = no {
            reply(no);
        }
    }

    /// The last window is gone: the system's quit goes on. True when it was one, so the app's
    /// own exit is held back for AppKit's.
    pub fn exit_requested() -> bool {
        let yes = gate().last_window_gone();
        if let Some(yes) = yes {
            reply(yes);
        }
        yes.is_some()
    }

    /// Adds `applicationShouldTerminate:` to the class of the application's delegate (tao's), once
    /// the delegate is set (`RunEvent::Ready`).
    pub fn ask_before_terminate(app: &AppHandle) {
        let _ = APP.set(app.clone());
        // SAFETY: on the main thread (the run callback); the method's type is `Q@:@` (an
        // NSUInteger from self, the selector and the sender), as `should_terminate` takes.
        unsafe {
            let ns_app: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
            let delegate: *mut AnyObject = msg_send![ns_app, delegate];
            if delegate.is_null() {
                return;
            }
            let class = (*delegate).class() as *const AnyClass as *mut AnyClass;
            let imp: Imp = std::mem::transmute(should_terminate as extern "C-unwind" fn(&AnyObject, Sel, *mut AnyObject) -> usize);
            // NO when the class has the method already: then it is left as it is.
            ffi::class_addMethod(class, sel!(applicationShouldTerminate:), imp, c"Q@:@".as_ptr());
            // Set again, in case AppKit noted at `setDelegate:` which methods the delegate answers.
            let _: () = msg_send![ns_app, setDelegate: delegate];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The app's tests keep their config, state and caches in a home of their own in the
    /// temporary folder (`coxswain-core`'s `test-home`), never the developer's own.
    #[test]
    fn tests_never_reach_the_real_home() {
        let mut all = coxswain_core::config::Config::paths();
        all.push(("home", coxswain_core::dirs::home_dir()));
        for (what, path) in all {
            let path = path.unwrap_or_else(|| panic!("{what}: none"));
            assert!(path.starts_with(std::env::temp_dir()), "{what}: {}", path.display());
        }
    }

    /// Shift+F10 on a file whose disk does not answer: what its name tells is listed, its
    /// contents are not waited for, under the cursor and marked alike.
    #[test]
    fn a_file_whose_disk_does_not_answer_is_counted_by_its_name() {
        let d = std::env::temp_dir().join(format!("coxswain-gui-test-silent-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let path = d.join("story.pdb");
        let mut book = vec![0u8; 80];
        book[60..68].copy_from_slice(b"TEXtREAd");
        std::fs::write(&path, book).unwrap();
        let books = || {
            let s = counted(Default::default(), Some(Cursor { path: path.clone(), is_dir: false }));
            let marked = coxswain_core::menu::Subject::of(&[&Entry { path: path.clone(), ..Default::default() }]);
            (s.files, s.ebooks, marked.files, marked.ebooks)
        };
        assert_eq!(books(), (1, 1, 1, 1));
        let silent = coxswain_core::clouds::silence(&d);
        assert_eq!(books(), (1, 0, 1, 0));
        // The marks as the page keeps them, counted by name.
        let mark = [Entry { path: path.clone(), ..Default::default() }];
        let now = || coxswain_core::menu::Subject::of(&[&mark[0]]);
        let kept = coxswain_core::menu::Subject { marked: 1, git: true, ..now() };
        silent.store(false, std::sync::atomic::Ordering::SeqCst);
        assert_eq!(books(), (1, 1, 1, 1), "it answers again");
        let menu = menu_subject(kept, None, || Some(now()));
        assert_eq!((menu.ebooks, menu.marked, menu.git, menu.by_name), (1, 1, true, false), "the menu counts the marks again");
        menu_subject(menu, None, || panic!("counted already"));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_listing_sends_a_path_only_where_the_page_cannot_join_it() {
        let e = |name: &str, path: PathBuf| Entry { name: name.into(), path, is_dir: false, is_symlink: false, is_exec: false, hidden: false, size: 0, modified: 0, created: 0, online: false, referenced: 0, origin: PathBuf::new() };
        let dir = Path::new("/srv/box");
        let (prefix, items) = to_page(dir, vec![e("..", "/srv".into()), e("a.txt", dir.join("a.txt")), e("x", dir.join("x")), e("b", Path::new("/elsewhere").join("b"))], |_| None, None);
        assert_eq!(prefix, format!("/srv/box{}", std::path::MAIN_SEPARATOR));
        let left: Vec<_> = items.iter().map(|i| i.entry.path.as_os_str().is_empty()).collect();
        assert_eq!(left, [false, true, true, false], "`..` and one elsewhere keep their paths");
        // A folder whose name ends in the letter the prefix is found with.
        assert_eq!(to_page(Path::new("/tmp/xx"), vec![], |_| None, None).0, format!("/tmp/xx{}", std::path::MAIN_SEPARATOR));
        let json = serde_json::to_string(&items[1]).unwrap();
        assert!(!json.contains("\"path\""), "{json}");
    }

    #[test]
    fn git_statuses_of_a_folder_come_from_git_alone() {
        let root = Path::new("/r");
        let out = "1 .M N... 100644 100644 100644 0 0 src/a.rs\0? new.txt\0! target/\0";
        let s = git::Status::parse(root, out);
        let (files, all) = children(&s, root);
        let mut names: Vec<_> = files.keys().cloned().collect();
        names.sort();
        assert_eq!(names, ["new.txt", "src", "target"], "files and folders right in it, a changed one by its folder");
        assert!(all.is_none());
        let (files, all) = children(&s, &root.join("target/debug"));
        assert!(files.is_empty());
        assert_eq!(all.map(|s| s.kind), Some(git::Kind::Ignored), "in an ignored folder, everything is");
    }

    /// The page's commands pick mode lets through: they read, show, count or keep something in
    /// memory (a hint counted, a tab's marks), and change no file, start no program on one and
    /// write no setting. `open_path` opens only web and mail links in pick mode.
    const PICK_ALLOWS: &[&str] = &[
        "preview_decide", "run_stop", "user_ask",
        "get_config", "action_menu", "hint", "enter_on", "hint_once", "action_ran", "hints_reset", "notices", "dismiss_notice", "show_tip_again", "find_away", "hit_place",
        "changes", "read_changes", "set_title", "quit_asking", "quit_cancelled", "index_status", "meaning_status", "chat_status", "meaning_models", "tab_list", "tab_rows",
        "tab_sort", "tab_find", "tab_quick", "tab_mark", "tab_pick", "tab_drop", "tab_reset", "dir_summary", "zfs_facts", "disk_health", "bsd_places", "clouds", "git_status",
        "git_facts", "git_last", "history_graph", "history_server", "history_allow", "history_forget", "branch_name", "git_tools", "terminals", "git_config", "places", "disks",
        "get_state", "repos", "get_note", "bin_summary", "bin_question", "find", "ask", "ask_stop", "ask_check", "meaning_change", "meaning_named", "meaning_named_notice", "setup_probe", "setup_probe_url", "setup_try",
        "setup_speed", "meaning_bench", "resolve_path", "folder_to_add", "delete_plan", "bin_open_way", "dir_sizes", "dir_size_known", "rename_plan", "rename_shown",
        "rename_typed", "replace_plan", "replace_progress", "replace_stop", "attrs_plan", "attrs_progress", "attrs_stop", "sync_check", "sync_plan", "sync_progress", "sync_stop",
        "undo_next", "open_path", "compare_open", "compare_close", "compare_state", "compare_rows", "compare_hex", "compare_next", "compare_next_stop", "folders_open", "folders_close", "folders_state",
        "folders_states", "folders_diff_only", "folders_ahead", "tip_next", "tip_latest", "tips_silenced", "plain_error", "viewer_detect", "module_notice", "git_blame",
        "git_line_history", "git_lines_cancel", "git_lines_here", "read_text", "code_language", "scripts", "check_update", "archive_password", "archive_has_password",
        "archive_peek", "archive_beside", "inside_forget", "media_from_memory", "sealed_open", "sealed_beside", "sealed_close", "page_scripts", "page_scripts_stop",
        "page_scripts_running", "plugin_page_show", "plugin_page_place", "plugin_page_reply", "plugin_page_focus", "plugin_page_stop", "sealed_check_plugin_pages",
        "sealed_check_keys", "sealed_check", "sealed_check_done", "sealed_check_titles", "sealed_check_page_windows", "sealed_check_ipc", "storage_place", "properties", "clip_set",
        "drop_keys", "drop_sure", "watch_dirs", "chess_looks", "chess_hit", "chess_is_book", "chess_streams", "chess_sniffed", "chess_memory", "chess_engines", "plugins_list", "plugin_show",
        "plugin_cancel", "plugin_claims", "plugins_done", "preview_open", "preview_event", "preview_fetch", "preview_close", "preview_output", "git_diff", "file_facts", "web_link",
        "old_picture", "module_names", "preview_cache", "job_progress", "job_stop", "pack_room", "preview_tools", "long_files_change", "long_files_choices", "preview_sample",
        "ebook_plan", "ebook_progress", "ebook_stop", "pull_stop", "searchable_plan", "searchable_progress", "searchable_stop", "pdf_scanned", "viruses_plan", "viruses_progress",
        "viruses_stop", "viruses_facts", "media_thumbnail", "media_plan", "media_progress", "media_stop", "export_plan", "export_progress", "export_stop", "drawio_xml",
        "drawio_thumbnail", "gpx_map", "dupes_scan", "preview_web", "dupes_progress", "dupes_cancel", "space_scan", "space_progress", "space_cancel", "space_view", "space_info",
        "space_toward", "space_gone", "space_close", "search_status", "search_level", "guide_seen", "nerd_font", "copy_text", "features", "settings_find", "open_docs",
        "manual_open", "manual_contents", "manual_page", "manual_follow", "manual_search", "manual_translator", "manual_cached", "manual_translate", "manual_translate_stop",
        "models_list", "hub_files", "disk_list", "own_store", "sums_algos", "sums_verify", "work_progress", "work_stop", "transcribe_plan", "transcript", "whisper_models", "whisper_name", "split_sizes",
        "split_size", "join_plan", "remote_progress", "remote_stop", "pick_choose", "pick_save",
    ];

    /// Every command that runs a file operation or gives the history something to undo changes
    /// files: found in the sources, so a new one put among `PICK_ALLOWS` fails here.
    #[test]
    fn a_picker_refuses_every_command_that_changes_files() {
        let mut found = vec![];
        for f in std::fs::read_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("src")).unwrap().map(|e| e.unwrap().path()).filter(|p| p.extension().is_some_and(|x| x == "rs")) {
            let src = std::fs::read_to_string(&f).unwrap().replace('\r', "");
            for after in src.split("\n#[tauri::command").skip(1) {
                let name = after.split_once("fn ").and_then(|(_, r)| r.split(['(', '<']).next()).unwrap();
                let body = after.split("\n}\n").next().unwrap();
                if ["job(", "job_of(", "each_undo(", ".remember("].iter().any(|c| body.contains(c)) {
                    found.push(name.to_string());
                }
            }
        }
        for known in ["delete", "dupes_bin", "copy", "attrs_apply", "replace_apply"] {
            assert!(found.iter().any(|c| c == known), "{known} not found: {found:?}");
        }
        let through: Vec<_> = found.iter().filter(|c| !PICK_REFUSES.contains(&c.as_str())).collect();
        assert!(through.is_empty(), "they change files, and a picker lets them through: {through:?}");
    }

    #[test]
    fn a_picker_opens_only_web_and_mail_links() {
        for yes in ["https://x", "HTTP://x", "mailto:a@b"] {
            assert!(is_link(Path::new(yes)), "{yes}");
        }
        for no in ["/tmp/https://x", "file:///etc/passwd", "ftp://x", "relative.txt", " https://x"] {
            assert!(!is_link(Path::new(no)), "{no}");
        }
    }

    /// The commands that run on the main thread, the webview's (`#[tauri::command]` without
    /// `async`): each only reads or changes memory, or needs that thread. Everything else is
    /// `async`, its disk work on a blocking thread, so a hung mount never freezes the window. A
    /// new plain command must be named here, which asks whether it touches the disk.
    const ON_THE_MAIN_THREAD: &[&str] = &[
        // Progress and stop of a run: an atomic or a lock its thread holds only briefly.
        "attrs_progress", "attrs_stop", "pull_stop", "searchable_progress", "searchable_stop", "media_progress", "media_stop", "export_progress", "export_stop",
        "ebook_progress", "ebook_stop", "sync_progress", "sync_stop", "manual_translate_stop", "git_lines_cancel", "ask_stop", "job_progress", "job_stop", "dupes_progress",
        "dupes_cancel", "space_progress", "space_cancel", "remote_progress", "remote_stop", "replace_progress", "replace_stop", "viruses_progress", "viruses_stop",
        "work_progress", "work_stop", "page_scripts_running", "run_stop",
        // The open folder compare, held in memory; a file compare's next difference stopped.
        "compare_next_stop", "folders_close", "folders_diff_only", "folders_state",
        // Words, settings and texts built in or already loaded.
        "inside_forget", "chess_looks", "chess_memory", "settings_find", "manual_contents", "manual_page", "manual_follow", "history_graph", "branch_name",
        "plain_error", "media_from_memory", "changes", "whisper_name", "rename_shown", "rename_typed", "undo_next", "code_language", "storage_place", "cloud_fetch",
        "viruses_facts", "split_sizes", "split_size", "sealed_close", "meaning_pull", "web_link",
        // The window and its views: they need the main thread.
        "quit_asking", "quit_cancelled", "set_title", "plugin_page_show", "plugin_page_place", "plugin_page_reply", "plugin_page_focus", "plugin_page_stop",
        // The sealed-view check (`COXSWAIN_SEALED_CHECK`), never in a user's run.
        "sealed_check_titles", "sealed_check_page_windows", "sealed_check_plugin_pages", "sealed_check_keys", "sealed_check", "sealed_check_ipc", "sealed_check_done",
    ];

    /// The `command(async)` functions that are not `async`: they run on the async runtime's few
    /// workers, so one that read the disk would hold a worker while a hung mount answers, and a
    /// few of them every command. Each only reads memory.
    const ON_THE_WORKERS: &[&str] = &[
        // The panes' listings, held in memory (`tab_rows` takes the tags from the state, whose
        // lock a save holds while it writes state.json).
        "tab_rows", "tab_find", "tab_quick", "tab_pick", "tab_reset", "tab_drop",
        // The built-in guide, and the clipboard.
        "manual_search", "copy_text", "clip_set",
    ];

    /// A change of the settings that leaves the language as it is sends neither the catalogue nor
    /// what stays as it is (bytes counted); a new language sends its texts, the whole config all.
    #[test]
    fn a_change_sends_the_texts_only_in_a_new_language() {
        let cfg = Config::default();
        let language = coxswain_core::i18n::language();
        let catalogue = serde_json::to_vec(&coxswain_core::i18n::catalogue(language)).unwrap().len();
        let change = serde_json::to_vec(&ui_from(&cfg, None, language, Some(language), || unreachable!("asked only for the whole config")).unwrap()).unwrap();
        let change_text = String::from_utf8_lossy(&change);
        assert!(!change_text.contains("\"strings\"") && !change_text.contains("\"viewer_rules\""), "no texts, nothing fixed");
        assert!(!change_text.contains("\"media_missing\""), "the page keeps the sentence it has");
        let other = serde_json::to_value(ui_from(&cfg, None, language, Some("xx"), || unreachable!("asked only for the whole config")).unwrap()).unwrap();
        assert!(other.get("media_missing").is_some(), "a new language: why nothing plays, said in it");
        assert!(change.len() * 4 < catalogue, "a change is {} bytes, the catalogue {catalogue}", change.len());
        assert!(texts(language, Some("xx")).is_some(), "a new language: its texts");
        assert!(texts(language, None).is_some(), "the whole config: the texts");
        assert!(texts(language, Some(language)).is_none());
    }

    #[test]
    fn only_named_commands_run_on_the_main_thread() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let (mut plain, mut workers) = (std::collections::BTreeSet::new(), std::collections::BTreeSet::new());
        for f in std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().path()).filter(|p| p.extension().is_some_and(|x| x == "rs")) {
            let src = std::fs::read_to_string(&f).unwrap();
            let lines: Vec<&str> = src.lines().collect();
            for (i, l) in lines.iter().enumerate() {
                let on_workers = match l.trim() {
                    "#[tauri::command]" => false,
                    "#[tauri::command(async)]" => true,
                    a if a.starts_with("#[tauri::command") => panic!("{}: {a}: name its form here", f.display()),
                    _ => continue,
                };
                let sig = lines[i + 1..].iter().map(|l| l.trim()).find(|l| !l.starts_with("#[") && !l.starts_with("//")).unwrap();
                let words: Vec<&str> = sig.split(|c: char| !(c.is_alphanumeric() || c == '_')).collect();
                let at = words.iter().position(|w| *w == "fn").unwrap_or_else(|| panic!("{}: {sig}", f.display()));
                let name = words[at + 1].to_string();
                if words[..at].contains(&"async") {
                    // An `async fn` holds no thread while it waits: `command(async)` adds nothing.
                    assert!(!on_workers, "{name}: an `async fn` is a plain `#[tauri::command]`");
                } else if on_workers {
                    workers.insert(name);
                } else {
                    plain.insert(name);
                }
            }
        }
        for (found, list, name, place) in [(&plain, ON_THE_MAIN_THREAD, "ON_THE_MAIN_THREAD", "on the main thread"), (&workers, ON_THE_WORKERS, "ON_THE_WORKERS", "on the async runtime's workers")] {
            let named: std::collections::BTreeSet<String> = list.iter().map(|n| n.to_string()).collect();
            let unnamed: Vec<_> = found.difference(&named).collect();
            assert!(unnamed.is_empty(), "{unnamed:?} run {place}: make each `async` with its disk work in `blocking` (`with_ctx` for one that needs the context), or name it in {name} if it only reads memory");
            let stale: Vec<_> = named.difference(found).collect();
            assert!(stale.is_empty(), "{stale:?} named in {name} but not such commands");
        }
    }

    /// Every command the page can call is either refused in pick mode or named here as one that
    /// changes nothing, so a new command cannot slip through by being forgotten; and every name
    /// in either list is a command, so a mistyped one cannot let its command through.

    /// An asked user-menu entry runs only as it was shown: a command the page did not show
    /// (the list moved under the dialog to another entry, asked or not) runs nothing (#1871).
    #[test]
    fn a_user_entry_runs_only_as_shown() {
        let line = |cmd: &str, ask| coxswain_core::tools::Line { cmd: cmd.into(), env: vec![], ask };
        let asked = line("xargs vim x", true);
        let shown = coxswain_core::menu_rule::shown(&asked);
        assert!(shown_matches(&asked, Some(&shown)));
        assert!(!shown_matches(&asked, None), "asked but not shown");
        assert!(!shown_matches(&line("xargs rm x", true), Some(&shown)), "another asked entry");
        assert!(!shown_matches(&line("rm -rf x", false), Some(&shown)), "another entry that does not ask");
        assert!(shown_matches(&line("vim x", false), None));
    }
    #[test]
    fn pick_mode_knows_every_command() {
        let src = include_str!("main.rs");
        let list = &src[src.find("generate_handler![").unwrap() + "generate_handler![".len()..];
        let list = &list[..list.find("]))").unwrap()];
        let names: std::collections::HashSet<&str> = list.split(',').map(|n| n.rsplit(']').next().unwrap_or(n).trim().rsplit("::").next().unwrap_or(n).trim()).filter(|n| !n.is_empty()).collect();
        for c in names.iter() {
            assert!(PICK_REFUSES.contains(c) != PICK_ALLOWS.contains(c), "{c}: name it in PICK_REFUSES if it writes files, runs a program on them or writes settings, else in PICK_ALLOWS (once, in one of them)");
        }
        for c in PICK_REFUSES.iter().chain(PICK_ALLOWS) {
            assert!(names.contains(c), "{c} is not a command");
        }
    }

    #[test]
    fn the_webview_stays_on_the_app() {
        let ok = |u: &str| local(&tauri::Url::parse(u).unwrap());
        assert!(ok("tauri://localhost/index.html") && ok("http://tauri.localhost/index.html") && ok("asset://localhost/%2Fhome%2Fme%2Fa.pdf") && ok("about:srcdoc"));
        assert!(!ok("http://asset.localhost/C%3A/a.pdf") && !ok("asset://evil.example/%2Fa.pdf"));
        // A sealed view's addresses while it is open, and nothing else of the scheme.
        let (token, url) = sealed::open(sealed::Root::Bundled("vendor/x"), "index.html", &coxswain_core::preview::Files::default(), vec![], None).unwrap();
        let url = url.replace(sealed::BASE, "sealed://localhost");
        assert!(ok(&url) && !ok(&url.replace(&token, "0123")) && !ok(&url.replace("localhost", "evil.example")) && !ok("http://sealed.localhost/0123/web/index.html"));
        sealed::close(&token);
        assert!(!ok(&url), "closed");
        // No document without a policy of its own: data:, blob:, about: pages other than a new frame's.
        assert!(ok("about:blank"));
        for bad in ["data:text/html,<img src=x>", "blob:tauri://localhost/0b1f", "blob:sealed://localhost/0b1f", "about:config", "javascript:alert(1)"] {
            assert!(!ok(bad), "{bad}");
        }
        assert!(!ok("https://example.com/") && !ok("http://example.com/") && !ok("file:///etc/passwd") && !ok("javascript:alert(1)"));
    }

    /// A name that is no text (`a\xffb`) next to the file it looks like (`a\u{FFFD}b`), in a folder
    /// of its own.
    #[cfg(all(unix, not(target_os = "macos")))]
    fn twins(name: &str) -> (PathBuf, PathBuf, PathBuf) {
        let d = std::env::temp_dir().join(format!("coxswain-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let odd = d.join(<std::ffi::OsStr as std::os::unix::ffi::OsStrExt>::from_bytes(b"a\xffb"));
        let like = d.join("a\u{FFFD}b");
        std::fs::write(&odd, "odd").unwrap();
        std::fs::write(&like, "like").unwrap();
        (d, odd, like)
    }

    /// A folder with a name that is no text is listed whole, and what the page sends back of that
    /// row is refused, not taken for its look-alike.
    #[cfg(all(unix, not(target_os = "macos")))]
    #[test]
    fn a_folder_with_a_name_that_is_no_text_is_listed_and_the_name_refused() {
        let (d, odd, _) = twins("odd-listing");
        let (mut entries, _) = bfs::list_lean(&d, true).unwrap();
        bfs::sort(&mut entries, SortKey::Name, false);
        let (prefix, items) = to_page(&d, entries, |_| None, None);
        let sent: Vec<serde_json::Value> = serde_json::from_str(&serde_json::to_string(&items).expect("the folder is sent")).unwrap();
        // As paged.svelte.js joins them.
        let paths: Vec<String> = sent.iter().map(|e| e["path"].as_str().map_or_else(|| format!("{prefix}{}", e["name"].as_str().unwrap()), str::to_string)).collect();
        assert_eq!(paths.len(), 3, "`..` and both files: {paths:?}");
        let (texts, marked): (Vec<_>, Vec<_>) = paths.iter().partition(|p| !p.contains('\0'));
        assert_eq!((texts.len(), marked.len()), (2, 1), "{paths:?}");
        assert_eq!(marked[0].trim_end_matches('\0'), odd.to_string_lossy(), "readable");
        assert!(std::fs::symlink_metadata(marked[0]).is_err(), "it names no file");
        for cmd in ["copy", "rename", "delete", "clip_set", "preview_open", "properties"] {
            assert!(names::refused(cmd, &serde_json::json!({ "paths": [marked[0]] })).is_some());
            assert!(names::refused(cmd, &serde_json::json!({ "paths": texts })).is_none(), "the look-alike itself is a file as any");
        }
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// Started from a home or in a folder whose name is no text, the page gets its config whole,
    /// each such path marked.
    #[cfg(unix)]
    #[test]
    fn the_config_is_sent_with_paths_that_are_no_text() {
        let odd = PathBuf::from(<std::ffi::OsStr as std::os::unix::ffi::OsStrExt>::from_bytes(b"/d/a\xffb"));
        let fixed = || UiFixed {
            start: [odd.clone(), "/ok".into()],
            duplicates: Some(vec![odd.clone()]),
            pick: Some(coxswain_core::pick::Request { start: Some(odd.clone()), out: Some(odd.join("out.txt")), ..Default::default() }),
            paths: vec![("config", Some(odd.clone())), ("cache", None)],
            config_path: Some(odd.join("config.toml")),
            home: odd.clone(),
            ..Default::default()
        };
        let sent = serde_json::to_value(ui_from(&Config::default(), None, coxswain_core::i18n::language(), None, fixed).unwrap()).expect("the config is sent");
        let marked = "/d/a\u{FFFD}b\0";
        assert_eq!(sent["home"], marked);
        assert_eq!(sent["start"], serde_json::json!([marked, "/ok"]));
        assert_eq!(sent["duplicates"], serde_json::json!([marked]));
        assert_eq!(sent["pick"]["start"], marked);
        assert_eq!(sent["pick"]["out"], format!("{marked}/out.txt"));
        assert_eq!(sent["paths"], serde_json::json!([["config", marked], ["cache", null]]));
        assert_eq!(sent["config_path"], format!("{marked}/config.toml"));
    }

    /// One source of an answer whose path is no text does not keep the others from the page.
    #[cfg(unix)]
    #[test]
    fn asks_sources_are_sent_with_a_path_that_is_no_text() {
        let odd = PathBuf::from(<std::ffi::OsStr as std::os::unix::ffi::OsStrExt>::from_bytes(b"/d/a\xffb"));
        let sent = serde_json::to_value(AskEvent::sources(&["/d/ok".into(), odd], vec![], String::new(), vec![None, None])).expect("the sources are sent");
        assert_eq!(sent["paths"], serde_json::json!(["/d/ok", "/d/a\u{FFFD}b\0"]));
    }

    /// Pasted from another file manager: the very file, never its look-alike, and as its name
    /// would change, refused.
    #[cfg(all(unix, not(target_os = "macos")))]
    #[test]
    fn a_pasted_name_that_is_no_text_is_refused() {
        let (d, odd, like) = twins("odd-paste");
        assert_eq!(from_clip(&to_clip(&odd)), odd);
        assert!(paste_name(&odd).is_err());
        assert_eq!(paste_name(&like).unwrap(), "a\u{FFFD}b");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn clipboard_uris_roundtrip() {
        let p = PathBuf::from("/tmp/a b/ø%.txt");
        if !cfg!(any(windows, target_os = "macos")) {
            assert_eq!(to_clip(&p), "file:///tmp/a%20b/%C3%B8%25.txt");
        }
        assert_eq!(from_clip(&to_clip(&p)), p);
        assert_eq!(from_clip("file:///x/%zz"), PathBuf::from("/x/%zz"));
    }
}

/// What the desktop app sends for a big folder, ignored by default: `cargo test --release -p
/// coxswain-gui -- --ignored --nocapture perf_`. `COXSWAIN_BENCH_DIR` is the folder with the
/// data `coxswain-core`'s `tests/perf.rs` makes; the JSON goes next to it for the DOM benchmark.
#[cfg(test)]
mod perf {
    use super::*;

    #[test]
    #[ignore]
    fn perf_list_dir_json_100k() {
        let Some(bench) = std::env::var_os("COXSWAIN_BENCH_DIR").map(PathBuf::from).filter(|d| d.join("flat-100000").is_dir()) else {
            return println!("no COXSWAIN_BENCH_DIR/flat-100000: run coxswain-core's perf_list_and_sort_100k first");
        };
        let dir = bench.join("flat-100000");
        let ms = |t: std::time::Instant| t.elapsed().as_secs_f64() * 1000.0;
        let t = std::time::Instant::now();
        let (mut entries, _) = bfs::list_with_archive(&dir, true).unwrap();
        bfs::sort(&mut entries, SortKey::Name, false);
        let (_, items) = to_page(&dir, entries, |_| None, None);
        println!("listing (list, sort, icons): {:.0} ms", ms(t));
        let t = std::time::Instant::now();
        let json = serde_json::to_vec(&items).unwrap();
        println!("listing to JSON: {:.0} ms, {:.1} MB for {} items", ms(t), json.len() as f64 / 1e6, items.len());
        std::fs::write(bench.join("listing.json"), json).unwrap();
    }
}
