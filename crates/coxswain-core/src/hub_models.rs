//! The other built-in models the user names: a model for search by meaning (a BERT model in
//! safetensors) and a Whisper model (a whisper.cpp `ggml` file), from Hugging Face or the mirror
//! set in Settings. Nothing about them is written into Coxswain: the Hub's listing says which
//! revision is newest and each file's length and SHA-256, and the files' own headers say what
//! they are. It reuses `chat_hub`'s listing, folders, record and download.
//!
//! Each download goes into a folder of its own, named by the model and the first eight characters
//! of its revision, so a newer version never replaces an older one. For the vectors' model that
//! matters most: the settings name the revision (`owner/repository@1a2b3c4d`), so downloading a
//! newer version changes nothing until the user chooses it, and choosing it is the change that
//! says first what is read again. A Whisper model has no such cost: the newest download is used.
//!
//! Model files come from strangers. Every header is read within bounds before the download, and
//! again when the model is loaded; sizes are checked against sane ranges and the memory the
//! model would need against this machine's.

use std::io::{self, Read};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::chat_hub::{self, Fetched, HubFile, RECORD};
use crate::meaning::{Pinned, Progress};
use crate::t;

/// The start of the folders of models for search by meaning.
pub const EMBED: &str = "hfe--";
/// The start of the folders of Whisper models.
pub const WHISPER: &str = "hfw--";

/// The lock of a download under way, in its folder.
const LOCK: &str = ".lock";

/// The files of a model for search by meaning that must be in its repository.
const CONFIG: &str = "config.json";
const TOKENIZER: &str = "tokenizer.json";
const WEIGHTS: &str = "model.safetensors";
/// What sentence-transformers repositories say beside them; each is optional.
const POOLING: &str = "1_Pooling/config.json";
const MODULES: &str = "modules.json";
const PROMPTS: &str = "config_sentence_transformers.json";

/// The most a file the checks read may be: the small ones, a tokenizer, a weights' header.
const MOST_SMALL: u64 = 1 << 20;
const MOST_TOKENIZER: u64 = 64 << 20;
const MOST_SAFETENSORS_HEADER: u64 = 16 << 20;
/// The fewest positions a model for search by meaning can have.
const LEAST_POSITIONS: usize = 8;
/// How many times the weights' header is read before it is refused: once, then once more at
/// the length it says (and a third time should it say another length).
const HEADER_READS: usize = 3;

/// How a model's token vectors become the passage's.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Pooling {
    /// The mean over the words (the e5 models).
    Mean,
    /// The first token's (the bge models).
    Cls,
}

/// What a download is: its files, and what their headers say that the choices need before the
/// model is loaded.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Record {
    pub repo: String,
    pub revision: String,
    /// The weights first, then the files that go with them.
    pub files: Vec<Fetched>,
    /// Numbers per vector; 0 for a Whisper model.
    #[serde(default)]
    pub dims: usize,
    #[serde(default = "Pooling::mean")]
    pub pooling: Pooling,
    /// What the model wants in front of a question and of a passage.
    #[serde(default)]
    pub query: String,
    #[serde(default)]
    pub passage: String,
    /// Tokens of a passage the model reads.
    #[serde(default)]
    pub tokens: usize,
    /// Bytes of memory it takes when it runs.
    #[serde(default)]
    pub memory: u64,
    /// Whisper: the work a second of sound takes, against the tiny model's.
    #[serde(default)]
    pub cost: f64,
    /// When it was downloaded, in milliseconds since 1970.
    pub downloaded: u64,
}

impl Pooling {
    fn mean() -> Pooling {
        Pooling::Mean
    }
}

impl Record {
    /// The weights' file.
    pub fn weights(&self) -> &Fetched {
        &self.files[0]
    }

    /// Bytes of all its files.
    pub fn bytes(&self) -> u64 {
        self.files.iter().fold(0, |a, f| a.saturating_add(f.len))
    }

    /// The first eight characters of its revision: what the settings and the folder carry.
    pub fn short(&self) -> &str {
        &self.revision[..8]
    }
}

/// The record of the download in `dir`, when it is whole: its record read, its files there at
/// their lengths.
pub fn whole(dir: &Path) -> Option<Record> {
    let bytes = std::fs::read(dir.join(RECORD)).ok().filter(|b| b.len() <= 1 << 20)?;
    let r: Record = serde_json::from_slice(&bytes).ok()?;
    let sane = r.revision.len() >= 8 && r.revision.is_char_boundary(8) && !r.files.is_empty();
    (sane && r.files.iter().all(|f| std::fs::metadata(dir.join(&f.name)).is_ok_and(|m| m.len() == f.len))).then_some(r)
}

/// A model for search by meaning, as the settings name it: `owner/repository@1a2b3c4d`, the
/// repository and the first eight characters of the revision.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Embedding {
    pub repo: String,
    pub revision: Option<String>,
}

impl Embedding {
    /// What the user typed or the settings hold: `owner/repository`, a page's address, either
    /// with `@revision` (eight characters or more of it) after.
    pub fn parse(input: &str) -> Result<Embedding, String> {
        let bad = || t!("models.hub_bad_name", "name" => input.trim(), "want" => "owner/repository");
        let (name, revision) = match input.trim().rsplit_once('@') {
            Some((n, r)) => (n, Some(r.trim())),
            None => (input.trim(), None),
        };
        let revision = match revision {
            Some(r) if r.len() >= 8 && r.chars().all(|c| c.is_ascii_hexdigit()) => Some(r[..8].to_lowercase()),
            Some(_) => return Err(bad()),
            None => None,
        };
        let n = chat_hub::Name::parse_as(name, None).map_err(|()| bad())?;
        Ok(Embedding { repo: n.repo, revision })
    }

    /// As the settings hold it.
    pub fn key(&self) -> String {
        match &self.revision {
            Some(r) => format!("{}@{r}", self.repo),
            None => self.repo.clone(),
        }
    }
}

/// The start of the folders of a model for search by meaning: `hfe--owner--name--`.
pub fn embed_prefix(repo: &str) -> String {
    format!("{EMBED}{}--", repo.replace('/', "--"))
}

/// The start of the folders of a Whisper model: `hfw--owner--name--file.bin--`.
pub fn whisper_prefix(repo: &str, file: &str) -> String {
    format!("{WHISPER}{}--{}--", repo.replace('/', "--"), file.replace('/', "--"))
}

/// Every whole download of the folders that start with `prefix` (and eight characters of a
/// revision, nothing more), each with its folder, for `repo`'s `file` when it is one. The name's
/// case does not count, as on the Hub: the settings may hold it as it was typed, the folder and
/// the record as the Hub spells it, or the other way round.
fn downloads(models: &Path, prefix: &str, repo: &str, file: Option<&str>) -> Vec<(PathBuf, Record)> {
    let Ok(rd) = std::fs::read_dir(models) else { return vec![] };
    rd.flatten()
        .filter(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let rev = name.get(..prefix.len()).filter(|start| start.eq_ignore_ascii_case(prefix)).map(|_| &name[prefix.len()..]);
            rev.is_some_and(|rev| rev.len() == 8 && rev.chars().all(|c| c.is_ascii_alphanumeric()))
        })
        .filter_map(|e| Some((e.path(), whole(&e.path())?)))
        .filter(|(_, r)| r.repo.eq_ignore_ascii_case(repo) && file.is_none_or(|f| r.weights().name == f))
        .collect()
}

/// The downloads of the model for search by meaning `repo`, newest first.
pub fn embeddings_of(models: &Path, repo: &str) -> Vec<(PathBuf, Record)> {
    let mut v = downloads(models, &embed_prefix(repo), repo, Some(WEIGHTS));
    v.sort_by_key(|(_, r)| std::cmp::Reverse(r.downloaded));
    v
}

/// The download of the model for search by meaning `name` names: the revision it says, or
/// without one the oldest (which a newer download never changes).
pub fn embedding_in(models: &Path, name: &Embedding) -> Option<(PathBuf, Record)> {
    let all = embeddings_of(models, &name.repo);
    match &name.revision {
        Some(rev) => all.into_iter().find(|(_, r)| r.short().eq_ignore_ascii_case(rev)),
        None => all.into_iter().last(),
    }
}

/// The newest download of the Whisper model `repo`'s `file`.
pub fn whisper_in(models: &Path, repo: &str, file: &str) -> Option<(PathBuf, Record)> {
    downloads(models, &whisper_prefix(repo, file), repo, Some(file)).into_iter().max_by_key(|(_, r)| r.downloaded)
}

/// Every whole download of each kind in `models`, with its folder.
pub fn all_in(models: &Path, prefix: &str) -> Vec<(PathBuf, Record)> {
    let Ok(rd) = std::fs::read_dir(models) else { return vec![] };
    rd.flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with(prefix))
        .filter_map(|e| Some((e.path(), whole(&e.path())?)))
        .collect()
}

// ---------------------------------------------------------------- reading what a stranger sent

/// The first `most` bytes of `file` at `revision`, asked for as a range.
fn head(hub: &str, repo: &str, revision: &str, file: &str, most: u64) -> Result<Vec<u8>, String> {
    let url = format!("{hub}/{repo}/resolve/{revision}/{file}");
    let res = chat_hub::agent(hub)
        .get(&url)
        .header("Range", &format!("bytes=0-{}", most.max(1) - 1))
        .call()
        .map_err(|e| crate::meaning::fetch_failed(hub, e).to_string())?;
    if res.status().as_u16() >= 400 {
        return Err(crate::meaning::fetch_failed(hub, format!("HTTP {}", res.status().as_u16())).to_string());
    }
    let mut out = Vec::new();
    res.into_body().into_reader().take(most).read_to_end(&mut out).map_err(|e| crate::meaning::fetch_failed(hub, e).to_string())?;
    Ok(out)
}

/// A small file of the repository: all of it, or none when it is longer than `most`.
fn small(hub: &str, repo: &str, revision: &str, f: &HubFile, most: u64) -> Result<Vec<u8>, String> {
    if f.size > most {
        return Err(t!("models.why_value", "name" => f.name.as_str(), "value" => crate::settings::human(f.size)));
    }
    head(hub, repo, revision, &f.name, f.size.max(1))
}

fn refused(file: &str, why: impl std::fmt::Display) -> String {
    t!("models.hub_refused", "file" => file, "why" => why.to_string())
}

/// What a sentence-transformers repository says of the model's output: how its token vectors
/// are pooled (a model that pools another way, or has a layer after the pooling, is refused),
/// and its prompts.
struct Extras {
    pooling: Pooling,
    prompts: Option<(String, String)>,
}

fn extras(hub: &str, repo: &str, revision: &str, files: &[HubFile]) -> Result<Extras, String> {
    let find = |n: &str| files.iter().find(|f| f.name == n);
    let json = |f: &HubFile| -> Result<serde_json::Value, String> {
        serde_json::from_slice(&small(hub, repo, revision, f, MOST_SMALL).map_err(|e| refused(&f.name, e))?).map_err(|e| refused(&f.name, e))
    };
    if let Some(f) = find(MODULES) {
        // Transformer, Pooling and Normalize are what Coxswain runs; a Dense layer (LaBSE) or any
        // other would change the vectors, which would then not be the model's.
        let m = json(f)?;
        if m.as_array().is_some_and(|a| a.len() > 16) {
            return Err(refused(MODULES, t!("models.why_value", "name" => "modules", "value" => m.as_array().map_or(0, Vec::len))));
        }
        for module in m.as_array().into_iter().flatten() {
            let kind = module["type"].as_str().unwrap_or_default().rsplit('.').next().unwrap_or_default();
            if !["Transformer", "Pooling", "Normalize"].contains(&kind) {
                return Err(refused(MODULES, t!("models.why_layer", "kind" => kind)));
            }
        }
    }
    let pooling = match find(POOLING) {
        None => Pooling::Mean,
        Some(f) => {
            let p = json(f)?;
            let on = |k: &str| p[format!("pooling_mode_{k}")].as_bool().unwrap_or(false);
            let (cls, mean) = (on("cls_token"), on("mean_tokens"));
            let other = ["max_tokens", "mean_sqrt_len_tokens", "weightedmean_tokens", "lasttoken"].iter().any(|k| on(k));
            match (cls, mean, other) {
                (true, false, false) => Pooling::Cls,
                (false, true, false) => Pooling::Mean,
                _ => return Err(refused(POOLING, t!("models.why_pooling"))),
            }
        }
    };
    let prompts = match find(PROMPTS) {
        None => None,
        Some(f) => {
            let v = json(f)?;
            let text = |keys: &[&str]| keys.iter().find_map(|k| v["prompts"][*k].as_str()).filter(|s| s.chars().count() <= 256).map(String::from);
            // Both or neither: a model with only one prompt is one the names below decide.
            text(&["query"]).zip(text(&["document", "passage"]))
        }
    };
    Ok(Extras { pooling, prompts })
}

/// A safetensors file's header, read within bounds: how many values its float tensors hold,
/// and the shape of the word embeddings. Its tensors must lie in the file, none past it.
pub(crate) fn safetensors_values(head: &[u8], file_len: u64) -> Result<(u64, Vec<usize>), String> {
    let n = head.get(..8).map(|b| u64::from_le_bytes(b.try_into().unwrap_or_default())).ok_or("its header is cut off")?;
    if n > MOST_SAFETENSORS_HEADER || n.saturating_add(8) > file_len {
        return Err(format!("a header of {n} bytes"));
    }
    let json = head.get(8..8 + n as usize).ok_or("its header is cut off")?;
    let v: serde_json::Map<String, serde_json::Value> = serde_json::from_slice(json).map_err(|e| e.to_string())?;
    if v.len() > 4096 {
        return Err(format!("{} tensors", v.len()));
    }
    let data = file_len - 8 - n;
    let (mut values, mut words) = (0u64, vec![]);
    let mut ranges = vec![];
    for (name, t) in &v {
        if name == "__metadata__" {
            continue;
        }
        let (size, counted) = match t["dtype"].as_str() {
            Some("F32") => (4, true),
            Some("F16" | "BF16") => (2, true),
            // Position ids and the like, which the model does not read.
            Some("I64") => (8, false),
            Some("I32") => (4, false),
            Some("U8" | "BOOL") => (1, false),
            other => return Err(format!("tensor {name} is {}", other.unwrap_or("of no type"))),
        };
        let shape: Vec<u64> = t["shape"].as_array().ok_or("a tensor without a shape")?.iter().map(|d| d.as_u64().unwrap_or(u64::MAX)).collect();
        if shape.len() > 8 {
            return Err(format!("tensor {name} has {} dimensions", shape.len()));
        }
        let count = shape.iter().try_fold(1u64, |a, &d| a.checked_mul(d)).filter(|c| *c <= 1 << 36).ok_or_else(|| format!("tensor {name}: shape {shape:?}"))?;
        let at = t["data_offsets"].as_array().filter(|a| a.len() == 2).and_then(|a| Some((a[0].as_u64()?, a[1].as_u64()?))).ok_or("a tensor without offsets")?;
        // Its bytes are its values', also of those not counted: a few ids in gigabytes is no model.
        if at.0 > at.1 || at.1 > data || at.1 - at.0 != count.saturating_mul(size) {
            return Err(format!("tensor {name} does not fit in the file"));
        }
        ranges.push(at);
        if counted {
            values = values.saturating_add(count);
        }
        if name.ends_with("embeddings.word_embeddings.weight") {
            words = shape.iter().map(|&d| d as usize).collect();
        }
    }
    // No two tensors share bytes: a thousand over the same megabyte would be read as a thousand.
    ranges.sort_unstable();
    if ranges.windows(2).any(|w| w[1].0 < w[0].1) {
        return Err("tensors share bytes".into());
    }
    // The tensors fill the file: a few small ones in a file of gigabytes is no model, and the
    // download would be the gigabytes.
    let mut end = 0u64;
    for (from, to) in &ranges {
        if *from != end {
            return Err("tensors leave gaps in the file".into());
        }
        end = *to;
    }
    if end != data {
        return Err("the file is longer than its tensors".into());
    }
    Ok((values, words))
}

/// Reads a safetensors file's header through `read` (the first `n` bytes of it) within bounds:
/// a megabyte, then the length it says, a few times at most.
fn weights_header(size: u64, mut read: impl FnMut(u64) -> Result<Vec<u8>, String>) -> Result<(u64, Vec<usize>), String> {
    let mut want = MOST_SMALL.min(size);
    for _ in 0..HEADER_READS {
        let bytes = read(want)?;
        let n = bytes.get(..8).map_or(0, |b| u64::from_le_bytes(b.try_into().unwrap_or_default()));
        if n.saturating_add(8) > want && n <= MOST_SAFETENSORS_HEADER && want < size {
            want = (n + 8).min(size);
            continue;
        }
        return safetensors_values(&bytes, size).map_err(|e| refused(WEIGHTS, t!("models.why_detail", "detail" => e)));
    }
    Err(refused(WEIGHTS, t!("models.why_unreadable")))
}

/// The sizes of a BERT model's `config.json` that candle builds it from, in sane ranges.
fn bert_sane(c: &candle_transformers::models::bert::Config) -> Result<(), String> {
    let range_from = |name: &str, v: usize, least: usize, most: usize| if v < least || v > most { Err(t!("models.why_value", "name" => name, "value" => v)) } else { Ok(()) };
    let range = |name: &str, v: usize, most: usize| range_from(name, v, 1, most);
    range("hidden_size", c.hidden_size, 4096)?;
    range("num_hidden_layers", c.num_hidden_layers, 64)?;
    range("num_attention_heads", c.num_attention_heads, 64)?;
    range("intermediate_size", c.intermediate_size, 16384)?;
    range("vocab_size", c.vocab_size, 1 << 20)?;
    // Fewer than eight positions is no model that reads a passage.
    range_from("max_position_embeddings", c.max_position_embeddings, LEAST_POSITIONS, 8192)?;
    range("type_vocab_size", c.type_vocab_size, 16)?;
    if c.hidden_size % c.num_attention_heads != 0 {
        return Err(t!("models.why_value", "name" => "hidden_size / num_attention_heads", "value" => format!("{} / {}", c.hidden_size, c.num_attention_heads)));
    }
    if c.pad_token_id >= c.vocab_size {
        return Err(t!("models.why_value", "name" => "pad_token_id", "value" => c.pad_token_id));
    }
    Ok(())
}

/// Bytes of memory a BERT model takes: its weights as 32-bit floats (candle converts them), the
/// work of a batch of eight passages of its longest, the tokenizer a few times over.
fn bert_memory(values: u64, c: &candle_transformers::models::bert::Config, tokens: usize, tokenizer_len: u64) -> u64 {
    let (batch, t, h) = (8u64, tokens as u64, c.hidden_size as u64);
    let work = batch * t * (4 * h + c.intermediate_size as u64) + batch * c.num_attention_heads as u64 * t * t;
    values.saturating_mul(4).saturating_add(work.saturating_mul(4)).saturating_add(tokenizer_len.saturating_mul(3))
}

/// What a model's name says it wants in front of a question and of a passage, for the models
/// whose repositories do not say (the e5 models, nomic's): a heuristic of names, as for servers.
pub(crate) fn prefixes_of(model: &str) -> (&'static str, &'static str) {
    let m = model.to_lowercase();
    if m.contains("e5") {
        ("query: ", "passage: ")
    } else if m.contains("nomic-embed") {
        ("search_query: ", "search_document: ")
    } else {
        ("", "")
    }
}

/// Checks a model for search by meaning in `repo` at `revision` against its listing, and reads
/// what it says: nothing of it is trusted before. The record it would have, without hashes
/// (`files` are filled in by the download), and the files to fetch.
pub(crate) fn check_embedding(hub: &str, repo: &str, revision: &str, files: &[HubFile]) -> Result<Checked, String> {
    let get = |n: &str| files.iter().find(|f| f.name == n).cloned().ok_or_else(|| refused(repo, t!("models.why_no_file", "file" => n)));
    let (config, tokenizer, weights) = (get(CONFIG)?, get(TOKENIZER)?, get(WEIGHTS)?);
    if tokenizer.size == 0 || tokenizer.size > MOST_TOKENIZER {
        return Err(refused(TOKENIZER, t!("models.why_value", "name" => TOKENIZER, "value" => crate::settings::human(tokenizer.size))));
    }
    // Weights are in LFS, which lists their SHA-256: without one there is nothing to check them by.
    if weights.sha256.is_none() || weights.size < 16 {
        return Err(t!("models.not_expected", "file" => WEIGHTS));
    }
    let text = small(hub, repo, revision, &config, MOST_SMALL).map_err(|e| refused(CONFIG, e))?;
    let c = bert_config(&text)?;
    let extras = extras(hub, repo, revision, files)?;
    // The weights' header: a megabyte, then what it says it needs.
    let (values, words) = weights_header(weights.size, |want| head(hub, repo, revision, WEIGHTS, want))?;
    words_match(&words, &c)?;
    let tokens = c.max_position_embeddings.min(512);
    let memory = bert_memory(values, &c, tokens, tokenizer.size);
    if !chat_hub::fits_memory(memory, 0, crate::setup::ram_gb()) {
        return Err(chat_hub::too_big(&format!("{repo}"), memory, 0));
    }
    let (query, passage) = extras.prompts.unwrap_or_else(|| {
        let (q, p) = prefixes_of(repo);
        (q.to_string(), p.to_string())
    });
    let record = Record { repo: repo.into(), revision: revision.into(), files: vec![], dims: c.hidden_size, pooling: extras.pooling, query, passage, tokens, memory, cost: 0.0, downloaded: 0 };
    // The small files kept in git have no SHA-256 listed: they are taken as they arrive, and
    // the record says what they were.
    let mut wanted = vec![weights, tokenizer, config];
    wanted.dedup_by(|a, b| a.name == b.name);
    Ok(Checked { record, wanted, config: text, values })
}

/// What `check_embedding` made of a repository: the record, the files to fetch, and the bytes of
/// `config.json` it read, which the kept file must be.
pub(crate) struct Checked {
    pub record: Record,
    pub wanted: Vec<HubFile>,
    pub config: Vec<u8>,
    /// How many values the weights' header says they hold.
    pub values: u64,
}

/// A BERT model's `config.json`, as candle reads it, refused when it is another family or its
/// sizes are outside any real model.
fn bert_config(text: &[u8]) -> Result<candle_transformers::models::bert::Config, String> {
    let c: candle_transformers::models::bert::Config = serde_json::from_slice(text).map_err(|e| refused(CONFIG, t!("models.why_detail", "detail" => e)))?;
    // Only BERT: another family (RoBERTa's positions start after the padding) would give vectors
    // that are not the model's.
    if c.model_type.as_deref() != Some("bert") {
        return Err(refused(CONFIG, match c.model_type.as_deref() {
            Some(other) => t!("models.why_family", "found" => other),
            None => t!("models.why_family_unset"),
        }));
    }
    bert_sane(&c).map_err(|e| refused(CONFIG, e))?;
    Ok(c)
}

/// The word embeddings the weights say, against what `config.json` says.
fn words_match(words: &[usize], c: &candle_transformers::models::bert::Config) -> Result<(), String> {
    if words != [c.vocab_size, c.hidden_size] {
        return Err(refused(WEIGHTS, t!("models.why_words", "words" => format!("{words:?}"), "vocab" => c.vocab_size, "hidden" => c.hidden_size)));
    }
    Ok(())
}

/// The first `n` bytes of a file kept on the disk.
fn head_of(path: &Path, n: u64) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    std::fs::File::open(path).and_then(|f| f.take(n).read_to_end(&mut out)).map_err(|e| e.to_string())?;
    Ok(out)
}

/// The checks of before the download, made again on the files that were kept: `config.json` is
/// the bytes that were checked, and the weights' header says what the config does.
fn verify_embedding(dir: &Path, config: &[u8], checked: u64) -> Result<(), String> {
    let kept = std::fs::read(dir.join(CONFIG)).map_err(|e| refused(CONFIG, e))?;
    if kept != config {
        return Err(refused(CONFIG, t!("models.why_changed")));
    }
    let c = bert_config(&kept)?;
    let weights = dir.join(WEIGHTS);
    let size = std::fs::metadata(&weights).map_err(|e| refused(WEIGHTS, e))?.len();
    let (values, words) = weights_header(size, |n| head_of(&weights, n).map_err(|e| refused(WEIGHTS, e)))?;
    // The memory was reckoned from the values counted before.
    if values != checked {
        return Err(refused(WEIGHTS, t!("models.why_changed")));
    }
    words_match(&words, &c)
}

/// A Whisper file kept on the disk has the header that was checked.
fn verify_whisper(dir: &Path, file: &str) -> Result<(), String> {
    let bytes = head_of(&dir.join(file), 48).map_err(|e| refused(file, e))?;
    caught_header(&bytes).map(|_| ()).map_err(|e| refused(file, e))
}

/// The settings' name (`owner/repository@revision`) of the model for search by meaning the user
/// typed, downloading its newest revision when none of the repository is there. Nothing here
/// changes which model the settings use: that is the caller's change, asked about first.
pub fn embedding_key(input: &str, p: &Progress) -> Result<String, String> {
    let n = Embedding::parse(input)?;
    let have = crate::models::folder().and_then(|m| embedding_in(&m, &n));
    let r = match (have, &n.revision) {
        (Some((_, r)), _) => r,
        (None, Some(_)) => return Err(refused(input, t!("models.why_not_downloaded"))),
        (None, None) => download_embedding(&n.repo, false, p).map_err(|e| e.to_string())?.1,
    };
    Ok(format!("{}@{}", r.repo, r.short()))
}

/// What to type for a model for search by meaning, and where it comes from and goes, and what
/// using another one costs.
pub fn embedding_hint(cfg: &crate::config::SearchConfig) -> String {
    let folder = crate::models::folder().map(|p| p.display().to_string()).unwrap_or_default();
    t!("settings.meaning_hub_hint", "host" => crate::meaning::hub_host_of(cfg), "folder" => folder)
}

/// The same for a Whisper model.
pub fn whisper_hint(cfg: &crate::config::SearchConfig) -> String {
    let folder = crate::models::folder().map(|p| p.display().to_string()).unwrap_or_default();
    t!("settings.whisper_hub_hint", "host" => crate::meaning::hub_host_of(cfg), "folder" => folder)
}

/// The hparams of a whisper.cpp `ggml` file: its first 48 bytes.
pub(crate) struct Hparams {
    pub audio_state: i32,
    pub audio_layers: i32,
    pub text_state: i32,
    pub text_layers: i32,
    pub vocab: i32,
}

/// Reads a Whisper model's header: the magic, then eleven numbers, each in the range of any
/// real model. The file is run by whisper.cpp, a program of its own, which reads the rest.
pub(crate) fn whisper_header(head: &[u8]) -> Result<Hparams, String> {
    let num = |i: usize| head.get(4 * i..4 * i + 4).map(|b| i32::from_le_bytes(b.try_into().unwrap_or_default())).ok_or_else(|| t!("models.why_unreadable"));
    if head.get(..4) != Some(&0x6767_6d6cu32.to_le_bytes()) {
        return Err(t!("models.why_not_ggml"));
    }
    let (vocab, a_ctx, a_state, a_head, a_layer, t_ctx, t_state, t_head, t_layer, mels, ftype) = (num(1)?, num(2)?, num(3)?, num(4)?, num(5)?, num(6)?, num(7)?, num(8)?, num(9)?, num(10)?, num(11)?);
    let within = |name: &str, v: i32, most: i32| if (1..=most).contains(&v) { Ok(()) } else { Err(t!("models.why_value", "name" => name, "value" => v)) };
    within("n_vocab", vocab, 1 << 17)?;
    within("n_audio_ctx", a_ctx, 4096)?;
    within("n_audio_state", a_state, 8192)?;
    within("n_audio_head", a_head, 128)?;
    within("n_audio_layer", a_layer, 128)?;
    within("n_text_ctx", t_ctx, 4096)?;
    within("n_text_state", t_state, 8192)?;
    within("n_text_head", t_head, 128)?;
    within("n_text_layer", t_layer, 128)?;
    within("n_mels", mels, 256)?;
    for (name, state, heads) in [("n_audio_state / n_audio_head", a_state, a_head), ("n_text_state / n_text_head", t_state, t_head)] {
        if state % heads != 0 {
            return Err(t!("models.why_value", "name" => name, "value" => format!("{state} / {heads}")));
        }
    }
    // 0 is 32-bit, 1 16-bit, the quantised types follow; 1000 times the quantisation's version.
    if !(0..10_000).contains(&ftype) || ftype % 1000 > 64 {
        return Err(t!("models.why_value", "name" => "ftype", "value" => ftype));
    }
    Ok(Hparams { audio_state: a_state, audio_layers: a_layer, text_state: t_state, text_layers: t_layer, vocab })
}

impl Hparams {
    /// The weights it holds, about: its layers' and the text's vocabulary.
    fn weights(&self) -> f64 {
        let layer = |l: i32, s: i32| 12.0 * f64::from(l) * f64::from(s) * f64::from(s);
        layer(self.audio_layers, self.audio_state) + layer(self.text_layers, self.text_state) + f64::from(self.vocab) * f64::from(self.text_state)
    }

    /// The work a second of sound takes, against the tiny model's (4 layers of 384 in each half,
    /// the multilingual vocabulary): the measure the speed estimates are made in.
    pub(crate) fn cost(&self) -> f64 {
        let tiny = Hparams { audio_state: 384, audio_layers: 4, text_state: 384, text_layers: 4, vocab: 51865 };
        self.weights() / tiny.weights()
    }
}

/// Checks a Whisper model `file` of `size` bytes at `revision`: its header, and that it fits in
/// this machine's memory. The record it would have.
pub(crate) fn check_whisper(hub: &str, repo: &str, revision: &str, file: &HubFile) -> Result<Record, String> {
    if file.sha256.is_none() {
        return Err(t!("models.not_expected", "file" => file.name.as_str()));
    }
    let bytes = head(hub, repo, revision, &file.name, 48.min(file.size.max(1)))?;
    let h = caught_header(&bytes).map_err(|e| refused(&file.name, e))?;
    // whisper.cpp reads the file into memory and keeps its compute buffers beside it.
    let memory = file.size.saturating_add(file.size / 2).saturating_add(512 << 20);
    if !chat_hub::fits_memory(memory, 0, crate::setup::ram_gb()) {
        return Err(chat_hub::too_big(&file.name, memory, 0));
    }
    Ok(Record { repo: repo.into(), revision: revision.into(), files: vec![], dims: 0, pooling: Pooling::Mean, query: String::new(), passage: String::new(), tokens: 0, memory, cost: h.cost(), downloaded: 0 })
}

fn caught_header(bytes: &[u8]) -> Result<Hparams, String> {
    chat_hub::caught(|| whisper_header(bytes)).unwrap_or_else(|| Err(t!("models.why_unreadable")))
}

// ---------------------------------------------------------------- downloading

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

/// Fetches `wanted` of `repo` at `revision` into `models`'s folder `prefix` + eight characters,
/// each checked against its listed length and SHA-256, and writes the record last, by a
/// rename: a folder without it is an unfinished download.
fn fetch_into(hub: &str, models: &Path, prefix: &str, mut record: Record, wanted: &[HubFile], verify: &dyn Fn(&Path) -> Result<(), String>, p: &Progress) -> io::Result<(PathBuf, Record)> {
    let dir = models.join(format!("{prefix}{}", record.short()));
    std::fs::create_dir_all(&dir)?;
    // One download into a folder at a time, by any Coxswain: another could be writing the files
    // that are deleted below. Where the disk has no locks it goes on without.
    let lock = std::fs::OpenOptions::new().write(true).create(true).truncate(false).open(dir.join(LOCK))?;
    let _held = match crate::fs::Held::try_lock(lock) {
        Err(std::fs::TryLockError::WouldBlock) => return Err(io::Error::other(refused(&record.repo, t!("models.why_busy")))),
        held => held.ok(),
    };
    // A folder with a record was finished once: never deleted here, and never written over with
    // another revision that starts with the same eight characters.
    let finished = dir.join(chat_hub::RECORD).exists();
    if finished && std::fs::read(dir.join(chat_hub::RECORD)).ok().and_then(|b| serde_json::from_slice::<Record>(&b).ok()).is_some_and(|r| r.revision != record.revision) {
        return Err(io::Error::other(t!("models.not_expected", "file" => format!("{}@{}", record.repo, record.revision))));
    }
    let pins: Vec<Pinned> = wanted.iter().map(|f| Pinned { repo: &record.repo, revision: &record.revision, name: &f.name, sha: f.sha256.as_deref(), len: f.size }).collect();
    let shas = crate::meaning::fetch_from(hub, &dir, &pins, p)?;
    // The checks of before the download, on the files kept: a stranger's server may send
    // other bytes the second time, and files left by an earlier try are not trusted.
    if let Err(why) = verify(&dir) {
        // Looked at again: on a disk without locks another download may have finished here.
        if !finished && !dir.join(chat_hub::RECORD).exists() {
            remove_unfinished(&dir);
        }
        return Err(io::Error::other(why));
    }
    record.files = wanted.iter().zip(shas).map(|(f, sha256)| Fetched { repo: record.repo.clone(), revision: record.revision.clone(), name: f.name.clone(), sha256, len: f.size }).collect();
    record.downloaded = now();
    let part = dir.join(format!("{RECORD}.part"));
    std::fs::write(&part, serde_json::to_vec_pretty(&record).map_err(io::Error::other)?)?;
    crate::fs::while_held(crate::fs::LONG, || std::fs::rename(&part, dir.join(RECORD)))?;
    Ok((dir, record))
}

/// Deletes an unfinished download's folder, its lock file last: gone sooner, another Coxswain
/// would take a lock of its own there and write files while they are deleted.
fn remove_unfinished(dir: &Path) {
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten().filter(|e| e.file_name() != LOCK) {
        let _ = match e.file_type() {
            Ok(t) if t.is_dir() => std::fs::remove_dir_all(e.path()),
            _ => std::fs::remove_file(e.path()),
        };
    }
    let _ = std::fs::remove_dir_all(dir);
}

/// The files of the first revision of `repo` on the Hub: its listing, and the name the Hub
/// spells the repository with (a name typed in other case is that one).
fn newest_as(hub: &str, repo: &str) -> io::Result<(String, String, Vec<HubFile>)> {
    if !chat_hub::valid_repo(repo) {
        return Err(io::Error::other(t!("models.hub_bad_name", "name" => repo, "want" => "owner/repository")));
    }
    chat_hub::listing_as(hub, repo).map_err(io::Error::other)
}

fn newest(hub: &str, repo: &str) -> io::Result<(String, Vec<HubFile>)> {
    newest_as(hub, repo).map(|(_, sha, files)| (sha, files))
}

/// Download the model for search by meaning `repo` into the built-in models' folder: its newest
/// revision (`newer`), or, when one is there already, that one, asking nothing. Its folder
/// and record. Nothing here changes which model the settings use.
pub fn download_embedding(repo: &str, newer: bool, p: &Progress) -> io::Result<(PathBuf, Record)> {
    let models = crate::models::folder().ok_or_else(|| io::Error::other("no cache folder"))?;
    download_embedding_from(&crate::meaning::hub(), &models, repo, newer, p)
}

/// The download of `repo` at `revision` (the eight characters the settings hold): there already,
/// or the newest when that is it. An older one cannot be fetched again: the Hub's listing gives
/// the newest only, so the user is told, and nothing is downloaded.
pub fn download_embedding_at(repo: &str, revision: &str, p: &Progress) -> io::Result<(PathBuf, Record)> {
    let models = crate::models::folder().ok_or_else(|| io::Error::other("no cache folder"))?;
    download_embedding_at_from(&crate::meaning::hub(), &models, repo, revision, p)
}

fn download_embedding_at_from(hub: &str, models: &Path, repo: &str, revision: &str, p: &Progress) -> io::Result<(PathBuf, Record)> {
    let name = Embedding { repo: repo.into(), revision: Some(revision.into()) };
    if let Some(have) = embedding_in(models, &name) {
        return Ok(have);
    }
    // That very revision, also when another of the repository is there: the settings name it.
    let (repo, newest, files) = newest_as(hub, repo)?;
    same_revision(&repo, revision, &newest).map_err(io::Error::other)?;
    fetch_embedding(hub, models, &repo, &newest, &files, p)
}

/// `revision` of `repo`, whose listing is `files`, checked and fetched.
fn fetch_embedding(hub: &str, models: &Path, repo: &str, revision: &str, files: &[HubFile], p: &Progress) -> io::Result<(PathBuf, Record)> {
    let Checked { record, wanted, config, values } = check_embedding(hub, repo, revision, files).map_err(io::Error::other)?;
    fetch_into(hub, models, &embed_prefix(repo), record, &wanted, &|dir| verify_embedding(dir, &config, values), p)
}

pub(crate) fn download_embedding_from(hub: &str, models: &Path, repo: &str, newer: bool, p: &Progress) -> io::Result<(PathBuf, Record)> {
    let have = embeddings_of(models, repo);
    if let Some(first) = have.first().filter(|_| !newer) {
        return Ok(first.clone());
    }
    let (repo, revision, files) = newest_as(hub, repo)?;
    let repo = repo.as_str();
    // The Hub spells the name another way than it was typed: what is there under that name counts.
    let have = if have.is_empty() { embeddings_of(models, repo) } else { have };
    if let Some(first) = have.first().filter(|_| !newer) {
        return Ok(first.clone());
    }
    // The same weights as a download there: nothing to download.
    let weights = files.iter().find(|f| f.name == WEIGHTS);
    if let Some(same) = have.iter().find(|(_, r)| r.revision == revision || weights.is_some_and(|w| w.sha256.as_deref() == Some(r.weights().sha256.as_str()) && r.files.iter().all(|f| files.iter().any(|g| g.name == f.name && g.size == f.len)))) {
        return Ok(same.clone());
    }
    fetch_embedding(hub, models, repo, &revision, &files, p)
}

/// The revision the settings name is the Hub's newest: another cannot be downloaded again.
fn same_revision(repo: &str, named: &str, newest: &str) -> Result<(), String> {
    if newest.to_lowercase().starts_with(&named.to_lowercase()) {
        return Ok(());
    }
    Err(refused(&format!("{repo}@{named}"), t!("models.why_gone", "newest" => &newest[..8.min(newest.len())])))
}

/// What downloading the model for search by meaning `input` names takes, said for the user to
/// agree to first, or None when it is downloaded already. The repository is listed and checked
/// as the download does, so a model that is refused is refused here, before anything is fetched.
pub fn embedding_download_notice(input: &str) -> Result<Option<String>, String> {
    embedding_notice_from(&crate::meaning::hub(), crate::models::folder().as_deref(), input, false)
}

/// The same for the model the settings name, whose revision is downloaded again while it is the
/// Hub's newest (`meaning::download_for`).
pub fn embedding_again_notice(key: &str) -> Result<Option<String>, String> {
    embedding_notice_from(&crate::meaning::hub(), crate::models::folder().as_deref(), key, true)
}

pub(crate) fn embedding_notice_from(hub: &str, models: Option<&Path>, input: &str, again: bool) -> Result<Option<String>, String> {
    let n = Embedding::parse(input)?;
    if models.and_then(|m| embedding_in(m, &n)).is_some() {
        return Ok(None);
    }
    if n.revision.is_some() && !again {
        return Err(refused(input, t!("models.why_not_downloaded")));
    }
    let (repo, revision, files) = newest_as(hub, &n.repo).map_err(|e| e.to_string())?;
    if let Some(named) = &n.revision {
        same_revision(&n.repo, named, &revision)?;
    } else if models.is_some_and(|m| !embeddings_of(m, &repo).is_empty()) {
        return Ok(None);
    }
    let Checked { wanted, .. } = check_embedding(hub, &repo, &revision, &files)?;
    // The sizes are the server's word: too large ones say so, they do not wrap to a small one.
    let bytes = wanted.iter().fold(0u64, |a, f| a.saturating_add(f.size));
    Ok(Some(t!("models.hub_size", "model" => repo, "size" => crate::settings::human(bytes), "host" => crate::meaning::hub_shown(hub))))
}

/// Download the Whisper model `repo`'s `file`: its newest revision (`newer`), or, when one is
/// there, that one.
pub fn download_whisper(repo: &str, file: &str, newer: bool, p: &Progress) -> io::Result<(PathBuf, Record)> {
    let models = crate::models::folder().ok_or_else(|| io::Error::other("no cache folder"))?;
    download_whisper_from(&crate::meaning::hub(), &models, repo, file, newer, p)
}

pub(crate) fn download_whisper_from(hub: &str, models: &Path, repo: &str, file: &str, newer: bool, p: &Progress) -> io::Result<(PathBuf, Record)> {
    let have = whisper_in(models, repo, file);
    if let Some(have) = have.clone().filter(|_| !newer) {
        return Ok(have);
    }
    if !chat_hub::valid_file(file) || !file.to_lowercase().ends_with(".bin") {
        return Err(io::Error::other(t!("models.hub_bad_name", "name" => format!("{repo}/{file}"), "want" => "owner/repository/file.bin")));
    }
    let (repo, revision, files) = newest_as(hub, repo)?;
    let repo = repo.as_str();
    let have = have.or_else(|| whisper_in(models, repo, file));
    let Some(f) = files.iter().find(|f| f.name == file) else {
        let bins: Vec<&str> = files.iter().filter(|f| f.name.to_lowercase().ends_with(".bin")).map(|f| f.name.as_str()).collect();
        return Err(io::Error::other(t!("ask.hub_no_file", "repo" => repo, "file" => file, "files" => if bins.is_empty() { "-".into() } else { bins.join(", ") })));
    };
    if let Some(have) = have.filter(|(_, r)| f.sha256.as_deref() == Some(r.weights().sha256.as_str())) {
        return Ok(have);
    }
    let record = check_whisper(hub, repo, &revision, f).map_err(io::Error::other)?;
    fetch_into(hub, models, &whisper_prefix(repo, file), record, std::slice::from_ref(f), &|dir| verify_whisper(dir, file), p)
}

/// A Whisper model as `whisper_model` names it: `owner/repository/file.bin`, or a page's or a
/// file's address.
pub fn whisper_name(input: &str) -> Result<(String, String), String> {
    let bad = || t!("models.hub_bad_name", "name" => input.trim(), "want" => "owner/repository/file.bin");
    let n = chat_hub::Name::parse_as(input, Some(".bin")).map_err(|()| bad())?;
    Ok((n.repo, n.file.ok_or_else(bad)?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat_hub::tests::hub;

    fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("coxswain-hubm-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    /// A BERT model one layer deep and eight numbers wide, as the three files of a repository.
    pub(crate) fn tiny_bert(vocab: usize, hidden: usize) -> (Vec<u8>, Vec<u8>, Vec<u8>) {
        let config = serde_json::json!({
            "model_type": "bert", "vocab_size": vocab, "hidden_size": hidden, "num_hidden_layers": 1,
            "num_attention_heads": 2, "intermediate_size": 16, "hidden_act": "gelu", "hidden_dropout_prob": 0.0,
            "max_position_embeddings": 32, "type_vocab_size": 2, "initializer_range": 0.02, "layer_norm_eps": 1e-12, "pad_token_id": 0
        });
        let mut tensors: Vec<(String, Vec<usize>)> = vec![
            ("embeddings.word_embeddings.weight".into(), vec![vocab, hidden]),
            ("embeddings.position_embeddings.weight".into(), vec![32, hidden]),
            ("embeddings.token_type_embeddings.weight".into(), vec![2, hidden]),
            ("embeddings.LayerNorm.weight".into(), vec![hidden]),
            ("embeddings.LayerNorm.bias".into(), vec![hidden]),
        ];
        for (n, s) in [("query", [hidden, hidden]), ("key", [hidden, hidden]), ("value", [hidden, hidden])] {
            tensors.push((format!("encoder.layer.0.attention.self.{n}.weight"), s.to_vec()));
            tensors.push((format!("encoder.layer.0.attention.self.{n}.bias"), vec![hidden]));
        }
        tensors.push(("encoder.layer.0.attention.output.dense.weight".into(), vec![hidden, hidden]));
        tensors.push(("encoder.layer.0.attention.output.dense.bias".into(), vec![hidden]));
        tensors.push(("encoder.layer.0.attention.output.LayerNorm.weight".into(), vec![hidden]));
        tensors.push(("encoder.layer.0.attention.output.LayerNorm.bias".into(), vec![hidden]));
        tensors.push(("encoder.layer.0.intermediate.dense.weight".into(), vec![16, hidden]));
        tensors.push(("encoder.layer.0.intermediate.dense.bias".into(), vec![16]));
        tensors.push(("encoder.layer.0.output.dense.weight".into(), vec![hidden, 16]));
        tensors.push(("encoder.layer.0.output.dense.bias".into(), vec![hidden]));
        tensors.push(("encoder.layer.0.output.LayerNorm.weight".into(), vec![hidden]));
        tensors.push(("encoder.layer.0.output.LayerNorm.bias".into(), vec![hidden]));
        let (mut header, mut data, mut at) = (serde_json::Map::new(), Vec::<u8>::new(), 0usize);
        for (i, (name, shape)) in tensors.iter().enumerate() {
            let n: usize = shape.iter().product();
            for j in 0..n {
                let ln = name.contains("LayerNorm.weight");
                let v: f32 = if ln { 1.0 } else if name.ends_with("bias") { 0.0 } else { (((i * 31 + j) as f32) * 0.37).sin() * 0.2 };
                data.extend_from_slice(&v.to_le_bytes());
            }
            header.insert(name.clone(), serde_json::json!({ "dtype": "F32", "shape": shape, "data_offsets": [at, at + n * 4] }));
            at += n * 4;
        }
        let h = serde_json::to_vec(&header).unwrap();
        let mut file = (h.len() as u64).to_le_bytes().to_vec();
        file.extend_from_slice(&h);
        file.extend_from_slice(&data);
        let vocab_json: serde_json::Map<String, serde_json::Value> = (0..vocab).map(|i| (if i == 0 { "[PAD]".to_string() } else { format!("w{i}") }, i.into())).collect();
        let tok = serde_json::json!({
            "version": "1.0", "truncation": null, "padding": null, "added_tokens": [], "normalizer": null,
            "pre_tokenizer": { "type": "Whitespace" }, "post_processor": null, "decoder": null,
            "model": { "type": "WordLevel", "vocab": vocab_json, "unk_token": "[PAD]" }
        });
        (serde_json::to_vec(&config).unwrap(), serde_json::to_vec(&tok).unwrap(), file)
    }

    #[test]
    fn a_name_is_a_repository_and_perhaps_a_revision() {
        let n = |s: &str| Embedding::parse(s).map(|n| (n.repo, n.revision));
        assert_eq!(n("BAAI/bge-small-en-v1.5"), Ok(("BAAI/bge-small-en-v1.5".into(), None)));
        assert_eq!(n(" intfloat/multilingual-e5-small@614241F622f5 "), Ok(("intfloat/multilingual-e5-small".into(), Some("614241f6".into()))));
        assert_eq!(n("https://huggingface.co/BAAI/bge-m3"), Ok(("BAAI/bge-m3".into(), None)));
        for bad in ["", "bge-m3", "a/b/c.bin", "a/b@", "a/b@xyz", "a/b@1234567", "../x/y", "a/-b"] {
            assert!(Embedding::parse(bad).is_err(), "{bad}");
        }
        assert_eq!(Embedding::parse("a/b@12345678abcd").unwrap().key(), "a/b@12345678");
        assert_eq!(whisper_name("org/w/ggml-x.bin"), Ok(("org/w".into(), "ggml-x.bin".into())));
        assert_eq!(whisper_name("https://huggingface.co/org/w/resolve/main/q/ggml-x.BIN?download=true"), Ok(("org/w".into(), "q/ggml-x.BIN".into())));
        for bad in ["org/w", "org/w/model.gguf", "org/w/../ggml.bin", "org/w/a--b.bin"] {
            assert!(whisper_name(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_safetensors_header_is_read_within_bounds() {
        let (_, _, file) = tiny_bert(40, 8);
        let (values, words) = safetensors_values(&file, file.len() as u64).unwrap();
        assert_eq!(words, vec![40, 8]);
        assert_eq!(values * 4 + 8 + u64::from_le_bytes(file[..8].try_into().unwrap()), file.len() as u64);
        // Cut short, a header past the file, a tensor past the data, one over another.
        assert!(safetensors_values(&file[..4], 4).is_err());
        assert!(safetensors_values(&(1u64 << 40).to_le_bytes(), 1 << 41).is_err());
        let with = |edit: &dyn Fn(&mut serde_json::Map<String, serde_json::Value>)| {
            let n = u64::from_le_bytes(file[..8].try_into().unwrap()) as usize;
            let mut h: serde_json::Map<String, serde_json::Value> = serde_json::from_slice(&file[8..8 + n]).unwrap();
            edit(&mut h);
            let h = serde_json::to_vec(&h).unwrap();
            let mut out = (h.len() as u64).to_le_bytes().to_vec();
            out.extend_from_slice(&h);
            out.extend_from_slice(&file[8 + n..]);
            out
        };
        let big = with(&|h| h["embeddings.word_embeddings.weight"]["shape"] = serde_json::json!([u32::MAX, u32::MAX, u32::MAX]));
        assert!(safetensors_values(&big, big.len() as u64).is_err());
        let past = with(&|h| h["embeddings.word_embeddings.weight"]["data_offsets"] = serde_json::json!([0u64, 1u64 << 40]));
        assert!(safetensors_values(&past, past.len() as u64).is_err());
        let shared = with(&|h| h["embeddings.LayerNorm.bias"]["data_offsets"] = h["embeddings.LayerNorm.weight"]["data_offsets"].clone());
        assert!(safetensors_values(&shared, shared.len() as u64).is_err());
        // A file longer than its tensors is no model: the download would be the rest.
        let mut long = file.clone();
        long.extend_from_slice(&[0u8; 64]);
        assert!(safetensors_values(&long, long.len() as u64).is_err());
        let odd = with(&|h| h["embeddings.LayerNorm.bias"]["dtype"] = "F8_E4M3".into());
        assert!(safetensors_values(&odd, odd.len() as u64).is_err());
        // A tensor the model does not read fills no more of the file than its own values.
        let ids = with(&|h| h["embeddings.LayerNorm.bias"]["dtype"] = "U8".into());
        assert!(safetensors_values(&ids, ids.len() as u64).is_err());
    }

    #[test]
    fn a_model_for_search_by_meaning_is_downloaded_once_and_a_newer_one_goes_beside_it() {
        let (config, tok, weights) = tiny_bert(40, 8);
        let files = vec![("config.json", config.clone(), false), ("tokenizer.json", tok.clone(), false), ("model.safetensors", weights.clone(), true), ("README.md", b"hi".to_vec(), false)];
        let (url, asked) = hub(vec![("org/tiny-e5", "aaaaaaaa11", files)]);
        let models = scratch("embed");
        let (dir, r) = download_embedding_from(&url, &models, "org/tiny-e5", false, &Progress::default()).unwrap();
        assert_eq!(dir.file_name().unwrap().to_string_lossy(), "hfe--org--tiny-e5--aaaaaaaa");
        assert_eq!((r.dims, r.pooling, r.tokens, r.query.as_str(), r.passage.as_str()), (8, Pooling::Mean, 32, "query: ", "passage: "));
        assert_eq!(r.weights().name, "model.safetensors");
        assert!(!asked.try_iter().any(|p| p.contains("README")));
        // Asked again: from the disk, nothing asked.
        download_embedding_from(&url, &models, "org/tiny-e5", false, &Progress::default()).unwrap();
        assert!(asked.try_recv().is_err());
        // Asked for a newer one, the same files: nothing new.
        assert_eq!(download_embedding_from(&url, &models, "org/tiny-e5", true, &Progress::default()).unwrap().0, dir);
        // A newer revision with other weights: a folder of its own, and the name that says the
        // first revision still finds the first.
        let mut other = weights.clone();
        let at = other.len() - 4;
        other[at] ^= 0x40;
        let (url2, _) = hub(vec![("org/tiny-e5", "cccccccc22", vec![("config.json", config, false), ("tokenizer.json", tok, false), ("model.safetensors", other, true)])]);
        let (dir2, _) = download_embedding_from(&url2, &models, "org/tiny-e5", true, &Progress::default()).unwrap();
        assert_ne!(dir2, dir);
        let named = |s: &str| embedding_in(&models, &Embedding::parse(s).unwrap()).map(|(d, _)| d);
        assert_eq!(named("org/tiny-e5@aaaaaaaa"), Some(dir.clone()));
        assert_eq!(named("org/tiny-e5@cccccccc"), Some(dir2.clone()));
        assert_eq!(named("org/tiny-e5"), Some(dir.clone()), "a name without a revision is the oldest, which a newer download never changes");
        assert_eq!(named("org/tiny-e5@dddddddd"), None);
        // The one the settings name, its folder gone: that one again, not the other there.
        std::fs::remove_dir_all(&dir2).unwrap();
        assert_eq!(download_embedding_at_from(&url2, &models, "org/tiny-e5", "cccccccc", &Progress::default()).unwrap().0, dir2);
        assert!(whole(&dir2).is_some() && whole(&dir).is_some());
        let _ = std::fs::remove_dir_all(&models);
    }

    #[test]
    fn a_model_that_is_not_one_for_search_by_meaning_is_refused_before_the_download() {
        let (config, tok, weights) = tiny_bert(40, 8);
        let refuse = |name: &'static str, files: Vec<(&'static str, Vec<u8>, bool)>| {
            let (url, asked) = hub(vec![("org/x", "aaaaaaaa11", files)]);
            let models = scratch(name);
            let e = download_embedding_from(&url, &models, "org/x", false, &Progress::default()).unwrap_err().to_string();
            assert!(!models.exists() || std::fs::read_dir(&models).map_or(true, |mut d| d.next().is_none()), "{name}: something was downloaded");
            let _ = std::fs::remove_dir_all(&models);
            e
        };
        let ok = || vec![("config.json", config.clone(), false), ("tokenizer.json", tok.clone(), false), ("model.safetensors", weights.clone(), true)];
        // Missing files.
        let mut v = ok();
        v.remove(1);
        assert!(refuse("no-tok", v).contains("tokenizer.json"));
        // Another family.
        let mut v = ok();
        v[0].1 = String::from_utf8(config.clone()).unwrap().replace("\"bert\"", "\"xlm-roberta\"").into_bytes();
        assert!(refuse("family", v).contains("xlm-roberta"));
        // Sizes outside any real model.
        let mut v = ok();
        v[0].1 = String::from_utf8(config.clone()).unwrap().replace("\"hidden_size\":8", "\"hidden_size\":4000000").into_bytes();
        assert!(refuse("huge", v).contains("hidden_size"));
        // The config says one shape and the weights another.
        let mut v = ok();
        v[0].1 = String::from_utf8(config.clone()).unwrap().replace("\"vocab_size\":40", "\"vocab_size\":41").into_bytes();
        assert!(refuse("shape", v).contains("word embeddings"));
        // Weights without a listed SHA-256 (not in LFS).
        let mut v = ok();
        v[2].2 = false;
        assert!(!refuse("nosha", v).is_empty());
        // A layer after the pooling, and a pooling that is neither.
        let mut v = ok();
        v.push(("modules.json", br#"[{"type":"sentence_transformers.models.Transformer"},{"type":"sentence_transformers.models.Dense"}]"#.to_vec(), false));
        assert!(refuse("dense", v).contains("Dense"));
        let mut v = ok();
        v.push(("1_Pooling/config.json", br#"{"pooling_mode_cls_token":false,"pooling_mode_mean_tokens":false,"pooling_mode_max_tokens":true}"#.to_vec(), false));
        assert!(refuse("max", v).contains("first token"));
    }

    #[test]
    fn the_repository_says_how_a_model_pools_and_what_it_is_asked() {
        let (config, tok, weights) = tiny_bert(40, 8);
        let files = vec![
            ("config.json", config, false),
            ("tokenizer.json", tok, false),
            ("model.safetensors", weights, true),
            ("1_Pooling/config.json", br#"{"pooling_mode_cls_token":true,"pooling_mode_mean_tokens":false}"#.to_vec(), false),
            ("config_sentence_transformers.json", br#"{"prompts":{"query":"Represent this sentence: ","document":""}}"#.to_vec(), false),
            ("modules.json", br#"[{"type":"sentence_transformers.models.Transformer"},{"type":"sentence_transformers.models.Pooling"},{"type":"sentence_transformers.models.Normalize"}]"#.to_vec(), false),
        ];
        let (url, _) = hub(vec![("org/bge-like", "aaaaaaaa11", files)]);
        let models = scratch("bge");
        let (_, r) = download_embedding_from(&url, &models, "org/bge-like", false, &Progress::default()).unwrap();
        assert_eq!((r.pooling, r.query.as_str(), r.passage.as_str()), (Pooling::Cls, "Represent this sentence: ", ""));
        let _ = std::fs::remove_dir_all(&models);
    }

    /// A Whisper header: the magic and eleven numbers (a tiny model's, with the file's rest).
    fn whisper_file(edit: &dyn Fn(&mut [i32; 11])) -> Vec<u8> {
        let mut n = [51865, 1500, 384, 6, 4, 448, 384, 6, 4, 80, 1];
        edit(&mut n);
        let mut f = 0x6767_6d6cu32.to_le_bytes().to_vec();
        n.iter().for_each(|v| f.extend_from_slice(&v.to_le_bytes()));
        f.extend_from_slice(&[7u8; 1000]);
        f
    }

    #[test]
    fn a_whisper_model_is_checked_by_its_header_and_downloaded_beside_older_ones() {
        let file = whisper_file(&|_| {});
        let (url, asked) = hub(vec![("org/w", "aaaaaaaa11", vec![("ggml-mine.bin", file.clone(), true), ("README.md", b"x".to_vec(), false)])]);
        let models = scratch("whisper");
        let (dir, r) = download_whisper_from(&url, &models, "org/w", "ggml-mine.bin", false, &Progress::default()).unwrap();
        assert_eq!(dir.file_name().unwrap().to_string_lossy(), "hfw--org--w--ggml-mine.bin--aaaaaaaa");
        assert!((r.cost - 1.0).abs() < 1e-9, "tiny is the unit: {}", r.cost);
        assert_eq!(whisper_in(&models, "org/w", "ggml-mine.bin").unwrap().0, dir);
        let _ = asked.try_iter().count();
        download_whisper_from(&url, &models, "org/w", "ggml-mine.bin", false, &Progress::default()).unwrap();
        assert!(asked.try_recv().is_err(), "from the disk");
        assert_eq!(whisper_files_in(&url).unwrap().len(), 1);
        // Not a whisper.cpp file, or numbers no model has: refused, nothing on the disk.
        for (name, bad) in [("magic", vec![0u8; 100]), ("vocab", whisper_file(&|n| n[0] = -1)), ("layers", whisper_file(&|n| n[4] = 100_000)), ("heads", whisper_file(&|n| n[3] = 7)), ("ftype", whisper_file(&|n| n[10] = 99_999)), ("short", vec![0x6c, 0x6d, 0x67, 0x67, 1, 0])] {
            let (u, _) = hub(vec![("org/b", "bbbbbbbb11", vec![("ggml-bad.bin", bad, true)])]);
            let m = scratch(&format!("w-{name}"));
            assert!(download_whisper_from(&u, &m, "org/b", "ggml-bad.bin", false, &Progress::default()).is_err(), "{name}");
            assert!(std::fs::read_dir(&m).map_or(true, |mut d| d.next().is_none()), "{name}");
            let _ = std::fs::remove_dir_all(&m);
        }
        // A file that is not in the repository says which are.
        let e = download_whisper_from(&url, &models, "org/w", "ggml-other.bin", false, &Progress::default()).unwrap_err().to_string();
        assert!(e.contains("ggml-mine.bin"), "{e}");
        let _ = std::fs::remove_dir_all(&models);
    }

    /// The `.bin` files of `org/w` on the test Hub.
    fn whisper_files_in(url: &str) -> Result<Vec<HubFile>, String> {
        let (_, files) = newest(url, "org/w").map_err(|e| e.to_string())?;
        Ok(files.into_iter().filter(|f| f.name.ends_with(".bin")).collect())
    }

    /// A downloaded model runs: its vectors have the width its config says, two poolings give
    /// two vectors, and a model whose weights lie about their sizes is refused at load.
    #[test]
    fn a_downloaded_model_runs_and_a_damaged_one_is_refused_at_load() {
        use crate::meaning::{Embedder, Spec};
        let (config, tok, weights) = tiny_bert(40, 8);
        let files = |w: Vec<u8>| vec![("config.json", config.clone(), false), ("tokenizer.json", tok.clone(), false), ("model.safetensors", w, true)];
        let (url, _) = hub(vec![("org/run", "aaaaaaaa11", files(weights.clone()))]);
        let models = scratch("run");
        let (dir, r) = download_embedding_from(&url, &models, "org/run", false, &Progress::default()).unwrap();
        let spec = |pooling| Spec { id: "builtin:org/run@aaaaaaaa".into(), dir: dir.clone(), dims: r.dims, pooling, query: r.query.clone(), passage: r.passage.clone(), tokens: r.tokens, memory: r.memory };
        let mean = Embedder::from_spec(spec(Pooling::Mean), true).expect("loads");
        let cls = Embedder::from_spec(spec(Pooling::Cls), true).expect("loads");
        let (a, b) = (mean.query("w1 w2 w3").unwrap(), cls.query("w1 w2 w3").unwrap());
        assert_eq!((a.len(), b.len()), (8, 8));
        assert!((a.iter().map(|x| x * x).sum::<f32>() - 1.0).abs() < 1e-3, "of length one");
        assert_ne!(a, b, "the pooling is the model's");
        assert_eq!(mean.passages(&["w1 w2".into(), "w3".into()]).len(), 2);
        // The config says another width than the download: refused, not run.
        let wide = Spec { dims: 16, ..spec(Pooling::Mean) };
        assert!(Embedder::from_spec(wide, true).is_none());
        // Weights cut short after the download (the disk, or a hand): the load fails, no panic.
        let f = std::fs::OpenOptions::new().write(true).open(dir.join("model.safetensors")).unwrap();
        f.set_len(100).unwrap();
        assert!(Embedder::from_spec(spec(Pooling::Mean), true).is_none());
        let _ = std::fs::remove_dir_all(&models);
    }

    /// The Hub spells the name in its case: the record, the folder and the settings carry that.
    #[test]
    fn the_name_is_the_one_the_hub_spells() {
        let (config, tok, weights) = tiny_bert(40, 8);
        let (url, asked) = hub(vec![("Org/Tiny-E5", "aaaaaaaa11", vec![("config.json", config, false), ("tokenizer.json", tok, false), ("model.safetensors", weights, true)])]);
        let models = scratch("case");
        let (dir, r) = download_embedding_from(&url, &models, "org/tiny-e5", false, &Progress::default()).unwrap();
        assert_eq!((r.repo.as_str(), dir.file_name().unwrap().to_string_lossy().into_owned()), ("Org/Tiny-E5", "hfe--Org--Tiny-E5--aaaaaaaa".to_string()));
        // Typed in yet another case: what is there under the Hub's name is found, nothing is fetched.
        let _ = asked.try_iter().count();
        assert_eq!(download_embedding_from(&url, &models, "ORG/tiny-E5", false, &Progress::default()).unwrap().0, dir);
        assert!(!asked.try_iter().any(|p| p.contains("/resolve/")), "nothing fetched");
        // Settings that hold the name in the case it was typed find it too.
        let typed = Embedding::parse("org/tiny-e5@aaaaaaaa").unwrap();
        assert_eq!(embedding_in(&models, &typed).unwrap().0, dir);
        assert_eq!(embedding_notice_from(&url, Some(&models), "org/tiny-e5@aaaaaaaa", true), Ok(None));
        let _ = std::fs::remove_dir_all(&models);
    }

    #[test]
    fn a_config_with_too_few_positions_and_a_revision_that_is_no_hash_are_refused() {
        let (config, tok, weights) = tiny_bert(40, 8);
        let files = |c: Vec<u8>| vec![("config.json", c, false), ("tokenizer.json", tok.clone(), false), ("model.safetensors", weights.clone(), true)];
        let models = scratch("few");
        let few = String::from_utf8(config.clone()).unwrap().replace("\"max_position_embeddings\":32", "\"max_position_embeddings\":4").into_bytes();
        let (url, _) = hub(vec![("org/few", "aaaaaaaa11", files(few))]);
        let e = download_embedding_from(&url, &models, "org/few", false, &Progress::default()).unwrap_err().to_string();
        assert!(e.contains("max_position_embeddings"), "{e}");
        let (url, _) = hub(vec![("org/nohash", "not-a-hash-at-all", files(config))]);
        assert!(download_embedding_from(&url, &models, "org/nohash", false, &Progress::default()).is_err());
        assert!(!models.exists() || std::fs::read_dir(&models).map_or(true, |mut d| d.next().is_none()), "nothing downloaded");
        let _ = std::fs::remove_dir_all(&models);
    }

    /// A header that keeps asking for more is read a few times, not for ever.
    #[test]
    fn the_weights_header_is_read_a_few_times_at_most() {
        let mut reads = 0;
        let e = weights_header(1 << 30, |want| {
            reads += 1;
            Ok(want.to_le_bytes().to_vec())
        })
        .unwrap_err();
        assert_eq!(reads, HEADER_READS, "{e}");
    }

    /// The files kept are checked again: a `config.json` left by an earlier try, the length of
    /// the one checked but other bytes, is not the model's, and the folder is not kept.
    #[test]
    fn the_files_kept_are_the_ones_that_were_checked() {
        let (config, tok, weights) = tiny_bert(40, 8);
        let (url, _) = hub(vec![("org/stale", "aaaaaaaa11", vec![("config.json", config.clone(), false), ("tokenizer.json", tok, false), ("model.safetensors", weights, true)])]);
        let models = scratch("stale");
        let dir = models.join("hfe--org--stale--aaaaaaaa");
        std::fs::create_dir_all(&dir).unwrap();
        let other = String::from_utf8(config).unwrap().replace("\"initializer_range\":0.02", "\"initializer_range\":0.03").into_bytes();
        std::fs::write(dir.join("config.json"), other).unwrap();
        let e = download_embedding_from(&url, &models, "org/stale", false, &Progress::default()).unwrap_err().to_string();
        assert!(e.contains("config.json"), "{e}");
        assert!(!dir.exists(), "an unfinished folder is not left");
        // A Whisper file kept with another header than the one checked.
        let w = models.join("w");
        std::fs::create_dir_all(&w).unwrap();
        std::fs::write(w.join("ggml-x.bin"), whisper_file(&|n| n[0] = -1)).unwrap();
        assert!(verify_whisper(&w, "ggml-x.bin").is_err());
        std::fs::write(w.join("ggml-x.bin"), whisper_file(&|_| {})).unwrap();
        assert!(verify_whisper(&w, "ggml-x.bin").is_ok());
        let _ = std::fs::remove_dir_all(&models);
    }

    /// A finished download is neither written over nor deleted by a revision that starts with the
    /// same eight characters, and a folder another download holds is left alone.
    #[test]
    fn a_finished_or_busy_folder_is_left_alone() {
        let (config, tok, weights) = tiny_bert(40, 8);
        let files = |c: &[u8]| vec![("config.json", c.to_vec(), false), ("tokenizer.json", tok.clone(), false), ("model.safetensors", weights.clone(), true)];
        let models = scratch("same8");
        let (url, _) = hub(vec![("org/same", "aaaaaaaa11", files(&config))]);
        let (dir, r) = download_embedding_from(&url, &models, "org/same", false, &Progress::default()).unwrap();
        let mut longer = config.clone();
        longer.push(b' ');
        let (config2, tok2, weights2) = tiny_bert(48, 8);
        let (url, _) = hub(vec![("org/same", "aaaaaaaa22", vec![("config.json", config2, false), ("tokenizer.json", tok2, false), ("model.safetensors", weights2, true)])]);
        assert!(download_embedding_from(&url, &models, "org/same", true, &Progress::default()).is_err());
        assert_eq!(whole(&dir).unwrap().revision, r.revision, "still whole");
        assert_eq!(std::fs::read(dir.join("config.json")).unwrap(), config);
        // Another Coxswain is downloading into the folder.
        let busy = models.join("hfe--org--busy--bbbbbbbb");
        std::fs::create_dir_all(&busy).unwrap();
        std::fs::write(busy.join("model.part"), "half").unwrap();
        let held = crate::fs::Held::try_lock(std::fs::File::create(busy.join(LOCK)).unwrap()).unwrap();
        let (url, _) = hub(vec![("org/busy", "bbbbbbbb11", files(&longer))]);
        assert!(download_embedding_from(&url, &models, "org/busy", false, &Progress::default()).is_err());
        assert!(busy.join("model.part").exists());
        drop(held);
        assert!(download_embedding_from(&url, &models, "org/busy", false, &Progress::default()).is_ok());
        let _ = std::fs::remove_dir_all(&models);
    }

    /// What a download takes is said first, from the listing, and nothing is fetched to say it.
    #[test]
    fn the_size_is_said_before_the_download() {
        let (config, tok, weights) = tiny_bert(40, 8);
        let all = config.len() + tok.len() + weights.len();
        let (url, asked) = hub(vec![("org/tiny-e5", "aaaaaaaa11", vec![("config.json", config, false), ("tokenizer.json", tok, false), ("model.safetensors", weights, true), ("README.md", vec![0; 5000], false)])]);
        let models = scratch("notice");
        let said = embedding_notice_from(&url, Some(&models), "org/tiny-e5", false).unwrap().expect("a notice");
        assert!(said.contains("org/tiny-e5") && said.contains(&crate::settings::human(all as u64)), "{said}");
        assert!(!asked.try_iter().any(|p| p.contains("README")), "only the files wanted are counted");
        download_embedding_from(&url, &models, "org/tiny-e5", false, &Progress::default()).unwrap();
        assert_eq!(embedding_notice_from(&url, Some(&models), "org/tiny-e5", false).unwrap(), None, "downloaded: nothing to say");
        assert!(embedding_notice_from(&url, Some(&models), "org/tiny-e5@dddddddd", false).is_err());
        assert!(embedding_notice_from(&url, Some(&models), "nonsense", false).is_err());
        // The settings' model, gone from the disk: its size again while it is the newest, else why not.
        assert_eq!(embedding_notice_from(&url, None, "org/tiny-e5@aaaaaaaa", true).unwrap(), Some(said));
        assert!(embedding_notice_from(&url, None, "org/tiny-e5@dddddddd", true).unwrap_err().contains("aaaaaaaa"));
        let _ = std::fs::remove_dir_all(&models);
    }

    #[test]
    fn a_big_whisper_costs_more_than_a_tiny_one() {
        let h = |s, l| Hparams { audio_state: s, audio_layers: l, text_state: s, text_layers: l, vocab: 51865 };
        assert!(h(768, 12).cost() > 5.0 && h(768, 12).cost() < 9.0, "small: {}", h(768, 12).cost());
        assert!(h(1280, 32).cost() > h(768, 12).cost());
    }
}
