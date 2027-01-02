//! Each tab's listing, held here rather than in the page: the page gets the rows in view (and
//! a margin) and the count, and asks for more as it scrolls. Sorting, marking, quick search
//! and the totals of the marked entries work on the whole listing here. A folder of a million
//! files costs the page what a screenful does.

use super::{names, read_listing, to_page, Ctx, Item, Meta, Res};
use coxswain_core::fs::{Entry, SortKey};
use coxswain_core::history;
use coxswain_core::menu::Subject;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::borrow::Cow;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// Up to this many entries a listing comes whole, so a small folder needs no more asking.
const WHOLE: usize = 5000;

/// Said instead of a listing when a later one of the tab was asked for: the page drops it.
const STALE: &str = "stale listing";

struct List {
    /// The page's number for the listing: a later one replaces it, an earlier one never does.
    generation: u64,
    dir: PathBuf,
    /// As `fs::list_lean` gives them: most without a path, which `Entry::path_in(dir)` gives back.
    entries: Vec<Entry>,
    /// Which entries are marked, by their row: a change of marks looks at the rows it changes
    /// and never makes a path. As long as `entries`.
    marked: Vec<bool>,
    /// How many are marked.
    n_marked: usize,
    /// The kept list of the archive `dir` is in (`archive::hold`): a large one goes once no
    /// tab lists a folder of it.
    _hold: Option<coxswain_core::archive::Hold>,
}

/// `e` of a listing of `dir` with its path, as everything outside the listing takes it.
fn full(dir: &Path, e: &Entry) -> Entry {
    let mut e = e.clone();
    if let Cow::Owned(p) = e.path_in(dir) {
        e.path = p;
    }
    e
}

/// The name of `e` as the page has it (`to_page`).
fn page_name(e: &Entry) -> Cow<'_, str> {
    if names::odd(&e.path) { format!("{}\0", e.name).into() } else { e.name.as_str().into() }
}

/// The tabs' listings, by the page's tab id.
#[derive(Default)]
pub struct Tabs(Mutex<HashMap<u64, List>>);

impl Tabs {
    /// The listings, also after a command panicked holding them: each listing is whole between
    /// commands, so one panic must not stop every panel from listing until a restart.
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<u64, List>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// What `tab`'s marked entries are, counted now.
    pub fn marked_subject(&self, tab: u64) -> Option<Subject> {
        self.with(tab, |l| l.marks()).ok().map(|m| m.done().subject)
    }

    fn with<T>(&self, tab: u64, f: impl FnOnce(&mut List) -> T) -> Res<T> {
        let mut all = self.lock();
        all.get_mut(&tab).map(f).ok_or_else(|| format!("no listing for tab {tab}"))
    }
}

#[derive(Serialize)]
struct Row {
    #[serde(flatten)]
    item: Item,
    /// Marked.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    m: bool,
}

/// Rows `from..` of a listing (paths joined from `prefix` by the page).
#[derive(Serialize)]
pub struct Rows {
    from: usize,
    /// What an entry's path starts with when it is the folder's path and its name: those
    /// entries come without a path (the page joins it), a third less JSON.
    prefix: String,
    items: Vec<Row>,
}

/// The marked entries: how many, their files' bytes, the folders among them (whose measured
/// sizes the page adds) and what they are, for the action menu and the hints.
/// The marked entries taken from a listing, to be counted outside the lock.
struct Pending(Vec<Entry>);

impl Pending {
    /// `done` on a blocking thread: a disk image or a single file is known by its first bytes.
    async fn count(self) -> Res<Marks> {
        crate::blocking(move || Ok(self.done())).await
    }

    fn done(self) -> Marks {
        let list: Vec<&Entry> = self.0.iter().collect();
        Marks {
            count: list.len(),
            bytes: list.iter().filter(|e| !e.is_dir).map(|e| e.size).sum(),
            dirs: list.iter().filter(|e| e.is_dir).map(|e| names::path(&e.path)).collect(),
            dir_bytes: list.iter().filter(|e| e.is_dir).map(|e| e.size).sum(),
            // By name, and for disk images and a single file by their first bytes (`Subject::of`).
            subject: Subject::of(&list),
        }
    }
}

#[derive(Serialize, Default)]
pub struct Marks {
    count: usize,
    bytes: u64,
    dirs: Vec<PathBuf>,
    /// The folders' own sizes as listed: inside an archive, their contents'.
    dir_bytes: u64,
    subject: Subject,
}

/// A listing as the page gets it: what it says of the folder, its length, where the cursor
/// goes, the rows around it and the marks.
#[derive(Serialize)]
pub struct TabListing {
    #[serde(flatten)]
    meta: Option<Meta>,
    total: usize,
    /// Where `..` leads, when the listing has it.
    up: Option<PathBuf>,
    /// The folder is an OCI image layout (it holds a file `oci-layout`): its `index.json`
    /// opens as the image.
    oci: bool,
    cursor: usize,
    rows: Rows,
    marks: Marks,
}

/// `from..to` within a listing of `len`: empty, never a panic, when the page asks for a view that
/// lies past its end or before `from` (a view that moved on while marks were being changed).
fn clamp(from: usize, to: usize, len: usize) -> (usize, usize) {
    let to = to.min(len);
    (from.min(to), to)
}

impl List {
    fn rows(&self, from: usize, to: usize, ctx: &Ctx) -> Rows {
        let (from, to) = clamp(from, to, self.entries.len());
        let part = &self.entries[from..to];
        let marked = self.marked[from..to].to_vec();
        let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        let cfg = ctx.cfg();
        let plain = cfg.plain_glyphs().then(|| cfg.glyphs());
        let (prefix, items) = to_page(&self.dir, part.iter().map(|e| full(&self.dir, e)).collect(), |p| st.tags.get(p).cloned(), plain.as_ref());
        Rows { from, prefix, items: items.into_iter().zip(marked).map(|(item, m)| Row { item, m }).collect() }
    }

    /// The rows around `cursor`, `span` on each side; all of a small listing.
    fn around(&self, cursor: usize, span: usize, ctx: &Ctx) -> Rows {
        if self.entries.len() <= WHOLE {
            return self.rows(0, WHOLE, ctx);
        }
        self.rows(cursor.saturating_sub(span), cursor + span, ctx)
    }

    fn marked(&self) -> impl Iterator<Item = &Entry> {
        // None marked: not a row looked at.
        let rows = if self.n_marked > 0 { self.entries.len() } else { 0 };
        self.entries.iter().zip(&self.marked).take(rows).filter(|(_, m)| **m).map(|(e, _)| e)
    }

    /// The paths of the marked entries, to find them again in another order or listing.
    fn marked_paths(&self) -> HashSet<PathBuf> {
        self.marked().map(|e| e.path_in(&self.dir).into_owned()).collect()
    }

    /// The entries whose paths are in `paths` marked, all others not.
    fn mark_paths(&mut self, paths: &HashSet<PathBuf>) {
        self.marked = if paths.is_empty() { vec![false; self.entries.len()] } else { self.entries.iter().map(|e| !e.is_parent() && paths.contains(&*e.path_in(&self.dir))).collect() };
        self.n_marked = self.marked.iter().filter(|m| **m).count();
    }

    /// The marked entries, copied: their counts are made (`Pending::done`) once the tabs' lock
    /// is let go, as a single marked file's first bytes are read.
    fn marks(&self) -> Pending {
        // A pass over the rows' marks per change, a path made only for the marked ones:
        // `Subject::of` needs them all.
        Pending(self.marked().map(|e| full(&self.dir, e)).collect())
    }

    fn up(&self) -> Option<PathBuf> {
        self.entries.first().filter(|e| e.is_parent()).map(|e| e.path_in(&self.dir).into_owned())
    }

    fn oci(&self) -> bool {
        self.entries.iter().any(|e| e.name == "oci-layout" && !e.is_dir)
    }

    fn find(&self, name: &str) -> Option<usize> {
        self.entries.iter().position(|e| page_name(e) == name || e.path_in(&self.dir).as_os_str() == name)
    }

    fn sort(&mut self, sort: SortKey, reverse: bool, measured: &HashMap<PathBuf, u64>) {
        // The marks follow their entries to their new rows.
        let marked = if self.n_marked > 0 { self.marked_paths() } else { HashSet::new() };
        self.sort_entries(sort, reverse, measured);
        if !marked.is_empty() {
            self.mark_paths(&marked);
        }
    }

    fn sort_entries(&mut self, sort: SortKey, reverse: bool, measured: &HashMap<PathBuf, u64>) {
        coxswain_core::fs::sort_in(&self.dir, &mut self.entries, sort, reverse, measured);
        if sort == SortKey::Commit
            && let Some(lasts) = history::last_changes_cached(&self.dir)
        {
            history::sort_by_last(&mut self.entries, &lasts, reverse);
        }
    }

    /// Sorted again as the page's listing number `generation`; refused when a later listing
    /// came first, whose rows the page holds as they came: sorting it would move other entries
    /// under the rows it marks by number.
    fn sort_as(&mut self, generation: u64, sort: SortKey, reverse: bool, measured: &HashMap<PathBuf, u64>) -> Res<()> {
        if self.generation > generation {
            return Err(STALE.into());
        }
        self.sort(sort, reverse, measured);
        self.generation = generation;
        Ok(())
    }

    /// Row `i` marked or not, the count kept.
    fn set(&mut self, i: usize, on: bool) {
        if let Some(m) = self.marked.get_mut(i)
            && *m != on
        {
            *m = on;
            if on { self.n_marked += 1 } else { self.n_marked -= 1 }
        }
    }

    fn mark(&mut self, op: MarkOp) {
        let real = |e: &Entry| !e.is_parent();
        match op {
            MarkOp::Toggle(i) => {
                if self.entries.get(i).is_some_and(real) {
                    self.set(i, !self.marked[i]);
                }
            }
            MarkOp::Range(a, b) => {
                for i in a..b.saturating_add(1).min(self.entries.len()) {
                    if real(&self.entries[i]) {
                        self.set(i, true);
                    }
                }
            }
            // As in a file explorer: everything in the folder, files and folders, but `..`.
            MarkOp::All => {
                for i in 0..self.entries.len() {
                    if real(&self.entries[i]) {
                        self.set(i, true);
                    }
                }
            }
            MarkOp::None => {
                self.marked.iter_mut().for_each(|m| *m = false);
                self.n_marked = 0;
            }
            MarkOp::Paths(paths) => {
                let paths: HashSet<PathBuf> = paths.into_iter().collect();
                for i in 0..self.entries.len() {
                    let e = &self.entries[i];
                    if real(e) && paths.contains(&names::path(&e.path_in(&self.dir))) {
                        self.set(i, true);
                    }
                }
            }
            MarkOp::Invert => {
                for i in 0..self.entries.len() {
                    if !self.entries[i].is_dir {
                        self.set(i, !self.marked[i]);
                    }
                }
            }
            MarkOp::Glob { patterns, on } => {
                // By letters, not bytes: `?` is one "æ" or "日", as in the terminal app.
                let pats: Vec<Vec<char>> = patterns.split([' ', ';', ',']).filter(|s| !s.is_empty()).map(|s| s.to_lowercase().chars().collect()).collect();
                for i in 0..self.entries.len() {
                    let e = &self.entries[i];
                    if e.is_dir {
                        continue;
                    }
                    let name: Vec<char> = e.name.to_lowercase().chars().collect();
                    if pats.iter().any(|g| coxswain_core::index::glob(g, &name)) {
                        self.set(i, on);
                    }
                }
            }
        }
    }
}

/// A change of marks.
#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MarkOp {
    /// The entry at this row.
    Toggle(usize),
    /// Rows from the first to the last, both included, marked.
    Range(usize, usize),
    All,
    None,
    /// These entries marked (those in the listing): what a check of checksums found changed.
    Paths(Vec<PathBuf>),
    /// The files' marks turned over; folders stay as they are.
    Invert,
    /// Files whose names match one of the patterns (`*.jpg *.png`), marked or unmarked.
    Glob { patterns: String, on: bool },
}

/// Read `dir` into tab `tab`: its marks stay where the folder is the same (those still there),
/// the cursor goes on `focus` (a name or a path), else stays at `cursor` as far as it can.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn tab_list(
    tab: u64,
    generation: u64,
    dir: PathBuf,
    show_hidden: bool,
    sort: SortKey,
    reverse: bool,
    focus: Option<String>,
    cursor: usize,
    span: usize,
    ctx: tauri::State<'_, Ctx>,
    tabs: tauri::State<'_, Tabs>,
) -> Res<TabListing> {
    let (mut entries, meta) = read_listing(dir, show_hidden, sort, reverse, &ctx).await?;
    crate::compare::hide_same(&meta.dir, &mut entries);
    let (mut answer, marks) = {
        let mut all = tabs.lock();
        let mut marked = HashSet::new();
        if let Some(old) = all.get(&tab) {
            if old.generation > generation {
                return Err(STALE.into());
            }
            if old.dir == meta.dir {
                marked = old.marked_paths();
            }
        }
        let mut list = List { generation, _hold: coxswain_core::archive::hold(&meta.dir), dir: meta.dir.clone(), marked: vec![], n_marked: 0, entries };
        list.mark_paths(&marked);
        let total = list.entries.len();
        let cursor = focus.and_then(|f| list.find(&f)).unwrap_or(cursor.min(total.saturating_sub(1)));
        let marks = list.marks();
        let answer = TabListing { total, up: list.up(), oci: list.oci(), cursor, rows: list.around(cursor, span, &ctx), marks: Marks::default(), meta: Some(meta) };
        all.insert(tab, list);
        (answer, marks)
    };
    answer.marks = marks.count().await?;
    Ok(answer)
}

/// Rows `from..to` of the tab's listing number `generation`; `None` when it has another now.
#[tauri::command(async)]
pub fn tab_rows(tab: u64, generation: u64, from: usize, to: usize, ctx: tauri::State<Ctx>, tabs: tauri::State<Tabs>) -> Res<Option<Rows>> {
    tabs.with(tab, |l| (l.generation == generation).then(|| l.rows(from, to, &ctx)))
}

/// Sort the tab's listing again, as number `generation`, the cursor kept on the entry at
/// `cursor`; by size, folders by their `measured` sizes (`fs::sort_in`).
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn tab_sort(tab: u64, generation: u64, sort: SortKey, reverse: bool, measured: HashMap<PathBuf, u64>, cursor: usize, span: usize, ctx: tauri::State<'_, Ctx>, tabs: tauri::State<'_, Tabs>) -> Res<TabListing> {
    let (mut answer, marks) = tabs.with(tab, |l| {
        let at = l.entries.get(cursor).map(|e| e.path_in(&l.dir).into_owned());
        l.sort_as(generation, sort, reverse, &measured)?;
        let cursor = at.and_then(|p| l.entries.iter().position(|e| e.path_in(&l.dir) == p.as_path())).unwrap_or(0);
        Ok::<_, String>((TabListing { meta: None, total: l.entries.len(), up: l.up(), oci: l.oci(), cursor, rows: l.around(cursor, span, &ctx), marks: Marks::default() }, l.marks()))
    })??;
    answer.marks = marks.count().await?;
    Ok(answer)
}

/// The row of the entry called `name` (or with that path).
#[tauri::command(async)]
pub fn tab_find(tab: u64, name: String, tabs: tauri::State<Tabs>) -> Res<Option<usize>> {
    tabs.with(tab, |l| l.find(&name))
}

/// Quick search: the first row whose name starts with `query` (`fs::quick_match`).
#[tauri::command(async)]
pub fn tab_quick(tab: u64, query: String, tabs: tauri::State<Tabs>) -> Res<Option<usize>> {
    tabs.with(tab, |l| coxswain_core::fs::quick_match(&l.entries, &query))
}

/// Change the marks of the tab's listing number `generation` (rows are by number: another
/// listing would have other entries there); what is marked now.
#[tauri::command]
pub async fn tab_mark(tab: u64, generation: u64, op: MarkOp, tabs: tauri::State<'_, Tabs>) -> Res<Marks> {
    let marks = tabs.with(tab, |l| {
        if l.generation != generation {
            return Err(STALE.to_string());
        }
        l.mark(op);
        Ok(l.marks())
    })??;
    marks.count().await
}

#[derive(Serialize)]
pub struct Pick {
    name: String,
    path: PathBuf,
    is_dir: bool,
}

/// Entries of the tab's listing, in its order, `..` never: the marked ones, the folders, or all.
#[tauri::command(async)]
pub fn tab_pick(tab: u64, which: String, tabs: tauri::State<Tabs>) -> Res<Vec<Pick>> {
    tabs.with(tab, |l| {
        let pick = |e: &Entry| Pick { name: page_name(e).into_owned(), path: names::path(&e.path_in(&l.dir)), is_dir: e.is_dir };
        match which.as_str() {
            "marked" => l.marked().map(pick).collect(),
            "dirs" => l.entries.iter().filter(|e| e.is_dir && !e.is_parent()).map(pick).collect(),
            _ => l.entries.iter().filter(|e| !e.is_parent()).map(pick).collect(),
        }
    })
}

/// The page started (again): no listing of an earlier page is kept.
#[tauri::command(async)]
pub fn tab_reset(tabs: tauri::State<Tabs>) {
    tabs.lock().clear();
}

/// A tab closed: its listing goes.
#[tauri::command(async)]
pub fn tab_drop(tab: u64, tabs: tauri::State<Tabs>) {
    tabs.lock().remove(&tab);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(names: &[(&str, bool)]) -> List {
        let dir = PathBuf::from("/d");
        let entries: Vec<Entry> = names
            .iter()
            .map(|&(name, is_dir)| Entry { name: name.into(), path: if name == ".." { "/".into() } else { PathBuf::new() }, is_dir, is_symlink: false, is_exec: false, hidden: false, size: 10, modified: 0, created: 0, online: false, referenced: 0, origin: PathBuf::new() })
            .collect();
        let n = entries.len();
        List { generation: 1, dir, entries, marked: vec![false; n], n_marked: 0, _hold: None }
    }

    #[test]
    fn marking_works_on_the_whole_listing_never_on_the_way_up() {
        let mut l = list(&[("..", true), ("src", true), ("a.rs", false), ("b.txt", false), ("C.RS", false)]);
        l.mark(MarkOp::All);
        assert_eq!(l.marks().done().count, 4, "all but ..");
        assert_eq!(l.marks().done().bytes, 30, "the files' bytes; a folder's size the page adds");
        assert_eq!(l.marks().done().dirs, [PathBuf::from("/d/src")]);
        l.mark(MarkOp::Invert);
        assert_eq!(l.marks().done().count, 1, "files turned over, folders kept");
        l.mark(MarkOp::None);
        l.mark(MarkOp::Glob { patterns: "*.rs;x".into(), on: true });
        let names: Vec<_> = l.marked().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["a.rs", "C.RS"], "in any case, in the listing's order");
        l.mark(MarkOp::Toggle(0));
        l.mark(MarkOp::Toggle(2));
        assert_eq!(l.marks().done().count, 1, "`..` is never marked; a marked one unmarked");
        l.mark(MarkOp::Range(0, 3));
        assert_eq!(l.marks().done().count, 4);
        assert_eq!(l.marks().done().subject.files, 3);
        l.mark(MarkOp::None);
        l.mark(MarkOp::Paths(vec![PathBuf::from("/d").join("b.txt"), PathBuf::from("/elsewhere")]));
        assert_eq!(l.marks().done().count, 1, "only what the listing has");
    }

    #[test]
    fn rows_asked_out_of_order_or_past_the_end_are_none() {
        assert_eq!(clamp(10, 5, 100), (5, 5), "a view that moved on: no rows, no panic");
        assert_eq!(clamp(60000, 400, 70000), (400, 400));
        assert_eq!(clamp(90, 200, 100), (90, 100));
        assert_eq!(clamp(200, 300, 100), (100, 100));
        assert_eq!(clamp(3, 7, 100), (3, 7));
    }

    #[test]
    fn a_panic_holding_the_listings_does_not_stop_listing() {
        let tabs = Tabs::default();
        tabs.lock().insert(1, list(&[("a", false)]));
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| tabs.with(1, |_| panic!("a command panicked"))));
        assert!(tabs.0.is_poisoned());
        assert_eq!(tabs.with(1, |l| l.entries.len()), Ok(1), "the next command still lists");
    }

    /// The cursor and the marks stay on a file whose name is no text, not on its look-alike.
    #[cfg(unix)]
    #[test]
    fn a_name_that_is_no_text_is_its_own_row() {
        let mut l = list(&[("a\u{FFFD}b", false), ("a\u{FFFD}b", false)]);
        l.entries[1].path = l.dir.join(<std::ffi::OsStr as std::os::unix::ffi::OsStrExt>::from_bytes(b"a\xffb"));
        assert_eq!(l.find("a\u{FFFD}b"), Some(0));
        assert_eq!(l.find("a\u{FFFD}b\0"), Some(1));
        l.mark(MarkOp::Paths(vec!["/d/a\u{FFFD}b".into()]));
        assert_eq!(l.marked, [true, false]);
        l.mark(MarkOp::None);
        l.mark(MarkOp::Toggle(1));
        let marked = l.marked_paths();
        l.mark_paths(&marked);
        assert_eq!(l.marked, [false, true]);
        l.mark(MarkOp::None);
        l.mark(MarkOp::Paths(vec!["/d/a\u{FFFD}b\0".into()]));
        assert_eq!(l.marked, [false, true]);
    }

    #[test]
    fn a_listing_is_found_by_name_or_path_and_sorted_again_in_place() {
        let mut l = list(&[("..", true), ("b", false), ("a", false)]);
        assert_eq!(l.find("b"), Some(1));
        let a = PathBuf::from("/d").join("a");
        assert_eq!(l.find(&a.to_string_lossy()), Some(2), "by path, with the system's separator");
        l.mark(MarkOp::Toggle(1));
        l.sort(SortKey::Name, false, &HashMap::new());
        assert_eq!(l.find("a"), Some(1), "`..` stays first");
        let names: Vec<_> = l.marked().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["b"], "a mark moves with its entry");
        assert_eq!(l.marked, [false, false, true]);
    }

    #[test]
    fn a_sort_asked_before_a_later_listing_leaves_that_listing_as_it_came() {
        let mut l = list(&[("..", true), ("b", false), ("a", false)]);
        l.generation = 7;
        assert_eq!(l.sort_as(6, SortKey::Name, false, &HashMap::new()), Err(STALE.to_string()));
        assert_eq!(l.find("b"), Some(1), "not sorted");
        l.sort_as(8, SortKey::Name, false, &HashMap::new()).unwrap();
        assert_eq!((l.find("a"), l.generation), (Some(1), 8));
    }
}
