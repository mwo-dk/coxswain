//! What Coxswain remembers between runs: the GUI session, favorites, tags, notes and recent
//! repositories. One JSON file in the data dir, written atomically.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FavoriteGroup {
    pub name: String,
    pub paths: Vec<PathBuf>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppState {
    /// Tabs, splits and view modes. Owned by the GUI; opaque here.
    pub session: serde_json::Value,
    /// The terminal app's tabs (`panel_tabs`): only while a side has more than one.
    /// One this version cannot read (a newer one's, a hand edit) is left out, never taken
    /// for a broken file that moves the whole state aside.
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "lenient")]
    pub terminal_tabs: Option<crate::panel_tabs::Saved>,
    pub favorites: Vec<FavoriteGroup>,
    /// Path -> tag color name.
    pub tags: BTreeMap<PathBuf, String>,
    /// Folder -> note text.
    pub notes: BTreeMap<PathBuf, String>,
    /// Most recent first: the last `RECENT_MAX` visited, and every pinned one.
    pub recent_repos: Vec<PathBuf>,
    /// Repositories pinned in the sidebar: they never drop out of `recent_repos`.
    pub pinned_repos: Vec<PathBuf>,
    /// Unix time of the last update check, and the latest version it found.
    pub update_checked: u64,
    pub latest_version: String,
    /// Who gave `latest_version`: the copy's channel, or GitHub when the channel could not say.
    #[serde(default)]
    pub latest_from: String,
    /// Notices (`notices`) dismissed, and the version last started, to tell of the next one.
    #[serde(default)]
    pub notices_dismissed: Vec<String>,
    #[serde(default)]
    pub seen_version: String,
    /// The version this install first started; empty for one that began before 3.0.0, which
    /// did not keep it (`notices::started`).
    pub first_version: String,
    /// The ending of the last archive packed (".7z"), suggested next time; empty: ".zip".
    pub pack_ending: String,
    /// The first-run guide was gone through or skipped.
    pub guide_seen: bool,
    /// What the start of 2.0 renamed in config.toml (`migrate`), for its notice.
    pub migrated: Vec<String>,
    /// How often each hint on the status line was shown (`menu::hint`).
    pub hints_shown: BTreeMap<String, u32>,
    /// Unix time of the last round of container image updates (`images`).
    pub images_checked: u64,
    /// Image -> the newer build a check found (`images::check`), until it is pulled: what the
    /// notice offers to update. Replaced by every check.
    pub images_newer: BTreeMap<String, String>,
    /// Container image -> Unix time a preview last ran in it (`images::stale`).
    pub images_used: BTreeMap<String, u64>,
    /// The servers a Subversion or CVS history may be read from (`wc::server`): each asked once.
    pub history_servers: Vec<String>,
    /// Preview tool -> the engine picked for it in a preview (`preview::converted`), until its
    /// kind's choice changes.
    pub preview_engines: BTreeMap<String, String>,
    /// What a newer Coxswain keeps here that this one does not know: saved as it was, so going
    /// back to an older version and forward again loses none of it.
    #[serde(flatten)]
    pub newer: serde_json::Map<String, serde_json::Value>,
    /// The file is there but could not be read (no permission, say): it is never saved over.
    #[serde(skip)]
    pub unreadable: bool,
}

impl Default for AppState {
    fn default() -> Self {
        AppState {
            session: serde_json::Value::Null,
            terminal_tabs: None,
            // Named in the language in use when the state is first created.
            favorites: vec![FavoriteGroup {
                name: crate::t!("state.favourites"),
                paths: vec![],
            }],
            tags: BTreeMap::new(),
            notes: BTreeMap::new(),
            recent_repos: vec![],
            pinned_repos: vec![],
            update_checked: 0,
            latest_version: String::new(),
            latest_from: String::new(),
            notices_dismissed: vec![],
            seen_version: String::new(),
            first_version: String::new(),
            pack_ending: String::new(),
            guide_seen: false,
            migrated: vec![],
            hints_shown: BTreeMap::new(),
            images_checked: 0,
            images_newer: BTreeMap::new(),
            images_used: BTreeMap::new(),
            history_servers: vec![],
            preview_engines: BTreeMap::new(),
            newer: serde_json::Map::new(),
            unreadable: false,
        }
    }
}

/// `T` when the value reads as one, else nothing: a part of the file this version does not
/// understand costs only that part.
fn lenient<'de, D: serde::Deserializer<'de>, T: serde::de::DeserializeOwned>(d: D) -> Result<Option<T>, D::Error> {
    Ok(serde_json::from_value(serde_json::Value::deserialize(d)?).ok())
}

/// How many repositories that are not pinned the sidebar keeps.
const RECENT_MAX: usize = 8;

/// A repository in the sidebar's list.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Repo {
    pub path: PathBuf,
    pub pinned: bool,
}

/// What a picker saved (`pick::keep_own_files`): read back instead of the file, so a notice
/// dismissed or a server allowed holds until the picker closes. One state per run.
static PICKED_STATE: std::sync::Mutex<Option<AppState>> = std::sync::Mutex::new(None);

fn picked_state() -> Option<AppState> {
    crate::pick::choosing().then(|| PICKED_STATE.lock().unwrap_or_else(|e| e.into_inner()).clone()).flatten()
}

/// Held by `write_lock` within this program.
static WRITING: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// What `write_lock` holds: this program's lock, and the file's that the other programs (the
/// other app, the search helper) take.
pub struct Writing {
    _file: Option<crate::fs::Held>,
    _here: std::sync::MutexGuard<'static, ()>,
}

/// Taken around every read, change and write of the state file (`AppState::edit_if`, the
/// desktop app's copy in memory), by every thread of every Coxswain program: a lock within the
/// program, and one on `state.lock` beside the file. Without that file (no data folder, a
/// system that cannot lock), or when another program holds it for two seconds (a stopped app,
/// a home on a network share whose locks hang), only this program's own writes wait for each
/// other.
pub fn write_lock() -> Writing {
    let here = WRITING.lock().unwrap_or_else(|e| e.into_inner());
    // A picker keeps its state in memory and makes nothing of Coxswain's own.
    let file = (!crate::pick::choosing()).then(AppState::path).flatten().and_then(|p| {
        crate::fs::private_dir(p.parent()?).ok()?;
        let f = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(p.with_extension("lock")).ok()?;
        for _ in 0..200 {
            match f.try_lock() {
                // Let go by an unlock, not only by closing (`fs::Held`).
                Ok(()) => return Some(crate::fs::Held(f)),
                Err(std::fs::TryLockError::WouldBlock) => std::thread::sleep(std::time::Duration::from_millis(10)),
                Err(_) => return None,
            }
        }
        None
    });
    Writing { _file: file, _here: here }
}

impl AppState {
    pub fn path() -> Option<PathBuf> {
        Some(crate::dirs::data_dir()?.join("coxswain").join("state.json"))
    }

    /// Missing file = defaults. A corrupt file (not JSON, not UTF-8) is moved aside to
    /// `state.json.bad` (`state.json.<time>.bad` when that is taken) so saving the defaults
    /// never destroys it, nor an earlier one.
    /// One that cannot be read gives defaults that are never saved over it.
    pub fn load_from(path: &Path) -> AppState {
        if let Some(st) = picked_state() {
            return st;
        }
        let bytes = match std::fs::read(path) {
            Ok(b) => b,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return AppState::default(),
            Err(_) => {
                return AppState {
                    unreadable: true,
                    ..AppState::default()
                };
            }
        };
        let mut st: AppState = serde_json::from_slice(&bytes).unwrap_or_else(|_| {
            let mut bad = path.with_extension("json.bad");
            if bad.exists() {
                bad = path.with_extension(format!("json.{}.bad", crate::fs::now()));
            }
            let _ = std::fs::rename(path, bad);
            AppState::default()
        });
        st.plain_paths();
        st
    }

    /// The paths saved by a version that kept Windows' `\\?\` in front (before 2.34.2) without
    /// it, as every path is now: a restored tab shows `C:\Users`, and a tag, a note or a
    /// favourite of such a path is found again. Nothing changes anywhere else.
    fn plain_paths(&mut self) {
        let plain = |p: &mut PathBuf| {
            let q = crate::fs::without_verbatim(p);
            if q != p.as_path() {
                *p = q.to_path_buf();
            }
        };
        if let Some(panes) = self.session.get_mut("panes").and_then(|v| v.as_array_mut()) {
            for tab in panes.iter_mut().filter_map(|p| p.get_mut("tabs")?.as_array_mut()).flatten() {
                if let Some(dir) = tab.get_mut("dir").filter(|d| d.is_string()) {
                    let mut p = PathBuf::from(dir.as_str().unwrap_or_default());
                    plain(&mut p);
                    *dir = serde_json::Value::String(p.to_string_lossy().into_owned());
                }
            }
        }
        let dedup = |v: &mut Vec<PathBuf>| {
            v.iter_mut().for_each(plain);
            let mut seen = std::collections::BTreeSet::new();
            v.retain(|p| seen.insert(p.clone()));
        };
        for g in &mut self.favorites {
            dedup(&mut g.paths);
        }
        dedup(&mut self.recent_repos);
        dedup(&mut self.pinned_repos);
        // A path saved both ways keeps what was saved under the plain one, the newer.
        for map in [&mut self.tags, &mut self.notes] {
            let (keep, old): (BTreeMap<_, _>, BTreeMap<_, _>) = std::mem::take(map).into_iter().partition(|(k, _)| crate::fs::without_verbatim(k) == k.as_path());
            *map = keep;
            for (mut k, v) in old {
                plain(&mut k);
                map.entry(k).or_insert(v);
            }
        }
    }

    pub fn save_to(&self, path: &Path) -> io::Result<()> {
        // A picker changes nothing of Coxswain's own, and says nothing of it: what was changed
        // holds for this run, in memory.
        if crate::pick::choosing() {
            *PICKED_STATE.lock().unwrap_or_else(|e| e.into_inner()) = Some(self.clone());
            return Ok(());
        }
        if self.unreadable {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!(
                    "{}: could not be read, so it is not saved over",
                    path.display()
                ),
            ));
        }
        // A path that is no text cannot be written down, and one would keep all the rest from it.
        let mut st = self.clone();
        let text = |p: &PathBuf| p.to_str().is_some();
        for list in st.favorites.iter_mut().map(|f| &mut f.paths).chain([&mut st.recent_repos, &mut st.pinned_repos]) {
            list.retain(text);
        }
        for map in [&mut st.tags, &mut st.notes] {
            map.retain(|p, _| text(p));
        }
        // A tab stays, in the folder above, so the one shown is still the one shown.
        for tab in st.terminal_tabs.iter_mut().flat_map(|t| &mut t.sides).flat_map(|s| &mut s.tabs) {
            while !text(&tab.dir) && tab.dir.pop() {}
        }
        // Notes, tags, favourites and recent folders: readable by the user alone.
        crate::fs::replace(path, &serde_json::to_vec_pretty(&st)?, true)
    }

    /// A copy kept in memory (the desktop app's) takes what was written since it was read (hint
    /// counts, dismissed notices, the terminal app's changes), before it is changed and saved.
    /// A missing or corrupt file leaves the copy as it is; one that cannot be read is never
    /// saved over.
    pub fn reload_from(&mut self, path: &Path) {
        if let Some(st) = picked_state() {
            return *self = st;
        }
        match std::fs::read(path) {
            Ok(bytes) => {
                if let Ok(st) = serde_json::from_slice(&bytes) {
                    *self = st;
                    self.plain_paths();
                }
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(_) => self.unreadable = true,
        }
    }

    pub fn reload(&mut self) {
        if let Some(p) = AppState::path() {
            self.reload_from(&p);
        }
    }

    /// The state file read, changed by `f` and written, all under `write_lock`: a change another
    /// thread or program makes meanwhile is never saved over. Written only when `f` says it
    /// changed something. What `f` gave comes back even when the write failed.
    pub fn edit_if<T>(f: impl FnOnce(&mut AppState) -> (T, bool)) -> (T, io::Result<()>) {
        let _held = write_lock();
        let mut st = AppState::load();
        let (out, changed) = f(&mut st);
        let saved = if changed { st.save() } else { Ok(()) };
        (out, saved)
    }

    /// `edit_if`, always written.
    pub fn edit<T>(f: impl FnOnce(&mut AppState) -> T) -> (T, io::Result<()>) {
        AppState::edit_if(|st| (f(st), true))
    }

    pub fn load() -> AppState {
        AppState::path()
            .map(|p| AppState::load_from(&p))
            .unwrap_or_default()
    }

    pub fn save(&self) -> io::Result<()> {
        match AppState::path() {
            Some(p) => self.save_to(&p),
            None => Err(io::Error::new(io::ErrorKind::NotFound, "no data directory")),
        }
    }

    /// Whether the first-run guide is due: on the very first start (no version was started
    /// before; one updated from 1.x has, and is told what is new instead), until it is closed.
    pub fn guide_due(&self) -> bool {
        !self.guide_seen && self.seen_version.is_empty()
    }

    /// The ending Pack suggests: the last one used, else ".zip".
    pub fn pack_ending(&self) -> &str {
        if crate::archive::pack_format(&self.pack_ending).is_some() {
            &self.pack_ending
        } else {
            ".zip"
        }
    }

    /// Moves `root` to the top of the recent repositories; false when it was there already, or
    /// its path is no text, which the list could not be saved or shown with.
    pub fn touch_repo(&mut self, root: &Path) -> bool {
        if root.to_str().is_none() || self.recent_repos.first().is_some_and(|r| r == root) {
            return false;
        }
        self.recent_repos.retain(|r| r != root);
        self.recent_repos.insert(0, root.to_path_buf());
        self.trim_repos();
        true
    }

    /// Drops the oldest repositories that are not pinned beyond `RECENT_MAX`.
    fn trim_repos(&mut self) {
        let mut kept = 0;
        let pinned = &self.pinned_repos;
        self.recent_repos.retain(|r| {
            pinned.contains(r) || {
                kept += 1;
                kept <= RECENT_MAX
            }
        });
    }

    /// Pins `root` (it never drops out) or unpins it (it keeps its place by its last visit, and
    /// goes when that is older than the last `RECENT_MAX` others); false when nothing changed.
    pub fn pin_repo(&mut self, root: &Path, pin: bool) -> bool {
        if self.pinned_repos.iter().any(|r| r == root) == pin {
            return false;
        }
        if pin {
            self.pinned_repos.push(root.to_path_buf());
            if !self.recent_repos.iter().any(|r| r == root) {
                self.recent_repos.insert(0, root.to_path_buf());
            }
        } else {
            self.pinned_repos.retain(|r| r != root);
            self.trim_repos();
        }
        true
    }

    /// Takes `root` out of the list, pinned or not; false when it was not there.
    pub fn remove_repo(&mut self, root: &Path) -> bool {
        let n = self.recent_repos.len() + self.pinned_repos.len();
        self.recent_repos.retain(|r| r != root);
        self.pinned_repos.retain(|r| r != root);
        n != self.recent_repos.len() + self.pinned_repos.len()
    }

    /// The sidebar's list: the pinned ones first, then the rest, each part by folder name
    /// (case and accents aside, the whole path when two names are the same) or, with `by_name`
    /// false, most recently visited first.
    pub fn repos(&self, by_name: bool) -> Vec<Repo> {
        let mut v: Vec<Repo> = self
            .recent_repos
            .iter()
            .map(|p| Repo {
                path: p.clone(),
                pinned: self.pinned_repos.contains(p),
            })
            .collect();
        let name = |p: &Path| {
            let n = p.file_name().map(|n| n.to_string_lossy()).unwrap_or_default();
            (crate::features::fold(&n), crate::features::fold(&p.to_string_lossy()))
        };
        if by_name {
            v.sort_by_cached_key(|r| (!r.pinned, name(&r.path)));
        } else {
            v.sort_by_key(|r| !r.pinned);
        }
        v
    }

    /// Empty color or text removes the entry.
    pub fn set_tag(&mut self, path: &Path, color: &str) {
        if color.is_empty() {
            self.tags.remove(path);
        } else {
            self.tags.insert(path.to_path_buf(), color.into());
        }
    }

    pub fn set_note(&mut self, dir: &Path, text: &str) {
        if text.trim().is_empty() {
            self.notes.remove(dir);
        } else {
            self.notes.insert(dir.to_path_buf(), text.into());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One path that is no text (a repository visited in such a folder) does not keep all the
    /// rest from being saved.
    #[cfg(unix)]
    #[test]
    fn a_path_that_is_no_text_does_not_stop_the_state_from_being_saved() {
        let d = std::env::temp_dir().join(format!("coxswain-test-odd-state-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let odd = Path::new(<std::ffi::OsStr as std::os::unix::ffi::OsStrExt>::from_bytes(b"/src/a\xffb"));
        let mut st = AppState::default();
        st.touch_repo(Path::new("/src/good"));
        assert!(!st.touch_repo(odd));
        st.recent_repos.push(odd.into());
        st.set_tag(odd, "red");
        st.set_tag(Path::new("/src/good"), "blue");
        // The terminal app's tabs: all stay, the odd one in the folder above it.
        let tab = |dir: &Path| crate::panel_tabs::SavedTab { dir: dir.into(), ..Default::default() };
        let side = |tabs: Vec<_>, active| crate::panel_tabs::SavedSide { tabs, active };
        st.terminal_tabs = crate::panel_tabs::Saved::of([side(vec![tab(odd), tab(Path::new("/a")), tab(Path::new("/b"))], 2), side(vec![tab(odd)], 0)]);
        st.save_to(&d.join("state.json")).unwrap();
        let back = AppState::load_from(&d.join("state.json"));
        let sides = back.terminal_tabs.unwrap().sides;
        assert_eq!(sides, [side(vec![tab(Path::new("/src")), tab(Path::new("/a")), tab(Path::new("/b"))], 2), side(vec![tab(Path::new("/src"))], 0)]);
        assert_eq!(back.recent_repos, [PathBuf::from("/src/good")]);
        assert_eq!(back.tags.into_iter().collect::<Vec<_>>(), [(PathBuf::from("/src/good"), "blue".to_string())]);
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// Tabs kept in a shape this version does not know cost only the tabs: the rest of the
    /// file is read, and not moved aside as broken.
    #[test]
    fn terminal_tabs_it_cannot_read_are_left_out() {
        let dir = std::env::temp_dir().join(format!("coxswain-state-tabs-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("state.json");
        std::fs::write(&path, r#"{"notes": {"/a": "kept"}, "terminal_tabs": {"sides": [{"tabs": [{"dir": "/a", "sort": "by_mood"}]}]}}"#).unwrap();
        let st = AppState::load_from(&path);
        assert_eq!(st.notes.get(Path::new("/a")).map(String::as_str), Some("kept"));
        assert_eq!(st.terminal_tabs, None);
        assert!(path.exists() && !path.with_extension("json.bad").exists());
        std::fs::write(&path, r#"{"terminal_tabs": {"sides": [{"tabs": [{"dir": "/a"}, {"dir": "/b", "sort": "size"}], "active": 1}]}}"#).unwrap();
        let st = AppState::load_from(&path);
        assert_eq!(st.terminal_tabs.unwrap().sides[0].tabs[1].sort, crate::fs::SortKey::Size);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn changes_made_at_once_on_many_threads_are_all_kept() {
        // Each thread reads, changes and writes the file over and over; none saves over another.
        // The test home outlives a run: an earlier run's keys go first.
        AppState::edit(|st| st.hints_shown.retain(|k, _| !k.starts_with("at-once-"))).1.unwrap();
        let start = std::sync::Arc::new(std::sync::Barrier::new(8));
        let threads: Vec<_> = (0..8)
            .map(|t| {
                let start = start.clone();
                std::thread::spawn(move || {
                    start.wait();
                    for i in 0..25 {
                        AppState::edit(|st| st.hints_shown.insert(format!("at-once-{t}-{i}"), 1)).1.unwrap();
                    }
                })
            })
            .collect();
        threads.into_iter().for_each(|t| t.join().unwrap());
        let kept = AppState::load().hints_shown.keys().filter(|k| k.starts_with("at-once-")).count();
        assert_eq!(kept, 8 * 25);
    }

    #[test]
    fn repos_pin_remove_and_order() {
        let mut s = AppState::default();
        let p = |n: &str| PathBuf::from(format!("/src/{n}"));
        for n in ["Zeta", "alpha", "Émile", "beta"] {
            s.touch_repo(&p(n));
        }
        let names = |s: &AppState, by_name| s.repos(by_name).iter().map(|r| r.path.file_name().unwrap().to_string_lossy().into_owned()).collect::<Vec<_>>();
        assert_eq!(names(&s, true), ["alpha", "beta", "Émile", "Zeta"], "case and accents aside");
        assert_eq!(names(&s, false), ["beta", "Émile", "alpha", "Zeta"], "newest first");
        assert!(s.pin_repo(&p("Zeta"), true));
        assert!(!s.pin_repo(&p("Zeta"), true));
        assert_eq!(names(&s, true)[0], "Zeta", "pinned first");
        assert!(s.repos(true)[0].pinned);
        // Twenty more visits: the pinned one stays, eight unpinned are kept.
        for i in 0..20 {
            s.touch_repo(&p(&format!("r{i}")));
        }
        assert_eq!(s.recent_repos.len(), RECENT_MAX + 1);
        assert!(s.recent_repos.contains(&p("Zeta")));
        assert!(s.pin_repo(&p("Zeta"), false));
        assert_eq!(s.recent_repos.len(), RECENT_MAX, "unpinned: the oldest goes");
        assert!(s.remove_repo(&p("r19")));
        assert!(!s.remove_repo(&p("r19")));
        assert!(!s.recent_repos.contains(&p("r19")));
    }

    /// A state saved with Windows' `\\?\` paths loads without it there: the tab shows
    /// `C:\Users\ann`, its tag and note are found by the path a listing now gives. Elsewhere such
    /// a name is an ordinary one and stays as it was.
    #[test]
    fn verbatim_paths_load_plain() {
        let d = std::env::temp_dir().join(format!("coxswain-state-plain-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let f = d.join("state.json");
        std::fs::write(&f, r#"{
            "session": {"panes": [{"tabs": [{"dir": "\\\\?\\C:\\Users\\ann", "view": "full"}, {"dir": "C:\\Temp"}]}, {"tabs": [{"view": "brief"}]}], "dual": true},
            "favorites": [{"name": "F", "paths": ["\\\\?\\D:\\Music"]}],
            "tags": {"\\\\?\\C:\\Users\\ann\\a.txt": "red", "\\\\?\\C:\\b": "old", "C:\\b": "new"},
            "notes": {"\\\\?\\C:\\Users\\ann": "todo"},
            "recent_repos": ["\\\\?\\C:\\src\\x", "C:\\src\\x"],
            "pinned_repos": ["\\\\?\\C:\\src\\x"]
        }"#).unwrap();
        let st = AppState::load_from(&f);
        let (ann, music, a, repo) = if cfg!(windows) {
            (r"C:\Users\ann", r"D:\Music", r"C:\Users\ann\a.txt", r"C:\src\x")
        } else {
            (r"\\?\C:\Users\ann", r"\\?\D:\Music", r"\\?\C:\Users\ann\a.txt", r"\\?\C:\src\x")
        };
        let tabs = &st.session["panes"][0]["tabs"];
        assert_eq!(tabs[0]["dir"], ann);
        assert_eq!(tabs[0]["view"], "full", "the rest of the tab as it was");
        assert_eq!(tabs[1]["dir"], r"C:\Temp");
        assert!(st.session["panes"][1]["tabs"][0].get("dir").is_none());
        assert_eq!(st.session["dual"], true);
        assert_eq!(st.favorites[0].paths, [PathBuf::from(music)]);
        assert_eq!(st.tags.get(Path::new(a)).map(String::as_str), Some("red"));
        assert_eq!(st.notes.get(Path::new(ann)).map(String::as_str), Some("todo"));
        assert_eq!(st.tags.get(Path::new(r"C:\b")).map(String::as_str), Some("new"), "the plain one wins");
        if cfg!(windows) {
            assert_eq!(st.recent_repos, [PathBuf::from(repo)], "saved both ways: once");
        } else {
            assert_eq!(st.recent_repos, [PathBuf::from(repo), PathBuf::from(r"C:\src\x")]);
        }
        assert_eq!(st.pinned_repos, [PathBuf::from(repo)]);
        let mut kept = AppState::default();
        kept.reload_from(&f);
        assert_eq!(kept, st, "a reload cleans them the same way");
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn state_roundtrip_and_corrupt_file() {
        let d = std::env::temp_dir().join(format!("coxswain-state-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let f = d.join("state.json");
        assert_eq!(AppState::load_from(&f), AppState::default());

        let mut s = AppState::default();
        s.set_tag(Path::new("/a"), "red");
        s.set_note(Path::new("/p"), "todo: ship it");
        for i in 0..20 {
            s.touch_repo(Path::new(&format!("/r{i}")));
        }
        assert!(s.touch_repo(Path::new("/r5")));
        assert!(!s.touch_repo(Path::new("/r5")));
        s.session = serde_json::json!({"tabs": [1, 2]});
        s.save_to(&f).unwrap();
        let back = AppState::load_from(&f);
        assert_eq!(back, s);
        assert_eq!(back.recent_repos.len(), RECENT_MAX);
        assert_eq!(back.recent_repos[0], Path::new("/r5"));

        s.set_tag(Path::new("/a"), "");
        s.set_note(Path::new("/p"), "  ");
        assert!(s.tags.is_empty() && s.notes.is_empty());

        std::fs::write(&f, "{not json").unwrap();
        assert_eq!(AppState::load_from(&f), AppState::default());
        let bad = |d: &Path| {
            std::fs::read_dir(d)
                .unwrap()
                .flatten()
                .filter(|e| e.file_name().to_string_lossy().ends_with(".bad"))
                .count()
        };
        assert_eq!(bad(&d), 1);
        // Not UTF-8 is corrupt too.
        std::fs::write(&f, b"\xff\xfe{}").unwrap();
        assert_eq!(AppState::load_from(&f), AppState::default());
        assert!(!f.exists() && bad(&d) == 2, "the first one is kept");
        // A file that cannot be read is never saved over.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            s.save_to(&f).unwrap();
            std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o000)).unwrap();
            let locked = AppState::load_from(&f);
            // Root reads it anyway.
            if locked.unreadable {
                assert!(locked.save_to(&f).is_err());
            }
            std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o600)).unwrap();
            assert_eq!(AppState::load_from(&f), s);
        }
        // What a newer version wrote is saved again as it was.
        std::fs::write(&f, r#"{"tags": {"/a": "red"}, "later_thing": {"x": [1, 2]}}"#).unwrap();
        let older = AppState::load_from(&f);
        older.save_to(&f).unwrap();
        let back: serde_json::Value = serde_json::from_slice(&std::fs::read(&f).unwrap()).unwrap();
        assert_eq!(back["later_thing"], serde_json::json!({"x": [1, 2]}));
        assert_eq!(back["tags"]["/a"], "red");
        s.save_to(&f).unwrap();
        // A copy kept in memory takes what another app saved since.
        let mut kept = s.clone();
        let mut other = AppState::load_from(&f);
        other.hints_shown.insert("find_scope".into(), 3);
        other.save_to(&f).unwrap();
        kept.reload_from(&f);
        assert_eq!(kept.hints_shown.get("find_scope"), Some(&3));
        std::fs::write(&f, "{not json").unwrap();
        kept.reload_from(&f);
        assert_eq!(
            kept.hints_shown.get("find_scope"),
            Some(&3),
            "corrupt: kept as it was"
        );
        std::fs::remove_dir_all(d).unwrap();
    }
}
