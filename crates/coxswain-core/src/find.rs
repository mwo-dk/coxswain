//! One Find: names, words in files, files about the words, and Ask, in one field and one list.
//!
//! The list is grouped: *Names*, *In files* (the files with the words), *About this* (files
//! close in meaning that lack the words) and *History* (commits). The groups come in an order
//! that follows the query's shape, and *In files* fuses the word rank with the meaning rank.
//! Both apps draw the rows `rows` makes, so they show the same list.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::config::SearchConfig;
use crate::index::{Hit, Results};
use crate::store::Store;
use crate::t;

/// Which part of Find is shown: everything, or one group, or Ask.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    #[default]
    All,
    Names,
    InFiles,
    About,
    Ask,
}

impl Kind {
    pub const EVERY: [Kind; 5] = [
        Kind::All,
        Kind::Names,
        Kind::InFiles,
        Kind::About,
        Kind::Ask,
    ];

    /// The next kind (Tab), or the one before (Shift+Tab), round.
    pub fn next(self, back: bool) -> Kind {
        let i = Self::EVERY.iter().position(|k| *k == self).unwrap_or(0);
        Self::EVERY[(i + if back { 4 } else { 1 }) % 5]
    }

    /// Its chip's label.
    pub fn label(self) -> String {
        t!(match self {
            Kind::All => "find.kind_all",
            Kind::Names => "find.kind_names",
            Kind::InFiles => "find.kind_in_files",
            Kind::About => "find.kind_about",
            Kind::Ask => "find.kind_ask",
        })
    }

    /// One line: what this kind shows, and the kind Tab goes to from `chip` (Tab steps from the
    /// chip, not from a typed prefix).
    pub fn hint(self, chip: Kind) -> String {
        let next = chip.next(false).label();
        match self {
            Kind::All => t!("find.hint_all", "next" => next),
            Kind::Names => t!("find.hint_names", "next" => next),
            Kind::InFiles => t!("find.hint_in_files", "next" => next),
            Kind::About => t!("find.hint_about", "next" => next),
            Kind::Ask => t!("find.hint_ask", "next" => next),
        }
    }
}

/// What a query looks like, which decides the order of the groups.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Shape {
    /// Name syntax (`*.rs`, `ext:md`, `!test`, `src/ foo`): names only.
    Syntax,
    /// One or two plain words: names first.
    Short,
    /// Three plain words or more: the files' words and meaning first.
    Long,
    /// Ends in `?`: as long, and the cursor starts on Ask.
    Question,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GroupId {
    Names,
    InFiles,
    About,
    History,
}

impl GroupId {
    pub fn label(self) -> String {
        t!(match self {
            GroupId::Names => "find.group_names",
            GroupId::InFiles => "find.group_in_files",
            GroupId::About => "find.group_about",
            GroupId::History => "find.group_history",
        })
    }

    /// The kind that shows this group alone.
    pub fn kind(self) -> Kind {
        match self {
            GroupId::Names => Kind::Names,
            GroupId::InFiles | GroupId::History => Kind::InFiles,
            GroupId::About => Kind::About,
        }
    }
}

/// Some hits, best first, and how many there were before the cut.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Group {
    pub hits: Vec<Hit>,
    pub total: usize,
}

/// Why a part of Find has nothing to show, and the one step that changes it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "off", content = "detail", rename_all = "snake_case")]
pub enum Off {
    /// The helper, which holds the files' text, is not running.
    NoHelper,
    /// The helper is busy (a model loading, a big search) and did not answer in time.
    Busy,
    /// Search inside files is off.
    TextOff,
    /// The scope is outside every folder whose text is read.
    NotRead(PathBuf),
    /// Search by meaning is off.
    MeaningOff,
    /// Search by meaning failed: why.
    MeaningError(String),
    /// The model has other weights than the files were read with: its engine id, how many files.
    MeaningChanged(String, usize),
    /// Nothing was close among the files with vectors: how many have them, of how many (Ask).
    MeaningMaking(usize, usize),
    /// Ask needs search by meaning first.
    AskNeedsMeaning,
    /// Ask has no chat model.
    AskNoModel,
    /// Ask's chat model cannot answer: why.
    AskModel(String),
}

impl Off {
    /// As an app of `version` can read it: one older than this helper may drop the whole answer
    /// over a reason it does not know.
    pub fn for_app(self, version: &str) -> Off {
        match self {
            Off::MeaningChanged(..) if crate::helper::older(version, crate::update::VERSION) => Off::MeaningError(self.text()),
            off => off,
        }
    }

    /// What is missing and why it matters, for the user.
    pub fn text(&self) -> String {
        match self {
            Off::NoHelper => t!("find.off_no_helper"),
            Off::Busy => t!("find.off_busy"),
            Off::TextOff => t!("find.off_text"),
            Off::NotRead(dir) => t!("find.off_not_read", "folder" => dir.display().to_string()),
            Off::MeaningOff => t!("find.off_meaning"),
            Off::MeaningError(why) => t!("settings.meaning_error", "why" => why),
            Off::MeaningChanged(engine, n) => crate::meaning::changed_text(engine, *n),
            Off::MeaningMaking(done, total) => t!("find.meaning_making", "done" => done, "total" => total),
            Off::AskNeedsMeaning => t!("find.off_ask_meaning"),
            Off::AskNoModel => t!("find.off_ask_model"),
            Off::AskModel(why) => why.clone(),
        }
    }

    /// The step's label: "Start it", "Read this folder too", "Set up".
    pub fn step(&self) -> String {
        t!(match self {
            Off::NoHelper => "find.step_start",
            Off::Busy => "common.try_again",
            Off::NotRead(_) => "find.step_read_too",
            Off::TextOff => "find.step_turn_on",
            Off::MeaningError(_) => "find.step_fix",
            Off::MeaningChanged(..) => "find.step_settings",
            _ => "find.step_set_up",
        })
    }

    /// The id under which it is not shown again (Delete), for the tips that can go.
    pub fn dismiss_id(&self) -> Option<&'static str> {
        match self {
            Off::MeaningOff => Some("find-about"),
            Off::AskNeedsMeaning | Off::AskNoModel => Some("find-ask"),
            _ => None,
        }
    }
}

/// What Find found for a query: each group, and why some have nothing.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Found {
    pub names: Group,
    pub in_files: Group,
    pub about: Group,
    pub history: Group,
    pub off: Vec<Off>,
    /// The names of the disks that are not plugged in, when their hits were left out.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub away: Vec<String>,
}

impl Found {
    pub fn group(&self, id: GroupId) -> &Group {
        match id {
            GroupId::Names => &self.names,
            GroupId::InFiles => &self.in_files,
            GroupId::About => &self.about,
            GroupId::History => &self.history,
        }
    }
}

/// A prefix typed at the start turns its kind on: `text:` in files, `about:` meaning alone, a
/// leading `?` Ask. English in every language, like `ext:`. The query without it.
pub fn parse(input: &str) -> (Option<Kind>, &str) {
    let s = input.trim_start();
    let prefix = |p: &str| {
        s.get(..p.len())
            .filter(|h| h.eq_ignore_ascii_case(p))
            .map(|_| s[p.len()..].trim_start())
    };
    if let Some(rest) = prefix("text:") {
        (Some(Kind::InFiles), rest)
    } else if let Some(rest) = prefix("about:") {
        (Some(Kind::About), rest)
    } else if let Some(rest) = s.strip_prefix('?') {
        (Some(Kind::Ask), rest.trim_start())
    } else {
        (None, input)
    }
}

/// The query's shape (6.2 of the design): name syntax, short, long or a question.
pub fn shape(query: &str) -> Shape {
    let q = query.trim();
    let question = q.ends_with('?');
    let body = q.trim_end_matches('?');
    let lower = body.to_lowercase();
    if body.contains(['*', '?', '!', '|', '"', '/', '\\'])
        || ["ext:", "file:", "folder:", "case:"]
            .iter()
            .any(|k| lower.contains(k))
    {
        return Shape::Syntax;
    }
    match body.split_whitespace().count() {
        _ if question => Shape::Question,
        0..=2 => Shape::Short,
        _ => Shape::Long,
    }
}

/// The groups in the order a query of this shape shows them.
pub fn order(shape: Shape) -> [GroupId; 4] {
    use GroupId::*;
    match shape {
        Shape::Syntax | Shape::Short => [Names, InFiles, About, History],
        Shape::Long | Shape::Question => [InFiles, About, Names, History],
    }
}

/// Whether the Ask row shows: two words or more, or a question; never for name syntax.
pub fn asks(query: &str) -> bool {
    let s = shape(query);
    s == Shape::Question
        || (s == Shape::Long || query.split_whitespace().count() > 1) && s != Shape::Syntax
}

/// Reciprocal rank fusion: a file scores `words / (k + its rank among the word hits)` plus
/// `meaning / (k + its rank among the meaning hits)`; `k` damps the lead of the very first ranks.
/// A file with only some of the words (the fallback when few have them all) weighs `some`
/// instead of `words`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Weights {
    pub k: f32,
    pub words: f32,
    pub some: f32,
    pub meaning: f32,
}

/// The word hits for fusion: best first, the first `every` with every word.
#[derive(Clone, Copy)]
pub struct Words<'a> {
    pub hits: &'a [Hit],
    pub every: usize,
}

/// Chosen with the search-quality eval (docs/reference/performance.md, "Search quality").
pub const WEIGHTS: Weights = Weights {
    k: 60.0,
    words: 1.0,
    some: 0.0,
    meaning: 2.0,
};

/// Each path's rank in a list (its first place, from 0): looked up once per hit, so fusing
/// lists of 40,000 hits is linear, not 40,000 scans of 40,000.
fn ranks(list: &[Hit]) -> HashMap<&Path, usize> {
    let mut r = HashMap::with_capacity(list.len());
    for (i, h) in list.iter().enumerate() {
        r.entry(h.path.as_path()).or_insert(i);
    }
    r
}

/// The word hits' and the meaning hits' ranks (`ranks`), with how the words' are weighed.
struct Ranked<'a> {
    words: HashMap<&'a Path, usize>,
    every: usize,
    meaning: HashMap<&'a Path, usize>,
}

impl<'a> Ranked<'a> {
    fn of(words: Words<'a>, meaning: &'a [Hit]) -> Ranked<'a> {
        Ranked {
            words: ranks(words.hits),
            every: words.every,
            meaning: ranks(meaning),
        }
    }

    /// A hit's fused score: its weighted reciprocal rank in each list it is in.
    fn score(&self, w: Weights, h: &Hit) -> f32 {
        let by_words = self.words.get(h.path.as_path()).map_or(0.0, |&r| {
            (if r < self.every { w.words } else { w.some }) / (w.k + r as f32 + 1.0)
        });
        by_words
            + self
                .meaning
                .get(h.path.as_path())
                .map_or(0.0, |&r| w.meaning / (w.k + r as f32 + 1.0))
    }

    /// `hits` best first by fused score; equal scores keep their order.
    fn by_score(&self, w: Weights, hits: impl Iterator<Item = Hit>) -> Vec<Hit> {
        let mut v: Vec<(f32, Hit)> = hits.map(|h| (self.score(w, &h), h)).collect();
        v.sort_by(|a, b| b.0.total_cmp(&a.0));
        v.into_iter().map(|(_, h)| h).collect()
    }
}

/// The word hits and the meaning hits, fused by rank: *In files* (every file with the words,
/// a file also close in meaning raised; a file with only some of them only when meaning finds
/// it too, or meaning is off), *About this* (files found by meaning alone), and *History*
/// (commits, from either). A file keeps its word snippet; ties keep the word order.
pub fn fuse(words: Words, meaning: &[Hit], w: Weights) -> (Vec<Hit>, Vec<Hit>, Vec<Hit>) {
    let ranked = Ranked::of(words, meaning);
    let commit = |h: &Hit| crate::history::is_history(&h.path);
    let close = |h: &Hit| ranked.meaning.contains_key(h.path.as_path());
    // A file with only some of the words stays when meaning agrees, or when there is no meaning.
    let kept = |(i, h): &(usize, &Hit)| *i < words.every || meaning.is_empty() || close(h);
    let words_kept: Vec<Hit> = words
        .hits
        .iter()
        .enumerate()
        .filter(kept)
        .map(|(_, h)| h.clone())
        .collect();
    let only_meaning = || {
        meaning
            .iter()
            .filter(|h| !ranked.words.contains_key(h.path.as_path()))
    };
    let in_files = ranked.by_score(w, words_kept.iter().filter(|h| !commit(h)).cloned());
    let about = ranked.by_score(w, only_meaning().filter(|h| !commit(h)).cloned());
    let history = ranked.by_score(
        w,
        words_kept
            .iter()
            .chain(only_meaning())
            .filter(|h| commit(h))
            .cloned(),
    );
    (in_files, about, history)
}

/// Every file of both lists once, best first by fused score: what the search-quality eval
/// measures against words alone and meaning alone.
pub fn fused(words: Words, meaning: &[Hit], w: Weights) -> Vec<Hit> {
    let ranked = Ranked::of(words, meaning);
    ranked.by_score(
        w,
        words
            .hits
            .iter()
            .chain(
                meaning
                    .iter()
                    .filter(|h| !ranked.words.contains_key(h.path.as_path())),
            )
            .cloned(),
    )
}

/// The most hits each list is asked for beyond those shown, for the fusion's room: the
/// terminal app shows up to 10,000 rows and draws one screen of them, so four times that
/// (40,000 snippets under the store's lock) bought nothing.
const DEEP_MOST: usize = 2_000;

/// What Find looks for: names from `names`, words and meaning from `store` (or why there is
/// none), below `scope` when given, `rows` hits per group at most. `text_roots`: the folders
/// whose text is read; `cover`: the names index's roots and exclusions (`Service::cover`). `away`:
/// with the hits on disks that are not plugged in. `gone`: whoever asked no longer waits, so
/// what is left is not looked for (asked between the steps that take long).
#[allow(clippy::too_many_arguments)]
pub fn run(
    names: impl FnOnce(&str, usize) -> Results,
    store: Result<&Store, Off>,
    text_roots: &[PathBuf],
    cover: (&[PathBuf], &[String]),
    query: &str,
    scope: Option<&Path>,
    kind: Kind,
    rows: usize,
    away: bool,
    gone: &dyn Fn() -> bool,
) -> Found {
    let (prefix, q) = parse(query);
    let kind = prefix.unwrap_or(kind);
    let mut found = Found::default();
    if q.trim().is_empty() || kind == Kind::Ask {
        return found;
    }
    let syntax = shape(q) == Shape::Syntax;
    // In the bin: its names, from its listing; nothing in it is indexed or read.
    if scope.is_some_and(crate::bin::is_bin) {
        if kind != Kind::About {
            found.names = crate::bin::find(q, rows);
        }
        return found;
    }
    if matches!(kind, Kind::All | Kind::Names) {
        let r = names(q, rows);
        // Local models by the model they are: a blob's own name is a hash (`local_models`).
        let models = if syntax {
            vec![]
        } else {
            crate::local_models::find(q, scope, rows)
        };
        let new = models.len();
        let model_paths: HashSet<PathBuf> = models.iter().map(|m| m.path.clone()).collect();
        let rest: Vec<Hit> = r.hits.into_iter().filter(|h| !model_paths.contains(&h.path)).collect();
        let mut hits = models;
        hits.extend(rest);
        // The files of disks that are not plugged in, by the names the store kept, after those
        // on disk.
        let (kept, gone) = match &store {
            Ok(s) if away => s.away_names(q, scope, rows, cover),
            _ => (vec![], 0),
        };
        let mut seen: HashSet<PathBuf> = hits.iter().map(|h| h.path.clone()).collect();
        let gone = gone - kept.iter().filter(|a| seen.contains(&a.path)).count();
        hits.extend(kept.into_iter().filter(|a| seen.insert(a.path.clone())));
        hits.truncate(rows.max(new));
        found.names = Group {
            hits,
            total: r.total + new + gone,
        };
    }
    if !away && let Ok(s) = &store {
        found.away = s.away_labels();
    }
    if kind == Kind::Names || kind == Kind::All && syntax {
        return found;
    }
    let store = match store {
        Ok(s) => s,
        Err(off) => {
            found.off.push(off);
            return found;
        }
    };
    if let Some(dir) = scope.filter(|d| {
        !text_roots
            .iter()
            .any(|r| d.starts_with(r) || r.starts_with(d))
    }) {
        found.off.push(Off::NotRead(dir.to_path_buf()));
        return found;
    }
    if gone() {
        return found;
    }
    // Each list deeper than shown, so the fusion has room: four times as deep, by at most
    // `DEEP_MOST` more.
    let deep = rows.saturating_mul(4).min(rows.saturating_add(DEEP_MOST));
    let (words, every) = if kind == Kind::About {
        Default::default()
    } else {
        store.search_words_with(q, scope, deep, away)
    };
    if gone() {
        return found;
    }
    let (meaning, why) = store.similar_with(q, scope, deep, away).map_or_else(|e| (vec![], Some(e)), |m| (m, None));
    if meaning.is_empty() {
        // Without a model it is off, unless its built-in one cannot be loaded.
        let off = || (!store.meaning.load(std::sync::atomic::Ordering::Relaxed)).then_some(Off::MeaningOff);
        found.off.extend(meaning_failed(store, why).or_else(off));
    }
    let commits_found = words
        .hits
        .iter()
        .filter(|h| crate::history::is_history(&h.path))
        .count();
    #[cfg_attr(not(feature = "games"), allow(unused_mut))]
    let (mut in_files, about, history) = fuse(
        Words {
            hits: &words.hits,
            every,
        },
        &meaning,
        WEIGHTS,
    );
    let group = |mut hits: Vec<Hit>, total: usize| {
        let total = total.max(hits.len());
        hits.truncate(rows);
        Group { hits, total }
    };
    // With the fallback to any of the words, the files meaning did not agree with are not shown:
    // the count is of those that are.
    let with_words = if words.hits.len() > every {
        in_files.len()
    } else {
        words.total.saturating_sub(commits_found)
    };
    // The games of game databases, each a hit of its own, in the place of their file's.
    #[cfg_attr(not(feature = "games"), allow(unused_mut))]
    let mut games_found = 0;
    #[cfg(feature = "games")]
    if kind != Kind::About && !syntax {
        // Only files Find reads: a table of a file opened elsewhere is not looked through.
        let within = |p: &Path| scope.is_none_or(|s| p.starts_with(s)) && text_roots.iter().any(|r| p.starts_with(r));
        for (path, hits, n) in crate::chess::games::find(q, &within, rows) {
            // Among the rows shown: the file's own hit's place, else as far down as they fit.
            let last = rows.saturating_sub(hits.len());
            let at = match in_files.iter().position(|h| h.path == path && h.game.is_none()) {
                Some(i) => {
                    in_files.remove(i);
                    games_found += n.saturating_sub(1);
                    i.min(last)
                }
                None => {
                    games_found += n;
                    last
                }
            };
            let at = at.min(in_files.len());
            in_files.splice(at..at, hits);
        }
    }
    let with_words = with_words + games_found;
    found.in_files = group(in_files, with_words);
    found.about = group(about, 0);
    found.history = group(history, commits_found);
    found
}

/// Why search by meaning just found nothing, when it could not look: the model does not answer, or
/// its weights are others now; `why` as the question itself was told.
fn meaning_failed(store: &Store, why: Option<String>) -> Option<Off> {
    let read = || store.meaning_counts().1;
    match store.vectors_held() {
        Some(crate::store::Held::Changed(_)) => Some(Off::MeaningChanged(store.engine_id().unwrap_or_default(), read())),
        // Known from the store before a new helper has asked the server.
        Some(crate::store::Held::Unsaid) => Some(Off::MeaningError(why.unwrap_or_else(|| crate::meaning::unsaid_text(read())))),
        None => why.map(Off::MeaningError),
    }
}

/// Why Ask found nothing: search by meaning failed (`why`), or not every file below `scope` has
/// its vectors yet.
pub(crate) fn nothing_close(store: &Store, scope: Option<&Path>, why: Option<String>) -> Option<Off> {
    meaning_failed(store, why).or_else(|| {
        let (done, total) = store.meaning_made(scope)?;
        (done < total).then_some(Off::MeaningMaking(done, total))
    })
}

/// Whether Ask can be asked, from the settings: it needs search by meaning and a chat model.
pub fn ask_ready(cfg: &SearchConfig) -> Result<(), Off> {
    if !cfg.meaning {
        Err(Off::AskNeedsMeaning)
    } else if cfg.ask_model.is_empty() {
        Err(Off::AskNoModel)
    } else {
        Ok(())
    }
}

/// A row of Find's list.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "row", rename_all = "snake_case")]
pub enum Row {
    /// Ask the query; `off` when Ask cannot be asked yet.
    Ask {
        off: Option<Off>,
    },
    /// A model is slow here, or a tip about one: what to say, and the better one (Enter takes it).
    Slow {
        poor: crate::setup::Poor,
    },
    /// A group's heading: how many of how many are shown.
    Head {
        group: GroupId,
        shown: usize,
        total: usize,
    },
    Hit {
        group: GroupId,
        hit: Hit,
    },
    /// More in the group than shown: Enter (or Tab) shows the group alone.
    More {
        group: GroupId,
        n: usize,
    },
    /// Why the group has nothing, and its step.
    Off {
        group: GroupId,
        off: Off,
    },
    /// Hits on disks that are not plugged in (their names), shown or `hidden`: Enter turns it.
    Away {
        disks: Vec<String>,
        hidden: bool,
    },
}

impl Row {
    /// Whether the cursor stops on it.
    pub fn selectable(&self) -> bool {
        !matches!(self, Row::Head { .. })
    }
}

/// The id, among the notices dismissed, under which hits on disks that are not plugged in are
/// hidden.
pub const AWAY_HIDDEN: &str = "find-away";

/// Whether the hits on disks that are not plugged in are shown, by the notices dismissed: what
/// the apps ask `run` for.
pub fn away_shown(dismissed: &[String]) -> bool {
    !dismissed.iter().any(|d| d == AWAY_HIDDEN)
}

/// The line of `Row::Away`: whose hits, and what Enter does.
pub fn away_text(disks: &[String], hidden: bool) -> String {
    let disks = disks.join(", ");
    t!(if hidden { "find.away_hidden" } else { "find.away_shown" }, "disks" => disks)
}

/// Enter on `Row::Away`: hits on disks that are not plugged in hidden, or shown again.
pub fn toggle_away(st: &mut crate::state::AppState) {
    if st.notices_dismissed.iter().any(|d| d == AWAY_HIDDEN) {
        st.notices_dismissed.retain(|d| d != AWAY_HIDDEN);
    } else {
        crate::notices::dismiss(st, AWAY_HIDDEN);
    }
}

/// Where a hit opens: its path; a hit on a disk that is not plugged in, where the disk is now,
/// or what to say while it is away (`Away::open`).
pub fn place(hit: &Hit) -> Result<PathBuf, String> {
    hit.away.as_ref().map_or_else(|| Ok(hit.path.clone()), |a| a.open(&hit.path))
}

/// In *All*, each group shows this many hits; the rest are a Tab away.
pub const ALL_ROWS: usize = 5;

/// The rows for `query` under the kind `chip` (a prefix in the query wins): the Ask row, then
/// each group with hits or a reason, in the order of the query's shape. `ask`: whether Ask can
/// be asked; `poor`: what `setup::poor` says, but the silenced tips: about Ask's chat model under
/// the Ask row, a tip about search by meaning at the head of what it found; `dismissed`: the tips
/// the user sent away.
pub fn rows(
    query: &str,
    chip: Kind,
    found: &Found,
    ask: Result<(), Off>,
    poor: &[crate::setup::Poor],
    dismissed: impl Fn(&str) -> bool,
) -> Vec<Row> {
    let (prefix, q) = parse(query);
    let kind = prefix.unwrap_or(chip);
    let mut out = vec![];
    if q.trim().is_empty() || kind == Kind::Ask {
        return out;
    }
    let shape = shape(q);
    let shown = |off: &Off| kind != Kind::All || off.dismiss_id().is_none_or(|id| !dismissed(id));
    if kind != Kind::Names && asks(q) {
        let off = ask.err();
        if off.as_ref().is_none_or(shown) {
            // Said when a model is chosen: one that cannot answer yet too (not downloaded).
            let ready = !matches!(off, Some(Off::AskNeedsMeaning | Off::AskNoModel));
            out.push(Row::Ask { off });
            out.extend(poor.iter().filter(|p| ready && p.ask && !p.silenced).map(|p| Row::Slow { poor: p.clone() }));
        }
    }
    let wanted = |g: GroupId| match kind {
        Kind::All => true,
        Kind::InFiles => matches!(g, GroupId::InFiles | GroupId::History),
        _ => g.kind() == kind,
    };
    // The disks that are not plugged in: those with hits listed, or, with their hits left out
    // (`run`'s `away`), every one.
    let hidden = !found.away.is_empty();
    let mut disks: Vec<String> = found.away.clone();
    for g in order(shape).into_iter().filter(|g| wanted(*g)) {
        let group = found.group(g);
        for a in group.hits.iter().filter_map(|h| h.away.as_ref()) {
            if !disks.contains(&a.label) {
                disks.push(a.label.clone());
            }
        }
        let mut hits = group.hits.iter();
        if group.hits.is_empty() {
            // Why the group is empty: the reasons that belong to it.
            let mine = |o: &Off| match o {
                Off::NoHelper | Off::TextOff | Off::NotRead(_) => g == GroupId::InFiles,
                // Words and meaning both wait: said once, where the Find looks.
                Off::Busy => g == if kind == Kind::About { GroupId::About } else { GroupId::InFiles },
                Off::MeaningOff | Off::MeaningError(_) | Off::MeaningChanged(..) => g == GroupId::About,
                _ => false,
            };
            for off in found.off.iter().filter(|o| mine(o) && shown(o)) {
                out.push(Row::Head {
                    group: g,
                    shown: 0,
                    total: 0,
                });
                out.push(Row::Off {
                    group: g,
                    off: off.clone(),
                });
            }
            continue;
        }
        let n = if kind == Kind::All {
            ALL_ROWS
        } else {
            usize::MAX
        };
        let shown = group.hits.len().min(n);
        out.push(Row::Head {
            group: g,
            shown,
            total: group.total.max(group.hits.len()),
        });
        // Only what can be silenced: a warning would stand here at every search. Its step is
        // Settings, which says what another model's vectors cost before it is taken.
        if g == GroupId::About {
            out.extend(poor.iter().filter(|p| !p.ask && !p.silenced && p.id.is_some()).map(|p| Row::Slow { poor: crate::setup::Poor { button: None, ..p.clone() } }));
        }
        out.extend(hits.by_ref().take(n).map(|h| Row::Hit {
            group: g,
            hit: h.clone(),
        }));
        if kind == Kind::All && group.total > shown {
            out.push(Row::More {
                group: g,
                n: group.total - shown,
            });
        }
    }
    if !disks.is_empty() {
        out.push(Row::Away { disks, hidden });
    }
    out
}

/// Where the cursor starts: on the Ask row for a question, else on the first hit.
pub fn start(query: &str, rows: &[Row]) -> usize {
    let (_, q) = parse(query);
    let ask = shape(q) == Shape::Question;
    rows.iter()
        .position(|r| {
            if ask {
                matches!(r, Row::Ask { .. })
            } else {
                matches!(r, Row::Hit { .. })
            }
        })
        .or_else(|| rows.iter().position(Row::selectable))
        .unwrap_or(0)
}

/// The next selectable row from `at`, `by` rows on (negative: back), within the list.
pub fn step(rows: &[Row], at: usize, by: isize) -> usize {
    let selectable: Vec<usize> = (0..rows.len()).filter(|&i| rows[i].selectable()).collect();
    if selectable.is_empty() {
        return 0;
    }
    let here = selectable
        .iter()
        .position(|&i| i >= at)
        .unwrap_or(selectable.len() - 1);
    selectable[(here as isize + by).clamp(0, selectable.len() as isize - 1) as usize]
}

/// The first line under the list: what can be searched, and what is still under way.
pub fn footer(status: &crate::helper::Status) -> String {
    let mut s = crate::tn!("search.indexed", status.len as u64);
    if status.state == crate::index::State::Building {
        s += &t!("search.building");
    }
    if status.texts > 0 || status.pending > 0 {
        s += &format!(" · {}", crate::tn!("search.texts", status.texts as u64));
    }
    if status.meaning && status.meaning_pending > 0 {
        let total = status.meaning_done + status.meaning_pending;
        s += &format!(
            " · {}",
            t!("find.meaning_of", "n" => status.meaning_done, "total" => total, "percent" => crate::settings::percent(status.meaning_done, total))
        );
    } else if status.meaning {
        s += &format!(" · {}", t!("find.meaning_for", "n" => status.meaning_done));
    }
    if status.meaning && status.meaning_changing > 0 {
        s += &format!(" · {}", crate::tn!("find.meaning_changing", status.meaning_changing));
    }
    if status.pending > 0 {
        s += &t!("search.reading", "n" => status.pending);
    }
    if status.by_hand.is_some() {
        s += &format!(" · {}", t!("find.by_hand"));
    } else if status.paused {
        s += &format!(" · {}", t!("find.paused"));
    } else if status.idle_wait && status.pending + status.meaning_pending > 0 {
        s += &format!(" · {}", t!("find.idle_wait"));
    }
    if status.meaning
        && status.meaning_renewing > 0
        && status.meaning_pending > 0
        && status.meaning_ms_per_passage > 0
    {
        s += &format!(
            " · {}",
            t!("search.meaning_renewing", "n" => status.meaning_pending, "time" => crate::notices::time_left(status))
        );
    }
    // Reading that stalled says why, here where it is missed.
    if let Some(why) = &status.error {
        s += &format!(" · {}", t!("settings.search_error", "why" => why));
    }
    s
}

/// The folders read, with `dir` added: what "Read this folder too" saves as `text_roots`. The
/// home folder stays when none were set, since that is what an empty list reads.
pub fn read_too(cfg: &SearchConfig, dir: &Path) -> Vec<PathBuf> {
    let mut roots = crate::store::roots(cfg);
    if !roots.iter().any(|r| r == dir) {
        roots.push(dir.to_path_buf());
    }
    roots
}

/// "Read this folder too": `dir` added to the folders read in config.toml, and the config as
/// it is now. The helper reads it once it starts again.
pub fn save_read_too(cfg: &SearchConfig, dir: &Path) -> Result<crate::config::Config, String> {
    let roots: toml_edit::Array = read_too(cfg, dir)
        .iter()
        .map(|p| p.display().to_string())
        .collect();
    crate::config::Config::save_value(&["search", "text_roots"], toml_edit::Value::Array(roots))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hit(p: &str) -> Hit {
        Hit {
            path: PathBuf::from(p),
            is_dir: false,
            snippet: Some(p.into()),
            similar: None,
            game: None,
            away: None,
        }
    }

    fn paths(v: &[Hit]) -> Vec<String> {
        v.iter().map(|h| h.path.display().to_string()).collect()
    }

    #[test]
    fn find_parse_prefixes() {
        assert_eq!(
            parse("text: rocket fuel"),
            (Some(Kind::InFiles), "rocket fuel")
        );
        assert_eq!(parse("ABOUT:brændstof"), (Some(Kind::About), "brændstof"));
        assert_eq!(
            parse("? what does it cost"),
            (Some(Kind::Ask), "what does it cost")
        );
        assert_eq!(
            parse("a?c.txt"),
            (None, "a?c.txt"),
            "a ? in the middle stays a wildcard"
        );
        assert_eq!(parse("ext:rs"), (None, "ext:rs"));
        assert_eq!(parse("texture"), (None, "texture"));
    }

    #[test]
    fn find_shape_of_queries() {
        for q in [
            "*.rs", "ext:md", "src/ foo", "!test", "foo|bar", "\"a b\"", "a?c", "file: x",
            "case: X",
        ] {
            assert_eq!(shape(q), Shape::Syntax, "{q}");
        }
        assert_eq!(shape("rocket"), Shape::Short);
        assert_eq!(shape("rocket fuel"), Shape::Short);
        assert_eq!(shape("rocket fuel cost"), Shape::Long);
        assert_eq!(shape("what does the rocket fuel cost?"), Shape::Question);
        assert_eq!(shape("rocket?"), Shape::Question);
        assert_eq!(order(Shape::Long)[0], GroupId::InFiles);
        assert_eq!(order(Shape::Short)[0], GroupId::Names);
        // The Ask row: two words or more, or a question; never name syntax, never one word.
        assert!(
            !asks("rocket")
                && asks("rocket fuel")
                && asks("rocket?")
                && !asks("*.rs")
                && asks("rocket fuel cost")
        );
    }

    #[test]
    fn find_fuse_by_rank() {
        let words = vec![hit("/a"), hit("/b"), hit("/c")];
        let meaning = vec![hit("/c"), hit("/d"), hit("/r/@history/abc")];
        let all = |hits| Words {
            hits,
            every: usize::MAX,
        };
        let (in_files, about, history) = fuse(all(&words), &meaning, WEIGHTS);
        // c has the words and is closest in meaning: it rises above a and b.
        assert_eq!(paths(&in_files), ["/c", "/a", "/b"]);
        assert_eq!(paths(&about), ["/d"], "found by meaning alone");
        assert!(
            in_files[0].snippet.as_deref() == Some("/c"),
            "the word snippet is kept"
        );
        assert_eq!(
            paths(&history),
            ["/r/@history/abc"],
            "a commit goes to History"
        );
        // A file with only some of the words stays when meaning finds it too, or meaning is off.
        let some = |every| Words {
            hits: &words,
            every,
        };
        assert_eq!(paths(&fuse(some(1), &[hit("/b")], WEIGHTS).0), ["/b", "/a"]);
        assert_eq!(paths(&fuse(some(1), &[], WEIGHTS).0), ["/a", "/b", "/c"]);
        // Ties keep the word order.
        let (in_files, ..) = fuse(all(&words), &[], WEIGHTS);
        assert_eq!(paths(&in_files), ["/a", "/b", "/c"]);
    }

    /// Fusing grows with the hits, not with their square: 8n word and meaning hits take about
    /// 8 times what n take (40,000 hits each once took 8×10^8 path comparisons).
    #[test]
    fn find_fuse_is_linear() {
        let lists = |n: usize| {
            let words: Vec<Hit> = (0..n).map(|i| hit(&format!("/w/{i}"))).collect();
            // Half the meaning hits have the words too, half do not.
            let meaning: Vec<Hit> = (0..n).map(|i| hit(&format!("/{}/{i}", if i % 2 == 0 { "w" } else { "m" }))).collect();
            (words, meaning)
        };
        let (small, big) = (lists(2_000), lists(16_000));
        let run = |(words, meaning): &(Vec<Hit>, Vec<Hit>)| {
            let w = Words { hits: words, every: words.len() / 2 };
            let (in_files, about, _) = fuse(w, meaning, WEIGHTS);
            assert!(!in_files.is_empty() && !about.is_empty());
            std::hint::black_box(fused(w, meaning, WEIGHTS));
        };
        crate::assert_costs_at_most(32, || run(&small), || run(&big));
    }

    /// Hits on a disk that is not plugged in are listed, with a line naming the disk that hides
    /// them; hidden, the line stays to show them again.
    #[test]
    fn find_rows_mark_and_hide_hits_on_away_disks() {
        let away = |p: &str, label: &str| Hit {
            away: Some(crate::store::Away { label: label.into(), disk: None }),
            ..hit(p)
        };
        let found = Found {
            names: Group { hits: vec![hit("/n"), away("/b/n", "BACKUP1")], total: 2 },
            in_files: Group { hits: vec![away("/b/w", "BACKUP1"), away("/c/w", "OLD")], total: 2 },
            ..Found::default()
        };
        let hits = |r: &[Row]| r.iter().filter(|r| matches!(r, Row::Hit { .. })).count();
        let shown = rows("rocket", Kind::All, &found, Ok(()), &[], |_| false);
        assert_eq!(hits(&shown), 4);
        assert_eq!(shown.last(), Some(&Row::Away { disks: vec!["BACKUP1".into(), "OLD".into()], hidden: false }));
        // Hidden, the store left them out (`run`'s `away`) and named the disks away.
        let left_out = Found {
            names: Group { hits: vec![hit("/n")], total: 1 },
            away: vec!["BACKUP1".into(), "OLD".into()],
            ..Found::default()
        };
        let hidden = rows("rocket", Kind::All, &left_out, Ok(()), &[], |_| false);
        assert_eq!(hits(&hidden), 1, "only the hit on disk");
        assert_eq!(hidden.last(), Some(&Row::Away { disks: vec!["BACKUP1".into(), "OLD".into()], hidden: true }));
        assert!(away_shown(&[]) && !away_shown(&[AWAY_HIDDEN.to_string()]));
        assert!(away_text(&["BACKUP1".into()], true).contains("BACKUP1"));
        // Enter on the line turns it, and again back.
        let mut st = crate::state::AppState::default();
        toggle_away(&mut st);
        assert!(st.notices_dismissed.iter().any(|d| d == AWAY_HIDDEN));
        toggle_away(&mut st);
        assert!(!st.notices_dismissed.iter().any(|d| d == AWAY_HIDDEN));
    }

    #[test]
    fn find_rows_follow_the_shape() {
        let found = Found {
            names: Group {
                hits: (0..7).map(|i| hit(&format!("/n{i}"))).collect(),
                total: 9,
            },
            in_files: Group {
                hits: vec![hit("/w")],
                total: 1,
            },
            off: vec![Off::MeaningOff],
            ..Found::default()
        };
        let none = |_: &str| false;
        let r = rows("rocket", Kind::All, &found, Ok(()), &[], none);
        assert!(
            matches!(
                r[0],
                Row::Head {
                    group: GroupId::Names,
                    shown: 5,
                    total: 9
                }
            ),
            "{r:?}"
        );
        assert_eq!(
            r.iter()
                .filter(|r| matches!(
                    r,
                    Row::Hit {
                        group: GroupId::Names,
                        ..
                    }
                ))
                .count(),
            5
        );
        assert!(r.contains(&Row::More {
            group: GroupId::Names,
            n: 4
        }));
        assert!(r.contains(&Row::Off {
            group: GroupId::About,
            off: Off::MeaningOff
        }));
        assert!(
            !r.iter().any(|r| matches!(r, Row::Ask { .. })),
            "one word: no Ask row"
        );
        assert_eq!(start("rocket", &r), 1);
        // Long: words first, the Ask row on top; a question starts on it.
        let r = rows(
            "rocket fuel cost",
            Kind::All,
            &found,
            Err(Off::AskNoModel),
            &[],
            none,
        );
        assert_eq!(
            r[0],
            Row::Ask {
                off: Some(Off::AskNoModel)
            }
        );
        assert!(matches!(
            r[1],
            Row::Head {
                group: GroupId::InFiles,
                ..
            }
        ));
        assert_eq!(start("rocket fuel cost", &r), 2);
        assert_eq!(
            start(
                "rocket fuel cost?",
                &rows("rocket fuel cost?", Kind::All, &found, Ok(()), &[], none)
            ),
            0
        );
        // A slow chat model is said under the Ask row, when Ask can be asked.
        let poor = crate::setup::Poor {
            ask: true,
            text: "slow".into(),
            short: "slow".into(),
            button: None,
            changes: Default::default(),
            tip: false,
            ..Default::default()
        };
        let tip = |ask, id: &str, silenced| crate::setup::Poor { ask, tip: true, id: Some(id.into()), silenced, ..Default::default() };
        let all = [poor, tip(true, "tip:ollama:A", false), tip(false, "tip:meaning-metal:m", false), tip(true, "tip:code:m", true)];
        let r = rows(
            "rocket fuel cost",
            Kind::All,
            &found,
            Ok(()),
            &all,
            none,
        );
        assert_eq!(r[..3], [Row::Ask { off: None }, Row::Slow { poor: all[0].clone() }, Row::Slow { poor: all[1].clone() }], "the warning does not hide the tip");
        // The tip about search by meaning is at the head of what it found, a silenced one nowhere.
        let by_meaning = Found { about: found.in_files.clone(), ..found.clone() };
        let r = rows("rocket fuel cost", Kind::All, &by_meaning, Ok(()), &all, none);
        let about = r.iter().position(|r| matches!(r, Row::Head { group: GroupId::About, .. })).unwrap();
        assert_eq!(r[about + 1], Row::Slow { poor: all[2].clone() });
        assert_eq!(r.iter().filter(|r| matches!(r, Row::Slow { .. })).count(), 3);
        assert!(matches!(r[start("rocket fuel cost", &r)], Row::Hit { .. }));
        assert!(
            !rows(
                "rocket fuel cost",
                Kind::All,
                &found,
                Err(Off::AskNoModel),
                &all,
                none
            )
            .iter()
            .any(|r| matches!(r, Row::Slow { poor } if poor.ask))
        );
        // Dismissed tips go, in All.
        let r = rows(
            "rocket fuel cost",
            Kind::All,
            &found,
            Err(Off::AskNoModel),
            &[],
            |id| id == "find-ask" || id == "find-about",
        );
        assert!(
            !r.iter()
                .any(|r| matches!(r, Row::Ask { .. } | Row::Off { .. })),
            "{r:?}"
        );
        // One chip: its group alone, all of it; the Names chip never asks.
        let r = rows("rocket fuel", Kind::Names, &found, Ok(()), &[], none);
        assert_eq!(r.iter().filter(|r| matches!(r, Row::Hit { .. })).count(), 7);
        assert!(
            !r.iter()
                .any(|r| matches!(r, Row::Ask { .. } | Row::More { .. }))
        );
        // A prefix wins over the chip.
        let r = rows("text: rocket", Kind::Names, &found, Ok(()), &[], none);
        assert!(r.iter().all(|r| !matches!(
            r,
            Row::Hit {
                group: GroupId::Names,
                ..
            }
        )));
        // The cursor steps over headings.
        let r = rows("rocket", Kind::All, &found, Ok(()), &[], none);
        let after_names = r
            .iter()
            .position(|r| matches!(r, Row::More { .. }))
            .unwrap();
        assert!(matches!(
            r[step(&r, after_names, 1)],
            Row::Hit {
                group: GroupId::InFiles,
                ..
            }
        ));
        assert_eq!(step(&r, 1, -5), 1);
    }

    #[test]
    fn find_ask_ready_and_read_too() {
        let mut cfg = SearchConfig::default();
        assert_eq!(ask_ready(&cfg), Err(Off::AskNeedsMeaning));
        cfg.meaning = true;
        assert_eq!(ask_ready(&cfg), Err(Off::AskNoModel));
        cfg.ask_model = "qwen3:8b".into();
        assert_eq!(ask_ready(&cfg), Ok(()));
        cfg.text_roots = vec![PathBuf::from("/home/u")];
        assert_eq!(
            read_too(&cfg, Path::new("/mnt/a")),
            [PathBuf::from("/home/u"), PathBuf::from("/mnt/a")]
        );
        assert_eq!(read_too(&cfg, Path::new("/home/u")).len(), 1);
    }
}
