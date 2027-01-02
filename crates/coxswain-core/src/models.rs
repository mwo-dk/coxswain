//! The built-in models on this machine, for both apps and `coxswain --models`: each one
//! downloaded (the embedding model and the chat models), with its size on disk, its folder,
//! when it was last used, whether it is loaded now and where, and whether the settings use it.
//! What is left over (an unfinished download, a model of an older pinned revision) is listed
//! too, as not in use. Each can be unloaded or deleted; deleting the one in use switches to
//! the recommended choice and says so.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::config::SearchConfig;
use crate::t;

/// What a model is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum For {
    /// Search by meaning: it makes the vectors.
    Meaning,
    /// Ask: it answers.
    Ask,
    /// Transcripts: Whisper's models, in one folder (`transcribe`).
    Transcripts,
    /// Nothing any more: an unfinished download, an older version, files of no model.
    Leftover,
}

/// A built-in model on the disk.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    /// Its folder's name, which `delete` takes.
    pub id: String,
    /// As the user sees it: "Qwen3 14B", "multilingual-e5-small".
    pub name: String,
    pub what: For,
    /// Why it is left over, in words.
    pub note: Option<String>,
    pub folder: PathBuf,
    pub bytes: u64,
    /// When it was last loaded or asked, in seconds since 1970; None when not yet.
    pub used: Option<u64>,
    /// The settings use it.
    pub in_use: bool,
    /// Loaded now: where ("on the CPU", "on the GPU (Metal)"), and about the memory it holds.
    pub loaded: Option<(String, u64)>,
    /// `line()`, for the desktop app.
    pub summary: String,
    /// A download of a model the user named from Hugging Face: a newer version can be asked for.
    #[serde(default)]
    pub named: bool,
    /// What follows when it is deleted while in use (`Instead::before`).
    #[serde(default)]
    pub instead: Option<String>,
}

impl Entry {
    /// What to ask before it is deleted: nothing when it is not in use, or when `said`, what the
    /// user has been shown and said yes to, holds what follows.
    pub fn ask_first(&self, said: &str) -> Option<String> {
        let what = self.instead.as_deref().filter(|w| !said.contains(w))?;
        Some(format!("{} {what}", t!("models.confirm", "model" => self.name.as_str())))
    }

    /// "2026-10-08", or "not used yet".
    pub fn used_text(&self) -> String {
        match self.used {
            Some(s) => t!("models.used", "date" => date(s)),
            None => t!("models.never_used"),
        }
    }

    /// One line about it: what it is for, its size, whether it is in use and loaded.
    pub fn line(&self) -> String {
        let what = match self.what {
            For::Meaning => t!("models.for_meaning"),
            For::Ask => t!("models.for_ask"),
            For::Transcripts => t!("models.for_transcripts"),
            For::Leftover => self.note.clone().unwrap_or_default(),
        };
        let mut parts = vec![
            what,
            crate::settings::human(self.bytes),
            if self.in_use {
                t!("models.in_use")
            } else {
                t!("models.not_in_use")
            },
        ];
        parts.push(match &self.loaded {
            Some((at, bytes)) => {
                t!("models.loaded", "where" => at, "size" => crate::settings::human(*bytes))
            }
            None => t!("models.not_loaded"),
        });
        parts.push(self.used_text());
        parts.join(" · ")
    }
}

/// The date of `secs` since 1970, here.
fn date(secs: u64) -> String {
    crate::clock::local(secs.min(jiff::Timestamp::MAX.as_second() as u64) as i64, "%Y-%m-%d").unwrap_or_default()
}

/// Where the built-in models are kept: the cache folder's `models`.
pub fn folder() -> Option<PathBuf> {
    Some(crate::helper::folder()?.join("models"))
}

/// The file whose time says when a model was last used.
const USED: &str = ".last-used";

/// Note that the model in `dir` was used now.
pub(crate) fn used(dir: &Path) {
    let _ = std::fs::write(dir.join(USED), "");
}

/// What is loaded in the search helper: the chat
/// model's id and whether on a Mac's GPU; where the embedding model runs, when it does.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Loaded {
    pub chat: Option<(String, bool)>,
    pub meaning: Option<crate::meaning::Runs>,
}

/// Every built-in model on the disk, those in use first.
pub fn list(cfg: &SearchConfig, loaded: &Loaded) -> Vec<Entry> {
    folder()
        .map(|d| list_in(&d, cfg, loaded))
        .unwrap_or_default()
}

/// The models in `dir`.
fn list_in(dir: &Path, cfg: &SearchConfig, loaded: &Loaded) -> Vec<Entry> {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return vec![];
    };
    // Every setting that names a chat model, as its model's own key: a file's address typed by
    // hand names the same model.
    let in_use_keys = [model_key(&cfg.ask_model), model_key(&cfg.ask_code_model)];
    let in_use = |key: String| in_use_keys.iter().flatten().any(|k| *k == key);
    let where_ = |metal: bool| {
        if metal {
            t!("meaning.on_metal")
        } else {
            t!("meaning.on_cpu")
        }
    };
    let mut out: Vec<Entry> = rd
        .flatten()
        .map(|e| {
            let path = e.path();
            let id = e.file_name().to_string_lossy().into_owned();
            let bytes = crate::fs::dir_size(&path).0;
            let used = std::fs::metadata(path.join(USED))
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_secs());
            let mut entry = Entry {
                id: id.clone(),
                name: id.clone(),
                what: For::Leftover,
                note: None,
                folder: path.clone(),
                bytes,
                used,
                in_use: false,
                loaded: None,
                summary: String::new(),
                named: false,
                instead: None,
            };
            if id == crate::transcribe::FOLDER {
                entry.name = "Whisper".into();
                entry.what = For::Transcripts;
                entry.in_use = cfg.whisper;
            } else if id == crate::meaning::folder_name() {
                entry.name = crate::meaning::MODEL.into();
                if crate::meaning::installed_in(&path) {
                    entry.what = For::Meaning;
                    entry.in_use = cfg.meaning && cfg.meaning_engine == "builtin" && cfg.meaning_builtin.trim().is_empty();
                    entry.loaded = loaded
                        .meaning
                        .as_ref()
                        .filter(|_| entry.in_use)
                        .map(|r| (r.text(), crate::meaning::size()));
                } else {
                    entry.note = Some(t!("models.unfinished"));
                }
            } else if let Some(m) = crate::chat::MODELS.iter().find(|m| m.folder_name() == id) {
                entry.name = m.name.to_string();
                if m.installed_in(&path) {
                    entry.what = For::Ask;
                    entry.in_use = in_use(m.key());
                    entry.loaded = loaded
                        .chat
                        .as_ref()
                        .filter(|(id, _)| *id == m.id)
                        .map(|(_, metal)| (where_(*metal), m.size()));
                } else {
                    entry.note = Some(t!("models.unfinished"));
                }
            } else if id.starts_with(crate::hub_models::EMBED) {
                // A model for search by meaning the user named: the settings name its revision,
                // and a newer download beside it is used only once they do.
                match crate::hub_models::whole(&path) {
                    Some(r) => {
                        entry.named = true;
                        entry.name = format!("{}@{}", r.repo, r.short());
                        entry.what = For::Meaning;
                        // The default one is in use when no other is named; a named one when the settings name its revision.
                        entry.in_use = cfg.meaning && cfg.meaning_engine == "builtin"
                            && crate::hub_models::Embedding::parse(&cfg.meaning_builtin).ok().filter(|_| !cfg.meaning_builtin.trim().is_empty())
                                .and_then(|n| crate::hub_models::embedding_in(dir, &n)).is_some_and(|(d, _)| d == path);
                        entry.loaded = loaded.meaning.as_ref().filter(|_| entry.in_use).map(|r2| (r2.text(), r.memory));
                    }
                    None => entry.note = Some(t!("models.unfinished")),
                }
            } else if id.starts_with(crate::hub_models::WHISPER) {
                // A Whisper model the user named: the newest download is the one used.
                match crate::hub_models::whole(&path) {
                    Some(r) => {
                        entry.named = true;
                        let file = r.weights().name.clone();
                        entry.name = format!("{}/{file}", r.repo);
                        let newest = crate::hub_models::whisper_in(&dir, &r.repo, &file).is_some_and(|(d, _)| d == path);
                        if newest {
                            entry.what = For::Transcripts;
                            entry.in_use = cfg.whisper && crate::hub_models::whisper_name(&cfg.whisper_model).is_ok_and(|(repo, f)| repo.eq_ignore_ascii_case(&r.repo) && f == file);
                        } else {
                            entry.note = Some(t!("models.older"));
                        }
                    }
                    None => entry.note = Some(t!("models.unfinished")),
                }
            } else if id.starts_with(crate::chat_hub::FOLDER) {
                // A model the user named: the newest download is the one used, an older one
                // stays until it is deleted.
                match crate::chat_hub::whole(&path) {
                    Some(r) => {
                        entry.named = true;
                        let m = crate::chat::Model::named(r.gguf.repo, r.gguf.name);
                        entry.name = m.name.to_string();
                        if m.folder().as_deref() == Some(path.as_path()) {
                            entry.what = For::Ask;
                            entry.in_use = in_use(m.key());
                            entry.loaded = loaded
                                .chat
                                .as_ref()
                                .filter(|(id, _)| *id == m.id)
                                .map(|(_, metal)| (where_(*metal), m.size()));
                        } else {
                            entry.note = Some(t!("models.older"));
                        }
                    }
                    None => entry.note = Some(t!("models.unfinished")),
                }
            } else {
                // A folder of another revision is named as its model, with eight other characters.
                let stem = id.rsplit_once('-').map_or(id.as_str(), |(s, _)| s);
                let older = crate::chat::MODELS
                    .iter()
                    .find(|m| m.id == stem)
                    .map(|m| m.name.as_ref())
                    .or((stem == crate::meaning::MODEL).then_some(crate::meaning::MODEL));
                entry.note = Some(match older {
                    Some(name) => {
                        entry.name = name.into();
                        t!("models.older")
                    }
                    None => t!("models.other"),
                });
            }
            entry.summary = entry.line();
            entry.instead = instead(cfg, &entry).map(|i| i.before);
            entry
        })
        .collect();
    out.sort_by_key(|e| (!e.in_use, e.what == For::Leftover, e.name.clone()));
    out
}

/// The key of the model a setting names, as the model's own (`None` when it names none).
fn model_key(setting: &str) -> Option<String> {
    (!setting.is_empty()).then(|| crate::chat::of(setting).map_or_else(|| setting.to_string(), |m| m.key()))
}

/// The key of the built-in chat model whose download `entry` is.
fn entry_key(entry: &Entry) -> Option<String> {
    crate::chat::MODELS
        .iter()
        .find(|m| m.name == entry.name)
        .map(|m| m.key())
        .or_else(|| named_of(entry).map(|m| m.key()))
}

/// Bytes the models not in use take: what "Delete all not in use" frees.
pub fn unused_bytes(entries: &[Entry]) -> u64 {
    entries.iter().filter(|e| !e.in_use).map(|e| e.bytes).sum()
}

/// What deleting a model in use does to the settings.
pub struct Instead {
    /// The options to save.
    pub changes: serde_json::Map<String, serde_json::Value>,
    /// What follows, said before anything is deleted or saved.
    pub before: String,
    /// The same once it is done.
    pub after: String,
}

/// What deleting `entry` does to the settings, when it is in use. Another built-in model that is
/// downloaded may take over for Ask; a server's never does, since it would be sent the text of
/// the user's files: only the user chooses one.
pub fn instead(cfg: &SearchConfig, entry: &Entry) -> Option<Instead> {
    if !entry.in_use {
        return None;
    }
    let model = entry.name.as_str();
    let mut changes = serde_json::Map::new();
    let (before, after) = match entry.what {
        For::Ask => {
            let now = |next: &str| {
                let next = crate::chat::shown(next);
                (t!("models.delete_ask_now", "next" => next.as_str()), t!("models.deleted_ask_now", "model" => model, "next" => next.as_str()))
            };
            // The model for code goes back to Ask's own when it is this one.
            let key = entry_key(entry);
            if key.is_some() && key == model_key(&cfg.ask_code_model) {
                changes.insert("ask_code_model".into(), String::new().into());
                if cfg.ask_model.is_empty() {
                    return Some(Instead { changes, before: t!("models.delete_ask_off"), after: t!("models.delete_ask_off") });
                }
                if key != model_key(&cfg.ask_model) {
                    let before = code_goes(cfg);
                    return Some(Instead { changes, after: before.clone(), before });
                }
            }
            // The recommended one, if it is at hand, else another built-in one downloaded.
            let next = crate::setup::recommend_ask(cfg, None);
            let next = match crate::chat::of(&next) {
                Some(m) if m.key() == cfg.ask_model || !m.installed() => crate::chat::MODELS
                    .iter()
                    .rev()
                    .find(|m| {
                        m.key() != cfg.ask_model
                            && m.installed()
                            && crate::chat::fitting(crate::setup::ram_gb()).any(|f| f.id == m.id)
                    })
                    .map(|m| m.key())
                    .unwrap_or_default(),
                _ => next,
            };
            changes.insert("ask_model".into(), next.clone().into());
            if next.is_empty() { (t!("models.delete_ask_off"), t!("models.deleted_ask_off", "model" => model)) } else { now(&next) }
        }
        // Off, not another model: that would read every file again. The vectors stay.
        For::Meaning => {
            changes.insert("search_meaning".into(), false.into());
            (t!("models.delete_meaning_off"), t!("models.deleted_meaning_off", "model" => model))
        }
        For::Transcripts => {
            changes.insert("search_whisper".into(), false.into());
            (t!("models.delete_whisper_off"), t!("models.deleted_whisper_off"))
        }
        For::Leftover => return None,
    };
    Some(Instead { changes, before, after })
}

/// Where questions about code go without a model of their own: to Ask's, and which server gets
/// them when that one leaves this machine, which the code did not so far.
fn code_goes(cfg: &SearchConfig) -> String {
    let now = t!("models.delete_code_now", "next" => crate::chat::shown(&cfg.ask_model));
    match crate::settings::leaves_said(cfg, "ask_model") {
        Some(sent) => format!("{now} {sent}"),
        None => now,
    }
}

/// What deleting every built-in chat model does to the settings, when Ask or its questions about
/// code use one: no other built-in one is left to take over.
pub fn instead_of_chat(cfg: &SearchConfig) -> Option<Instead> {
    let built_in = |m: &str| !m.is_empty() && crate::chat::of(m).is_some();
    let (ask, code) = (built_in(&cfg.ask_model), built_in(&cfg.ask_code_model));
    if !ask && !code {
        return None;
    }
    let mut changes = serde_json::Map::new();
    if ask {
        changes.insert("ask_model".into(), String::new().into());
    }
    if code {
        changes.insert("ask_code_model".into(), String::new().into());
    }
    let before = if ask || cfg.ask_model.is_empty() { t!("models.delete_ask_off") } else { code_goes(cfg) };
    Some(Instead { changes, after: before.clone(), before })
}

/// The entry `name` names: its folder's name, its model's id or `ask_model`, or its name.
pub fn find<'a>(entries: &'a [Entry], name: &str) -> Option<&'a Entry> {
    let n = name
        .trim()
        .trim_start_matches(crate::chat::PREFIX)
        .to_lowercase();
    // A suggestion by its id, a named model by `owner/repo/file.gguf`.
    let id_of = |e: &Entry| {
        crate::chat::MODELS
            .iter()
            .find(|m| m.name == e.name)
            .map(|m| m.id.to_lowercase())
            .or_else(|| crate::chat_hub::whole(&e.folder).map(|r| format!("{}/{}", r.gguf.repo, r.gguf.name).to_lowercase()))
    };
    entries
        .iter()
        .find(|e| e.id.to_lowercase() == n)
        .or_else(|| {
            entries.iter().find(|e| {
                e.what != For::Leftover
                    && (e.name.to_lowercase() == n || id_of(e).as_deref() == Some(n.as_str()))
            })
        })
}

/// The model a user named whose download `entry` is (the one in use or an older one).
pub fn named_of(entry: &Entry) -> Option<crate::chat::Model> {
    let r = crate::chat_hub::whole(&entry.folder)?;
    Some(crate::chat::Model::named(r.gguf.repo, r.gguf.name))
}

/// Download a newer version of the named model whose download `entry` is, beside the ones
/// there: what was done, in words. Only when the user asks: nothing is checked by itself.
pub fn update(entry: &Entry, p: &crate::meaning::Progress) -> Result<String, String> {
    let id = entry.id.as_str();
    // A model for search by meaning: downloaded beside, never switched to: the settings name
    // the revision in use, and choosing another is the change that says what is read again.
    if id.starts_with(crate::hub_models::EMBED) {
        let r = crate::hub_models::whole(&entry.folder).ok_or_else(|| t!("models.no_newer_kind", "model" => entry.name.as_str()))?;
        let (_, got) = crate::hub_models::download_embedding(&r.repo, true, p).map_err(|e| e.to_string())?;
        return Ok(if got.revision == r.revision { t!("models.newest", "model" => entry.name.as_str()) } else { t!("models.updated_embed", "model" => r.repo.as_str(), "revision" => got.short()) });
    }
    if id.starts_with(crate::hub_models::WHISPER) {
        let r = crate::hub_models::whole(&entry.folder).ok_or_else(|| t!("models.no_newer_kind", "model" => entry.name.as_str()))?;
        let file = r.weights().name.clone();
        let (_, got) = crate::hub_models::download_whisper(&r.repo, &file, true, p).map_err(|e| e.to_string())?;
        return Ok(if got.revision == r.revision { t!("models.newest", "model" => entry.name.as_str()) } else { t!("models.updated", "model" => entry.name.as_str()) });
    }
    let m = named_of(entry).ok_or_else(|| t!("models.no_newer_kind", "model" => entry.name.as_str()))?;
    match m.download_newer(p) {
        Ok(true) => Ok(t!("models.updated", "model" => m.name)),
        Ok(false) => Ok(t!("models.newest", "model" => m.name)),
        Err(e) => Err(e.to_string()),
    }
}

/// What the apps say after `helper::Client::unload` gave `now`.
pub fn unloaded_text(model: &str, now: bool) -> String {
    if now { t!("models.unloaded", "model" => model) } else { t!("models.unloads_after", "model" => model) }
}

/// Delete a model's folder; a chat model is let go of first, in the helper.
pub fn delete(entry: &Entry, helper: &crate::helper::Client) -> std::io::Result<()> {
    if entry.what == For::Ask {
        helper.unload_for_delete();
    }
    remove_dir(&entry.folder)
}

/// Delete a folder and all in it; one that is not there is no error. A chat model's file goes
/// first: Windows deletes none that is in use (a long answer still holds it, mapped), and then
/// the model stays whole.
pub(crate) fn remove_dir(dir: &std::path::Path) -> std::io::Result<()> {
    fn weights(dir: &std::path::Path) -> std::io::Result<()> {
        for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let (path, kind) = (e.path(), e.file_type()?);
            if kind.is_dir() {
                weights(&path)?;
            } else if path.extension().is_some_and(|x| x.eq_ignore_ascii_case("gguf")) {
                std::fs::remove_file(path)?;
            }
        }
        Ok(())
    }
    // A link to a folder elsewhere: the link alone goes, never what is behind it.
    if dir.symlink_metadata().is_ok_and(|m| m.is_dir()) {
        weights(dir)?;
    }
    match std::fs::remove_dir_all(dir) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A model's folder goes with all in it; where it is a link to the user's own folder, that
    /// folder and its models stay.
    #[cfg(unix)]
    #[test]
    fn deleting_a_linked_model_leaves_what_it_leads_to() {
        let dir = std::env::temp_dir().join(format!("coxswain-models-link-{}", std::process::id()));
        let (own, model) = (dir.join("own"), dir.join("model"));
        for d in [own.join("deep"), model.join("deep")] {
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join("m.gguf"), b"x").unwrap();
        }
        for to in [model.join("linked"), dir.join("link")] {
            std::os::unix::fs::symlink(&own, to).unwrap();
        }
        remove_dir(&model).unwrap();
        let _ = remove_dir(&dir.join("link"));
        assert!(!model.exists() && own.join("deep/m.gguf").exists());
        remove_dir(&dir.join("nothing")).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Models of this revision, an unfinished download and an older revision, in a cache of a
    /// test's own: each is named, the leftovers are not in use, and a name finds its entry.
    #[test]
    fn the_models_on_the_disk_are_listed() {
        let dir = std::env::temp_dir().join(format!("coxswain-models-{}", std::process::id()));
        let small = &crate::chat::MODELS[0];
        let chat = dir.join(small.folder_name());
        std::fs::create_dir_all(&chat).unwrap();
        // Unfinished: a part of the weights.
        std::fs::write(chat.join("Qwen3-1.7B-Q4_K_M.gguf.part"), vec![0u8; 1000]).unwrap();
        let old = dir.join("qwen3-14b-0123abcd");
        std::fs::create_dir_all(&old).unwrap();
        std::fs::write(old.join("weights.gguf"), vec![0u8; 5000]).unwrap();
        used(&old);
        let cfg = SearchConfig {
            ask_model: small.key(),
            ..SearchConfig::default()
        };
        let all = list_in(&dir, &cfg, &Loaded::default());
        assert_eq!(all.len(), 2, "{all:?}");
        let e = find(&all, "qwen3-14b-0123abcd").unwrap();
        assert_eq!(
            (e.name.as_str(), e.what, e.in_use, e.bytes),
            ("Qwen3 14B", For::Leftover, false, 5000)
        );
        assert!(e.used.is_some() && e.note.as_deref() == Some(t!("models.older").as_str()));
        let e = all.iter().find(|e| e.folder == chat).unwrap();
        assert_eq!(
            (e.what, e.in_use),
            (For::Leftover, false),
            "an unfinished download is not in use"
        );
        assert_eq!(unused_bytes(&all), 6000);
        assert!(instead(&cfg, e).is_none());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A model for the vectors and a Whisper model the user named are listed with their
    /// repository: the vectors' model in use only at the revision the settings name, a newer
    /// download beside it not in use, a Whisper model older than the newest one an older version.
    #[test]
    fn named_models_for_the_vectors_and_whisper_are_listed() {
        let dir = std::env::temp_dir().join(format!("coxswain-models-named-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let make = |folder: &str, repo: &str, rev: &str, file: &str, at: u64| {
            let d = dir.join(folder);
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join(file), b"0123456789").unwrap();
            let r = crate::hub_models::Record {
                repo: repo.into(),
                revision: rev.into(),
                files: vec![crate::chat_hub::Fetched { repo: repo.into(), revision: rev.into(), name: file.into(), sha256: "00".into(), len: 10 }],
                dims: 8,
                pooling: crate::hub_models::Pooling::Mean,
                query: String::new(),
                passage: String::new(),
                tokens: 32,
                memory: 0,
                cost: 1.0,
                downloaded: at,
            };
            std::fs::write(d.join(crate::chat_hub::RECORD), serde_json::to_vec(&r).unwrap()).unwrap();
            d
        };
        let (e1, e2) = (make("hfe--org--bge--aaaaaaaa", "org/bge", "aaaaaaaa11", "model.safetensors", 1), make("hfe--org--bge--bbbbbbbb", "org/bge", "bbbbbbbb22", "model.safetensors", 2));
        let (w1, w2) = (make("hfw--org--w--ggml-x.bin--aaaaaaaa", "org/w", "aaaaaaaa11", "ggml-x.bin", 1), make("hfw--org--w--ggml-x.bin--bbbbbbbb", "org/w", "bbbbbbbb22", "ggml-x.bin", 2));
        let cfg = SearchConfig { meaning: true, whisper: true, meaning_builtin: "org/bge@aaaaaaaa".into(), whisper_model: "org/w/ggml-x.bin".into(), ..SearchConfig::default() };
        let all = list_in(&dir, &cfg, &Loaded::default());
        let of = |f: &PathBuf| all.iter().find(|e| &e.folder == f).unwrap();
        assert_eq!((of(&e1).what, of(&e1).in_use, of(&e1).name.as_str()), (For::Meaning, true, "org/bge@aaaaaaaa"), "{all:?}");
        assert_eq!((of(&e2).what, of(&e2).in_use), (For::Meaning, false), "a newer download is not in use until the settings name it");
        assert_eq!((of(&w2).what, of(&w2).in_use, of(&w2).name.as_str()), (For::Transcripts, true, "org/w/ggml-x.bin"));
        assert_eq!(of(&w1).what, For::Leftover, "the older Whisper download");
        assert!(all.iter().filter(|e| e.named).count() == 4);
        // Chosen by the settings, the newer revision is the one in use.
        let cfg = SearchConfig { meaning_builtin: "org/bge@bbbbbbbb".into(), ..cfg };
        let all = list_in(&dir, &cfg, &Loaded::default());
        assert_eq!(all.iter().find(|e| e.folder == e2).unwrap().instead, Some(t!("models.delete_meaning_off")), "said on the list already");
        assert!(all.iter().find(|e| e.folder == e2).unwrap().in_use && !all.iter().find(|e| e.folder == e1).unwrap().in_use);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A built-in model set as Ask's model for code is in use too: "delete all not in use"
    /// keeps it, and deleting it by hand gives code questions back to Ask's own model.
    #[test]
    fn the_model_for_code_is_in_use() {
        let dir = std::env::temp_dir().join(format!("coxswain-models-code-{}", std::process::id()));
        let (small, other) = (&crate::chat::MODELS[0], &crate::chat::MODELS[1]);
        let folder = dir.join(small.folder_name());
        std::fs::create_dir_all(&folder).unwrap();
        // Its files at their sizes, sparse: nothing is written.
        for f in small.pins() {
            std::fs::File::create(folder.join(f.name)).unwrap().set_len(f.len).unwrap();
        }
        let cfg = SearchConfig {
            ask_model: other.key(),
            ask_code_model: small.key(),
            ..SearchConfig::default()
        };
        let all = list_in(&dir, &cfg, &Loaded::default());
        let e = all.iter().find(|e| e.folder == folder).unwrap();
        assert_eq!((e.what, e.in_use), (For::Ask, true), "{all:?}");
        assert_eq!(unused_bytes(&all), 0);
        let Instead { changes, after: said, .. } = instead(&cfg, e).unwrap();
        assert_eq!(changes.get("ask_code_model").and_then(|v| v.as_str()), Some(""));
        assert!(!changes.contains_key("ask_model"), "{changes:?}");
        assert_eq!(said, t!("models.delete_code_now", "next" => crate::chat::shown(&cfg.ask_model)));
        // Ask's own is a server's: where the code then goes is said before.
        let before = |model: &str, url: &str| {
            let on = SearchConfig { ask_model: model.into(), ask_url: url.into(), ask_engine: "ollama".into(), ..cfg.clone() };
            instead(&on, e).unwrap().before
        };
        let goes = |model: &str| t!("models.delete_code_now", "next" => model);
        assert_eq!(before("m", "http://box:8080/v1"), format!("{} {}", goes("m"), t!("settings.ask_remote", "host" => "box:8080")));
        // A stand-in for an Ollama here: a cloud model's questions end at ollama.com, a model of
        // its own stays, and one it does not list may leave.
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let here = format!("http://{}", server.local_addr().unwrap());
        std::thread::spawn(move || {
            use std::io::{Read, Write};
            let (mut c, _) = server.accept().unwrap();
            let _ = c.read(&mut [0u8; 4096]);
            let body = r#"{"models":[{"name":"mine:latest","remote_host":"https://ollama.com:443"},{"name":"own:latest"}]}"#;
            let _ = write!(c, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
        });
        // Its list asked for as the app does, and noted: in tests no server is asked by itself.
        let listed = crate::settings::ask_ollama_tags(&here, crate::test_limit(std::time::Duration::from_secs(5)));
        crate::settings::note_ollama_tags(&here, listed);
        let cloud = before("mine", &here);
        assert!(cloud.contains("ollama.com") && !cloud.contains("127.0.0.1") && cloud != format!("{} {}", goes("mine"), t!("settings.ask_remote_maybe")), "{cloud}");
        assert_eq!(before("own", &here), goes("own"), "nothing leaves: no warning");
        assert_eq!(before("new", &here), format!("{} {}", goes("new"), t!("settings.ask_remote_maybe")));
        let off = SearchConfig { ask_model: String::new(), ..cfg.clone() };
        assert_eq!(instead(&off, e).unwrap().before, t!("models.delete_ask_off"));
        // Neither setting names it: not in use.
        let cfg = SearchConfig { ask_model: other.key(), ..SearchConfig::default() };
        assert!(!list_in(&dir, &cfg, &Loaded::default()).iter().any(|e| e.in_use));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Deleting the chat model in use turns Ask to another one downloaded, or off.
    #[test]
    fn deleting_the_model_in_use_says_what_comes_instead() {
        let e = Entry {
            id: "x".into(),
            name: "Qwen3 14B".into(),
            what: For::Ask,
            note: None,
            folder: PathBuf::new(),
            bytes: 0,
            used: None,
            in_use: true,
            loaded: None,
            summary: String::new(),
            named: false,
            instead: None,
        };
        let cfg = SearchConfig {
            ask_model: "builtin:qwen3-14b".into(),
            ..SearchConfig::default()
        };
        let Instead { changes, before, after: said } = instead(&cfg, &e).unwrap();
        assert!(
            changes["ask_model"]
                .as_str()
                .is_some_and(|m| m != "builtin:qwen3-14b"),
            "{changes:?}"
        );
        assert!(said.contains("Qwen3 14B"), "{said}");
        // Asked with what follows, until that has been shown.
        let e = Entry { instead: Some(before.clone()), ..e };
        assert_eq!(e.ask_first(""), Some(format!("{} {before}", t!("models.confirm", "model" => "Qwen3 14B"))));
        assert_eq!(e.ask_first(&e.ask_first("").unwrap()), None);
        assert!(e.ask_first("Something else follows.").is_some(), "what follows has changed: asked again");
        let meaning = Entry {
            what: For::Meaning,
            ..e
        };
        let Instead { changes, before, .. } = instead(&cfg, &meaning).unwrap();
        assert_eq!(serde_json::Value::from(changes), serde_json::json!({ "search_meaning": false }), "off, and no other model put in its place");
        assert_eq!(before, t!("models.delete_meaning_off"));
    }

    /// All built-in chat models deleted: Ask is off, or the code goes to Ask's own on a server,
    /// which is said, and no setting names a model that is gone.
    #[test]
    fn deleting_every_chat_model_says_what_follows() {
        let cfg = |ask: &str, code: &str| SearchConfig { ask_model: ask.into(), ask_code_model: code.into(), ask_url: "http://box:8080/v1".into(), ask_engine: "openai".into(), ..SearchConfig::default() };
        let (a, b) = (crate::chat::MODELS[0].key(), crate::chat::MODELS[1].key());
        assert!(instead_of_chat(&cfg("", "")).is_none() && instead_of_chat(&cfg("m", "n")).is_none(), "none in use");
        let both = instead_of_chat(&cfg(&a, &b)).unwrap();
        assert_eq!((both.before, serde_json::Value::from(both.changes)), (t!("models.delete_ask_off"), serde_json::json!({ "ask_model": "", "ask_code_model": "" })));
        let code = instead_of_chat(&cfg("m", &b)).unwrap();
        assert_eq!(serde_json::Value::from(code.changes), serde_json::json!({ "ask_code_model": "" }));
        assert!(code.before.contains("box:8080"), "{}", code.before);
    }
}
