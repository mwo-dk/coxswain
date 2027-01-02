//! Notices: what Coxswain can do that this user has not turned on yet, and what a new version
//! brought. The terminal app shows one at a time in its status line; the desktop app lists them
//! under *Settings → What's new*, with a count on its Settings button. One that was dismissed,
//! or acted on, is not shown again.

use serde::Serialize;

use crate::config::Config;
use crate::helper::Status;
use crate::state::AppState;
use crate::t;

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct Notice {
    /// Remembered once dismissed.
    pub id: String,
    pub text: String,
    /// The Settings section that does it (desktop app).
    pub settings: Option<&'static str>,
    /// A line to copy and run (an install command): shown with a Copy button.
    pub copy: Option<String>,
    /// The line of config.toml it is about: shown with a button that opens the file there.
    pub config_line: Option<usize>,
    /// The container image a newer build of which this is about: *Update* pulls it.
    pub image: Option<String>,
}

impl Notice {
    fn new(id: impl Into<String>, text: String, settings: Option<&'static str>) -> Notice {
        Notice {
            id: id.into(),
            text,
            settings,
            copy: None,
            config_line: None,
            image: None,
        }
    }
}

/// One notice for each setting config.toml gives that could not be used (`Config::refused`):
/// its line and what is wrong, while it stays wrong. The terminal app shows them in a dialog
/// at start, the desktop app first in its status line.
pub fn refused(cfg: &Config) -> Vec<Notice> {
    cfg.refused
        .iter()
        .map(|r| Notice {
            config_line: Some(r.line),
            ..Notice::new(
                format!("config:{}", r.problem),
                t!("notice.config_refused", "line" => r.line, "problem" => r.problem),
                None,
            )
        })
        .collect()
}

/// About how long the files still to get their vectors take here: the files to go, times
/// the passages a file has had so far (over every file done, not the last few: the newest
/// go first and are seldom typical), times what a passage takes as the helper measured it.
/// "40 minutes", "3 hours".
pub fn time_left(status: &Status) -> String {
    let per_file = if status.meaning_done > 0 {
        status.meaning_passages as f64 / status.meaning_done as f64
    } else {
        1.0
    };
    crate::meaning::about(
        status.meaning_pending as f64 * per_file * status.meaning_ms_per_passage as f64 / 1000.0,
    )
}

/// The desktop app's web view plays no video or sound from the app's own addresses (WebKitGTK
/// 2.52 and older), as its page found when it first showed a player: each is read into memory
/// to play, up to `MEDIA_IN_MEMORY` (`gui/src/Media.svelte`).
fn media_flag() -> &'static std::sync::atomic::AtomicBool {
    #[cfg(not(test))]
    {
        static FLAG: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        &FLAG
    }
    // A test thread has a flag of its own: another test's notices stay as they are.
    #[cfg(test)]
    {
        thread_local!(static FLAG: &'static std::sync::atomic::AtomicBool = Box::leak(Box::new(std::sync::atomic::AtomicBool::new(false))));
        FLAG.with(|f| *f)
    }
}
/// The most of a song or video the desktop app reads into memory to play it there.
pub const MEDIA_IN_MEMORY: u64 = 256 * 1024 * 1024;

/// The desktop app's page found that its web view plays media only from memory: said once.
pub fn media_from_memory() {
    media_flag().store(true, std::sync::atomic::Ordering::Relaxed);
}

/// The notice that asks whether the terminal's icons show. The terminal app's first-run guide
/// shows the same two icons and dismisses it for whoever saw them there.
pub const ICONS_CHECK: &str = "icons-check";

/// The notice to show now, if any. `terminal`: the notice names the command instead of Settings.
pub fn next(cfg: &Config, status: &Status, state: &AppState, terminal: bool) -> Option<Notice> {
    all(cfg, status, state, terminal).into_iter().next()
}

/// Every notice not dismissed yet, the most pressing first.
pub fn all(cfg: &Config, status: &Status, state: &AppState, terminal: bool) -> Vec<Notice> {
    let version = crate::update::VERSION;
    let seen = |id: &str| state.notices_dismissed.iter().any(|d| d == id);
    // A mistake in config.toml, before anything else: the terminal app has said it at start.
    let mut all = if terminal { vec![] } else { refused(cfg) };
    // The desktop app's default theme became Nord in 3.0.0: said once to whoever never chose one
    // and started a version before it (one that kept no `first_version`). A new install has
    // never seen another default, though saving any setting leaves `[gui] theme` unset.
    let before_3 = !state.seen_version.is_empty() && state.first_version.is_empty();
    if !terminal && cfg.gui_theme_unset && before_3 {
        all.push(Notice::new("default-theme-nord", t!("notice.default_theme_nord"), Some("looks")));
    }
    // The terminal draws in its own font, which Coxswain cannot see: whoever never chose icons
    // and did not see them in the first-run guide is asked once whether they show, with what to do when they are boxes.
    if terminal && cfg.glyphs_unset && !cfg.plain_glyphs() {
        let key = cfg.tty_key(crate::config::Action::Settings).unwrap_or("F12");
        let place = format!("{} ({key}) → {} → {}", t!("settings.title"), t!("settings.area.looks"), t!("setting.glyphs"));
        let text = t!("notice.icons_check", "glyphs" => "\u{f07b} \u{f15b}", "where" => place);
        let copy = crate::tools::install("nerd-font");
        let text = match &copy {
            Some(line) => format!("{text} {line}"),
            None => text,
        };
        all.push(Notice { copy, ..Notice::new(ICONS_CHECK, text, Some("glyphs")) });
    }
    // An update rewrote config.toml (`migrate`): what, once per rewrite.
    if !state.migrated.is_empty() {
        let changes = state.migrated.join(", ");
        all.push(Notice::new(
            format!("migrated:{changes}"),
            t!("notice.migrated", "changes" => changes),
            Some("keys"),
        ));
    }
    // Actions in [keys] this version does not know (a newer one's, or a typo): left out, once.
    if !cfg.unknown_actions.is_empty() {
        let names = cfg.unknown_actions.join(", ");
        all.push(Notice::new(format!("unknown-actions:{names}"), t!("notice.unknown_actions", "names" => names), Some("keys")));
    }
    // A folder sync that ended left what it replaced or deleted: in the bin now, or still in
    // its folder where the bin could not take it (Disk use removes it). Each once.
    for l in crate::compare::aside::left() {
        let undo = cfg.key_for(crate::config::Action::Undo).unwrap_or("Ctrl+Z");
        let (n, size) = (crate::settings::count(l.files as usize), crate::settings::human(l.bytes));
        let text = if l.binned {
            t!("notice.sync_binned", "n" => n, "size" => size, "folder" => l.folder().display(), "undo" => undo)
        } else {
            t!("notice.sync_kept", "n" => n, "size" => size, "path" => l.path().display(), "undo" => undo)
        };
        all.push(Notice::new(l.id(), text, (!l.binned).then_some("disk_yours")));
    }
    // An unfinished copy an earlier run left, which the start did not take away. Each once.
    for l in crate::spill::left() {
        let text = if l.whole {
            t!("err.kept_unnamed", "path" => l.path.display())
        } else {
            t!("notice.unfinished_copy", "path" => l.path.display(), "size" => crate::settings::human(l.bytes))
        };
        all.push(Notice::new(format!("unfinished:{}", l.path.display()), text, None));
    }
    // Search has stalled: why, before anything else. Dismissed, it comes back with another why.
    if let Some(why) = &status.error {
        all.push(Notice::new(
            format!("error:{why}"),
            t!("notice.search_error", "why" => why),
            Some("search"),
        ));
    }
    // A check found a newer build of a pulled image: Update pulls it, Not now (dismissed) waits
    // for a newer one still. The terminal app names where to update it.
    if crate::images::asks(&cfg.preview.image_updates) && cfg.preview.container != "off" {
        // A short or localhost name is never checked: a finding from before that rule is not shown.
        for (image, build) in state.images_newer.iter().filter(|(i, b)| cfg.preview.images.values().any(|c| c == *i) && (*b == "pin" || crate::images::checkable(i))) {
            let name = crate::images::short(image);
            let key = cfg.tty_key(crate::config::Action::Settings).unwrap_or("F12");
            let text = if terminal { t!("notice.image_newer_tui", "image" => name, "key" => key) } else { t!("notice.image_newer", "image" => name) };
            all.push(Notice { image: Some(image.clone()), ..Notice::new(image_id(image, build), text, Some("previews")) });
        }
    }
    // The model has other weights under its name: told once for each, the user decides.
    if let (Some(crate::store::Held::Changed(weights)), Some(text)) = (&status.meaning_held, status.held_text()) {
        all.push(Notice::new(format!("meaning-changed:{weights}"), text, Some("search_meaning")));
    } else if let Some(why) = status.meaning_error.as_ref().filter(|_| cfg.search.meaning) {
        all.push(Notice::new(
            format!("error:{why}"),
            t!("notice.meaning_error", "why" => why),
            Some("search_meaning"),
        ));
    }
    // Start with my session is on, but systemd or launchd did not start the helper: this app did.
    if crate::helper::UNSTARTED.load(std::sync::atomic::Ordering::Relaxed) {
        let text = if cfg!(target_os = "macos") {
            t!("notice.helper_unstarted_macos")
        } else {
            t!("notice.helper_unstarted")
        };
        all.push(Notice::new("helper-unstarted", text, Some("search")));
    }
    // A newer version's helper runs, which this app cannot talk to: a restart brings the new one.
    if let Some(v) = &status.outdated {
        all.push(Notice::new(
            format!("helper-outdated-{v}"),
            t!("notice.helper_outdated", "version" => v),
            None,
        ));
    }
    // On a Mac: why macOS asks about folders, and what Coxswain reads.
    if cfg!(target_os = "macos") {
        all.push(Notice::new(
            "macos-folders",
            t!("notice.macos_folders"),
            None,
        ));
    }
    // The vectors are made again to cover whole documents, or to leave no other model's in the
    // store (`one_model`): once the time one takes is known. The id is new with that repair, so
    // a notice dismissed at the renewal before shows once more.
    if status.meaning && status.meaning_renewing > 0 && status.meaning_ms_per_passage > 0 {
        let (n, time) = (status.meaning_renewing, time_left(status));
        let text = if status.meaning_renew_model {
            t!("notice.meaning_renew_model", "n" => n, "time" => time)
        } else {
            t!("notice.meaning_renew", "n" => n, "time" => time)
        };
        all.push(Notice::new(
            format!("renew-passages-{}-one-model", crate::meaning::SCHEME),
            text,
            Some("search_meaning"),
        ));
    }
    // Everything chosen for long files, with words in files off: nothing is kept, whole or not.
    if crate::long_files::Rule::of(&cfg.search).any() && !cfg.search.text {
        all.push(Notice::new("long-files-text-off", t!("notice.long_files_text_off"), Some("search_text")));
    }
    // Clouds found: their files that are only online are found by name, never downloaded.
    if cfg.search.cloud != "all" && !status.clouds.is_empty() {
        // Each once, in the order first seen: two OneDrive roots name OneDrive once.
        let mut names: Vec<&str> = vec![];
        for (n, _) in &status.clouds {
            if !names.contains(&n.as_str()) {
                names.push(n);
            }
        }
        let names = names.join(", ");
        let text = if terminal {
            t!("notice.cloud_tui", "names" => names)
        } else {
            t!("notice.cloud", "names" => names)
        };
        all.push(Notice::new("cloud", text, Some("search")));
    }
    // After an update, in the terminal app: where to read what it brought. Not on a first
    // start. The desktop app counts the versions not read on its Settings button instead.
    if terminal && !state.seen_version.is_empty() && state.seen_version != version {
        all.push(Notice::new(
            format!("new-{version}"),
            t!("notice.updated_tui", "version" => version),
            None,
        ));
    }
    // 2.36: the desktop app's defaults changed for whoever never set them: said once.
    // Not on a first run: someone who never knew the old defaults has nothing to be told.
    let earlier = !state.seen_version.is_empty() || state.guide_seen;
    if !terminal && earlier && cfg.right_click.is_empty() {
        all.push(Notice::new("right-click-menu", t!("notice.right_click_menu", "mark" => cfg.keys_shown(crate::config::Action::Mark)), Some("right_click")));
    }
    if !terminal && earlier && cfg.typing.is_empty() {
        let key = cfg.key_for(crate::config::Action::CommandLine).unwrap_or("F9");
        all.push(Notice::new("typing-jumps", t!("notice.typing_jumps", "key" => key), Some("typing")));
    }
    // A repository was opened: its history is a key away.
    if !state.recent_repos.is_empty() {
        let key = cfg.key_for(crate::config::Action::History).unwrap_or("F9");
        all.push(Notice::new(
            "history",
            t!("notice.history", "key" => key),
            None,
        ));
    }
    // "Open in your git tool" found none: what to install, or where to name one. Once.
    let missed = crate::handoff::MISSING.load(std::sync::atomic::Ordering::Relaxed);
    if missed != 0 {
        let key = cfg.key_for(crate::config::Action::GitTool).unwrap_or("F9");
        let copy = crate::handoff::install();
        // What opened instead, as it was.
        let text = t!(
            match missed {
                crate::handoff::OPENED_SHELL => "notice.git_tool_shell",
                crate::handoff::OPENED_NOTHING => "notice.git_tool_nothing",
                _ => "notice.git_tool",
            },
            "key" => key
        );
        // The terminal app has no Copy button: the line is in the text.
        let text = match &copy {
            Some(line) => format!("{text} {line}"),
            None => text,
        };
        all.push(Notice {
            copy,
            ..Notice::new("git-tool", text, Some("git_tool"))
        });
    }
    // A Jujutsu repository was opened and jj is not installed: git is asked where it can be.
    if crate::vcs::JJ_MISSING.load(std::sync::atomic::Ordering::Relaxed) {
        all.push(Notice::new("jj-missing", t!("notice.jj_missing"), None));
    }
    // A cloud store named in config.toml that cannot be opened (its variable not set, say).
    // One asked over plain http on another machine: its signatures can be read on the way.
    for store in crate::storage::shown(&cfg.storage) {
        if let Some(why) = store.problem {
            all.push(Notice::new(format!("storage-{}", store.name), t!("notice.storage_problem", "name" => store.name, "why" => why), Some("privacy")));
        }
        if store.plain_http {
            all.push(Notice::new(format!("storage-http-{}", store.name), t!("notice.storage_http", "name" => store.name, "host" => store.host), Some("privacy")));
        }
    }
    // A real folder where the stores are shown hides them.
    if !cfg.storage.stores.is_empty()
        && let Some(p) = crate::storage::path().filter(|p| std::fs::symlink_metadata(p).is_ok())
    {
        all.push(Notice::new("storage-hidden", t!("notice.storage_hidden", "path" => p.display()), Some("privacy")));
    }
    // The bin was looked at where Coxswain sees only part of it: a Flatpak's own, a Mac's
    // without a way back (or, without Full Disk Access, not at all).
    if crate::bin::LIMITED.load(std::sync::atomic::Ordering::Relaxed) {
        let text = if crate::tools::flatpak().is_some() { t!("notice.bin_flatpak") } else { t!("notice.bin_mac") };
        all.push(Notice::new("bin-limited", text, None));
    }
    // A disk's bin with items that another user may have made or may lead elsewhere: its items
    // are not listed, put back or emptied. Once.
    if let Some(p) = crate::bin::UNTRUSTED.lock().unwrap_or_else(|e| e.into_inner()).clone() {
        all.push(Notice::new(format!("bin-untrusted:{}", p.display()), t!("notice.bin_untrusted", "path" => p.display()), None));
    }
    // The bin in the home is a link that is not followed: why, in the words F8 says it.
    if let Some(why) = crate::bin::AWAY.lock().unwrap_or_else(|e| e.into_inner()).clone() {
        all.push(Notice::new(format!("bin-away:{why}"), why, None));
    }
    // A far disk (NFS, SMB, FUSE) that did not answer the last listing in time: its bin is left
    // out, not waited for. Named, so nothing is hidden.
    // Each silence its own notice (when its look began), so a share that is gone again next
    // week is named again.
    for s in crate::bin::SILENT.lock().unwrap_or_else(|e| e.into_inner()).clone() {
        all.push(Notice::new(format!("bin-silent:{}:{}", s.top.display(), s.since), t!("notice.bin_silent", "path" => s.top.display()), None));
    }
    // The folder compiled plugins are kept in is not this user's alone: plugins load without it.
    // Once, whatever the reason.
    #[cfg(wasmtime)]
    if let Some((p, why)) = crate::plugins::cache::UNUSABLE.lock().unwrap_or_else(|e| e.into_inner()).clone() {
        all.push(Notice::new(format!("plugin-cache:{}", p.display()), t!("notice.plugin_cache", "path" => p.display(), "why" => why), None));
    }
    // A real folder named @bin in the home (another program made it): it hides the bin. Once.
    if let Some(p) = crate::bin::shadowed() {
        all.push(Notice::new("bin-shadowed", t!("notice.bin_shadowed", "path" => p.display()), None));
    }
    // A Parquet, CSV or workbook file was previewed in a build without DuckDB (`cargo install` without
    // `--features sql`, the OpenBSD port, pkgsrc, illumos, where DuckDB does not build): its
    // preview has no SQL button. Once.
    if crate::sql::MISSING.load(std::sync::atomic::Ordering::Relaxed) {
        all.push(Notice::new("sql-not-built", t!("notice.sql_not_built"), None));
    }
    // A Mercurial repository was opened and hg is not installed.
    if crate::vcs::HG_MISSING.load(std::sync::atomic::Ordering::Relaxed) {
        all.push(Notice::new("hg-missing", t!("notice.hg_missing"), None));
    }
    // A Subversion or CVS history was asked for, and its program is not installed.
    for (flag, id, system, program) in [
        (&crate::wc::SVN_MISSING, "svn-missing", "Subversion", "svn"),
        (&crate::wc::CVS_MISSING, "cvs-missing", "CVS", "cvs"),
    ] {
        if flag.load(std::sync::atomic::Ordering::Relaxed) {
            all.push(Notice::new(id, t!("notice.wc_tool_missing", "system" => system, "program" => program), None));
        }
    }
    // Space read a disk's health: what needs attention there, each once (a new state is a new
    // notice); what it could not read without a program or without root, once each.
    let found = crate::health::found();
    let space_key = cfg.key_for(crate::config::Action::SpaceView).unwrap_or("Alt+U");
    for (id, what, mount) in &found.problems {
        all.push(Notice::new(id.clone(), t!("notice.health", "what" => what, "mount" => mount.display(), "key" => space_key), None));
    }
    for program in &found.missing {
        let copy = crate::tools::install(program);
        let text = t!("notice.health_missing", "program" => program);
        let text = match (&copy, terminal) {
            (Some(line), true) => format!("{text} {line}"),
            _ => text,
        };
        all.push(Notice { copy, ..Notice::new(format!("disk-health-missing:{program}"), text, None) });
    }
    for what in &found.root {
        all.push(Notice::new(format!("disk-health-root:{what}"), t!("notice.health_root", "what" => what, "key" => space_key), None));
    }
    // Home is on ZFS: its snapshots are a key away.
    if !seen("zfs") && crate::dirs::home_dir().is_some_and(|h| crate::zfs::dataset_of(&h).is_some()) {
        let key = cfg
            .key_for(crate::config::Action::Snapshots)
            .unwrap_or("F9");
        all.push(Notice::new("zfs", t!("notice.zfs", "key" => key), None));
    }
    if cfg.search.text && !cfg.search.meaning && status.texts > 0 {
        let text = if terminal {
            t!("notice.meaning_tui")
        } else {
            t!("notice.meaning")
        };
        all.push(Notice::new("meaning", text, Some("search_meaning")));
    }
    // Waiting for an idle machine for a day, with much to read: said once, as it may never come.
    let behind = status.pending + status.meaning_pending;
    if behind >= 1000 && status.idle_wait && status.waits_since.is_some_and(|t| t > 0 && crate::store::now().saturating_sub(t) >= 86_400) {
        all.push(Notice::new("idle-backlog", t!("notice.idle_backlog", "n" => crate::settings::count(behind)), Some("search_background")));
    }
    // The built-in model on a Mac's GPU, or on its CPU when the GPU could not be used: said once.
    let runs = status.meaning_runs.as_ref().filter(|_| status.meaning);
    if let Some(runs) = runs {
        if runs.metal {
            all.push(Notice::new(
                "meaning-metal",
                t!("notice.meaning_metal", "n" => format!("{:.0}", runs.faster.max(1.0))),
                Some("search_meaning"),
            ));
        } else if let Some(why) = runs
            .cpu_why
            .as_ref()
            .filter(|w| **w != crate::meaning::Fallback::Chosen)
        {
            all.push(Notice::new(
                "meaning-cpu",
                t!("notice.meaning_cpu", "why" => why.text()),
                Some("search_meaning"),
            ));
        }
    }
    // A built-in model on the processor while a server runs its models on the graphics card,
    // or a chat model too large for the processor: said once here, and on its line in
    // Settings for as long as the choice stands.
    for p in crate::setup::poor(&cfg.search, false) {
        all.extend(of_poor(p, &cfg.search.ask_model, &state.notices_dismissed, terminal));
    }
    // The desktop app's preview cannot play video and sound here: what to install.
    if !terminal {
        if let Some(why) = crate::tools::media_missing() {
            all.push(Notice::new("media", why, None));
        } else if media_flag().load(std::sync::atomic::Ordering::Relaxed) {
            let max = crate::settings::human(MEDIA_IN_MEMORY);
            all.push(Notice::new("media-from-memory", t!("notice.media_from_memory", "max" => max), None));
        }
        // Chinese, Japanese, Korean, Persian, Armenian or Georgian without a font for it: what to install.
        if crate::tools::script_font_missing() {
            let lang = crate::i18n::language();
            let text = match lang {
                "ja" | "ko" | "zh-TW" | "zh-SG" => match crate::tools::install("cjk-font") {
                    Some(cmd) => t!("notice.cjk_font_cmd", "cmd" => cmd),
                    None => t!("notice.cjk_font"),
                },
                _ => {
                    t!("notice.script_font", "fonts" => crate::tools::script_fonts(lang))
                }
            };
            all.push(Notice::new(
                if matches!(lang, "ja" | "ko" | "zh-TW" | "zh-SG") {
                    "cjk-font"
                } else {
                    "script-font"
                },
                text,
                None,
            ));
        }
    }
    // In Termux: the phone's folders wait for termux-setup-storage, the clipboard and the
    // battery for Termux:API.
    if crate::termux::storage_missing() {
        let key = cfg
            .key_for(crate::config::Action::GotoLeft)
            .unwrap_or("Alt+F1");
        all.push(Notice {
            copy: Some("termux-setup-storage".into()),
            ..Notice::new(
                "termux-storage",
                t!("notice.termux_storage", "key" => key),
                None,
            )
        });
    }
    if crate::termux::api_missing() {
        all.push(Notice {
            copy: Some("pkg install termux-api".into()),
            ..Notice::new("termux-api", t!("notice.termux_api"), None)
        });
    }
    // A new translation in use: where to suggest a better word.
    if let Some(l) = crate::i18n::find(crate::i18n::language()).filter(|l| l.new()) {
        let text = if terminal {
            t!("notice.language_new_tui", "language" => l.name)
        } else {
            t!("notice.language_new", "language" => l.name)
        };
        all.push(Notice::new(
            format!("language-{}", l.code),
            text,
            Some("language"),
        ));
    }
    // The search helper found no tesseract: pictures and scans have no words to search.
    if cfg.search.text
        && status
            .tools
            .iter()
            .any(|(name, there)| name == "tesseract" && !there)
    {
        let copy = crate::tools::install("tesseract");
        let text = match &copy {
            Some(line) => t!("notice.tesseract_install", "command" => line),
            None => t!("notice.tesseract"),
        };
        all.push(Notice {
            copy,
            ..Notice::new("tesseract", text, Some("search"))
        });
    }
    // Apache Tika is turned on, but there is no podman or docker to run it in. Once.
    if cfg.search.tika
        && cfg.search.text
        && status.tika == Some(crate::images::pulls::State::NoRuntime)
    {
        all.push(Notice::new("tika-runtime", t!("notice.tika_no_runtime"), Some("search_tika")));
    }
    // Transcribing is on, but cannot run here (no whisper.cpp, no podman or docker, no model).
    if cfg.search.whisper
        && cfg.search.text
        && let Some(crate::transcribe::State::Off(why)) = status.transcripts.as_ref().map(|t| &t.state)
    {
        all.push(Notice::new("whisper-off", t!("notice.whisper_off", "why" => why), Some("search_whisper")));
    }
    // Disk images open like folders, but no 7-Zip reads them: what to install. Once.
    if cfg.archive.disk_images && crate::disk_image::seven_zip().is_none() {
        let copy = crate::tools::install("7z");
        let text = match &copy {
            Some(line) => t!("disk_image.next_install", "command" => line),
            None => t!("disk_image.next_install_get"),
        };
        all.push(Notice {
            copy,
            ..Notice::new("7zip", text, Some("disk_images"))
        });
    }
    // The chess view asks an engine about each position, but none is installed: what to install.
    #[cfg(feature = "games")]
    if cfg.chess.analysis
        && let Err(text) = crate::chess::play::engine_for(cfg)
    {
        let copy = crate::chess::play::install();
        all.push(Notice {
            copy,
            ..Notice::new("chess-engine", text, Some("chess_analysis"))
        });
    }
    all.retain(|n| !seen(&n.id));
    all
}

/// A version's changes, from the changelog at the bottom of the README: plain text, and the
/// links in it as (label, address).
#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct Change {
    pub version: String,
    pub date: String,
    pub parts: Vec<(String, Option<String>)>,
}

const DOCS_URL: &str = "https://github.com/mwo-dk/coxswain/blob/master/";

/// Every version's changes, newest first.
pub fn changes() -> Vec<Change> {
    changelog(
        include_str!(env!("COXSWAIN_CHANGELOG")),
        env!("COXSWAIN_CHANGELOG_BASE"),
    )
}

/// A version's whole text, its links written out after their labels: `coxswain --whats-new`
/// and the terminal app's viewer.
pub fn text(c: &Change) -> String {
    c.parts
        .iter()
        .map(|(t, url)| url.as_ref().map_or_else(|| t.clone(), |u| format!("{t} <{u}>")))
        .collect()
}

/// A version's whole text in a file of the cache, for the terminal app's viewer: Enter on a
/// version under *What's new*.
pub fn text_file(c: &Change) -> std::io::Result<std::path::PathBuf> {
    let name: String = c
        .version
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric() || *ch == '.')
        .collect();
    let to = crate::archive::run_folder("news", false)?.join(format!("coxswain-{name}.txt"));
    std::fs::write(&to, format!("Coxswain {}  {}\n\n{}\n", c.version, c.date, text(c)))?;
    Ok(to)
}

fn changelog(readme: &str, base: &str) -> Vec<Change> {
    // `## Changelog` in the README, `# Changelog` on its docs page.
    let Some((_, table)) = readme.split_once("# Changelog") else {
        return vec![];
    };
    table
        .lines()
        .filter_map(|line| {
            let mut cells = line.strip_prefix("| **")?.splitn(3, " | ");
            let version = cells.next()?.strip_suffix("**")?.to_string();
            let date = cells.next()?.to_string();
            let text = cells
                .next()?
                .trim_end()
                .strip_suffix('|')?
                .trim()
                .replace("\\|", "|");
            Some(Change {
                version,
                date,
                parts: parts(&text, base),
            })
        })
        .collect()
}

/// Markdown made plain: emphasis and code marks go, `[label](target)` becomes a link, a page
/// of the docs one on GitHub. Each change of a version (a bold lead after the previous one's
/// link) starts a paragraph of its own. A `[` that opens no link (`[%eval]`) stays text.
fn parts(text: &str, base: &str) -> Vec<(String, Option<String>)> {
    let plain = |s: &str| s.replace(['*', '`'], "");
    let text = text.replace(") **", ")\n\n**");
    let mut out = vec![];
    let mut rest = text.as_str();
    let mut from = 0;
    while let Some(open) = rest[from..].find('[').map(|i| from + i) {
        let Some(close) = rest[open + 1..].find(['[', ']']).map(|i| open + 1 + i) else {
            break;
        };
        let Some(after) = rest[close..].strip_prefix("](") else {
            from = close; // `[` with no link: text
            continue;
        };
        let label = &rest[open + 1..close];
        let Some((target, tail)) = after.split_once(')') else {
            break;
        };
        out.push((plain(&rest[..open]), None));
        let url = if target.starts_with("http") {
            target.to_string()
        } else if let Some(up) = target.strip_prefix("../") {
            format!("{DOCS_URL}{up}")
        } else {
            format!("{DOCS_URL}{base}{target}")
        };
        out.push((plain(label), Some(url)));
        rest = tail;
        from = 0;
    }
    out.push((plain(rest), None));
    out.retain(|(t, _)| !t.is_empty());
    out
}

/// The versions after the one whose changes were last read, newest first.
pub fn unread(state: &AppState) -> Vec<Change> {
    if state.seen_version.is_empty() {
        return vec![];
    }
    changes()
        .into_iter()
        .filter(|c| crate::update::is_newer(&state.seen_version, &c.version))
        .collect()
}

/// The changes have been read, up to this version.
pub fn read(state: &mut AppState) {
    // Read before any start (`coxswain --whats-new` first): this install begins here.
    started(state);
    state.seen_version = crate::update::VERSION.to_string();
}

/// The id of the notice of `build`, a newer build of `image` (`AppState::images_newer`).
pub fn image_id(image: &str, build: &str) -> String {
    format!("image-newer:{image}@{build}")
}

/// The notice of `p` (`setup::poor`), if it is still to be shown. A tip has an id of its own that
/// changes with the advice, and Dismiss silences it everywhere. Seen is not silenced: shown in the
/// terminal app, or opened with Show me, its notice goes under `seen-<id>`, and the tip stays in
/// Find and Settings.
fn of_poor(p: crate::setup::Poor, ask_model: &str, dismissed: &[String], terminal: bool) -> Option<Notice> {
    let id = match &p.id {
        Some(tip) => {
            let seen = seen_id(tip);
            if p.silenced || dismissed.contains(&seen) {
                return None;
            }
            if terminal { seen } else { tip.clone() }
        }
        None if dismissed.contains(&crate::setup::old_id(p.ask, ask_model)) => return None,
        None if p.ask => format!("poor:ask:{ask_model}"),
        None => "poor:meaning".into(),
    };
    Some(Notice { copy: p.copy, ..Notice::new(id, p.text, Some(if p.ask { "ask_model" } else { "meaning_engine" })) })
}

/// The id under which the notice `id` is put away once its *Show me* was followed: a tip's
/// (`tip:…`) does not silence the tip.
pub fn seen_id(id: &str) -> String {
    if id.starts_with("tip:") { format!("seen-{id}") } else { id.to_string() }
}

/// The old id of the Ollama tip named no card, and the terminal app kept it for merely showing
/// the tip: it becomes the tip of the card here, once that is known, so the next card is told of.
/// Whether `state` changed.
pub fn name_old_tip(state: &mut AppState) -> bool {
    if !state.notices_dismissed.iter().any(|d| d == OLD_OLLAMA_TIP) {
        return false;
    }
    let look = crate::setup::look(false);
    let gpu = look.as_ref().and_then(|l| l.machine.gpu.as_ref());
    gpu.is_some_and(|(_, name, _)| name_for(state, name))
}

fn name_for(state: &mut AppState, gpu: &str) -> bool {
    state.notices_dismissed.retain(|d| d != OLD_OLLAMA_TIP);
    dismiss(state, &format!("{}{gpu}", crate::setup::OLLAMA_TIP));
    true
}

/// Dismissed search and meaning errors kept, the last dismissed: each why has an id of its own.
/// A count, not whether each is still live: the helper's status comes after the start, and an
/// error dismissed for good would come back at each start before it.
const ERRORS_KEPT: usize = 8;

/// Remember a notice as seen, and the version in use. Ids that carry changing text do not pile
/// up in state.json: a newer build of an image replaces the older one's, and only the newest
/// `ERRORS_KEPT` errors are kept (a folder sync's go at start, `forget_gone`).
pub fn dismiss(state: &mut AppState, id: &str) {
    // One silence of a far disk's bin kept per disk: each new one has an id of its own.
    if let Some(top) = id.strip_prefix("bin-silent:").and_then(|r| r.rsplit_once(':')).map(|(t, _)| t) {
        let same = format!("bin-silent:{top}:");
        state.notices_dismissed.retain(|d| !d.starts_with(&same));
    }
    if !state.notices_dismissed.iter().any(|d| d == id) {
        state.notices_dismissed.push(id.to_string());
    }
    let image = |d: &str| d.strip_prefix("image-newer:").and_then(|r| r.rsplit_once('@')).map(|(image, _)| image.to_string());
    if let Some(mine) = image(id) {
        state.notices_dismissed.retain(|d| d == id || image(d).is_none_or(|i| i != mine));
    }
    if id.starts_with("error:") {
        let errors = state.notices_dismissed.iter().filter(|d| d.starts_with("error:")).count();
        let mut over = errors.saturating_sub(ERRORS_KEPT);
        state.notices_dismissed.retain(|d| {
            let old = over > 0 && d.starts_with("error:") && d != id;
            over -= usize::from(old);
            !old
        });
    }
    if id.starts_with("new-") {
        state.seen_version = crate::update::VERSION.to_string();
    }
}

/// Dismissed ids starting with `prefix` whose notice can never come back, as `live` (every id
/// of that kind that still can) says, dropped. Whether any was.
pub fn forget_gone(dismissed: &mut Vec<String>, prefix: &str, live: &[String]) -> bool {
    let before = dismissed.len();
    dismissed.retain(|d| !d.starts_with(prefix) || live.contains(d));
    dismissed.len() != before
}

/// The id the Ollama tip had before a tip's id said what it advises: it silences that tip for
/// every card.
const OLD_OLLAMA_TIP: &str = "gpu-ollama";

/// Whether the notice or tip `id` is among the `dismissed` ones.
pub fn silenced(dismissed: &[String], id: &str) -> bool {
    dismissed.iter().any(|d| d == id || (d == OLD_OLLAMA_TIP && id.starts_with("tip:ollama:")))
}

/// The reverse of `dismiss`: `id` (a feature tip, model advice, a notice) is shown again.
pub fn unsilence(state: &mut AppState, id: &str) {
    state.notices_dismissed.retain(|d| !silenced(std::slice::from_ref(d), id));
}

/// The first start of this version: remembered, so the next update is told of.
pub fn started(state: &mut AppState) -> bool {
    if state.seen_version.is_empty() {
        state.seen_version = crate::update::VERSION.to_string();
        state.first_version = crate::update::VERSION.to_string();
        return true;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Ids that carry changing text do not pile up: a newer build of an image replaces the
    /// older one's, errors keep the newest few, and a folder sync's go once its record has.
    #[test]
    fn dismissed_ids_of_changing_text_do_not_pile_up() {
        let mut st = AppState { notices_dismissed: vec!["cloud".into()], ..Default::default() };
        for build in ["1", "2", "3"] {
            dismiss(&mut st, &image_id("docker.io/a/b:1", build));
        }
        dismiss(&mut st, &image_id("docker.io/a/b:1@sha256:x", "9"));
        for i in 0..20 {
            dismiss(&mut st, &format!("error:disk full {i}"));
        }
        let errors: Vec<_> = st.notices_dismissed.iter().filter(|d| d.starts_with("error:")).cloned().collect();
        assert_eq!(errors, (12..20).map(|i| format!("error:disk full {i}")).collect::<Vec<_>>());
        assert!(st.notices_dismissed.contains(&image_id("docker.io/a/b:1", "3")) && st.notices_dismissed.contains(&image_id("docker.io/a/b:1@sha256:x", "9")));
        assert_eq!(st.notices_dismissed.iter().filter(|d| d.starts_with("image-newer:")).count(), 2, "{:?}", st.notices_dismissed);
        st.notices_dismissed.extend(["sync-aside:a".to_string(), "sync-aside:b".to_string()]);
        assert!(forget_gone(&mut st.notices_dismissed, "sync-aside:", &["sync-aside:b".into()]));
        assert!(!st.notices_dismissed.contains(&"sync-aside:a".to_string()) && st.notices_dismissed.contains(&"sync-aside:b".to_string()));
        assert!(!forget_gone(&mut st.notices_dismissed, "sync-aside:", &["sync-aside:b".into()]));
        assert_eq!(st.notices_dismissed[0], "cloud", "other ids stay");
    }

    #[test]
    fn media_played_from_memory_is_said_once_in_the_desktop_app() {
        let (cfg, status) = (Config::default(), Status::default());
        let said = |st: &AppState, terminal| all(&cfg, &status, st, terminal).iter().any(|n| n.id == "media-from-memory");
        let mut st = AppState::default();
        assert!(!said(&st, false), "only once the page found it");
        media_from_memory();
        // Where GStreamer's plugins are missing, that notice says what to install instead.
        assert_eq!(said(&st, false), crate::tools::media_missing().is_none());
        assert!(!said(&st, true), "the terminal app plays nothing");
        dismiss(&mut st, "media-from-memory");
        assert!(!said(&st, false));
    }

    #[test]
    fn a_silenced_tip_is_shown_again_alone() {
        let mut st = AppState::default();
        st.notices_dismissed = vec!["tip:ollama:A".into(), "tip:ollama:B".into()];
        unsilence(&mut st, "tip:ollama:A");
        assert_eq!(st.notices_dismissed, ["tip:ollama:B"]);
        // Silenced under the id it had before: that counts for every card, and is taken back too.
        st.notices_dismissed = vec!["gpu-ollama".into(), "tip:feature:bin".into()];
        assert!(silenced(&st.notices_dismissed, "tip:ollama:A") && !silenced(&st.notices_dismissed, "tip:metal:m"));
        unsilence(&mut st, "tip:ollama:A");
        assert_eq!(st.notices_dismissed, ["tip:feature:bin"]);
    }

    #[test]
    fn the_old_ollama_tip_silences_the_card_here_and_no_later_one() {
        let mut st = AppState { notices_dismissed: vec!["gpu-ollama".into(), "cloud".into()], ..Default::default() };
        name_for(&mut st, "A");
        assert_eq!(st.notices_dismissed, ["cloud", "tip:ollama:A"]);
        assert!(!silenced(&st.notices_dismissed, "tip:ollama:B"));
        assert!(!name_old_tip(&mut st), "once");
    }

    #[test]
    fn a_tip_seen_is_not_silenced_and_a_warning_dismissed_before_stays_away() {
        let tip = crate::setup::Poor { ask: true, tip: true, id: Some("tip:code:m".into()), ..Default::default() };
        let mut st = AppState::default();
        let id = |p: &crate::setup::Poor, st: &AppState, terminal| of_poor(p.clone(), "q", &st.notices_dismissed, terminal).map(|n| n.id);
        assert_eq!(id(&tip, &st, false).as_deref(), Some("tip:code:m"));
        let shown = id(&tip, &st, true).unwrap();
        assert_eq!(shown, seen_id("tip:code:m"));
        dismiss(&mut st, &shown);
        assert_eq!((id(&tip, &st, false), id(&tip, &st, true)), (None, None));
        assert!(!silenced(&st.notices_dismissed, "tip:code:m"), "Find and Settings still show it");
        // A warning, not a tip: dismissed now, it silences no tip of the same model.
        let slow = crate::setup::Poor { id: None, tip: false, ..tip };
        let now = id(&slow, &st, true).unwrap();
        assert_ne!(now, crate::setup::old_id(true, "q"));
        st.notices_dismissed = vec![crate::setup::old_id(true, "q")];
        assert_eq!(id(&slow, &st, false), None);
    }

    #[test]
    fn a_bracket_that_opens_no_link_stays_text_and_each_change_is_a_paragraph() {
        let got = parts(
            "**One.** A `[%eval]` shows. [Chess](chess.md) **Two.** More [x] [Bin](files/bin.md)",
            "docs/",
        );
        let links: Vec<_> = got.iter().filter(|(_, u)| u.is_some()).map(|(t, _)| t.as_str()).collect();
        assert_eq!(links, ["Chess", "Bin"]);
        assert_eq!(got[0].0, "One. A [%eval] shows. ");
        assert_eq!(got[2].0, "\n\nTwo. More [x] ");
    }

    #[test]
    fn the_icon_question_is_asked_of_the_terminal_app_that_never_chose_icons() {
        let ids = |cfg: &Config, terminal| all(cfg, &Status::default(), &AppState::default(), terminal).into_iter().map(|n| n.id).collect::<Vec<_>>();
        let unset = Config { glyphs_unset: true, ..Config::default() };
        assert!(ids(&unset, true).contains(&"icons-check".to_string()));
        assert!(!ids(&unset, false).contains(&"icons-check".to_string()));
        assert!(!ids(&Config::default(), true).contains(&"icons-check".to_string()));
        assert!(!ids(&Config { glyphs: "ascii".into(), ..unset }, true).contains(&"icons-check".to_string()));
    }

    #[test]
    fn the_nord_notice_is_for_an_install_from_before_3_only() {
        let cfg = Config::parse("[search]\nmax_results = 7\n").unwrap();
        assert!(cfg.gui_theme_unset);
        let nord = |state: &AppState| all(&cfg, &Status::default(), state, false).iter().any(|n| n.id == "default-theme-nord");
        // A new install, once started and a setting saved: never knew another default.
        let mut new = AppState::default();
        started(&mut new);
        assert!(!nord(&new));
        // One updated from 2.x: started before, with no first version kept.
        let old = AppState { seen_version: "2.40.0".into(), ..AppState::default() };
        assert!(nord(&old));
        // A theme chosen, or the notice dismissed: nothing.
        assert!(!all(&Config::parse("[gui]\ntheme = \"cyber\"\n").unwrap(), &Status::default(), &old, false).iter().any(|n| n.id == "default-theme-nord"));
        // What is new read first, before either app started: a new install still.
        let mut read_first = AppState::default();
        read(&mut read_first);
        assert!(!nord(&read_first));
        let mut gone = old.clone();
        dismiss(&mut gone, "default-theme-nord");
        assert!(!nord(&gone));
    }

    #[test]
    fn notices_come_one_at_a_time_and_stay_away_once_dismissed() {
        let cfg = Config::default();
        let mut status = Status {
            state: crate::index::State::Ready,
            len: 1,
            texts: 10,
            pending: 0,
            bytes: 0,
            paused: false,
            idle_wait: false,
            by_hand: None,
            waits_since: None,
            roots: vec![],
            gone: vec![],
            tools: vec![("tesseract".into(), false)],
            meaning: false,
            meaning_pending: 0,
            meaning_done: 0,
            meaning_changing: 0,
            meaning_passages: 0,
            meaning_renewing: 0,
            meaning_renew_model: false,
            meaning_ms_per_passage: 0,
            meaning_engine: String::new(),
            meaning_error: None,
            meaning_held: None,
            meaning_runs: None,
            chat_loaded: None,
            error: None,
            clouds: vec![],
            tika: None,
            ebooks: None,
            transcripts: None,
            outdated: None,
            changes_left: 0,
            changes_freed: None,
        };
        let mut state = AppState::default();
        // Whether this machine's GStreamer can play video is not what is tested here.
        dismiss(&mut state, "media");
        // Nor whether the bin, looked at by another test, is all of the system's here.
        dismiss(&mut state, "bin-limited");
        // Nor whether another test found no Mercurial.
        dismiss(&mut state, "hg-missing");
        // Nor whether the home folder is on ZFS (it is on illumos and many FreeBSD machines).
        dismiss(&mut state, "zfs");
        // The desktop app's changed defaults are told to whoever never set them.
        let earlier = AppState { guide_seen: true, ..state.clone() };
        assert!(all(&cfg, &status, &earlier, false).iter().any(|n| n.id == "right-click-menu") && !all(&cfg, &status, &earlier, true).iter().any(|n| n.id == "right-click-menu"));
        assert!(!all(&cfg, &status, &state, false).iter().any(|n| n.id == "right-click-menu"), "a first run is told nothing about old defaults");
        dismiss(&mut state, "right-click-menu");
        dismiss(&mut state, "typing-jumps");
        // On a Mac: the folder prompts explained, once.
        let first = next(&cfg, &status, &state, false).map(|n| n.id);
        assert_eq!(
            first.as_deref() == Some("macos-folders"),
            cfg!(target_os = "macos"),
            "{first:?}"
        );
        dismiss(&mut state, "macos-folders");
        assert!(started(&mut state), "a first start is told of nothing new");
        assert!(!started(&mut state));

        let ids =
            |state: &AppState, status: &Status| next(&cfg, status, state, false).map(|n| n.id);
        assert_eq!(ids(&state, &status).as_deref(), Some("meaning"));
        dismiss(&mut state, "meaning");
        let n = next(&cfg, &status, &state, false).unwrap();
        assert_eq!(n.id, "tesseract");
        // Where Coxswain knows the line that installs it, the notice says it and offers to copy it.
        if let Some(line) = crate::tools::install("tesseract") {
            assert!(
                n.text.contains(&line) && n.copy.as_deref() == Some(line.as_str()),
                "{n:?}"
            );
        }
        dismiss(&mut state, "tesseract");
        assert_eq!(ids(&state, &status), None);

        // A model changed under its name is told once, and again when it changes once more.
        let changed = |weights: &str| Status { meaning: true, meaning_done: 7, meaning_held: Some(crate::store::Held::Changed(weights.into())), ..status.clone() };
        let told = next(&cfg, &changed("2"), &state, false).unwrap();
        assert!(told.text.contains('7') && told.settings == Some("search_meaning"), "{told:?}");
        dismiss(&mut state, &told.id);
        assert_eq!(ids(&state, &changed("2")), None);
        assert!(ids(&state, &changed("3")).is_some());

        state.seen_version = "0.9.0".into();
        assert_eq!(
            ids(&state, &status),
            None,
            "the desktop app counts what is new on its Settings button"
        );
        assert!(!unread(&state).is_empty());
        let tui = next(&cfg, &status, &state, true).unwrap();
        assert_eq!(
            tui.id,
            format!("new-{}", crate::update::VERSION),
            "the terminal app tells of an update"
        );
        assert!(tui.text.contains("--whats-new"), "{}", tui.text);
        dismiss(&mut state, &tui.id);
        assert_eq!(
            (
                next(&cfg, &status, &state, true),
                state.seen_version.as_str()
            ),
            (None, crate::update::VERSION)
        );
        assert!(unread(&state).is_empty());

        // In a repository for the first time: told of the history, once.
        state.touch_repo(std::path::Path::new("/r"));
        assert_eq!(ids(&state, &status).as_deref(), Some("history"));
        assert!(
            next(&cfg, &status, &state, true)
                .unwrap()
                .text
                .contains("Ctrl+G")
        );
        dismiss(&mut state, "history");
        assert_eq!(ids(&state, &status), None);

        // Started on a config.toml of 1.x: what 2.0 renamed, first, once.
        state.migrated = vec!["[keys] mkdir → new_folder".into()];
        let n = next(&cfg, &status, &state, true).unwrap();
        assert!(
            n.id == "migrated:[keys] mkdir → new_folder" && n.text.contains("mkdir → new_folder"),
            "{n:?}"
        );
        dismiss(&mut state, &n.id);
        assert_eq!(ids(&state, &status), None);
        // A later rewrite (the old switches into modules): said too, once.
        state.migrated = vec!["bom_viewer = false → [modules] off = [\"bom\"]".into()];
        let n = next(&cfg, &status, &state, true).unwrap();
        assert!(n.text.contains("bom_viewer"), "{n:?}");
        dismiss(&mut state, &n.id);
        assert_eq!(ids(&state, &status), None);
        state.migrated.clear();

        // Search stalled: said at once, and again when the reason changes.
        status.meaning_error = Some("http://localhost:11434: Connection refused".into());
        assert_eq!(ids(&state, &status), None, "not while meaning is off");
        // By the settings: a built-in model that cannot be loaded leaves it off in the helper.
        let mut on = cfg.clone();
        on.search.meaning = true;
        let cfg = on;
        let n = next(&cfg, &status, &state, true).unwrap();
        assert!(n.text.contains("Connection refused"), "{}", n.text);
        dismiss(&mut state, &n.id);
        status.meaning = true;
        status.meaning_error = None;
        status.error = Some("constraint failed".into());
        assert!(
            next(&cfg, &status, &state, true)
                .unwrap()
                .text
                .contains("constraint failed")
        );
        status.error = None;

        // A newer build of a pulled image: the terminal app names Settings' key as the keymap
        // has it; Update (`images::updated`) dismisses it; a short name's old finding is not shown.
        let mut cfg = cfg.clone();
        cfg.preview.image_updates = "ask".into();
        cfg.preview.images.insert("x".into(), "docker.io/a/b:1".into());
        cfg.preview.images.insert("y".into(), "localhost/c:1".into());
        cfg.keys.insert(crate::config::Action::Settings, vec!["F11".into()]);
        state.images_newer.insert("docker.io/a/b:1".into(), "sha256:n".into());
        state.images_newer.insert("localhost/c:1".into(), "sha256:n".into());
        let mine: Vec<Notice> = all(&cfg, &status, &state, true).into_iter().filter(|n| n.image.is_some()).collect();
        assert_eq!(mine.len(), 1, "{mine:?}");
        assert!(mine[0].text.contains("F11") && !mine[0].text.contains("F12"), "{}", mine[0].text);
        assert!(crate::images::updated(&mut state, "docker.io/a/b:1"));
        assert!(state.notices_dismissed.contains(&mine[0].id) && !state.images_newer.contains_key("docker.io/a/b:1"));
        assert!(!all(&cfg, &status, &state, false).iter().any(|n| n.image.is_some()));
        state.images_newer.clear();

        // Updated while this app ran, to a version whose helper it cannot talk to: once.
        status.outdated = Some("9.0.0".into());
        let n = next(&cfg, &status, &state, true).unwrap();
        assert!(
            n.id == "helper-outdated-9.0.0" && n.text.contains("9.0.0"),
            "{n:?}"
        );
        dismiss(&mut state, &n.id);
        assert_eq!(ids(&state, &status), None);
        status.outdated = None;

        // Clouds found: told once that their online files stay there.
        status.clouds = vec![
            ("OneDrive".into(), "/c/OneDrive".into()),
            ("Dropbox".into(), "/c/Dropbox".into()),
            ("OneDrive".into(), "/c/OneDrive - Work".into()),
        ];
        let n = next(&cfg, &status, &state, false).unwrap();
        assert_eq!(n.id, "cloud");
        assert!(n.text.contains("OneDrive, Dropbox"), "{}", n.text);
        assert_eq!(n.text.matches("OneDrive").count(), 1, "{}", n.text);
        dismiss(&mut state, "cloud");
        assert_eq!(ids(&state, &status), None);

        // Vectors made again to cover whole documents: told once, with the time it takes here.
        status.meaning_renewing = 3437;
        assert_eq!(
            ids(&state, &status),
            None,
            "not before the time a file takes is known"
        );
        (status.meaning_pending, status.meaning_ms_per_passage) = (3437, 1200);
        let n = next(&cfg, &status, &state, true).unwrap();
        assert!(
            n.text.contains("3437") && n.text.contains("69 minutes"),
            "{}",
            n.text
        );
        // The repair of a store that may hold another model's vectors says so (#1262).
        status.meaning_renew_model = true;
        let m = next(&cfg, &status, &state, true).unwrap();
        assert_eq!((m.id.as_str(), m.text), (n.id.as_str(), t!("notice.meaning_renew_model", "n" => 3437, "time" => "69 minutes")));
        status.meaning_renew_model = false;
        // Five passages a file so far: five times as long.
        (status.meaning_done, status.meaning_passages) = (100, 500);
        assert_eq!(time_left(&status), "6 hours");
        (status.meaning_done, status.meaning_passages) = (0, 0);
        dismiss(&mut state, &n.id);

        // The built-in model on a Mac: on its GPU, or on its CPU and why; once each.
        use crate::meaning::{Fallback, Runs};
        status.meaning_runs = Some(Runs {
            metal: true,
            faster: 6.4,
            cpu_why: None,
        });
        let n = next(&cfg, &status, &state, false).unwrap();
        assert!(
            n.id == "meaning-metal" && n.text.contains('6'),
            "{}",
            n.text
        );
        dismiss(&mut state, &n.id);
        status.meaning_runs = Some(Runs {
            metal: false,
            faster: 0.0,
            cpu_why: Some(Fallback::Chosen),
        });
        assert_eq!(
            ids(&state, &status),
            None,
            "the CPU the user chose is no news"
        );
        status.meaning_runs = Some(Runs {
            metal: false,
            faster: 0.0,
            cpu_why: Some(Fallback::Load("no memory".into())),
        });
        let n = next(&cfg, &status, &state, true).unwrap();
        assert!(
            n.id == "meaning-cpu" && n.text.contains("no memory"),
            "{}",
            n.text
        );
        dismiss(&mut state, &n.id);
        assert_eq!(ids(&state, &status), None);
    }

    #[test]
    fn changelog_is_read_with_its_links() {
        let all = changes();
        assert_eq!(
            all[0].version,
            crate::update::VERSION,
            "the changelog has a row for this version"
        );
        assert!(all.len() > 50 && all.iter().all(|c| c.date.len() == 10));
        let c = &changelog(
            "## Changelog\n| Version | Date | What's new |\n|---|---|---|\n| **1.2.3** | 2026-01-02 | *Ask* is `quicker` a \\| b. [Ask](docs/search/ask.md) · [site](https://x.dk) |\n",
            "",
        )[0];
        assert_eq!(c.version, "1.2.3");
        assert_eq!(c.parts[0], ("Ask is quicker a | b. ".into(), None));
        assert_eq!(
            c.parts[1],
            ("Ask".into(), Some(format!("{DOCS_URL}docs/search/ask.md")))
        );
        assert_eq!(c.parts[3], ("site".into(), Some("https://x.dk".into())));
    }

    /// A far disk's silence dismissed is kept once per disk: the next silence's id replaces it,
    /// so the list of dismissed notices does not grow with each one.
    #[test]
    fn a_far_disks_silences_keep_one_dismissed_id() {
        let mut state = AppState::default();
        dismiss(&mut state, "bin-silent:/mnt/nas:100");
        dismiss(&mut state, "bin-silent:/mnt/other:100");
        dismiss(&mut state, "bin-silent:/mnt/nas:200");
        assert_eq!(state.notices_dismissed, ["bin-silent:/mnt/other:100", "bin-silent:/mnt/nas:200"]);
    }
}
