//! Settings: every option the apps let the user change, described once. Each has its place in
//! config.toml, the area of Settings it sits in, and what it costs (disk, processor, network, data
//! that leaves the machine); its label and one-line explanation are the `setting.<name>` and
//! `setting.<name>.hint` texts. The desktop app's Settings window is built from this, and so is
//! the terminal app's. Here too: reading and writing the values, where `--settings=<name>`
//! opens, the search level, the status lines of search, and what can leave the machine.

use std::path::{Path, PathBuf};

use serde::Serialize;
use serde_json::Value;

use crate::config::{Config, SearchConfig};
use crate::helper::Status;
use crate::t;

/// An area of Settings, by what users come for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Area {
    /// How everything stands, the next steps, and what's new.
    Overview,
    /// Finding files: names, words in files, meaning, Ask.
    Search,
    Previews,
    /// Which viewers are loaded (`modules`).
    Modules,
    /// Chess and the other board games: the board, the engine, analysing a game, the book.
    Games,
    /// The plugins installed, installing one, which plugin shows which type of file: a build
    /// with the `plugins` feature only (#863).
    Plugins,
    Looks,
    Behaviour,
    /// Every action and its keys.
    Keys,
    /// The update check, what can leave the machine, where things are kept.
    Privacy,
}

impl Area {
    /// The areas, in the order of the list: Plugins only in a build with them.
    pub const ALL: &'static [Area] = &[
        Area::Overview,
        Area::Search,
        Area::Previews,
        Area::Modules,
        Area::Games,
        #[cfg(feature = "plugins")]
        Area::Plugins,
        Area::Looks,
        Area::Behaviour,
        Area::Keys,
        Area::Privacy,
    ];

    /// Its name in `--settings=<name>` and in the `settings.area.<name>` text.
    pub fn id(self) -> &'static str {
        match self {
            Area::Overview => "overview",
            Area::Search => "search",
            Area::Previews => "previews",
            Area::Modules => "modules",
            Area::Games => "games",
            Area::Plugins => "plugins",
            Area::Looks => "looks",
            Area::Behaviour => "behaviour",
            Area::Keys => "keys",
            Area::Privacy => "privacy",
        }
    }

    pub fn label(self) -> String {
        crate::i18n::tr(&format!("settings.area.{}", self.id()), &[])
    }
}

/// What an option costs, shown as a badge beside it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Cost {
    /// Room on the disk.
    Disk,
    /// Processor time, mostly in the background.
    Cpu,
    /// It downloads.
    Network,
    /// Something of the user's (text, questions) is sent to a server, which may be elsewhere.
    Leaves,
}

impl Cost {
    pub fn label(self) -> String {
        t!(match self {
            Cost::Disk => "settings.cost.disk",
            Cost::Cpu => "settings.cost.cpu",
            Cost::Network => "settings.cost.network",
            Cost::Leaves => "settings.cost.leaves",
        })
    }
}

/// One option.
#[derive(Debug, Serialize)]
pub struct Opt {
    /// What the apps call it: `search_text`. Its texts are `setting.<name>` and `setting.<name>.hint`.
    pub name: &'static str,
    /// Where it lives in config.toml: `["search", "text"]`.
    pub path: &'static [&'static str],
    pub area: Area,
    /// Its costs when it is set to the dearest; what shows is `badges`.
    #[serde(skip)]
    pub costs: &'static [Cost],
}

/// A cost as it shows: `to` is the host that gets the user's text, for `Leaves`.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Badge {
    pub cost: Cost,
    pub to: Option<String>,
}

impl Badge {
    pub fn label(&self) -> String {
        match &self.to {
            Some(h) => format!("{} ({h})", self.cost.label()),
            None => self.cost.label(),
        }
    }
}

/// The host that `name` (`meaning_url`, `ask_model`, `ask_code_model`) sends the user's text to,
/// when that server is not this machine (empty when it has no name yet), or the cloud an Ollama
/// here sends that model on to (`ollama.com`). The built-in models and a local model send nothing.
pub fn leaves_to(s: &SearchConfig, name: &str) -> Option<String> {
    let uses_server = match name {
        "meaning_url" => s.meaning_engine != "builtin",
        "ask_model" => !s.ask_model.is_empty() && crate::chat::of(&s.ask_model).is_none(),
        "ask_code_model" => !s.ask_code_model.is_empty() && crate::chat::of(&s.ask_code_model).is_none(),
        _ => return None,
    };
    if !uses_server {
        return None;
    }
    let url = if name == "meaning_url" { server_url(s) } else { ask_server_url(s) };
    if !is_local(&url) {
        return Some(host(&url).to_string());
    }
    let model = match name {
        // What the vectors are asked of: Ollama's `bge-m3` when none is named.
        "meaning_url" if s.meaning_model.is_empty() && s.meaning_engine != "openai" => "bge-m3",
        "meaning_url" => &s.meaning_model,
        "ask_model" => &s.ask_model,
        _ => &s.ask_code_model,
    };
    // An unlisted chat model may be one made from a cloud model since the list came; an unlisted
    // vector model cannot run (Ollama answers *model not found*), and is often just not pulled yet.
    ollama_remote(&url, model, name != "meaning_url")
}

/// `leaves_to` in a sentence, for a question asked before it is so: what of the user's is sent
/// where. None when nothing leaves this machine, or the server has no name yet.
pub fn leaves_said(s: &SearchConfig, name: &str) -> Option<String> {
    let host = leaves_to(s, name).filter(|h| !h.is_empty())?;
    let maybe = host == t!("settings.ollama_maybe");
    Some(match (name == "meaning_url", maybe) {
        (true, true) => t!("settings.meaning_remote_maybe"),
        (true, false) => t!("settings.meaning_remote", "host" => host),
        (false, true) => t!("settings.ask_remote_maybe"),
        (false, false) => t!("settings.ask_remote", "host" => host),
    })
}

/// `costs` as they show for the option `name` with these settings: `Leaves` only when `name`
/// sends to a server that is not this machine.
pub fn badges(costs: &[Cost], name: &str, s: &SearchConfig) -> Vec<Badge> {
    costs
        .iter()
        .filter_map(|c| match c {
            Cost::Leaves => leaves_to(s, name).map(|h| Badge { cost: *c, to: Some(h).filter(|h| !h.is_empty()) }),
            _ => Some(Badge { cost: *c, to: None }),
        })
        .collect()
}

impl Opt {
    pub fn badges(&self, s: &SearchConfig) -> Vec<Badge> {
        badges(self.costs, self.name, s)
    }

    pub fn label(&self) -> String {
        crate::i18n::tr(&format!("setting.{}", self.name), &[])
    }

    pub fn hint(&self) -> String {
        crate::i18n::tr(&format!("setting.{}.hint", self.name), &[])
    }

    /// The options the helper reads when it starts: a change restarts it, and reading goes on
    /// where it was. The language, as it says what went wrong; not Ask's, read by the app itself.
    pub fn restarts_helper(&self) -> bool {
        self.name == "language" || self.path[0] == "search" && !self.name.starts_with("ask_")
    }

    /// Optional in config.toml: empty means the key is taken out (the default applies).
    fn optional(&self) -> bool {
        matches!(self.name, "editor" | "viewer" | "terminal" | "git_tool" | "chess_book" | "chess_engine")
    }
}

const fn opt(
    name: &'static str,
    path: &'static [&'static str],
    area: Area,
    costs: &'static [Cost],
) -> Opt {
    Opt {
        name,
        path,
        area,
        costs,
    }
}

use Area::*;
use Cost::*;

/// Every option, by area.
pub const OPTIONS: &[Opt] = &[
    opt("search_text", &["search", "text"], Search, &[Disk, Cpu]),
    opt(
        "search_meaning",
        &["search", "meaning"],
        Search,
        &[Disk, Cpu, Network],
    ),
    opt("search_archives", &["search", "archives"], Search, &[Cpu]),
    opt(
        "search_archives_everywhere",
        &["search", "archives_everywhere"],
        Search,
        &[Disk, Cpu],
    ),
    opt("search_history", &["search", "history"], Search, &[Disk]),
    opt("search_commit_changes", &["search", "commit_changes"], Search, &[Disk, Cpu]),
    opt("search_commit_changes_in", &["search", "commit_changes_in"], Search, &[Disk, Cpu]),
    opt("search_cloud", &["search", "cloud"], Search, &[Network]),
    opt("cloud_read", &["search", "cloud_read"], Search, &[Network]),
    opt("search_tika", &["search", "tika"], Search, &[Disk, Cpu, Network]),
    opt("search_whisper", &["search", "whisper"], Search, &[Disk, Cpu, Network]),
    opt("whisper_model", &["search", "whisper_model"], Search, &[Disk]),
    opt("text_max_size", &["search", "text_max_size"], Search, &[]),
    opt("max_results", &["search", "max_results"], Search, &[]),
    opt("text_roots", &["search", "text_roots"], Search, &[]),
    opt("names_only", &["search", "names_only"], Search, &[]),
    opt("text_exclude", &["search", "text_exclude"], Search, &[]),
    opt("name_roots", &["search", "name_roots"], Search, &[]),
    opt("name_exclude", &["search", "name_exclude"], Search, &[]),
    opt("watch", &["search", "watch"], Search, &[Cpu]),
    opt("search_background", &["search", "background"], Search, &[Cpu, Disk]),
    opt("meaning_engine", &["search", "meaning_engine"], Search, &[]),
    opt("meaning_url", &["search", "meaning_url"], Search, &[Leaves]),
    opt("meaning_model", &["search", "meaning_model"], Search, &[]),
    opt("meaning_builtin", &["search", "meaning_builtin"], Search, &[Disk, Network]),
    opt(
        "meaning_key_env",
        &["search", "meaning_key_env"],
        Search,
        &[],
    ),
    opt("meaning_device", &["search", "meaning_device"], Search, &[]),
    opt("long_files", &["search", "long_files"], Search, &[Disk, Cpu]),
    opt("long_files_everything", &["search", "long_files_everything"], Search, &[Disk, Cpu]),
    opt("long_files_sample", &["search", "long_files_sample"], Search, &[]),
    opt("ask_model", &["search", "ask_model"], Search, &[Leaves]),
    opt(
        "ask_code_model",
        &["search", "ask_code_model"],
        Search,
        &[Leaves],
    ),
    opt("ask_url", &["search", "ask_url"], Search, &[]),
    opt("ask_engine", &["search", "ask_engine"], Search, &[]),
    opt("ask_key_env", &["search", "ask_key_env"], Search, &[]),
    opt("ask_think", &["search", "ask_think"], Search, &[]),
    opt("ask_context", &["search", "ask_context"], Search, &[]),
    opt("preview_prefer", &["preview", "prefer"], Previews, &[]),
    opt(
        "preview_container",
        &["preview", "container"],
        Previews,
        &[],
    ),
    opt(
        "latex_image",
        &["preview", "images", "latex"],
        Previews,
        &[Disk, Network],
    ),
    opt("latex_auto", &["preview", "latex_auto"], Previews, &[Cpu]),
    opt("drawio", &["preview", "drawio"], Previews, &[Disk, Network, Cpu]),
    opt(
        "image_updates",
        &["preview", "image_updates"],
        Previews,
        &[Network, Disk],
    ),
    opt("image_prune", &["preview", "image_prune"], Previews, &[]),
    opt("virus_scan", &["preview", "virus_scan"], Previews, &[Disk, Network]),
    opt("preview_timeout", &["preview", "timeout"], Previews, &[]),
    opt("modules_off", &["modules", "off"], Modules, &[]),
    opt("chess_notation", &["chess", "notation"], Games, &[]),
    opt("chess_board", &["chess", "board"], Games, &[]),
    opt("chess_book", &["chess", "book"], Games, &[]),
    opt("chess_pieces", &["chess", "pieces"], Games, &[]),
    opt("chess_analysis", &["chess", "analysis"], Games, &[Cpu]),
    opt("chess_engine", &["chess", "engine"], Games, &[]),
    opt("chess_engine_limit", &["chess", "engine_limit"], Games, &[]),
    opt("chess_engine_time", &["chess", "engine_time"], Games, &[]),
    opt("chess_engine_depth", &["chess", "engine_depth"], Games, &[]),
    opt("chess_engine_nodes", &["chess", "engine_nodes"], Games, &[]),
    opt("chess_engine_lines", &["chess", "engine_lines"], Games, &[]),
    opt("chess_review_limit", &["chess", "review_limit"], Games, &[]),
    opt("chess_review_time", &["chess", "review_time"], Games, &[]),
    opt("chess_review_depth", &["chess", "review_depth"], Games, &[]),
    opt("chess_review_nodes", &["chess", "review_nodes"], Games, &[]),
    opt("chess_position_index", &["chess", "position_index"], Games, &[Cpu, Disk]),
    opt("chess_position_depth", &["chess", "position_depth"], Games, &[]),
    opt("language", &["language"], Looks, &[]),
    opt("theme", &["gui", "theme"], Looks, &[]),
    opt("tui_theme", &["theme"], Looks, &[]),
    opt("glyphs", &["glyphs"], Looks, &[]),
    opt("font", &["gui", "font"], Looks, &[]),
    opt("mono_font", &["gui", "mono_font"], Looks, &[]),
    opt("icon_font", &["gui", "icon_font"], Looks, &[]),
    opt("font_size", &["gui", "font_size"], Looks, &[]),
    opt("line_height", &["gui", "line_height"], Looks, &[]),
    opt("age_colours", &["gui", "age_colours"], Looks, &[]),
    opt("show_hidden", &["show_hidden"], Behaviour, &[]),
    opt("confirm_delete", &["confirm_delete"], Behaviour, &[]),
    opt("right_click", &["right_click"], Behaviour, &[]),
    opt("typing", &["typing"], Behaviour, &[]),
    opt("hints", &["hints"], Behaviour, &[]),
    opt("tips", &["tips"], Behaviour, &[]),
    opt("folder_sizes", &["folder_sizes"], Behaviour, &[Cpu]),
    opt("disk_images", &["archive", "disk_images"], Behaviour, &[]),
    opt("repos_order", &["gui", "repos_order"], Behaviour, &[]),
    opt(
        "git_last_commit",
        &["git", "last_commit"],
        Behaviour,
        &[Cpu],
    ),
    opt("git_tool", &["git", "tool"], Behaviour, &[]),
    opt("git_prefer_git", &["git", "prefer_git"], Behaviour, &[]),
    opt("editor", &["editor"], Behaviour, &[]),
    opt("viewer", &["viewer"], Behaviour, &[]),
    opt("terminal", &["terminal"], Behaviour, &[]),
    opt("check_updates", &["check_updates"], Privacy, &[Network]),
    opt("model_mirror", &["search", "model_mirror"], Privacy, &[Network]),
];

/// The option called `name`.
pub fn find(name: &str) -> Option<&'static Opt> {
    OPTIONS.iter().find(|o| o.name == name)
}

/// A group of an area's options under a heading, the same in both apps: its name (where
/// `Row::Head` and the desktop app's block are found), its heading's text key (none: the
/// area's first options, without a heading), its options in the order shown.
#[derive(Debug, Serialize)]
pub struct Group {
    pub area: Area,
    pub id: &'static str,
    pub head: Option<&'static str>,
    pub options: &'static [&'static str],
}

impl Group {
    pub fn label(&self) -> String {
        self.head.map(|h| crate::i18n::tr(h, &[])).unwrap_or_default()
    }
}

const fn group(area: Area, id: &'static str, head: Option<&'static str>, options: &'static [&'static str]) -> Group {
    Group { area, id, head, options }
}

/// Every option in exactly one group, by area (a test checks it). Go, draughts, shogi and
/// xiangqi have no settings of their own: *Board* is theirs too.
pub const GROUPS: &[Group] = &[
    group(Search, "reads", Some("settings.group.reads"), &["search_text", "search_archives", "search_archives_everywhere", "search_history", "search_commit_changes", "search_commit_changes_in", "search_cloud", "cloud_read", "search_tika", "search_whisper", "whisper_model", "text_max_size", "max_results"]),
    group(Search, "folders", Some("settings.group.folders"), &["text_roots", "names_only", "text_exclude", "name_roots", "name_exclude", "watch"]),
    group(Search, "meaning", Some("settings.group.meaning"), &["search_meaning", "meaning_engine", "meaning_builtin", "meaning_url", "meaning_model", "meaning_key_env", "meaning_device", "long_files", "long_files_everything", "long_files_sample"]),
    group(Search, "ask", Some("settings.group.ask"), &["ask_model", "ask_url", "ask_engine", "ask_key_env", "ask_code_model", "ask_think", "ask_context"]),
    group(Search, "background", Some("settings.group.background"), &["search_background"]),
    group(Previews, "previews_general", Some("settings.group.general"), &["preview_prefer", "preview_timeout"]),
    group(Previews, "documents", Some("settings.group.documents"), &["latex_auto", "drawio"]),
    group(Previews, "images", Some("settings.group.images"), &["preview_container", "latex_image", "image_updates", "image_prune"]),
    group(Previews, "safety", Some("settings.group.safety"), &["virus_scan"]),
    group(Modules, "module_switches", None, &["modules_off"]),
    group(Games, "board", Some("settings.group.board"), &["chess_board", "chess_pieces", "chess_notation"]),
    group(Games, "chess_engines", Some("chess.engines_title"), &["chess_analysis", "chess_engine", "chess_engine_limit", "chess_engine_time", "chess_engine_depth", "chess_engine_nodes", "chess_engine_lines"]),
    group(Games, "review", Some("settings.group.review"), &["chess_review_limit", "chess_review_time", "chess_review_depth", "chess_review_nodes"]),
    group(Games, "book", Some("settings.group.book"), &["chess_book"]),
    group(Games, "chess_positions", Some("settings.group.positions"), &["chess_position_index", "chess_position_depth"]),
    group(Looks, "looks_both", None, &["language", "glyphs"]),
    group(Looks, "looks_tui", Some("settings.theme_tui"), &["tui_theme"]),
    group(Looks, "looks_gui", Some("settings.theme_gui"), &["theme", "font", "mono_font", "icon_font", "font_size", "line_height", "age_colours"]),
    group(Behaviour, "panels", Some("settings.group.panels"), &["show_hidden", "confirm_delete", "right_click", "typing", "hints", "tips", "folder_sizes", "disk_images", "repos_order"]),
    group(Behaviour, "git", Some("settings.group.git"), &["git_last_commit", "git_tool", "git_prefer_git"]),
    group(Behaviour, "programs", Some("settings.group.programs"), &["editor", "viewer", "terminal"]),
    group(Privacy, "updates", None, &["check_updates", "model_mirror"]),
];

/// The groups of `area`, in order.
pub fn groups(area: Area) -> impl Iterator<Item = &'static Group> {
    GROUPS.iter().filter(move |g| g.area == area)
}

impl Opt {
    /// The group it is shown in.
    pub fn group(&self) -> Option<&'static Group> {
        GROUPS.iter().find(|g| g.options.contains(&self.name))
    }

    /// Its place in config.toml as written there: `[search] text`, or `language` at the top.
    pub fn key(&self) -> String {
        match self.path.split_last() {
            Some((last, [])) => last.to_string(),
            Some((last, table)) => format!("[{}] {last}", table.join(".")),
            None => String::new(),
        }
    }
}

/// *Find a setting*: the options whose label, explanation, group heading (in the current
/// language) or config.toml key hold every word of `query`, case and accents aside (`Größe` finds
/// `grosse`, `[chess] engine`, `chess.engine` and `chess_engine` all find the engine), in
/// the order Settings shows them.
pub fn search(query: &str) -> Vec<&'static Opt> {
    let words: Vec<String> = crate::features::fold(query).split_whitespace().map(String::from).collect();
    if words.is_empty() {
        return vec![];
    }
    GROUPS
        .iter()
        .flat_map(|g| g.options.iter().filter_map(|n| find(n)))
        .filter(|o| {
            let group = o.group().map(|g| g.label()).unwrap_or_default();
            let hay = crate::features::fold(&[o.label(), o.hint(), o.name.to_string(), o.path.join("."), o.key(), group].join("\n"));
            words.iter().all(|w| hay.contains(w.as_str()))
        })
        .collect()
}

/// The value of every option, by name, as config.toml holds it now (an unset optional one as
/// an empty text).
pub fn values(cfg: &Config, gui: bool) -> serde_json::Map<String, Value> {
    let all = serde_json::to_value(cfg).unwrap_or_default();
    let mut map: serde_json::Map<String, Value> = OPTIONS
        .iter()
        .map(|o| {
            let v = o
                .path
                .iter()
                .try_fold(&all, |v, k| v.get(k))
                .cloned()
                .unwrap_or(Value::Null);
            (
                o.name.to_string(),
                if v.is_null() {
                    Value::String(String::new())
                } else {
                    v
                },
            )
        })
        .collect();
    // The two that differ by app, as the app that asks has them.
    map.insert("right_click".into(), if cfg.right_click_menu(gui) { "menu" } else { "mark" }.into());
    map.insert("typing".into(), if cfg.type_to_jump(gui) { "find" } else { "command" }.into());
    map
}

/// `text` (a config.toml) with the options in `changes` set, its comments and layout kept.
pub fn apply(text: &str, changes: &serde_json::Map<String, Value>) -> Result<String, String> {
    let mut text = text.to_string();
    for (name, v) in changes {
        let o = find(name).ok_or_else(|| t!("err.unknown_setting", "name" => name))?;
        if o.optional() && v.as_str() == Some("") {
            text = Config::unset(&text, o.path)?;
            continue;
        }
        if let (true, Some(address)) = (name == "model_mirror", v.as_str()) {
            crate::meaning::check_hub(address)?;
        }
        let value: toml_edit::Value = match v {
            Value::Bool(b) => (*b).into(),
            Value::Number(n) => match n.as_i64() {
                Some(i) => i.into(),
                None => n
                    .as_f64()
                    .ok_or_else(|| t!("err.unsupported_value", "name" => name))?
                    .into(),
            },
            Value::String(s) => s.as_str().into(),
            Value::Array(a) => {
                let texts: Option<Vec<&str>> = a.iter().map(|v| v.as_str()).collect();
                texts
                    .ok_or_else(|| t!("err.unsupported_value", "name" => name))?
                    .into_iter()
                    .collect::<toml_edit::Array>()
                    .into()
            }
            _ => return Err(t!("err.unsupported_value", "name" => name)),
        };
        text = Config::edit(&text, o.path, value)?;
    }
    Ok(text)
}

/// Write `changes` into the user's config.toml (comments and layout kept) and use the new
/// language at once. Only what parses is written, and through a file beside it, so a broken or
/// half-written config never replaces a working one. The caller restarts the helper when an
/// option says so (`Opt::restarts_helper`).
pub fn save(changes: &serde_json::Map<String, Value>) -> Result<Config, String> {
    save_to(
        &Config::path().ok_or_else(|| t!("err.no_config_folder"))?,
        changes,
    )
}

/// `save`, to the config.toml at `path`.
pub fn save_to(
    path: &std::path::Path,
    changes: &serde_json::Map<String, Value>,
) -> Result<Config, String> {
    let cfg = crate::config::update_config(path, |text| {
        let new_text = apply(text, changes)?;
        let cfg = Config::parse_saved(text, &new_text)?;
        Ok((Some(new_text), cfg))
    })?;
    // Only a save of the language changes it: the language is the whole process's, and a save
    // of another option must not swap it (a test saving one, on a Mac set to US English).
    if changes.contains_key("language") {
        crate::i18n::set_language(crate::i18n::resolve(&cfg.language));
    }
    crate::disk_image::set_open(cfg.archive.disk_images);
    crate::storage::configure(&cfg.storage);
    crate::modules::set_off(&cfg.modules.off);
    #[cfg(feature = "plugins")]
    crate::plugins::registry::set(&cfg.plugins);
    Ok(cfg)
}

/// Where Settings opens for `--settings=<name>` and a notice's *Show me*: the area, and the
/// option to show in it. An area's name or an option's; anything else, the Overview.
pub fn open_at(section: &str) -> (Area, Option<&'static str>) {
    if let Some(&a) = Area::ALL.iter().find(|a| a.id() == section) {
        return (a, None);
    }
    if let Some((g, area)) = PLACES.iter().find(|g| g.0 == section) {
        return (*area, Some(g));
    }
    match find(section) {
        Some(o) => (o.area, Some(o.name)),
        None => (Overview, None),
    }
}

/// Groups that Settings opens at by name, in both apps, with their area (1.x's names of
/// sections, `meaning` and `ask`, open Overview).
const PLACES: [(&str, Area); 5] = [("models", Search), ("disk", Privacy), ("disk_yours", Privacy), ("preview_tools", Previews), ("chess_engines", Games)];

/// Every name `open_at` knows, with where it opens: for the desktop app, which opens Settings
/// at sections given by notices too.
pub fn sections() -> Vec<(&'static str, Area, Option<&'static str>)> {
    let names = Area::ALL
        .iter()
        .map(|a| a.id())
        .chain(PLACES.map(|g| g.0))
        .chain(OPTIONS.iter().map(|o| o.name));
    names.map(|n| (n, open_at(n).0, open_at(n).1)).collect()
}

// ---------------------------------------------------------------- the search level

/// How far Find looks: a preset of the three switches that matter most.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Level {
    /// File names, on the whole machine. Nothing is opened.
    Names,
    /// Also the words inside the files read.
    Text,
    /// Also files about the words, in any language.
    Meaning,
    /// Also questions answered by a chat model.
    Ask,
}

impl Level {
    pub const ALL: [Level; 4] = [Level::Names, Level::Text, Level::Meaning, Level::Ask];

    pub fn id(self) -> &'static str {
        match self {
            Level::Names => "names",
            Level::Text => "text",
            Level::Meaning => "meaning",
            Level::Ask => "ask",
        }
    }

    /// What it costs with these settings, beyond the level below it.
    pub fn badges(self, s: &SearchConfig) -> Vec<Badge> {
        // Meaning sends the text of files to its model server, as *Server* (`meaning_url`) says.
        if self != Level::Ask {
            return badges(self.costs(), "meaning_url", s);
        }
        // Before Ask is chosen no model is set: count the server it would use.
        let mut c = s.clone();
        // A server on this machine has no model to send on yet.
        if c.ask_model.is_empty() && !is_local(&ask_server_url(&c)) {
            c.ask_model = "server".into();
        }
        let mut b = badges(self.costs(), "ask_model", &c);
        // Code questions go to ask_code_model, which may be a server when ask_model is built in.
        if self.costs().contains(&Cost::Leaves) && b.is_empty() {
            b = badges(self.costs(), "ask_code_model", &c);
        }
        b
    }

    /// What it costs at most, beyond the level below it.
    fn costs(self) -> &'static [Cost] {
        match self {
            Level::Names => &[],
            Level::Text => &[Disk, Cpu],
            Level::Meaning => &[Disk, Cpu, Network, Leaves],
            Level::Ask => &[Leaves],
        }
    }
}

/// The level the settings make, or none for a mix no level makes (meaning on, text off).
pub fn level(s: &SearchConfig) -> Option<Level> {
    match (s.text, s.meaning, s.ask_model.is_empty()) {
        (false, false, _) => Some(Level::Names),
        (true, false, _) => Some(Level::Text),
        (true, true, true) => Some(Level::Meaning),
        (true, true, false) => Some(Level::Ask),
        (false, true, _) => None,
    }
}

/// What choosing `level` changes, as options to save; `None` when it needs something chosen or
/// installed first (a model for meaning, a chat model for Ask): then the search setup guide
/// opens instead. `builtin_ready`: the built-in model is downloaded. Going down a level keeps
/// what was set up (the model stays; deleting it is a button of its own), except that leaving
/// Ask forgets its chat model, as that is what turns Ask on.
pub fn level_changes(
    level: Level,
    s: &SearchConfig,
    builtin_ready: bool,
) -> Option<serde_json::Map<String, Value>> {
    let meaning_ready = s.meaning_engine != "builtin" || builtin_ready;
    let mut m = serde_json::Map::new();
    let mut set = |k: &str, v: Value| {
        m.insert(k.to_string(), v);
    };
    match level {
        Level::Names => {
            set("search_text", false.into());
            set("search_meaning", false.into());
        }
        Level::Text => {
            set("search_text", true.into());
            set("search_meaning", false.into());
        }
        Level::Meaning | Level::Ask if !meaning_ready => return None,
        Level::Ask if s.ask_model.is_empty() => return None,
        Level::Meaning | Level::Ask => {
            set("search_text", true.into());
            set("search_meaning", true.into());
            if level == Level::Meaning && !s.ask_model.is_empty() {
                set("ask_model", "".into());
            }
        }
    }
    Some(m)
}

// ---------------------------------------------------------------- how search stands

/// A part of search, in the status lines.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Part {
    Names,
    Text,
    Meaning,
    Ask,
    /// Apache Tika, for other formats: only while it is turned on.
    Tika,
    /// calibre, for e-books: only while e-books are searched.
    Ebooks,
    /// Transcripts with Whisper: only while it is turned on.
    Whisper,
}

/// The one step a status line offers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Step {
    /// Turn on the level that has this part.
    TurnOn,
    /// Start background reading.
    Start,
    /// Read what waits, at full speed.
    ReadNow,
    /// Read every file's meaning again with the model in use.
    ReadAgain,
    /// Pause all reading by hand, for a time that is asked for, or go on.
    PauseReading,
    ResumeReading,
    /// Open the search setup guide.
    SetUp,
    /// Ask the chat model a test question.
    TryIt,
    /// Time the model on a few passages.
    Bench,
    /// Transcribing: pause, go on, or let every file waiting go.
    Pause,
    Resume,
    StopTranscribing,
    /// A download that failed: try it now, or show the runtime's own error.
    RetryNow,
    Details,
}

impl Step {
    pub fn label(self) -> String {
        t!(match self {
            Step::TurnOn => "settings.step.turn_on",
            Step::Start => "settings.step.start",
            Step::ReadNow => "settings.step.read_now",
            Step::ReadAgain => "settings.step.read_again",
            Step::PauseReading => "settings.step.pause_reading",
            Step::ResumeReading => "settings.step.resume_reading",
            Step::SetUp => "settings.step.set_up",
            Step::TryIt => "settings.step.try_it",
            Step::Bench => "settings.step.bench",
            Step::Pause => "settings.step.pause",
            Step::Resume => "settings.step.resume",
            Step::StopTranscribing => "settings.step.stop_transcribing",
            Step::RetryNow => "settings.step.retry_now",
            Step::Details => "settings.step.details",
        })
    }
}

/// One line of the status block: what a part is doing, a second line when something needs
/// saying, and its next step.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Line {
    pub part: Part,
    pub label: String,
    pub text: String,
    pub note: Option<String>,
    /// The note is a problem, not news.
    pub bad: bool,
    pub step: Option<Step>,
    /// A second step beside it: "Let the rest go" while transcribing or paused.
    pub also: Option<Step>,
    /// The model chosen is a poor choice here: what to say, and the better one; and the tips
    /// about it, the silenced ones too (*Show again*).
    pub poor: Vec<crate::setup::Poor>,
    /// Work under way: files done of all, for a progress bar.
    pub bar: Option<(usize, usize)>,
    /// The runtime's own error, which *Details* shows.
    pub details: Option<String>,
}

/// A progress bar of `width` cells for the terminal: `done` of `total`, filled from the left.
pub fn bar(done: usize, total: usize, width: usize) -> String {
    let full = if total == 0 {
        width
    } else {
        (done.min(total) * width) / total
    };
    format!("{}{}", "█".repeat(full), "░".repeat(width - full))
}

/// Whole percent of `done` of `total`, never 100 while something is left.
pub fn percent(done: usize, total: usize) -> usize {
    if total == 0 {
        100
    } else {
        ((done.min(total) * 100) / total).min(if done < total { 99 } else { 100 })
    }
}

/// A count with its thousands set apart by a narrow space, which reads right in every language:
/// 912 330.
pub fn count(n: usize) -> String {
    let d = n.to_string();
    let mut out = String::new();
    for (i, c) in d.chars().enumerate() {
        if i > 0 && (d.len() - i).is_multiple_of(3) {
            out.push('\u{202f}');
        }
        out.push(c);
    }
    crate::i18n::digits(out)
}

/// Bytes as the desktop app writes them: exact below 10 KB, then one decimal.
pub fn human(n: u64) -> String {
    crate::i18n::digits(human_latin(n))
}

fn human_latin(n: u64) -> String {
    if n < 10_240 {
        return format!("{n} {}", t!("unit.B"));
    }
    let mut v = n as f64;
    for u in ["KB", "MB", "GB", "TB", "PB", "EB"] {
        v /= 1024.0;
        if v < 1024.0 || u == "EB" {
            return if v < 100.0 {
                format!("{v:.1} {}", crate::i18n::tr(&format!("unit.{u}"), &[]))
            } else {
                format!("{v:.0} {}", crate::i18n::tr(&format!("unit.{u}"), &[]))
            };
        }
    }
    unreachable!("the last unit takes any size")
}

/// `url` as the HTTP client reads it (a bare `localhost:11434` as `http://` is): None when it
/// cannot, and then no request goes anywhere.
pub(crate) fn uri(url: &str) -> Option<ureq::http::Uri> {
    if url.contains("://") { url.parse().ok() } else { format!("http://{url}").parse().ok() }
}

/// The server's address without its scheme and path: `localhost:11434`. Read as the HTTP client
/// reads it, so `http://evil.com\@127.0.0.1` is not taken for this machine; a URL it cannot
/// read gives the text after the scheme, up to the path.
pub fn host(url: &str) -> &str {
    if let Some(a) = uri(url).as_ref().and_then(|u| u.authority()).map(|a| a.as_str().rsplit_once('@').map_or(a.as_str(), |(_, h)| h).to_string())
        && let Some(i) = url.find(&a)
    {
        return &url[i..i + a.len()];
    }
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let rest = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    rest.rsplit_once('@').map_or(rest, |(_, h)| h)
}

/// Whether the server at `url` is this machine: `localhost` or a loopback address, as the HTTP
/// client reads the URL. A name that only starts like one (`127.0.0.1.nip.io`) is not.
pub fn is_local(url: &str) -> bool {
    let Some(u) = uri(url) else { return false };
    let name = u.host().unwrap_or("").trim_start_matches('[').trim_end_matches(']');
    name.eq_ignore_ascii_case("localhost") || name.parse::<std::net::IpAddr>().is_ok_and(|a| a.to_canonical().is_loopback())
}

/// Where the model `model` of the server at `url` (on this machine) really runs, when that is
/// elsewhere: a cloud model of an Ollama (`gemma4:cloud`, `gpt-oss:120b-cloud`) or one made from
/// one, which Ollama sends every prompt on to (`ollama.com`, or the `remote_host` its list
/// names). The server's list of models is read when it is an Ollama, on any port; while that
/// list is unknown (no answer, or too slow), or does not name the model yet, the model may
/// leave: `perhaps ollama.com` (for a model it does not list yet, only when `unlisted`).
pub fn ollama_remote(url: &str, model: &str, unlisted: bool) -> Option<String> {
    let name = ollama_name(model)?;
    let cloud = ollama_cloud(&name).then(|| "ollama.com".to_string());
    let maybe = || cloud.clone().or_else(|| Some(crate::t!("settings.ollama_maybe")));
    match ollama_listed(url) {
        Tags::NotOllama => cloud,
        Tags::Unknown => maybe(),
        Tags::Models(v) => match v.into_iter().find(|(n, _)| ollama_name(n).as_deref() == Some(name.as_str())) {
            Some((_, h)) => h.map(|h| host(&h).to_string()),
            None if unlisted => maybe(),
            None => cloud,
        },
    }
}

/// Whether the name says a cloud model: the tag `cloud` or one ending in `-cloud`.
pub fn ollama_cloud(model: &str) -> bool {
    ollama_name(model).is_some_and(|n| n.rsplit_once(':').is_some_and(|(_, t)| t == "cloud" || t.ends_with("-cloud")))
}

/// A model's name as Ollama resolves it: `Mine` and `library/mine` are `mine:latest`.
fn ollama_name(model: &str) -> Option<String> {
    let m = model.trim().to_lowercase();
    let m = m.strip_prefix("registry.ollama.ai/").unwrap_or(&m);
    let m = m.strip_prefix("library/").unwrap_or(m);
    let last = m.rsplit('/').next().unwrap_or(m);
    (!m.is_empty()).then(|| if last.contains(':') { m.to_string() } else { format!("{m}:latest") })
}

/// What a server on this machine says of its models at `/api/tags`.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Tags {
    /// No answer, or none in time: any model may be sent on.
    Unknown,
    /// It answered, but is no Ollama (no list of models at `/api/tags`): a model's name alone
    /// tells.
    NotOllama,
    /// Every model it has, with the `remote_host` of those that run elsewhere.
    Models(Vec<(String, Option<String>)>),
}

/// The models of the Ollama at `url`, from its `/api/tags`, asked only of a server on this
/// machine (one elsewhere has everything leave anyway). The first time it waits for the answer
/// (half a second at most); after that it gives what it has and asks again in the background
/// every 30 seconds, so a server that hangs never holds up the terminal app's drawing. A list
/// older than five minutes is asked for again, and waited for, as the first time. No answer is
/// kept as `Unknown`, never as an empty list.
fn ollama_listed(url: &str) -> Tags {
    let base = url.trim_end_matches('/').trim_end_matches("/v1").trim_end_matches("/api").trim_end_matches('/').to_string();
    let wait = std::time::Duration::from_millis(500);
    let known = {
        let mut listed = OLLAMA_LISTED.lock().unwrap_or_else(|e| e.into_inner());
        match listed.get_mut(&base) {
            Some((at, _)) if at.elapsed() >= std::time::Duration::from_secs(300) => None,
            Some((at, v)) => {
                let stale = at.elapsed() >= std::time::Duration::from_secs(30);
                if stale {
                    *at = std::time::Instant::now();
                }
                Some((v.clone(), stale))
            }
            None => None,
        }
    };
    if !is_local(&base) {
        return Tags::NotOllama;
    }
    // Tests never ask a real Ollama: they say what it lists with `note_ollama_tags`; a server
    // they say nothing of is no Ollama.
    if cfg!(any(test, feature = "test-home")) {
        return known.map_or(Tags::NotOllama, |(v, _)| v);
    }
    match known {
        Some((v, stale)) => {
            if stale {
                std::thread::spawn(move || note_ollama_tags(&base, ask_ollama_tags(&base, wait)));
            }
            v
        }
        None => {
            let v = ask_ollama_tags(&base, wait);
            note_ollama_tags(&base, v.clone());
            v
        }
    }
}

/// What the server at `base` lists of its models: `Unknown` when it does not answer in `wait`.
pub(crate) fn ask_ollama_tags(base: &str, wait: std::time::Duration) -> Tags {
    // Straight to the server here: no proxy, no redirect elsewhere.
    let agent = crate::meaning::agent(|b| b.timeout_global(Some(wait)).http_status_as_error(false).max_redirects(0).proxy(None));
    let Ok(mut res) = agent.get(&format!("{base}/api/tags")).call() else { return Tags::Unknown };
    match res.status().as_u16() {
        // No such page: no Ollama. Any other error (a proxy's 401, a 429) proves nothing.
        404 | 405 | 501 => return Tags::NotOllama,
        200..300 => {}
        _ => return Tags::Unknown,
    }
    let Ok(body) = res.body_mut().read_to_string() else { return Tags::Unknown };
    // An Ollama always answers `{"models": [...]}`; another server may answer anything.
    match serde_json::from_str::<serde_json::Value>(&body) {
        Ok(tags) if tags["models"].is_array() || tags["models"].is_null() && tags.get("models").is_some() => Tags::Models(ollama_models(&tags)),
        _ => Tags::NotOllama,
    }
}

/// Every model of an Ollama `/api/tags` reply, with the `remote_host` of one that runs elsewhere.
fn ollama_models(tags: &serde_json::Value) -> Vec<(String, Option<String>)> {
    let set = |v: &serde_json::Value| v.as_str().is_some_and(|h| !h.is_empty());
    tags["models"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|m| {
            let away = set(&m["remote_host"]) || set(&m["remote_model"]);
            let to = m["remote_host"].as_str().filter(|h| !h.is_empty()).unwrap_or("https://ollama.com");
            Some((m["name"].as_str()?.to_string(), away.then(|| to.to_string())))
        })
        .collect()
}

/// The models of an Ollama `/api/tags` reply that run elsewhere: (name, `remote_host`).
pub(crate) fn ollama_remotes(tags: &serde_json::Value) -> Vec<(String, String)> {
    ollama_models(tags).into_iter().filter_map(|(n, h)| Some((n, h?))).collect()
}

/// Keeps what the server at `base` said of its models.
pub(crate) fn note_ollama_tags(base: &str, tags: Tags) {
    OLLAMA_LISTED.lock().unwrap_or_else(|e| e.into_inner()).insert(base.trim_end_matches('/').to_string(), (std::time::Instant::now(), tags));
}

type Listed = std::collections::HashMap<String, (std::time::Instant, Tags)>;
static OLLAMA_LISTED: std::sync::LazyLock<std::sync::Mutex<Listed>> = std::sync::LazyLock::new(Default::default);

/// The server that makes the vectors (or Ask's, with the built-in model: Ollama here).
pub fn server_url(s: &SearchConfig) -> String {
    if s.meaning_url.is_empty() && s.meaning_engine != "openai" {
        crate::meaning::OLLAMA.to_string()
    } else {
        s.meaning_url.clone()
    }
}

/// The server Ask's chat model runs on: `ask_url` when one is set (a server that only chats),
/// else the one that makes the vectors (Ollama here with the built-in vectors).
pub fn ask_server_url(s: &SearchConfig) -> String {
    if s.ask_url.is_empty() {
        server_url(s)
    } else {
        s.ask_url.clone()
    }
}

/// A server error in words with the step it calls for, not as it came: a server that does not
/// answer is said to be so.
fn cause(why: &str, url: &str) -> String {
    let w = why.to_lowercase();
    if [
        "connection refused",
        "connect",
        "dns",
        "timed out",
        "unreachable",
    ]
    .iter()
    .any(|k| w.contains(k))
    {
        t!("settings.status.down", "host" => host(url))
    } else {
        t!("settings.status.failed", "why" => why)
    }
}

/// The status block of Finding files, from the settings and the helper's status. `helper`:
/// the helper answers (without it there is no reading). `poor`: the models chosen that are
/// poor choices here (`setup::poor`), each said on its line for as long as it stands.
pub fn status(
    s: &SearchConfig,
    st: &Status,
    helper: bool,
    poor: &[crate::setup::Poor],
    images: &std::collections::BTreeMap<String, String>,
) -> Vec<Line> {
    let line = |part, key: &str, text: String| Line {
        part,
        label: t!(key),
        text,
        note: None,
        bad: false,
        step: None,
        also: None,
        poor: vec![],
        bar: None,
        details: None,
    };
    let mut names = line(
        Part::Names,
        "settings.status.names",
        t!("settings.status.names_ready", "n" => count(st.len)),
    );
    if st.state != crate::index::State::Ready {
        names.text = t!("settings.status.names_building", "n" => count(st.len));
    }
    let mut text = line(
        Part::Text,
        "settings.status.text",
        t!("settings.status.off"),
    );
    if !s.text {
        text.note = Some(t!("settings.status.text_off"));
        text.step = Some(Step::TurnOn);
    } else if !helper {
        text.text = t!("settings.status.not_running");
        text.note = Some(t!("settings.status.text_no_helper"));
        text.bad = true;
        text.step = Some(Step::Start);
    } else {
        text.text = t!("settings.status.text_ready", "texts" => count(st.texts), "pending" => count(st.pending), "size" => human(st.bytes));
        if let Some(why) = &st.error {
            text.note = Some(t!("settings.status.text_error", "why" => why));
            text.bad = true;
        } else if let Some(until) = st.by_hand {
            text.note = Some(crate::gentle::pause::text(until));
        } else if st.paused {
            text.note = Some(t!("settings.status.paused"));
        } else if st.idle_wait {
            text.note = Some(t!("settings.status.idle_wait"));
        }
        // Read now also for what waits besides text: vectors, checksums.
        let hand = if st.by_hand.is_some() { Step::ResumeReading } else { Step::PauseReading };
        if st.pending > 0 || st.by_hand.is_none() && st.idle_wait {
            (text.step, text.also) = (Some(Step::ReadNow), Some(hand));
        } else {
            text.step = Some(hand);
        }
        // The changes of commits being read, or what taking them out freed (for ten minutes).
        if text.note.is_none() && st.changes_left > 0 {
            text.note = Some(t!("changes.reading", "n" => count(st.changes_left)));
        } else if let Some((freed, at)) = st.changes_freed.filter(|(_, at)| crate::store::now().saturating_sub(*at) < 600) {
            text.note = text.note.take().or_else(|| Some(t!("changes.freed", "size" => human(freed), "at" => crate::i18n::date_time(at))));
        }
    }
    let url = server_url(s);
    let mut meaning = line(
        Part::Meaning,
        "settings.status.meaning",
        t!("settings.status.off"),
    );
    if !s.meaning {
        meaning.note = Some(t!("settings.status.meaning_off"));
        meaning.step = Some(Step::SetUp);
    } else {
        let builtin = !matches!(s.meaning_engine.as_str(), "ollama" | "openai");
        let by = if builtin {
            t!("settings.status.builtin", "where" => st.meaning_runs.as_ref().map(|r| r.text()).unwrap_or_else(|| t!("meaning.on_cpu")))
        } else {
            let model = if s.meaning_model.is_empty() {
                "bge-m3"
            } else {
                &s.meaning_model
            };
            t!("settings.status.server", "model" => model, "host" => host(&url))
        };
        let total = st.meaning_done + st.meaning_pending;
        meaning.text = t!("settings.status.meaning_ready", "done" => count(st.meaning_done), "total" => count(total), "by" => by);
        if let Some(held) = st.held_text() {
            let why = st.meaning_error.as_ref().filter(|_| st.meaning_held == Some(crate::store::Held::Unsaid));
            meaning.note = Some(why.map_or(held.clone(), |w| format!("{} {held}", cause(w, &url))));
            meaning.bad = true;
            meaning.step = Some(Step::ReadAgain);
        } else if let Some(why) = &st.meaning_error {
            // The built-in model did not load: what was read is of no use now.
            if builtin && st.meaning_runs.is_none() {
                meaning.text = t!("settings.status.not_running");
            }
            meaning.note = Some(cause(why, &url));
            meaning.bad = true;
            meaning.step = Some(Step::SetUp);
        } else if st.meaning_pending > 0 {
            meaning.bar = Some((st.meaning_done, total));
            if st.meaning_ms_per_passage > 0 {
                meaning.note = Some(
                    t!("settings.status.meaning_left", "time" => crate::notices::time_left(st)),
                );
            }
        }
        if st.meaning_error.is_none() && st.meaning_changing > 0 {
            let changing = crate::tn!("settings.status.meaning_changing", st.meaning_changing);
            meaning.note = Some(match meaning.note.take() {
                Some(left) => format!("{left} {changing}"),
                None => changing,
            });
        }
        // The model's speed here, and what the files to go take at it: measured on request.
        if meaning.step.is_none() {
            meaning.step = Some(Step::Bench);
        }
    }
    let mut ask = line(Part::Ask, "settings.status.ask", t!("settings.status.off"));
    match crate::find::ask_ready(s) {
        Err(crate::find::Off::AskNeedsMeaning) => {
            ask.note = Some(t!("settings.status.ask_needs_meaning"));
            ask.step = Some(Step::SetUp);
        }
        Err(_) => {
            ask.note = Some(t!("settings.status.ask_no_model"));
            ask.step = Some(Step::SetUp);
        }
        Ok(()) => {
            ask.text = match crate::chat::of(&s.ask_model) {
                Some(_) => crate::chat::shown(&s.ask_model),
                None => t!("settings.status.server", "model" => s.ask_model, "host" => host(&ask_server_url(s))),
            };
            ask.step = Some(Step::TryIt);
        }
    }
    // A tip is listed whatever the part's state: what was silenced can always be shown again.
    let runs = [s.meaning && st.meaning_error.is_none() && st.meaning_held.is_none(), crate::find::ask_ready(s).is_ok()];
    meaning.poor = poor.iter().filter(|p| !p.ask && (runs[0] || p.id.is_some())).cloned().collect();
    ask.poor = poor.iter().filter(|p| p.ask && (runs[1] || p.id.is_some())).cloned().collect();
    let mut lines = vec![names, text, meaning, ask];
    if s.tika && s.text {
        let image = crate::images::short(&images["tika"]).to_string();
        let tika = line(Part::Tika, "settings.status.tika", t!("settings.status.not_running"));
        lines.push(pull_line(tika, st.tika.as_ref().filter(|_| helper), "Tika", &image, "settings.status.tika_ready"));
    }
    // calibre, while e-books are searched: the helper says when.
    if let Some(state) = st.ebooks.as_ref().filter(|_| helper) {
        let image = crate::images::short(&images["calibre"]).to_string();
        let calibre = line(Part::Ebooks, "settings.status.ebooks", t!("settings.status.not_running"));
        lines.push(pull_line(calibre, Some(state), "calibre", &image, "settings.status.ebooks_ready"));
    }
    if s.whisper && s.text {
        use crate::transcribe::State;
        let mut w = line(Part::Whisper, "settings.status.whisper", t!("settings.status.not_running"));
        if let Some(ts) = st.transcripts.as_ref().filter(|_| helper) {
            w.text = t!("settings.status.whisper_counts", "done" => count(ts.done), "waiting" => count(ts.waiting));
            match &ts.state {
                State::Idle if st.by_hand.is_none() && ts.idle_wait => w.note = Some(t!("settings.status.idle_wait")),
                State::Idle => {}
                State::Working => {
                    if let Some((path, pct)) = &ts.current {
                        let name = path.file_name().unwrap_or_default().to_string_lossy();
                        w.note = Some(t!("settings.status.whisper_working", "name" => name, "percent" => pct));
                    }
                    if let Some(left) = ts.left.filter(|l| *l > 0) {
                        let left = t!("settings.status.whisper_left", "time" => crate::transcribe::span(left));
                        w.note = Some(w.note.take().map_or(left.clone(), |n| format!("{n} {left}")));
                    }
                    w.step = Some(Step::Pause);
                }
                State::Paused => {
                    w.note = Some(t!("settings.status.whisper_paused"));
                    w.step = Some(Step::Resume);
                }
                State::Battery => w.note = Some(t!("settings.status.paused")),
                State::Downloading(done, total) => {
                    w.note = Some(t!("settings.status.whisper_downloading", "host" => if ts.from.is_empty() { crate::meaning::hub_host_of(s) } else { ts.from.clone() }, "done" => human(*done), "total" => human(*total)));
                    w.bar = Some((*done as usize, *total as usize));
                }
                State::Pulling(progress) => {
                    let image = crate::images::short(&images["whisper"]).to_string();
                    w.note = Some(format!("{} {progress}", t!("settings.status.tika_pulling", "image" => image)).trim().to_string());
                }
                State::Off(why) => {
                    w.note = Some(t!("settings.status.failed", "why" => why));
                    w.bad = true;
                }
            }
            // The image could not be pulled: why and when it is tried again, with Retry now.
            if let Some(p) = ts.pull.as_ref().filter(|p| matches!(p, crate::images::pulls::State::Waiting { .. } | crate::images::pulls::State::Unpulled { .. })) {
                let image = crate::images::short(&images["whisper"]).to_string();
                let l = pull_line(w.clone(), Some(p), "Whisper", &image, "");
                (w.note, w.step, w.also, w.details, w.bad) = (l.note, l.step, l.also, l.details, l.bad);
            }
            if ts.waiting > 0 {
                match w.step {
                    None => w.step = Some(Step::StopTranscribing),
                    Some(Step::Pause | Step::Resume) => w.also = Some(Step::StopTranscribing),
                    Some(_) => {}
                }
            }
        }
        lines.push(w);
    }
    lines
}

/// The line of a tool that runs from a pulled image (Tika, calibre): ready, downloading, off
/// with the reason, or waiting to be tried again, with *Retry now* and the runtime's own error
/// under *Details*.
fn pull_line(mut l: Line, state: Option<&crate::images::pulls::State>, name: &str, image: &str, ready: &str) -> Line {
    use crate::images::pulls::State;
    match state {
        None => {}
        Some(State::Ready) => l.text = t!(ready),
        Some(State::Pulling(progress)) => {
            l.text = t!("settings.status.tika_pulling", "image" => image);
            l.note = (!progress.is_empty()).then(|| progress.clone());
        }
        Some(State::NoRuntime) => {
            l.text = t!("settings.status.off");
            l.note = Some(t!("settings.status.tika_no_runtime"));
            l.bad = true;
        }
        Some(State::Waiting { fault, at, .. }) => {
            l.text = t!("settings.status.tika_waiting");
            l.note = Some(t!("settings.status.pull_again", "name" => name, "fault" => fault.text(), "time" => crate::i18n::time(*at)));
        }
        Some(State::Unpulled { fault, .. }) => {
            l.text = t!("settings.status.off");
            l.note = Some(t!("settings.status.pull_unpulled", "name" => name, "fault" => fault.text()));
            l.bad = true;
        }
        Some(State::Failed(why)) => {
            l.text = t!("settings.status.off");
            l.note = Some(t!("settings.status.failed", "why" => why));
            l.bad = true;
        }
    }
    if matches!(state, Some(State::Waiting { .. } | State::Unpulled { .. })) {
        l.step = Some(Step::RetryNow);
    }
    if let Some(details) = state.and_then(State::details) {
        l.also = Some(Step::Details);
        l.details = Some(details.to_string());
    }
    l
}

// ---------------------------------------------------------------- privacy

/// Something that can leave the machine, and where to.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Out {
    pub what: String,
    pub to: String,
    /// The server is this machine: nothing leaves it after all.
    pub local: bool,
}

/// What the settings as they are can send or fetch, and where: the update check, the built-in
/// model's download, the model server, Ask, cloud files, container images.
pub fn outbound(cfg: &Config) -> Vec<Out> {
    let out = |key: &str, to: &str, local| Out {
        what: t!(key),
        to: to.to_string(),
        local,
    };
    let s = &cfg.search;
    let hub = crate::meaning::hub_for(s);
    let model = |key: &str| out(key, crate::meaning::hub_shown(&hub), is_local(&hub));
    let mut v = vec![];
    if cfg.check_updates {
        v.push(out("settings.out.update", &crate::update::host(), false));
    }
    let url = server_url(s);
    if s.meaning && s.meaning_engine == "builtin" && !crate::meaning::installed_for(s) {
        v.push(model("settings.out.model"));
    }
    if s.meaning && s.meaning_engine != "builtin" {
        let to = leaves_to(s, "meaning_url");
        v.push(out("settings.out.meaning", to.as_deref().unwrap_or(host(&url)), to.is_none()));
    }
    let code = leaves_to(s, "ask_code_model");
    match crate::chat::of(&s.ask_model) {
        Some(m) if !m.installed() => {
            v.push(model("settings.out.chat_model"));
            if let Some(h) = &code {
                v.push(out("settings.out.ask", h, false))
            }
        }
        Some(_) => {
            if let Some(h) = code.as_ref().filter(|_| crate::find::ask_ready(s).is_ok()) {
                v.push(out("settings.out.ask", h, false))
            }
        }
        None if crate::find::ask_ready(s).is_ok() => match leaves_to(s, "ask_model").or(code) {
            Some(h) => v.push(out("settings.out.ask", &h, false)),
            None => v.push(out("settings.out.ask", host(&ask_server_url(s)), true)),
        },
        None => {}
    }
    // A guide page goes to Ask's model when the user says yes to Send: named where it goes.
    if let crate::manual::Translator::Away { host, .. } = crate::manual::translator(s) {
        v.push(out("settings.out.guide", &host, false));
    }
    if s.cloud == "all" || !s.cloud_read.is_empty() {
        v.push(out(
            "settings.out.cloud",
            &t!("settings.out.cloud_where"),
            false,
        ));
    }
    // Each cloud store named: listed and read when its folder is opened.
    for store in crate::storage::shown(&cfg.storage) {
        v.push(Out { what: t!("settings.out.storage", "name" => store.name), to: store.host, local: store.local });
    }
    if s.whisper && s.text {
        v.push(model("settings.out.whisper"));
        if let Ok(crate::transcribe::Engine::Container { image, .. }) = crate::transcribe::engine(cfg) {
            v.push(out("settings.out.whisper_image", registry(&image), false));
        }
    }
    if s.tika && s.text && cfg.preview.container != "off" {
        let image = cfg.preview.images.get("tika").map_or("", String::as_str);
        if !image.is_empty() {
            v.push(out("settings.out.tika", registry(image), false));
        }
    }
    if cfg.preview.prefer != "local" && cfg.preview.container != "off" {
        let mut hosts: Vec<&str> = cfg
            .preview
            .images
            .values()
            .filter(|i| !i.is_empty())
            .map(|i| registry(i))
            .collect();
        hosts.sort();
        hosts.dedup();
        if !hosts.is_empty() {
            let asks = crate::images::asks(&cfg.preview.image_updates);
            let what = match (crate::images::every(&cfg.preview.image_updates), asks) {
                (Some(7), true) => "settings.out.images_ask_weekly",
                (Some(_), true) => "settings.out.images_ask_monthly",
                (Some(7), false) => "settings.out.images_weekly",
                (Some(_), false) => "settings.out.images_monthly",
                (None, _) => "settings.out.images",
            };
            v.push(out(what, &hosts.join(", "), false));
        }
    }
    if cfg.preview.virus_scan {
        v.push(out("settings.out.viruses", crate::viruses::SERVER, false));
    }
    v
}

/// `outbound`, with where the helper fetches Whisper's model from when that is elsewhere: files
/// wait that another app, with another `HF_ENDPOINT`, asked for.
pub fn outbound_now(cfg: &Config, st: &crate::helper::Status) -> Vec<Out> {
    let mut v = outbound(cfg);
    let what = t!("settings.out.whisper");
    if let Some(from) = st.transcripts.as_ref().map(|t| &t.from).filter(|f| !f.is_empty())
        && let Some(i) = v.iter().position(|o| o.what == what)
        && v[i].to != *from
    {
        v.insert(i + 1, Out { what, to: from.clone(), local: is_local(from) });
    }
    v
}

/// The registry a container image comes from: `docker.io` unless its name starts with one.
pub(crate) fn registry(image: &str) -> &str {
    match image.split_once('/') {
        Some((first, _)) if first.contains(['.', ':']) || first == "localhost" => first,
        _ => "docker.io",
    }
}

/// What an Add box under *Finding files → Folders* adds, in both apps: the folder typed, a
/// relative one taken from the panel's folder, or from the nearest real folder above it when
/// the panel is inside an archive or another view (the home folder when none is); nothing when
/// the box is empty.
pub fn folder_to_add(panel: &Path, input: &str) -> Option<PathBuf> {
    let input = input.trim();
    if input.is_empty() {
        return None;
    }
    let home = crate::dirs::home_dir().unwrap_or_default();
    let base = panel.ancestors().find(|p| p.is_dir()).unwrap_or(&home);
    let p = crate::fs::resolve(base, input);
    Some(crate::fs::canonical(&p).unwrap_or(p))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// "Can leave this machine" shows only for a server that is not this machine, naming it.
    #[test]
    fn a_chat_server_of_its_own_is_the_one_ask_leaves_to() {
        let mut s = SearchConfig { meaning_engine: "builtin".into(), ask_model: "m".into(), ..Default::default() };
        assert_eq!(ask_server_url(&s), crate::meaning::OLLAMA);
        s.ask_url = "https://chat.example.com/v1".into();
        assert_eq!(leaves_to(&s, "ask_model").as_deref(), Some("chat.example.com"));
        assert!(leaves_to(&s, "meaning_url").is_none());
        s.ask_url = "http://127.0.0.1:8080/v1".into();
        assert_eq!(ask_server_url(&s), s.ask_url);
        assert_eq!(server_url(&s), crate::meaning::OLLAMA);
    }

    #[test]
    fn the_leaves_badge_follows_the_server() {
        let any = |s: &SearchConfig| {
            ["meaning_url", "ask_model", "ask_code_model"]
                .iter()
                .any(|n| OPTIONS.iter().find(|o| o.name == *n).unwrap().badges(s).iter().any(|b| b.cost == Cost::Leaves))
                || Level::Ask.badges(s).iter().any(|b| b.cost == Cost::Leaves)
        };
        let mut s = SearchConfig::default();
        s.meaning_engine = "builtin".into();
        s.ask_model = format!("{}{}", crate::chat::PREFIX, crate::chat::MODELS[0].id);
        assert!(!any(&s), "built-in models send nothing");
        assert!(Level::Meaning.badges(&s).iter().all(|b| b.cost != Cost::Leaves));
        s.ask_model = String::new();
        s.meaning_url = "https://api.example.com/v1".into();
        assert!(Level::Ask.badges(&s).iter().any(|b| b.cost == Cost::Leaves), "Ask not chosen yet");
        s.meaning_url = String::new();
        s.ask_model = format!("{}{}", crate::chat::PREFIX, crate::chat::MODELS[0].id);
        s.meaning_engine = "ollama".into();
        s.ask_model = "llama3".into();
        s.ask_code_model = "qwen3-coder".into();
        s.meaning_url = "http://localhost:11434".into();
        assert!(!any(&s), "localhost");
        s.meaning_url = "http://127.0.0.1:8000/v1".into();
        assert!(!any(&s), "127.0.0.1");
        s.meaning_url = "http://[::1]:8000".into();
        assert!(!any(&s), "::1");
        s.meaning_url = String::new();
        assert!(!any(&s), "Ollama's default");
        s.meaning_url = "https://api.example.com/v1".into();
        for n in ["meaning_url", "ask_model", "ask_code_model"] {
            let o = OPTIONS.iter().find(|o| o.name == n).unwrap();
            let b = o.badges(&s);
            assert_eq!(b.last().map(|b| b.to.clone()), Some(Some("api.example.com".to_string())), "{n}");
            assert!(b.last().unwrap().label().ends_with("(api.example.com)"));
        }
        assert!(Level::Ask.badges(&s).iter().any(|b| b.cost == Cost::Leaves));
        let m = Level::Meaning.badges(&s);
        assert_eq!(m.last().map(|b| b.to.clone()), Some(Some("api.example.com".to_string())), "{m:?}");
        // A built-in chat model on a remote embedding server: the questions stay.
        s.ask_model = format!("{}{}", crate::chat::PREFIX, crate::chat::MODELS[0].id);
        s.ask_code_model = String::new();
        assert!(leaves_to(&s, "ask_model").is_none() && leaves_to(&s, "meaning_url").is_some());
        assert!(!Level::Ask.badges(&s).iter().any(|b| b.cost == Cost::Leaves));
        // A built-in chat model with a remote model for code: Ask still sends code questions out.
        s.ask_code_model = "qwen3-coder".into();
        let b = Level::Ask.badges(&s);
        assert_eq!(b.last().and_then(|b| b.to.clone()).as_deref(), Some("api.example.com"));
        s.meaning = true;
        assert!(outbound(&Config { search: s.clone(), ..Config::default() }).iter().any(|o| o.to == "api.example.com" && !o.local));
    }

    /// A folder typed in an Add box is taken from the panel's folder, or from the real folder
    /// the archive the panel is in sits in; an empty box adds nothing, not the panel's folder.
    #[test]
    fn a_folder_added_is_never_inside_an_archive() {
        let d = crate::fs::Scratch::named("settings-add-folder");
        std::fs::create_dir_all(d.join("docs")).unwrap();
        std::fs::write(d.join("a.zip"), b"PK").unwrap();
        let real = crate::fs::canonical(&d).unwrap();
        assert_eq!(folder_to_add(&d.join("a.zip/inner"), ""), None);
        assert_eq!(folder_to_add(&d, "  "), None);
        assert_eq!(folder_to_add(&d.join("a.zip/inner"), "docs"), Some(real.join("docs")));
        assert_eq!(folder_to_add(&d, "docs"), Some(real.join("docs")));
        assert_eq!(folder_to_add(&d.join("a.zip"), &real.join("docs").display().to_string()), Some(real.join("docs")));
        // `.` is the panel's folder, or the one its archive sits in; `~` the home folder.
        assert_eq!(folder_to_add(&d, "."), Some(real.clone()));
        assert_eq!(folder_to_add(&d.join("a.zip/inner"), "."), Some(real.clone()));
        let home = crate::dirs::home_dir().unwrap();
        let home = crate::fs::canonical(&home).unwrap_or(home);
        assert_eq!(folder_to_add(&d, "~"), Some(home.clone()));
        // A panel with no real folder above it (a view of its own): relative to home.
        assert_eq!(folder_to_add(Path::new("no-such-view/x"), "."), Some(home));
    }

    #[test]
    fn settings_every_option_is_explained_in_every_language() {
        // Texts of their own: every language but the variants (English, German, French, …),
        // which take the rest from British English or their own language.
        for l in crate::i18n::LANGUAGES
            .iter()
            .filter(|l| !l.code.starts_with("en-") && crate::i18n::chain(l.code).len() == 2)
            .map(|l| l.code)
            .chain(["en-GB"])
        {
            let own = crate::i18n::own(l);
            let lacks: Vec<String> = OPTIONS
                .iter()
                .flat_map(|o| {
                    [
                        format!("setting.{}", o.name),
                        format!("setting.{}.hint", o.name),
                    ]
                })
                .chain(
                    Area::ALL
                        .iter()
                        .map(|a| format!("settings.area.{}", a.id())),
                )
                .chain(GROUPS.iter().filter_map(|g| g.head.map(String::from)))
                .chain(Level::ALL.iter().flat_map(|v| {
                    [
                        format!("settings.level.{}", v.id()),
                        format!("settings.level.{}.hint", v.id()),
                    ]
                }))
                .filter(|k| {
                    !own.get(k)
                        .and_then(|v| v.as_str())
                        .is_some_and(|s| !s.trim().is_empty())
                })
                .collect();
            assert!(lacks.is_empty(), "{l} lacks {lacks:?}");
        }
    }

    #[test]
    fn settings_values_follow_the_description() {
        let cfg = Config::default();
        let v = values(&cfg, false);
        assert_eq!(v.len(), OPTIONS.len());
        // Each one is found where the description says, unset optional ones as empty text.
        assert_eq!(v["search_text"], Value::Bool(cfg.search.text));
        assert_eq!(
            v["latex_image"],
            Value::String(cfg.preview.images["latex"].clone())
        );
        assert_eq!(v["tui_theme"], Value::String(cfg.theme.clone()));
        assert_eq!(v["editor"], Value::String(String::new()));
        assert!(
            v.iter().all(|(k, x)| !x.is_null() && find(k).is_some()),
            "{v:?}"
        );
        let mut names: Vec<&str> = OPTIONS.iter().map(|o| o.name).collect();
        names.sort();
        names.dedup();
        assert_eq!(names.len(), OPTIONS.len(), "an option is described twice");
    }

    #[test]
    fn settings_apply_keeps_comments_and_writes_every_kind() {
        let text = "# mine\nshow_hidden = false # keep\n\n[gui]\nfont_size = 13\n";
        let mut ch = serde_json::Map::new();
        ch.insert("show_hidden".into(), true.into());
        ch.insert("line_height".into(), serde_json::json!(1.5));
        ch.insert("text_roots".into(), serde_json::json!(["/a", "/b"]));
        ch.insert("editor".into(), "hx".into());
        let new = apply(text, &ch).unwrap();
        assert!(
            new.contains("# mine") && new.contains("show_hidden = true # keep"),
            "{new}"
        );
        let cfg = Config::parse(&new).unwrap();
        assert_eq!(
            (cfg.gui.line_height, cfg.editor.as_deref()),
            (1.5, Some("hx"))
        );
        assert_eq!(cfg.search.text_roots.len(), 2);
        // An empty editor takes the key out again: $EDITOR applies.
        let mut ch = serde_json::Map::new();
        ch.insert("editor".into(), "".into());
        let cfg = Config::parse(&apply(&new, &ch).unwrap()).unwrap();
        assert_eq!(cfg.editor, None);
        ch.insert("nonsense".into(), true.into());
        assert!(apply(&new, &ch).is_err());
    }

    #[test]
    fn settings_apply_keeps_other_keys_and_defaults() {
        let text = "# my config\ntheme = \"nc\"  # terminal\n\n[gui]\n# big text\nfont_size = 15\n\n[keys]\nquit = [\"F10\"]\n";
        let mut ch = serde_json::Map::new();
        ch.insert("font_size".into(), 17.into());
        ch.insert("language".into(), "da".into());
        ch.insert("latex_image".into(), "texlive:medium".into());
        ch.insert("show_hidden".into(), false.into());
        ch.insert("names_only".into(), serde_json::json!(["/home/me/Mail"]));
        ch.insert("search_archives".into(), false.into());
        ch.insert("cloud_read".into(), serde_json::json!(["/home/me/gdrive"]));
        let out = apply(text, &ch).unwrap();
        for kept in [
            "# my config",
            "theme = \"nc\"  # terminal",
            "# big text",
            "quit = [\"F10\"]",
        ] {
            assert!(out.contains(kept), "{kept} lost:\n{out}");
        }
        let cfg = Config::parse(&out).unwrap();
        assert_eq!(
            (cfg.gui.font_size, cfg.language.as_str(), cfg.show_hidden),
            (17.0, "da", false)
        );
        assert_eq!(cfg.preview.images["latex"], "texlive:medium");
        assert_eq!(
            cfg.search.names_only,
            [std::path::PathBuf::from("/home/me/Mail")]
        );
        assert_eq!(
            (cfg.search.cloud_read, cfg.search.cloud.as_str()),
            (
                vec![std::path::PathBuf::from("/home/me/gdrive")],
                "local-only"
            ),
            "online files stay there unless asked"
        );
        assert!(
            !cfg.search.archives && Config::default().search.archives,
            "on unless switched off"
        );
        assert_eq!(
            crate::images::short(&cfg.preview.images["plantuml"]), "docker.io/plantuml/plantuml:latest",
            "other defaults stay"
        );
        assert!(
            apply(
                text,
                &serde_json::Map::from_iter([("nope".into(), 1.into())])
            )
            .is_err()
        );
    }

    #[test]
    fn settings_never_write_over_a_config_that_cannot_be_read() {
        let dir = std::env::temp_dir().join(format!("coxswain-unreadable-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        // A comment in Latin-1: not UTF-8, so it cannot be read as text.
        let old = b"# caf\xe9\ntheme = \"nc\"\n";
        std::fs::write(&path, old).unwrap();
        let mut ch = serde_json::Map::new();
        ch.insert("show_hidden".into(), true.into());
        assert!(save_to(&path, &ch).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), old);
        // A missing one is written new.
        std::fs::remove_file(&path).unwrap();
        save_to(&path, &ch).unwrap();
        assert!(
            std::fs::read_to_string(&path)
                .unwrap()
                .contains("show_hidden = true")
        );
        assert!(
            std::fs::read_dir(&dir)
                .unwrap()
                .flatten()
                .all(|e| !e.file_name().to_string_lossy().ends_with(".tmp")),
            "nothing left beside it"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn settings_sizes_go_up_to_exabytes() {
        assert_eq!(human_latin(1 << 50), "1.0 PB");
        assert_eq!(human_latin(1 << 60), "1.0 EB");
    }

    #[test]
    fn settings_open_at_an_area_or_an_option() {
        assert_eq!(open_at(""), (Overview, None));
        assert_eq!(open_at("search"), (Search, None));
        assert_eq!(open_at("search_meaning"), (Search, Some("search_meaning")));
        assert_eq!(open_at("ask_model"), (Search, Some("ask_model")));
        assert_eq!(open_at("language"), (Looks, Some("language")));
        assert_eq!(open_at("previews"), (Previews, None));
        assert_eq!(open_at("check_updates"), (Privacy, Some("check_updates")));
        assert_eq!(open_at("disk"), (Privacy, Some("disk")));
        // A kept sync folder's notice opens Disk use at the user's own files, not at its top.
        assert_eq!(open_at("disk_yours"), (Privacy, Some("disk_yours")));
        // Chess moved from Previews to Games: its old names open there.
        assert_eq!(open_at("games"), (Games, None));
        assert_eq!(open_at("chess_engines"), (Games, Some("chess_engines")));
        assert_eq!(open_at("chess_book"), (Games, Some("chess_book")));
        assert_eq!(open_at("chess_review_time"), (Games, Some("chess_review_time")));
        // The section names of 1.x are gone with 2.0.
        for old in ["meaning", "ask", "news", "cloud", "no-such"] {
            assert_eq!(open_at(old), (Overview, None), "{old}");
        }
        // Every section a notice opens is one of them.
        let known = sections();
        let status = Status {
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
            meaning: true,
            meaning_pending: 0,
            meaning_done: 0,
            meaning_changing: 0,
            meaning_passages: 0,
            meaning_renewing: 0,
            meaning_renew_model: false,
            meaning_ms_per_passage: 0,
            meaning_engine: String::new(),
            meaning_error: Some("down".into()),
            meaning_held: None,
            meaning_runs: None,
            chat_loaded: None,
            error: Some("stalled".into()),
            clouds: vec![("OneDrive".into(), "/c".into())],
            tika: None,
            ebooks: None,
            transcripts: None,
            outdated: None,
            changes_left: 0,
            changes_freed: None,
        };
        let mut state = crate::state::AppState::default();
        state.migrated = vec!["[keys] mkdir → new_folder".into()];
        for n in crate::notices::all(&Config::default(), &status, &state, false) {
            if let Some(s) = n.settings {
                assert!(known.iter().any(|k| k.0 == s), "{}: {s}", n.id);
            }
        }
    }

    #[test]
    fn settings_every_option_is_in_one_group_of_its_area() {
        for o in OPTIONS {
            let gs: Vec<&Group> = GROUPS.iter().filter(|g| g.options.contains(&o.name)).collect();
            assert_eq!(gs.len(), 1, "{} is in {} groups", o.name, gs.len());
            assert_eq!(gs[0].area, o.area, "{}: its group {} is of another area", o.name, gs[0].id);
        }
        for g in GROUPS {
            assert!(g.options.iter().all(|n| find(n).is_some()), "{}: an unknown option", g.id);
            assert!(OPTIONS.iter().all(|o| o.name != g.id) && Area::ALL.iter().all(|a| a.id() != g.id), "{}: also an option's or an area's name", g.id);
        }
        let ids: std::collections::HashSet<_> = GROUPS.iter().map(|g| g.id).collect();
        assert_eq!(ids.len(), GROUPS.len(), "a group's name twice");
    }

    #[test]
    fn settings_every_option_is_found_by_its_config_key() {
        crate::i18n::set_language("en-GB");
        for o in OPTIONS {
            for q in [o.key(), o.path.join("."), o.name.to_string(), o.name.to_uppercase()] {
                assert!(search(&q).iter().any(|x| x.name == o.name), "{q} does not find {}", o.name);
            }
        }
        assert_eq!(find("search_text").unwrap().key(), "[search] text");
        assert_eq!(find("language").unwrap().key(), "language");
        assert!(search("").is_empty() && search("  ").is_empty());
        assert!(search("no such setting at all").is_empty());
        // Every word, in any order, case and accents aside.
        assert!(search("ENGINE time").iter().any(|o| o.name == "chess_engine_time"));
        assert!(search("bóok").iter().any(|o| o.name == "chess_book"));
    }

    #[test]
    fn settings_levels_turn_on_what_they_need() {
        let mut s = SearchConfig::default();
        s.text = true;
        s.meaning = false;
        assert_eq!(level(&s), Some(Level::Text));
        let ch = level_changes(Level::Names, &s, false).unwrap();
        assert_eq!(
            (ch["search_text"].as_bool(), ch["search_meaning"].as_bool()),
            (Some(false), Some(false))
        );
        // Meaning with the built-in model not downloaded, or Ask without a chat model: the guide.
        assert_eq!(level_changes(Level::Meaning, &s, false), None);
        assert!(level_changes(Level::Meaning, &s, true).is_some());
        assert_eq!(level_changes(Level::Ask, &s, true), None);
        s.meaning_engine = "ollama".into();
        s.ask_model = "qwen3:8b".into();
        let ch = level_changes(Level::Ask, &s, false).unwrap();
        assert_eq!(
            (ch["search_text"].as_bool(), ch["search_meaning"].as_bool()),
            (Some(true), Some(true))
        );
        s.meaning = true;
        assert_eq!(level(&s), Some(Level::Ask));
        // Down from Ask to meaning forgets the chat model; down to text keeps it.
        assert_eq!(
            level_changes(Level::Meaning, &s, false).unwrap()["ask_model"],
            ""
        );
        assert!(
            !level_changes(Level::Text, &s, false)
                .unwrap()
                .contains_key("ask_model")
        );
        s.text = false;
        assert_eq!(level(&s), None);
    }

    #[test]
    fn settings_status_says_the_next_step() {
        let mut s = SearchConfig::default();
        let st = Status {
            state: crate::index::State::Ready,
            len: 912_330,
            texts: 3875,
            pending: 438,
            bytes: 0,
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
            paused: true,
            idle_wait: false,
            by_hand: None,
            waits_since: None,
            roots: vec![],
            gone: vec![],
            tools: vec![],
            clouds: vec![],
            tika: None,
            ebooks: None,
            transcripts: None,
            outdated: None,
            changes_left: 0,
            changes_freed: None,
        };
        s.text = true;
        s.meaning = false;
        let lines = status(&s, &st, true, &[], &crate::preview_tools::default_images());
        assert_eq!(
            lines.iter().map(|l| l.step).collect::<Vec<_>>(),
            [
                None,
                Some(Step::ReadNow),
                Some(Step::SetUp),
                Some(Step::SetUp)
            ]
        );
        assert!(
            lines[0].text.contains("912\u{202f}330"),
            "{}",
            lines[0].text
        );
        assert_eq!(
            (count(7), count(1000), count(12_345_678)),
            (
                "7".into(),
                "1\u{202f}000".into(),
                "12\u{202f}345\u{202f}678".into()
            )
        );
        assert_eq!(status(&s, &st, false, &[], &crate::preview_tools::default_images())[1].step, Some(Step::Start));
        s.meaning = true;
        s.meaning_engine = "ollama".into();
        s.ask_model = "qwen3:8b".into();
        let st = Status {
            meaning_error: Some("http://localhost:11434: Connection refused".into()),
            ..st
        };
        let lines = status(&s, &st, true, &[], &crate::preview_tools::default_images());
        assert!(
            lines[2].bad
                && lines[2]
                    .note
                    .as_deref()
                    .unwrap()
                    .contains("localhost:11434"),
            "{:?}",
            lines[2]
        );
        assert_eq!(lines[3].step, Some(Step::TryIt));
        // What was read is kept and not searched: why, how many files, and the way out.
        for held in [crate::store::Held::Changed("2".into()), crate::store::Held::Unsaid] {
            let st = Status { meaning: true, meaning_held: Some(held), meaning_done: 1234, meaning_engine: "ollama:bge-m3:latest".into(), ..st.clone() };
            let line = &status(&s, &st, true, &[], &crate::preview_tools::default_images())[2];
            let note = line.note.as_deref().unwrap();
            assert!(line.bad && note.contains("1\u{202f}234") && note.contains(&t!("settings.step.read_again")), "{line:?}");
            assert_eq!(line.step, Some(Step::ReadAgain));
        }
        let st = Status {
            meaning_error: None,
            meaning_done: 23_611,
            meaning_pending: 245_762,
            ..st
        };
        let lines = status(&s, &st, true, &[], &crate::preview_tools::default_images());
        assert_eq!(lines[2].bar, Some((23_611, 269_373)));
        assert_eq!(bar(23_611, 269_373, 20), "█░░░░░░░░░░░░░░░░░░░");
        assert_eq!(
            (
                percent(23_611, 269_373),
                percent(269_372, 269_373),
                percent(5, 5),
                percent(0, 0)
            ),
            (8, 99, 100, 100)
        );
        // A file an app keeps saving: said apart, not in the files to go.
        let st = Status {
            meaning_pending: 0,
            meaning_changing: 1,
            ..st
        };
        let lines = status(&s, &st, true, &[], &crate::preview_tools::default_images());
        assert_eq!(lines[2].bar, None);
        assert_eq!(
            lines[2].note.as_deref(),
            Some(crate::tn!("settings.status.meaning_changing", 1).as_str())
        );
        let st = Status { meaning: true, ..st };
        let footer = crate::find::footer(&st);
        assert!(
            footer.contains(&crate::tn!("find.meaning_changing", 1)),
            "{footer}"
        );
        // Transcribing or paused with files waiting: both steps, so the rest can be let go.
        s.whisper = true;
        let whisper = |state, waiting| {
            let ts = crate::transcribe::Status { waiting, state, ..Default::default() };
            let st = Status { transcripts: Some(ts), ..st.clone() };
            let l = status(&s, &st, true, &[], &crate::preview_tools::default_images()).into_iter().find(|l| l.part == Part::Whisper).unwrap();
            (l.step, l.also)
        };
        use crate::transcribe::State as T;
        assert_eq!(whisper(T::Working, 3), (Some(Step::Pause), Some(Step::StopTranscribing)));
        assert_eq!(whisper(T::Paused, 3), (Some(Step::Resume), Some(Step::StopTranscribing)));
        assert_eq!(whisper(T::Working, 0), (Some(Step::Pause), None));
        assert_eq!(whisper(T::Idle, 3), (Some(Step::StopTranscribing), None));
    }

    #[test]
    fn settings_say_what_leaves_and_where() {
        assert_eq!(
            host("http://user@my-server:13305/api/v1"),
            "my-server:13305"
        );
        assert!(
            is_local("http://localhost:11434")
                && is_local("http://127.0.0.1:8000/v1")
                && is_local("http://[::1]:1234")
        );
        assert!(!is_local("http://my-server:13305/api/v1"));
        assert!(is_local("http://LOCALHOST:11434") && is_local("http://[::ffff:127.0.0.1]:1") && is_local("http://u:p@127.0.0.2"));
        for away in ["http://127.0.0.1.nip.io:11434", "http://127.evil.com", "http://localhost.evil.com", "http://0.0.0.0:11434", "http://[::ffff:8.8.8.8]:1"] {
            assert!(!is_local(away), "{away}");
        }
        // As the HTTP client reads the URL: a backslash before `@` makes no URL, so not this machine.
        assert!(!is_local("http://evil.com\\@127.0.0.1") && !is_local("http://evil.com\\@localhost:11434"));
        assert!(!is_local("http://127.0.0.1@evil.com") && host("http://127.0.0.1@evil.com/x") == "evil.com");
        assert!(is_local("localhost:11434") && host("http://u:p@127.0.0.1:1/api?x#y") == "127.0.0.1:1");
        assert_eq!(
            (
                registry("docker.io/pandoc/core"),
                registry("texlive/texlive"),
                registry("ghcr.io/x/y:1")
            ),
            ("docker.io", "docker.io", "ghcr.io")
        );
        let mut cfg = Config::default();
        cfg.check_updates = false;
        cfg.preview.container = "off".into();
        cfg.search.meaning = false;
        assert!(outbound(&cfg).is_empty());
        cfg.preview.container = "auto".into();
        cfg.preview.image_updates = "weekly".into();
        assert_eq!(
            outbound(&cfg),
            [Out {
                what: t!("settings.out.images_weekly"),
                // Typst's image is on ghcr.io.
                to: "docker.io, ghcr.io".into(),
                local: false
            }],
            "keeping images up to date names the registry"
        );
        cfg.preview.container = "off".into();
        cfg.check_updates = true;
        cfg.search.meaning = true;
        cfg.search.meaning_engine = "openai".into();
        cfg.search.meaning_url = "http://my-server:13305/api/v1".into();
        cfg.search.ask_model = "qwen3:8b".into();
        let out = outbound(&cfg);
        assert_eq!(
            out.iter()
                .map(|o| (o.to.as_str(), o.local))
                .collect::<Vec<_>>(),
            [
                ("api.github.com", false),
                ("my-server:13305", false),
                ("my-server:13305", false)
            ]
        );
    }

    /// A mirror is named wherever a model would come from; one on this machine is marked so, and
    /// an address that cannot be one is refused as it is entered.
    #[test]
    fn a_mirror_is_named_and_checked_on_entry() {
        crate::i18n::set_language("en-GB");
        let mut cfg = Config::default();
        cfg.search.text = true;
        cfg.search.whisper = true;
        cfg.search.whisper_model = "large-v3-turbo".into();
        let whisper = |cfg: &Config| outbound(cfg).into_iter().find(|o| o.what == t!("settings.out.whisper")).unwrap();
        cfg.search.model_mirror = "https://mirror.example/hf".into();
        assert_eq!((whisper(&cfg).to.as_str(), whisper(&cfg).local), ("mirror.example", false));
        cfg.search.model_mirror = "http://localhost:8081".into();
        assert_eq!((whisper(&cfg).to.as_str(), whisper(&cfg).local), ("localhost:8081", true));
        let save = |v: &str| apply("", serde_json::json!({ "model_mirror": v }).as_object().unwrap());
        assert!(save("HTTPS://mirror.example/hf/").unwrap().contains("mirror.example"));
        assert!(save("").is_ok());
        for bad in ["mirror.example", "https://mirror.example/?a=1", "ftp://mirror.example", "https://"] {
            assert!(save(bad).unwrap_err().contains("https://"), "{bad}");
        }
    }

    /// Whisper's model downloading: the status line names the host it comes from, the mirror too.
    #[test]
    fn whispers_status_names_where_its_model_comes_from() {
        crate::i18n::set_language("en-GB");
        let mut s = SearchConfig { text: true, whisper: true, ..SearchConfig::default() };
        s.model_mirror = "https://mirror.example".into();
        let mut st = crate::helper::Status { transcripts: Some(Default::default()), ..Default::default() };
        st.transcripts.as_mut().unwrap().state = crate::transcribe::State::Downloading(1 << 20, 2 << 20);
        let note = |st: &crate::helper::Status| status(&s, st, true, &[], &Config::default().preview.images).into_iter().find(|l| l.part == Part::Whisper).unwrap().note.unwrap();
        assert!(note(&st).contains("mirror.example") && !note(&st).contains("Hugging"), "{}", note(&st));
        // The helper's word counts: another app's HF_ENDPOINT may have been handed to it.
        st.transcripts.as_mut().unwrap().from = "proxy.example".into();
        assert!(note(&st).contains("proxy.example"), "{}", note(&st));
        let mut cfg = Config { search: s.clone(), ..Config::default() };
        let to = |cfg: &Config| outbound_now(cfg, &st).into_iter().filter(|o| o.what == t!("settings.out.whisper")).map(|o| o.to).collect::<Vec<_>>();
        assert_eq!(to(&cfg), ["mirror.example", "proxy.example"]);
        cfg.search.model_mirror = "https://proxy.example".into();
        assert_eq!(to(&cfg), ["proxy.example"], "never twice");
    }

    /// An Ollama on this machine sends a cloud model's prompts on to ollama.com: its options get
    /// the badge with that host, the Privacy list names it, and the setup guide never picks it.
    #[test]
    fn an_ollama_cloud_model_leaves_the_machine() {
        let tags = serde_json::json!({"models": [
            {"name": "qwen3:8b", "model": "qwen3:8b", "size": 5, "digest": "a", "details": {}},
            {"name": "mine:latest", "model": "mine:latest", "remote_model": "gpt-oss:120b", "remote_host": "https://ollama.com:443", "size": 0, "digest": "b"},
            {"name": "gemma4:cloud", "model": "gemma4:cloud", "remote_model": "gemma4", "size": 0, "digest": "c"}
        ]});
        assert_eq!(ollama_remotes(&tags), [("mine:latest".to_string(), "https://ollama.com:443".to_string()), ("gemma4:cloud".to_string(), "https://ollama.com".to_string())]);
        let url = "http://127.0.0.1:47311";
        note_ollama_tags(url, Tags::Models(ollama_models(&tags)));
        assert_eq!(ollama_remote(url, "mine", true), Some("ollama.com:443".to_string()), "made from a cloud model: listed");
        for same in ["Mine", " mine:latest", "library/mine", "registry.ollama.ai/library/mine"] {
            assert_eq!(ollama_remote(url, same, true), Some("ollama.com:443".to_string()), "{same}");
        }
        assert_eq!(ollama_remote(url, "qwen3:8b", true), None);
        assert_eq!(ollama_remote(url, "gpt-oss:120b-cloud", true), Some("ollama.com".to_string()), "by its name, unlisted");
        let not = "http://127.0.0.1:47312";
        note_ollama_tags(not, Tags::NotOllama);
        assert_eq!(ollama_remote(not, "mine", true), None, "not an Ollama: the name alone tells");
        assert_eq!(ollama_remote(not, "gemma4:cloud", true), Some("ollama.com".to_string()));
        assert!(ollama_cloud("Gemma4:Cloud") && ollama_cloud("localhost:5000/x/y:7b-cloud") && !ollama_cloud("localhost:5000/cloud") && !ollama_cloud("cloudy:7b"));
        let mut s = SearchConfig::default();
        s.meaning_engine = "ollama".into();
        s.meaning_url = url.into();
        s.ask_model = "qwen3:8b".into();
        assert_eq!(leaves_to(&s, "ask_model"), None);
        s.ask_model = "mine".into();
        s.meaning_model = "gemma4:cloud".into();
        assert_eq!(leaves_to(&s, "ask_model").as_deref(), Some("ollama.com:443"));
        assert_eq!(leaves_to(&s, "meaning_url").as_deref(), Some("ollama.com"));
        assert_eq!(Level::Meaning.badges(&s).last().map(|b| b.label()), Some(format!("{} (ollama.com)", Cost::Leaves.label())));
        let o = OPTIONS.iter().find(|o| o.name == "ask_model").unwrap();
        assert_eq!(o.badges(&s).last().map(|b| b.label()), Some(format!("{} (ollama.com:443)", Cost::Leaves.label())));
        let mut cfg = Config::default();
        cfg.check_updates = false;
        cfg.preview.container = "off".into();
        cfg.search = s.clone();
        cfg.search.meaning = true;
        let out = outbound(&cfg);
        assert!(out.iter().any(|o| o.what == t!("settings.out.meaning") && o.to == "ollama.com" && !o.local), "{out:?}");
        // The built-in chat model not downloaded yet, with a code model on a server elsewhere.
        cfg.search.ask_model = format!("{}{}", crate::chat::PREFIX, crate::chat::MODELS[0].id);
        cfg.search.ask_code_model = "qwen3-coder:480b-cloud".into();
        if crate::chat::of(&cfg.search.ask_model).is_some_and(|m| !m.installed()) {
            let out = outbound(&cfg);
            assert!(out.iter().any(|o| o.what == t!("settings.out.ask") && o.to == "ollama.com" && !o.local), "{out:?}");
        }
        // The list as a real Ollama answers it, over HTTP.
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = server.local_addr().unwrap().port();
        let body = tags.to_string();
        let answer = std::thread::spawn(move || {
            use std::io::{Read, Write};
            let (mut c, _) = server.accept().unwrap();
            let mut buf = [0u8; 4096];
            let _ = c.read(&mut buf);
            let _ = write!(c, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
        });
        let listed = ask_ollama_tags(&format!("http://127.0.0.1:{port}"), crate::test_limit(std::time::Duration::from_secs(5)));
        assert_eq!(listed, Tags::Models(ollama_models(&tags)));
        answer.join().unwrap();
    }

    /// A server that answers `/api/tags` with `status` and `body`, once; its base URL.
    /// `hold`: it answers nothing until the client hangs up.
    fn tags_server(status: &str, body: &str, hold: bool) -> (String, std::thread::JoinHandle<()>) {
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://127.0.0.1:{}", server.local_addr().unwrap().port());
        let (status, body) = (status.to_string(), body.to_string());
        let answer = std::thread::spawn(move || {
            use std::io::{Read, Write};
            let (mut c, _) = server.accept().unwrap();
            let mut buf = [0u8; 4096];
            let _ = c.read(&mut buf);
            if hold {
                while c.read(&mut buf).is_ok_and(|n| n > 0) {}
                return;
            }
            let _ = write!(c, "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
        });
        (base, answer)
    }

    /// A list that did not come, or came too late, is unknown, never empty: a model under a plain
    /// name may have been made from a cloud model, so it may leave, and the guide asks first.
    #[test]
    fn an_unknown_ollama_list_may_leave() {
        let wait = crate::test_limit(std::time::Duration::from_secs(5));
        // Too slow: no answer within the wait is none.
        let (base, answer) = tags_server("200 OK", "", true);
        assert_eq!(ask_ollama_tags(&base, std::time::Duration::from_millis(200)), Tags::Unknown, "slow");
        answer.join().unwrap();
        // No server at all.
        let gone = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let gone_url = format!("http://127.0.0.1:{}", gone.local_addr().unwrap().port());
        drop(gone);
        assert_eq!(ask_ollama_tags(&gone_url, wait), Tags::Unknown, "no answer");
        let (base, answer) = tags_server("500 Internal Server Error", "", false);
        assert_eq!(ask_ollama_tags(&base, wait), Tags::Unknown, "a server error");
        answer.join().unwrap();
        // Another server: an error, or no list of models, says it is no Ollama.
        let (base, answer) = tags_server("401 Unauthorized", "", false);
        assert_eq!(ask_ollama_tags(&base, wait), Tags::Unknown, "a proxy's refusal proves nothing");
        answer.join().unwrap();
        let (base, answer) = tags_server("404 Not Found", "", false);
        assert_eq!(ask_ollama_tags(&base, wait), Tags::NotOllama);
        answer.join().unwrap();
        let (base, answer) = tags_server("200 OK", r#"{"models":null}"#, false);
        assert_eq!(ask_ollama_tags(&base, wait), Tags::Models(vec![]), "an older Ollama with no models");
        answer.join().unwrap();
        let (base, answer) = tags_server("200 OK", r#"{"error":"Unexpected endpoint"}"#, false);
        assert_eq!(ask_ollama_tags(&base, wait), Tags::NotOllama);
        answer.join().unwrap();

        let maybe = t!("settings.ollama_maybe");
        let url = "http://127.0.0.1:47313";
        note_ollama_tags(url, Tags::Unknown);
        assert_eq!(ollama_remote(url, "mine", false).as_ref(), Some(&maybe), "made from a cloud model, under a plain name");
        assert_eq!(ollama_remote(url, "gemma4:cloud", false).as_deref(), Some("ollama.com"));
        // Listed, but not this model (made after the list was kept): a chat model may leave too;
        // a vector model not pulled yet cannot run.
        note_ollama_tags(url, Tags::Models(vec![("qwen3:8b".into(), None)]));
        assert_eq!(ollama_remote(url, "qwen3:8b", true), None);
        assert_eq!(ollama_remote(url, "mine", true).as_ref(), Some(&maybe));
        assert_eq!(ollama_remote(url, "bge-m3", false), None);
        // No chat model chosen yet: nothing to send on.
        let mut s = SearchConfig::default();
        s.meaning_url = url.into();
        assert!(Level::Ask.badges(&s).iter().all(|b| b.cost != Cost::Leaves), "{:?}", Level::Ask.badges(&s));
        note_ollama_tags(url, Tags::Unknown);
        // Ask's badge and Settings' list say so, for Ollama and for an Ollama behind the OpenAI
        // engine on a port of its own.
        for engine in ["ollama", "openai"] {
            let mut s = SearchConfig::default();
            s.meaning_engine = engine.into();
            s.meaning_url = format!("{url}/v1");
            s.ask_model = "mine".into();
            s.meaning_model = "mine".into();
            assert_eq!(leaves_to(&s, "ask_model").as_ref(), Some(&maybe), "{engine}");
            assert_eq!(Level::Meaning.badges(&s).last().and_then(|b| b.to.clone()).as_ref(), Some(&maybe), "{engine}");
            let o = OPTIONS.iter().find(|o| o.name == "ask_model").unwrap();
            assert_eq!(o.badges(&s).last().map(|b| b.label()), Some(format!("{} ({maybe})", Cost::Leaves.label())));
            let mut cfg = Config::default();
            cfg.check_updates = false;
            cfg.preview.container = "off".into();
            cfg.search = s;
            cfg.search.meaning = true;
            let out = outbound(&cfg);
            assert!(out.iter().any(|o| o.what == t!("settings.out.meaning") && o.to == maybe && !o.local), "{out:?}");
        }
    }
}
