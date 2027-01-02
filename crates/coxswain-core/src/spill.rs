//! What Coxswain leaves on the disk by itself, kept in bounds: the previews no one looked at for
//! a month go, and the passing names a copy writes beside its destination
//! (`.name.coxswain-tmp-…`, a disk image's `.name.<run>.coxswain-tmp`, the editor's
//! `.name.coxswain-<run>-….tmp`) are noted, so the next start removes what a run that was killed
//! or crashed left in the user's folders.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, SystemTime};

/// A preview folder not shown for this long goes (`prune_previews`).
pub const PREVIEWS_KEPT: Duration = Duration::from_secs(30 * 24 * 3600);
/// The most the preview cache keeps: past it, the folders shown longest ago go first.
pub const PREVIEWS_MOST: u64 = 4 << 30;
/// A folder shown again is marked used at most this often, so thumbnails write nothing on each look.
const MARK_EVERY: Duration = Duration::from_secs(24 * 3600);
/// `prune_previews` looks through the folder at most this often in one run.
const PRUNE_EVERY: Duration = Duration::from_secs(6 * 3600);
/// The file that says a preview is being made: one there means the run making it never ended
/// (killed, the power gone), so what is beside it is not a whole preview.
pub const MAKING: &str = ".making";

/// The preview cache: `previews/` in the cache folder.
pub fn previews_dir() -> Option<PathBuf> {
    Some(crate::helper::folder()?.join("previews"))
}

/// The preview folder `dir` was shown now: its date moves (by a file made and removed in it, which
/// works on every system), so `prune_previews` keeps it. Nothing when it is not there.
pub fn used(dir: &Path) {
    let old = std::fs::metadata(dir)
        .and_then(|m| m.modified())
        .is_ok_and(|t| t.elapsed().unwrap_or_default() > MARK_EVERY);
    if old {
        let mark = dir.join(".used");
        if std::fs::File::create(&mark).is_ok() {
            let _ = std::fs::remove_file(&mark);
        }
    }
}

/// `dir` is being made: `.making` in it until `whole` says the result is complete. A run cut
/// short (killed, the power gone) or one that failed leaves it, so what is there is made again
/// the next time, never shown as a whole preview.
pub fn begin(dir: &Path) {
    let _ = std::fs::write(dir.join(MAKING), "");
}

/// The preview in `dir` is complete: `begin`'s mark goes.
pub fn whole(dir: &Path) {
    let _ = std::fs::remove_file(dir.join(MAKING));
}

/// A run that made a preview in `dir` never ended.
pub fn half_made(dir: &Path) -> bool {
    dir.join(MAKING).exists()
}

/// The preview folders not shown for `PREVIEWS_KEPT`, removed; at most every `PRUNE_EVERY` in a
/// run. A folder being made now has today's date, so it stays.
pub fn prune_previews() {
    static LAST: Mutex<Option<SystemTime>> = Mutex::new(None);
    {
        let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
        if last.is_some_and(|t| t.elapsed().unwrap_or_default() < PRUNE_EVERY) {
            return;
        }
        *last = Some(SystemTime::now());
    }
    if let Some(dir) = previews_dir() {
        prune_in(&dir, PREVIEWS_KEPT, PREVIEWS_MOST);
    }
}

/// The folders in `dir` not shown for `age` removed, then the ones shown longest ago until all
/// of them take no more than `most`. Each is first renamed `.gone-…`, so a look meanwhile finds
/// none and makes it anew, never a folder half removed; a `.gone-…` a cut prune left goes too.
fn prune_in(dir: &Path, age: Duration, most: u64) {
    let mut kept: Vec<(SystemTime, u64, PathBuf)> = vec![];
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let Ok(m) = std::fs::symlink_metadata(e.path()) else {
            continue;
        };
        if !m.is_dir() {
            continue;
        }
        if name.starts_with(".gone-") {
            let _ = std::fs::remove_dir_all(e.path());
            continue;
        }
        let Ok(when) = m.modified() else { continue };
        if when.elapsed().unwrap_or_default() > age {
            gone(&e.path());
        } else {
            kept.push((when, crate::fs::dir_size(&e.path()).0, e.path()));
        }
    }
    let mut total: u64 = kept.iter().map(|k| k.1).sum();
    kept.sort();
    for (_, bytes, path) in kept {
        if total <= most {
            break;
        }
        gone(&path);
        // Counted as gone even when it could not go, so no newer one goes in its stead.
        total = total.saturating_sub(bytes);
    }
}

/// A preview folder renamed out of the way, then removed.
pub(crate) fn gone(path: &Path) {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let aside = path.with_file_name(format!(".gone-{name}-{}", std::process::id()));
    if std::fs::rename(path, &aside).is_ok() {
        let _ = std::fs::remove_dir_all(&aside);
    }
}

// ---------------------------------------------------------------- passing names beside copies

/// This run's name in the names of its lists, folders and passing names: `<pid>_<8 hex>`, its
/// process id and a random part, so runs that share a process id (each launch in a Flatpak
/// sandbox is the same process there) never take each other's for their own.
pub fn run() -> &'static str {
    static RUN: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    RUN.get_or_init(|| {
        use std::hash::{BuildHasher, Hasher};
        // Seeded at random for each process.
        let mut h = std::collections::hash_map::RandomState::new().build_hasher();
        h.write_u128(
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos()),
        );
        format!("{}_{:08x}", std::process::id(), h.finish() as u32)
    })
}

/// This run's list of the folders it wrote passing names in and the passing folders it made,
/// `staging/<run>` in the cache, held locked while the run lives: a list no one holds is a run
/// that ended.
struct Journal {
    file: std::fs::File,
    seen: std::collections::HashSet<PathBuf>,
}

static JOURNAL: Mutex<Option<Journal>> = Mutex::new(None);
/// The list could not be made (no cache folder, a lock refused): not tried again for each file.
static NO_JOURNAL: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn staging_dir() -> Option<PathBuf> {
    Some(crate::helper::folder()?.join("staging"))
}

/// Where the notes of what was left are: among the lists; a test's apart from the others', whose
/// notices they would be.
fn notes_dir() -> Option<PathBuf> {
    let dir = staging_dir()?;
    Some(if cfg!(test) { dir.join(format!("notes-{:?}", std::thread::current().id())) } else { dir })
}

/// A passing name is about to be written in `dir`: noted once per folder in this run, so a crash
/// leaves a list of where to look. Folders inside a passing one go with it and are not noted.
pub(crate) fn staging_in(dir: &Path) {
    if dir
        .components()
        .any(|c| ours(&c.as_os_str().to_string_lossy(), None))
    {
        return;
    }
    in_journal(|j| {
        if j.seen.insert(dir.to_path_buf()) {
            let _ = j.file.write_all(format!("{}\n", line_of(dir)).as_bytes());
        }
    });
}

/// The passing folder at `path` was made by this run, is `id`, and no one else can put anything
/// in it (`fs::Passing`): noted before anything is written in it, so the start after a crash
/// may take away all of it, and only it. Once per folder, after the one it is in (`staging_in`).
pub(crate) fn made(path: &Path, id: &crate::pinned::Id) {
    let line = serde_json::to_string(&Line { path: path.to_path_buf(), id: Some(*id), made: true, kept: false }).unwrap_or_default();
    in_journal(|j| {
        // Whole in one write, so none is cut short and it costs one call.
        let _ = j.file.write_all(format!("{line}\n").as_bytes());
        sync_soon(&j.file);
    });
}

/// The passing folder `path`, which this run may have noted as made, holds what came out and is to
/// stay: no start removes it from now on, also after a power cut. An error when that cannot be noted.
pub(crate) fn keep(path: &Path) -> std::io::Result<()> {
    #[cfg(test)]
    if KEEPS_NOT.get() {
        return Err(std::io::ErrorKind::StorageFull.into());
    }
    let line = serde_json::to_string(&Line { path: path.to_path_buf(), id: None, made: false, kept: true })?;
    let mut noted = Ok(());
    in_journal(|j| noted = note_kept(j, &line, staging_dir().map(|d| d.join(run()))));
    noted
}

/// `line` in this run's list, on the disk. A list that does not take it (a full disk) goes: it would
/// have the folder removed after a crash, and without it only what other copies left stays too. What
/// this run makes from then on is noted in a new one, where one can be made.
fn note_kept(j: &mut Journal, line: &str, list: Option<PathBuf>) -> std::io::Result<()> {
    j.file.write_all(format!("{line}\n").as_bytes()).and_then(|()| crate::fs::sync_file(&j.file)).inspect_err(|_| {
        if let Some(list) = list
            && std::fs::remove_file(&list).is_ok()
            && let Some(new) = open_list(&list)
        {
            *j = new;
        }
    })
}

#[cfg(test)]
thread_local! {
    /// `keep` cannot note anything, for a test.
    pub(crate) static KEEPS_NOT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Another app that looks at the list while it is made and not yet held, for a test.
    static UNHELD: std::cell::Cell<Option<fn(&Path)>> = const { std::cell::Cell::new(None) };
}

/// The list brought to the disk within a second, for when the power goes, on a thread of its
/// own: a copy never waits for it, and many small ones share one. (A run that crashes or is
/// killed needs none: what was written stays with the system.)
fn sync_soon(list: &std::fs::File) {
    use std::sync::atomic::{AtomicBool, Ordering};
    static WAITING: AtomicBool = AtomicBool::new(false);
    if WAITING.swap(true, Ordering::Relaxed) {
        return;
    }
    let Ok(list) = list.try_clone() else {
        WAITING.store(false, Ordering::Relaxed);
        return;
    };
    let waits = std::thread::Builder::new().spawn(move || {
        std::thread::sleep(Duration::from_secs(1));
        // Before it: a line written meanwhile gets a turn of its own.
        WAITING.store(false, Ordering::Relaxed);
        let _ = list.sync_data();
    });
    if waits.is_err() {
        WAITING.store(false, Ordering::Relaxed);
    }
}

/// `f` with this run's list, made when there is none yet; not at all where none can be made.
fn in_journal(f: impl FnOnce(&mut Journal)) {
    use std::sync::atomic::Ordering;
    if NO_JOURNAL.load(Ordering::Relaxed) {
        return;
    }
    let mut j = JOURNAL.lock().unwrap_or_else(|e| e.into_inner());
    if j.is_none() {
        *j = open_journal();
        if j.is_none() {
            NO_JOURNAL.store(true, Ordering::Relaxed);
        }
    }
    if let Some(j) = j.as_mut() {
        f(j);
    }
}

/// A line of a run's list: a folder passing names were written in, or with `made` a passing
/// folder the run made. Up to 3.3.0 a line was the folder's path alone.
#[derive(serde::Serialize, serde::Deserialize)]
struct Line {
    #[serde(with = "path_json")]
    path: PathBuf,
    /// Which folder it is, so the empty one a disk is mounted on is not taken for the disk's.
    #[serde(default)]
    id: Option<crate::pinned::Id>,
    #[serde(default)]
    made: bool,
    /// The passing folder made before holds what came out whole: the start leaves it, and names it.
    #[serde(default)]
    kept: bool,
}

/// Which folder is at `dir` now; `None` when it cannot be told.
fn id_of(dir: &Path) -> Option<crate::pinned::Id> {
    Some(crate::pinned::dir::Dir::root(dir).ok()?.stat().ok()?.id)
}

/// A folder as a line of a run's list, so the sweep finds the very folder.
fn line_of(dir: &Path) -> String {
    serde_json::to_string(&Line { path: dir.to_path_buf(), id: id_of(dir), made: false, kept: false }).unwrap_or_default()
}

/// A line of a run's list read back; `None` for one it does not give: cut short, or a newer version's.
fn read_line(line: &[u8]) -> Option<Line> {
    // Not through a `Value`, which cannot hold the 128-bit numbers of ReFS.
    if line.starts_with(b"{") {
        return serde_json::from_slice(line).ok();
    }
    Some(Line { path: path_json::path(serde_json::from_slice(line).ok()?)?, id: None, made: false, kept: false })
}

/// A path in JSON, every path whole: a string, or where it is not UTF-8 (possible on the BSDs,
/// illumos and Linux, and Windows' unpaired surrogates) its raw bytes (unix) or UTF-16 units
/// (Windows) as an array. For `#[serde(with = "crate::spill::path_json")]` too.
pub(crate) mod path_json {
    use std::path::{Path, PathBuf};

    pub(crate) fn value(p: &Path) -> serde_json::Value {
        if let Some(s) = p.to_str() {
            return s.into();
        }
        #[cfg(unix)]
        let raw: Vec<u16> = std::os::unix::ffi::OsStrExt::as_bytes(p.as_os_str())
            .iter()
            .map(|&b| u16::from(b))
            .collect();
        #[cfg(windows)]
        let raw: Vec<u16> = std::os::windows::ffi::OsStrExt::encode_wide(p.as_os_str()).collect();
        raw.into()
    }

    /// `value` read back; `None` for a value it does not give.
    pub(crate) fn path(v: serde_json::Value) -> Option<PathBuf> {
        match v {
            serde_json::Value::String(s) => Some(PathBuf::from(s)),
            serde_json::Value::Array(units) => {
                let units: Vec<u16> = units
                    .iter()
                    .map(|u| u.as_u64().and_then(|u| u16::try_from(u).ok()))
                    .collect::<Option<_>>()?;
                #[cfg(unix)]
                let os = <std::ffi::OsString as std::os::unix::ffi::OsStringExt>::from_vec(
                    units
                        .iter()
                        .map(|&u| u8::try_from(u).ok())
                        .collect::<Option<Vec<u8>>>()?,
                );
                #[cfg(windows)]
                let os =
                    <std::ffi::OsString as std::os::windows::ffi::OsStringExt>::from_wide(&units);
                Some(PathBuf::from(os))
            }
            _ => None,
        }
    }

    pub(crate) fn serialize<S: serde::Serializer>(p: &Path, s: S) -> Result<S::Ok, S::Error> {
        serde::Serialize::serialize(&value(p), s)
    }

    pub(crate) fn deserialize<'de, D: serde::Deserializer<'de>>(d: D) -> Result<PathBuf, D::Error> {
        let v = <serde_json::Value as serde::Deserialize>::deserialize(d)?;
        path(v).ok_or_else(|| serde::de::Error::custom("not a path"))
    }
}

fn open_journal() -> Option<Journal> {
    let dir = staging_dir()?;
    crate::fs::private_dir(&dir).ok()?;
    open_list(&dir.join(run()))
}

/// A new list at `list`, which is there only once it is held: one that is free says its run ended
/// (`alive`), and another app would clear what that run works on. So it is made and locked under
/// a name no run has.
fn open_list(list: &Path) -> Option<Journal> {
    let new = list.with_file_name(format!("new-{}", list.file_name()?.to_string_lossy()));
    // Readable too: Windows locks only a handle that may read or write the whole file.
    let file = std::fs::OpenOptions::new().create(true).read(true).append(true).open(&new).ok()?;
    #[cfg(test)]
    if let Some(f) = UNHELD.get() {
        f(list);
    }
    if file.try_lock().is_err() || std::fs::rename(&new, list).is_err() {
        let _ = std::fs::remove_file(&new);
        return None;
    }
    Some(Journal { file, seen: Default::default() })
}

/// A passing name: a copy's `.name.coxswain-tmp-<run>-…` (a file or a folder), a disk image's
/// `.name.<run>.coxswain-tmp`, a save's `.name.coxswain-<run>-….tmp`; with `run`, only that
/// run's (`run()`, or a bare process id from an older version).
pub(crate) fn ours(name: &str, run: Option<&str>) -> bool {
    if !name.starts_with('.') {
        return false;
    }
    match run {
        Some(run) => {
            name.contains(&format!(".coxswain-tmp-{run}-"))
                || name.ends_with(&format!(".{run}.coxswain-tmp"))
                || (name.contains(&format!(".coxswain-{run}-")) && name.ends_with(".tmp"))
        }
        None => name.contains(".coxswain-tmp-") || name.ends_with(".coxswain-tmp"),
    }
}

/// At start: what runs that ended without tidying (a crash, a kill, the power gone) left beside
/// their copies, removed: only names of `ours` with that run's name, in the folders its list
/// names, never through a link; a folder with something in it only when the list says which one
/// was made and it is that one still, this user's alone (`fs::remove_noted`). Any other is left,
/// and a notice names it (`left`). A list a running app holds is left.
pub fn sweep_staging() {
    if let Some(dir) = staging_dir() {
        sweep_staging_in(&dir, SWEEP_WAIT);
    }
}

/// How long the start waits for the lists' sweeps; one still going on (a network folder that
/// does not answer) goes on by itself, and the others are not held behind it.
const SWEEP_WAIT: Duration = Duration::from_secs(60);

/// Each ended run's list swept on a thread of its own, waited for up to `wait` in all.
fn sweep_staging_in(dir: &Path, wait: Duration) {
    let (done, all_done) = std::sync::mpsc::channel();
    let mut started = 1;
    let end = std::time::Instant::now() + wait;
    {
        let (done, dir) = (done.clone(), dir.to_path_buf());
        std::thread::spawn(move || {
            forget_gone(&dir);
            let _ = done.send(());
        });
    }
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        // A list whose run was cut short before it got its name (`open_list`): empty. Not one of
        // today: its run may be about to lock it.
        if name.strip_prefix("new-").is_some_and(|n| run_of(n) == Some(n)) {
            let day = Duration::from_secs(24 * 3600);
            if e.metadata().and_then(|m| m.modified()).is_ok_and(|t| t.elapsed().unwrap_or_default() > day) && held(&e.path()) == Some(false) {
                let _ = std::fs::remove_file(e.path());
            }
            continue;
        }
        if name == run() || run_of(&name) != Some(name.as_str()) {
            continue;
        }
        let done = done.clone();
        started += 1;
        std::thread::spawn(move || {
            sweep_list(&e.path(), &name, end);
            let _ = done.send(());
        });
    }
    for _ in 0..started {
        let left = end.saturating_duration_since(std::time::Instant::now());
        if all_done.recv_timeout(left).is_err() {
            break;
        }
    }
}

/// A list something is still open in (a disk not there, a line that cannot be read) is looked
/// through again at each start for this long after its run, then forgotten; nothing it names is
/// removed for that.
const LIST_KEPT: Duration = Duration::from_secs(365 * 24 * 3600);

/// One ended run's list at `path`: each folder it names swept on a thread of its own, so a
/// folder that does not answer (a network mount gone) holds back none of the others; when all
/// were swept by `end`, the list is removed, else it stays for the next start (`LIST_KEPT`).
// ponytail: a thread per folder named; a hung one stays blocked until the run ends. Lists name
// a few folders each (where files were written), so that is a few threads at most.
fn sweep_list(path: &Path, run: &str, end: std::time::Instant) {
    let Ok(list) = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)
    else {
        return;
    };
    let Ok(mut list) = crate::fs::Held::try_lock(list) else {
        return;
    };
    // Read through the handle that holds the lock: Windows refuses any other.
    let mut text = vec![];
    let mut whole = list.0.read_to_end(&mut text).is_ok();
    let mut folders: std::collections::HashMap<PathBuf, Vec<Line>> = Default::default();
    let lines: Vec<_> = text.split(|&b| b == b'\n').filter(|l| !l.is_empty()).map(read_line).collect();
    let kept: Vec<PathBuf> = lines.iter().flatten().filter(|l| l.kept).map(|l| l.path.clone()).collect();
    let goes: Vec<PathBuf> = lines.iter().flatten().filter(|l| l.made && !kept.contains(&l.path)).map(|l| l.path.clone()).collect();
    for line in lines {
        match line {
            // It goes with the one it is in.
            Some(l) if kept.contains(&l.path) && goes.iter().any(|g| l.path.starts_with(g)) => {}
            Some(l) if l.made && kept.contains(&l.path) => {}
            Some(l) if l.made || l.kept => match l.path.parent() {
                Some(p) => folders.entry(p.to_path_buf()).or_default().push(l),
                None => whole = false,
            },
            Some(l) => folders.entry(l.path.clone()).or_default().push(l),
            None => whole = false,
        }
    }
    let (done, all_done) = std::sync::mpsc::channel();
    let started = folders.len();
    let lists = path.parent().unwrap_or(Path::new(".")).to_path_buf();
    for (folder, lines) in folders {
        let (done, run, lists) = (done.clone(), run.to_string(), lists.clone());
        std::thread::spawn(move || {
            let _ = done.send(sweep_folder(&folder, &run, &lines, &lists));
        });
    }
    for _ in 0..started {
        whole &= all_done.recv_timeout(end.saturating_duration_since(std::time::Instant::now())).unwrap_or(false);
    }
    let old = || list.0.metadata().and_then(|m| m.modified()).is_ok_and(|t| t.elapsed().unwrap_or_default() > LIST_KEPT);
    if whole || old() {
        // Removed while still held, so no run takes it up between.
        let _ = std::fs::remove_file(path);
    }
    drop(list);
}

/// A folder that hangs, for a test: its sweep sleeps this long first.
#[cfg(test)]
static HANG: std::sync::Mutex<Option<(PathBuf, Duration)>> = std::sync::Mutex::new(None);

/// The run's passing names in `folder` removed: files, empty folders, and the folders `lines` say
/// it made; any other is noted in `lists` as left. In another folder than the one it was then, all
/// with such a name is noted and nothing is touched, unless its disk may number the same folder anew
/// (FAT, a share): the names hold the run's random part. Whether it was that folder: else nothing
/// may be known of it yet.
fn sweep_folder(folder: &Path, run: &str, lines: &[Line], lists: &Path) -> bool {
    #[cfg(test)]
    {
        let hang = HANG.lock().unwrap().clone();
        if let Some((_, d)) = hang.filter(|(f, _)| f == folder) {
            std::thread::sleep(d);
        }
    }
    let Ok(there) = std::fs::read_dir(folder) else { return false };
    let now = id_of(folder);
    let same = lines.iter().filter(|l| !l.made).filter_map(|l| l.id).all(|was| now.is_some_and(|now| now.same_after_restart(&was)));
    let touch = same || crate::fs::numbers_anew(folder);
    let mut whole = same;
    for entry in there {
        let Ok(entry) = entry else {
            whole = false;
            break;
        };
        if !ours(&entry.file_name().to_string_lossy(), Some(run)) {
            continue;
        }
        let path = entry.path();
        let kept = lines.iter().any(|l| l.kept && l.path == path);
        match std::fs::symlink_metadata(&path) {
            Ok(_) if !touch => note_left(lists, &path, kept),
            Ok(m) if m.is_file() => crate::fs::remove_passing(&path),
            // Only ever an empty one, whoever made it.
            Ok(m) if m.is_dir() && std::fs::remove_dir(&path).is_err() && !remove_made(&path, lines) => note_left(lists, &path, kept),
            _ => {}
        }
    }
    whole
}

/// The passing folder at `path` removed, when `lines` say which one was made there and it is.
fn remove_made(path: &Path, lines: &[Line]) -> bool {
    lines.iter().filter(|l| l.made && l.path == path).filter_map(|l| l.id.as_ref()).any(|id| crate::fs::remove_noted(path, id).is_ok())
}

/// Whether this run noted the passing folder `path` as one it made.
#[cfg(test)]
pub(crate) fn made_here(path: &Path) -> bool {
    use std::io::{Read, Seek};
    let mut text = String::new();
    let mut j = JOURNAL.lock().unwrap();
    let f = &mut j.as_mut().unwrap().file;
    f.seek(std::io::SeekFrom::Start(0)).unwrap();
    f.read_to_string(&mut text).unwrap();
    text.lines().filter_map(|l| read_line(l.as_bytes())).any(|l| l.made && l.path == path)
}

/// An unfinished copy that was left where it is, as it cannot be shown that all in it is
/// Coxswain's own: named once in a notice (`notices`), until it is gone.
#[derive(Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Left {
    #[serde(with = "path_json")]
    pub path: PathBuf,
    pub bytes: u64,
    /// Not unfinished: what came out whole and could not be given its name.
    #[serde(default)]
    pub whole: bool,
}

/// A note of one left, among the runs' lists: a file each, so no two starts write over one another.
const LEFT: &str = "left-";

/// The passing folder at `path` could not be taken away, and nothing else says so.
pub(crate) fn left_here(path: &Path) {
    note_here(path, false);
}

/// The passing folder at `path` holds what came out whole and could not be given its name.
pub(crate) fn whole_here(path: &Path) {
    note_here(path, true);
}

fn note_here(path: &Path, whole: bool) {
    if std::fs::symlink_metadata(path).is_err() {
        return;
    }
    if let Some(lists) = notes_dir().filter(|d| crate::fs::private_dir(d).is_ok()) {
        note_left(&lists, path, whole);
    }
}

fn note_left(lists: &Path, path: &Path, whole: bool) {
    // The same name for the same path, whichever version notes it.
    let note = lists.join(format!("{LEFT}{}", &blake3::hash(path.as_os_str().as_encoded_bytes()).to_hex()[..16]));
    if read_left(&note).is_some_and(|l| l.path == path) {
        return;
    }
    let left = Left { path: path.to_path_buf(), bytes: crate::fs::dir_size(path).0, whole };
    let _ = std::fs::write(note, serde_json::to_vec(&left).unwrap_or_default());
}

fn read_left(note: &Path) -> Option<Left> {
    serde_json::from_slice(&std::fs::read(note).ok()?).ok()
}

/// The notes of what was left, and what they say.
fn lefts(lists: &Path) -> Vec<(PathBuf, Left)> {
    let notes = std::fs::read_dir(lists).into_iter().flatten().flatten();
    let mut v: Vec<_> = notes.filter(|e| e.file_name().to_string_lossy().starts_with(LEFT)).filter_map(|e| Some((e.path(), read_left(&e.path())?))).collect();
    v.sort_by(|a, b| a.1.path.cmp(&b.1.path));
    v
}

/// The unfinished copies the starts left, for the notices. The disks they are on are not asked.
pub fn left() -> Vec<Left> {
    notes_dir().map(|d| lefts(&d).into_iter().map(|(_, l)| l).collect()).unwrap_or_default()
}

/// The notes of those the user has taken away since; one whose disk is not there stays.
fn forget_gone(lists: &Path) {
    for (note, left) in lefts(lists) {
        let gone = std::fs::symlink_metadata(&left.path).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound);
        if gone && left.path.parent().is_some_and(Path::is_dir) {
            let _ = std::fs::remove_file(note);
        }
    }
}

/// At a clean exit of either app or the search helper, as the last thing it does: this run's
/// work folders in the cache and its list go, and nothing more is noted.
pub fn at_exit() {
    if let Some(cache) = crate::helper::folder() {
        remove_own_in(&cache, run());
    }
    #[cfg(feature = "games")]
    crate::chess::positions::sweep_own();
    let mut j = JOURNAL.lock().unwrap_or_else(|e| e.into_inner());
    NO_JOURNAL.store(true, std::sync::atomic::Ordering::Relaxed);
    if let Some(held) = j.take() {
        if let Some(dir) = staging_dir() {
            // Removed while still held, as the sweep does.
            let _ = std::fs::remove_file(dir.join(run()));
        }
        drop(held);
    }
}

// ---------------------------------------------------------------- runs alive and ended

/// This run's list, made now and held while it lives, so other runs can tell it is alive
/// (`alive`); at the start of both apps and the search helper.
pub fn register() {
    let mut j = JOURNAL.lock().unwrap_or_else(|e| e.into_inner());
    if j.is_none() && !NO_JOURNAL.load(std::sync::atomic::Ordering::Relaxed) {
        *j = open_journal();
        if j.is_none() {
            NO_JOURNAL.store(true, std::sync::atomic::Ordering::Relaxed);
        }
    }
}

/// Whether the run named `run` (`run()`, or an older version's process id) lives: `Some(true)`
/// while it holds its list, `Some(false)` when its list is there and free (it ended), `None`
/// when it has none (it ran before lists were kept, or its list was swept).
pub fn alive(run: &str) -> Option<bool> {
    if run == self::run() {
        return Some(true);
    }
    held(&staging_dir()?.join(run))
}

/// Whether the list of the run `run` is held, asked as another run would (`alive` answers this
/// run's own without looking).
#[cfg(test)]
pub(crate) fn list_held(run: &str) -> Option<bool> {
    held(&staging_dir()?.join(run))
}

/// Whether another holds the lock of the list at `list`; `None` when there is none. One got is
/// let go at once, by `Held`, so no program started meanwhile keeps it (#802).
fn held(list: &Path) -> Option<bool> {
    let f = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(list)
        .ok()?;
    Some(crate::fs::Held::try_lock(f).is_err())
}

/// The run a run's folder is named by: `<run>`, `<run>-<n>`, `inside-<run>`,
/// `coxswain-archive-<run>-<n>`, `coxswain-replace-<run>-…`; `<run>` is `run()`'s
/// `<pid>_<hex>`, or an older version's bare process id.
fn run_of(name: &str) -> Option<&str> {
    let rest = name
        .strip_prefix("inside-")
        .or_else(|| name.strip_prefix("coxswain-archive-"))
        .or_else(|| name.strip_prefix("coxswain-replace-"))
        .unwrap_or(name);
    let run = rest.split('-').next()?;
    let (pid, part) = run.split_once('_').unwrap_or((run, "0"));
    let ok = !pid.is_empty()
        && pid.bytes().all(|b| b.is_ascii_digit())
        && !part.is_empty()
        && part.bytes().all(|b| b.is_ascii_hexdigit());
    ok.then_some(run)
}

/// `alive` for a run's folder named `name`; `None` for a name no run gives.
pub(crate) fn alive_by_name(name: &str) -> Option<bool> {
    alive(run_of(name)?)
}

/// A day: how long the folder of a run that keeps no list (an older version) is left alone.
const DAY: Duration = Duration::from_secs(24 * 3600);

/// A run's folder at `path` that a live run may be using: its run holds its list, or it keeps
/// none and the folder changed within a day. Names no run's id gives are never in use.
pub(crate) fn in_use(path: &Path) -> bool {
    let Some(name) = path.file_name().map(|n| n.to_string_lossy()) else {
        return false;
    };
    let Some(run) = run_of(&name) else {
        return false;
    };
    match alive(run) {
        Some(live) => live,
        None => std::fs::metadata(path)
            .and_then(|m| m.modified())
            .is_ok_and(|t| t.elapsed().unwrap_or_default() <= DAY),
    }
}

/// The folders in the cache's `sub` named by runs: what goes when their run ended.
const RUN_FOLDERS: &[&str] = &[
    "scratch",
    "media",
    "geo",
    "ocr",
    "export",
    "clamscan",
    "pull",
    "peek",
    "nested",
    "cbv",
    "provenance",
    "locked",
];

/// Every run's folder in `dir` whose run ended, removed (never through a link).
pub(crate) fn clear_ended_in(dir: &Path) -> std::io::Result<()> {
    let mut last = Ok(());
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        if !std::fs::symlink_metadata(&p).is_ok_and(|m| m.is_dir()) || in_use(&p) {
            continue;
        }
        if let Err(err) = std::fs::remove_dir_all(&p)
            && err.kind() != std::io::ErrorKind::NotFound
        {
            last = Err(err);
        }
    }
    last
}

/// The work folders of the run `run` in the cache folder `cache` (`RUN_FOLDERS`, `inside-<run>`)
/// removed, never through a link.
fn remove_own_in(cache: &Path, run: &str) {
    let subs = RUN_FOLDERS.iter().map(|s| cache.join(s));
    for dir in subs.chain([cache.to_path_buf()]) {
        for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let p = e.path();
            if run_of(&e.file_name().to_string_lossy()) == Some(run)
                && std::fs::symlink_metadata(&p).is_ok_and(|m| m.is_dir())
            {
                let _ = std::fs::remove_dir_all(&p);
            }
        }
    }
}

/// Whether `name` in the cache folder is one of `RUN_FOLDERS`: cleared run by run.
pub(crate) fn by_run(name: &str) -> bool {
    RUN_FOLDERS.contains(&name)
}

/// At start: the work folders of runs that ended (a crash, a kill, the power gone) removed: in
/// the cache, `RUN_FOLDERS` and the search helper's `inside-<run>`; in the temp folder, the
/// `coxswain-archive-…` an older version kept there, and find-and-replace's undo copies of
/// runs that ended. A folder a live run uses stays (`in_use`).
pub fn sweep_ended() {
    if let Some(cache) = crate::helper::folder() {
        for sub in RUN_FOLDERS {
            let _ = clear_ended_in(&cache.join(sub));
        }
        for e in std::fs::read_dir(&cache).into_iter().flatten().flatten() {
            let p = e.path();
            if e.file_name().to_string_lossy().starts_with("inside-")
                && std::fs::symlink_metadata(&p).is_ok_and(|m| m.is_dir())
                && !in_use(&p)
            {
                let _ = std::fs::remove_dir_all(&p);
            }
        }
        // Files chosen in pick mode: the program that asked reads them after the run ends.
        crate::archive::sweep(&cache.join(crate::pick::PICKED), DAY);
    }
    sweep_old_temp(&std::env::temp_dir());
    crate::replace::sweep();
}

/// `coxswain-archive-<pid>-<n>` in the temp folder (where versions before this one kept their
/// scratch), of runs that ended: only this user's own folders, never through a link.
fn sweep_old_temp(tmp: &Path) {
    for e in std::fs::read_dir(tmp).into_iter().flatten().flatten() {
        let p = e.path();
        if !e
            .file_name()
            .to_string_lossy()
            .starts_with("coxswain-archive-")
        {
            continue;
        }
        let Ok(m) = std::fs::symlink_metadata(&p) else {
            continue;
        };
        #[cfg(unix)]
        // SAFETY: geteuid has no preconditions.
        let mine = std::os::unix::fs::MetadataExt::uid(&m) == unsafe { libc::geteuid() };
        #[cfg(not(unix))]
        let mine = true;
        if m.is_dir() && mine && !in_use(&p) {
            let _ = std::fs::remove_dir_all(&p);
        }
    }
}

/// At each start of either app and the search helper: this run's list made, what runs that
/// ended left removed, and the preview cache kept in bounds. Runs that ended are swept before
/// their lists go (`sweep_staging`), so their folders are known as theirs.
pub fn at_start() {
    register();
    sweep_ended();
    // Before the lists go: a sync's folder aside is known as an ended run's by its list.
    crate::compare::aside::sweep();
    #[cfg(feature = "games")]
    crate::chess::positions::sweep_ended();
    sweep_staging();
    // A preview's proposed changes kept by a run that crashed.
    crate::preview::propose::sweep();
    prune_previews();
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Seek;

    /// A run's list found free is let go at once, also while other threads start programs: no
    /// ended run is seen alive and no sweep is skipped for it (#802). The count is of probes,
    /// not of time: before `Held`, about a third saw the list held.
    #[cfg(unix)]
    #[test]
    fn a_free_list_stays_free_while_programs_start() {
        let d = folder("held");
        let list = d.join("list");
        std::fs::write(&list, "").unwrap();
        let held = crate::fs::while_programs_start(|| (0..2000).filter(|_| held(&list) != Some(false)).count());
        assert_eq!(held, 0);
        let _ = std::fs::remove_dir_all(&d);
    }

    fn folder(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("coxswain-spill-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// A folder's date set back (unix: Windows cannot open a folder for it, so those tests are unix's).
    #[cfg(unix)]
    fn age(p: &Path, days: u64) {
        let t = SystemTime::now() - Duration::from_secs(days * 24 * 3600);
        std::fs::File::open(p)
            .and_then(|f| f.set_modified(t))
            .unwrap();
    }

    #[test]
    #[cfg(unix)]
    fn previews_not_shown_for_a_month_go_and_used_ones_stay() {
        let d = folder("prune");
        for n in ["old", "shown", "new"] {
            std::fs::create_dir(d.join(n)).unwrap();
            std::fs::write(d.join(n).join("out.pdf"), "x").unwrap();
        }
        age(&d.join("old"), 40);
        age(&d.join("shown"), 40);
        used(&d.join("shown"));
        prune_in(&d, PREVIEWS_KEPT, PREVIEWS_MOST);
        assert!(!d.join("old").exists());
        assert!(
            d.join("shown/out.pdf").exists(),
            "shown again: its date moved"
        );
        assert!(d.join("new/out.pdf").exists());
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Past the most it keeps, the folders shown longest ago go first.
    #[test]
    #[cfg(unix)]
    fn past_its_size_the_cache_drops_the_least_recently_shown() {
        let d = folder("cap");
        for (n, days) in [("a", 3), ("b", 2), ("c", 1)] {
            std::fs::create_dir(d.join(n)).unwrap();
            std::fs::write(d.join(n).join("out.pdf"), vec![1u8; 1000]).unwrap();
            age(&d.join(n), days);
        }
        prune_in(&d, PREVIEWS_KEPT, 2500);
        assert!(!d.join("a").exists(), "shown longest ago");
        assert!(d.join("b").exists() && d.join("c").exists());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_preview_cut_short_or_failed_is_half_made_until_it_is_whole() {
        let d = folder("making");
        begin(&d);
        // Killed here, or the build failed: the mark stays.
        assert!(half_made(&d));
        whole(&d);
        assert!(!half_made(&d));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    #[cfg(unix)]
    fn a_cut_prune_leaves_nothing_half_removed() {
        let d = folder("gone");
        std::fs::create_dir_all(d.join(".gone-abc-1/x")).unwrap();
        std::fs::create_dir(d.join("kept")).unwrap();
        prune_in(&d, PREVIEWS_KEPT, PREVIEWS_MOST);
        assert!(!d.join(".gone-abc-1").exists());
        assert!(d.join("kept").exists());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn only_passing_names_of_that_run_are_ours() {
        assert!(ours(".a.txt.coxswain-tmp-77-3", Some("77")));
        assert!(ours(".photos.coxswain-tmp-77-0-1f", Some("77")));
        assert!(ours(".disk.77.coxswain-tmp", Some("77")));
        assert!(!ours(".a.txt.coxswain-tmp-770-3", Some("77")));
        assert!(!ours(".a.txt.coxswain-tmp-78-3", Some("77")));
        assert!(
            !ours("a.txt.coxswain-tmp-77-3", Some("77")),
            "no leading dot: the user's"
        );
        assert!(!ours(".a.77.coxswain-tmp.txt", Some("77")));
        assert!(ours(".notes.txt.coxswain-77-0-1f.tmp", Some("77")));
        assert!(!ours(".notes.txt.coxswain-770-0-1f.tmp", Some("77")));
        assert!(!ours(".notes.txt.coxswain-77-0-1f", Some("77")));
    }

    /// The crash case: a run noted a folder and left a half copy there, then died (its list is
    /// not locked); the next start removes the half copy and the list, and nothing else. The list
    /// is one of 3.3.0, which does not say which folder the run made: one with something in it stays, and
    /// is named with its size.
    #[test]
    fn a_dead_runs_half_copies_are_removed_at_start() {
        let d = folder("sweep");
        let (target, lists) = (d.join("target"), d.join("staging"));
        std::fs::create_dir_all(target.join(".photos.coxswain-tmp-4242-0-a/sub")).unwrap();
        std::fs::write(target.join(".photos.coxswain-tmp-4242-0-a/sub/x.jpg"), "x").unwrap();
        std::fs::write(target.join(".a.txt.coxswain-tmp-4242-1"), "half").unwrap();
        std::fs::create_dir(target.join(".disk.4242.coxswain-tmp")).unwrap();
        // Another run's, a live one's and the user's own stay.
        std::fs::write(target.join(".a.txt.coxswain-tmp-4243-1"), "other").unwrap();
        std::fs::write(target.join("a.txt"), "mine").unwrap();
        std::fs::create_dir(&lists).unwrap();
        let line = serde_json::to_string(&target.to_string_lossy()).unwrap();
        std::fs::write(lists.join("4242"), format!("{line}\n")).unwrap();
        // A live run's list, held: left alone with what it names.
        let live = lists.join("4243");
        std::fs::write(&live, format!("{line}\n")).unwrap();
        let held = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&live)
            .unwrap();
        held.lock().unwrap();
        sweep_staging_in(&lists, SWEEP_WAIT);
        let photos = target.join(".photos.coxswain-tmp-4242-0-a");
        assert!(photos.join("sub/x.jpg").exists());
        assert_eq!(lefts(&lists).into_iter().map(|(_, l)| l).collect::<Vec<_>>(), [Left { path: photos.clone(), bytes: 1, whole: false }]);
        assert!(!target.join(".a.txt.coxswain-tmp-4242-1").exists());
        assert!(!target.join(".disk.4242.coxswain-tmp").exists());
        assert!(!lists.join("4242").exists());
        assert!(target.join(".a.txt.coxswain-tmp-4243-1").exists());
        assert!(target.join("a.txt").exists());
        assert!(live.exists());
        drop(held);
        // Taken away by hand: the next start forgets it.
        std::fs::remove_dir_all(&photos).unwrap();
        sweep_staging_in(&lists, SWEEP_WAIT);
        assert!(lefts(&lists).is_empty());
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A run's list of `lines`, as one that crashed left it, swept as the next start does.
    fn sweep_lines(lists: &Path, run: &str, lines: &str) {
        std::fs::create_dir_all(lists).unwrap();
        std::fs::write(lists.join(run), lines).unwrap();
        sweep_staging_in(lists, SWEEP_WAIT);
    }

    /// A folder the crashed run made goes with all in it, whatever modes it has by then, and only
    /// while it is that one and still this user's alone: a folder of the user's put at its name,
    /// and one that was opened to others, stay and are named.
    #[test]
    #[cfg(unix)]
    fn only_the_folder_a_run_made_is_swept() {
        use std::os::unix::fs::PermissionsExt;
        let mode = |p: &Path, m| std::fs::set_permissions(p, std::fs::Permissions::from_mode(m)).unwrap();
        let d = folder("made");
        let (target, lists) = (d.join("target"), d.join("staging"));
        std::fs::create_dir(&target).unwrap();
        let mut lines = format!("{}\n", line_of(&target));
        let at = |n: &str| target.join(format!(".{n}.coxswain-tmp-4251-0-a"));
        for n in ["half", "swapped", "opened"] {
            std::fs::create_dir(at(n)).unwrap();
            mode(&at(n), 0o700);
            std::fs::create_dir(at(n).join("sub")).unwrap();
            std::fs::write(at(n).join("sub/x"), "x").unwrap();
            mode(&at(n).join("sub"), 0o500);
            let mut id = id_of(&at(n)).unwrap();
            // The disk has another number since the machine started again.
            if n == "half" && id.born.is_some() {
                id.dev += 1;
            }
            lines += &format!("{}\n", serde_json::to_string(&Line { path: at(n), id: Some(id), made: true, kept: false }).unwrap());
        }
        std::os::unix::fs::symlink(&target, at("half").join("link")).unwrap();
        std::fs::rename(at("swapped"), d.join("aside")).unwrap();
        std::fs::create_dir(at("swapped")).unwrap();
        mode(&at("swapped"), 0o700);
        std::fs::write(at("swapped").join("mine"), "m").unwrap();
        mode(&at("opened"), 0o770);
        sweep_lines(&lists, "4251", &lines);
        assert!(!at("half").exists() && target.exists());
        assert!(at("swapped").join("mine").exists() && at("opened").join("sub/x").exists());
        assert_eq!(lefts(&lists).into_iter().map(|(_, l)| l.path).collect::<Vec<_>>(), [at("opened"), at("swapped")]);
        assert!(!lists.join("4251").exists(), "all of it is known");
        mode(&at("opened").join("sub"), 0o700);
        mode(&d.join("aside/sub"), 0o700);
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// An extract and a copy out on a disk that renames no folders still arrive whole, moved file by
    /// file; on one that renames nothing at all what came out is kept, the error names where, and the
    /// next start leaves it (#2101).
    #[test]
    fn what_came_out_is_never_thrown_away_for_its_name() {
        let d = folder("unnamed");
        let (src, a) = (d.join("src"), d.join("whole.zip"));
        std::fs::create_dir_all(src.join("sub/deep")).unwrap();
        for f in ["a", "sub/b", "sub/deep/c"] {
            std::fs::write(src.join(f), f).unwrap();
        }
        crate::archive::create(&a, &[src.clone()]).unwrap();
        let out = |into: &Path, refuses: fn(&Path) -> bool| {
            std::fs::create_dir(into).unwrap();
            crate::fs::REFUSES.set(Some(refuses));
            let r = [crate::archive::extract(&a, into), crate::archive::copy_out(&a, "src", into, None, false)];
            crate::fs::REFUSES.set(None);
            r
        };
        let has = |top: &Path| ["a", "sub/b", "sub/deep/c"].iter().filter(|f| std::fs::read(top.join(f)).is_ok_and(|b| b == f.as_bytes())).count();
        // No folder.
        let [x, c] = out(&d.join("one"), |p| p.is_dir());
        let (x, c) = (x.unwrap(), c.unwrap());
        assert_eq!((&x, &c), (&d.join("one/whole"), &d.join("one/src")));
        assert_eq!((has(&x.join("src")), has(&c)), (3, 3));
        assert_eq!(std::fs::read_dir(d.join("one")).unwrap().count(), 2, "no passing folder left");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode();
            assert_eq!([&x, &x.join("src/sub"), &c, &c.join("sub")].map(|p| mode(p)), [mode(&src); 4]);
        }
        // One file held: the others arrive, it stays.
        let [x, _] = out(&d.join("held"), |p| p.is_dir() || p.ends_with("sub/b"));
        let e = x.unwrap_err().to_string();
        assert_eq!(has(&d.join("held/whole/src")), 2, "{e}");
        let kept = |into: &Path, name: &str| -> PathBuf { std::fs::read_dir(into).unwrap().map(|e| e.unwrap().path()).find(|p| p.file_name().unwrap().to_string_lossy().starts_with(&format!(".{name}."))).unwrap() };
        let held = kept(&d.join("held"), "whole").join("whole");
        assert!(held.join("src/sub/b").is_file());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode();
            let parts = [&held, &d.join("held/whole")].map(|p| ["", "src", "src/sub"].map(|f| mode(&p.join(f))));
            assert_eq!(parts, [[mode(&src); 3]; 2], "both parts get their modes back");
        }
        // Nothing at all (but the files that are still written, under names with a dot).
        let into = d.join("none");
        let errors = out(&into, |p| !p.file_name().unwrap().to_string_lossy().starts_with('.'));
        let kept = [kept(&into, "whole"), kept(&into, "src")];
        assert_eq!(std::fs::read_dir(&into).unwrap().count(), 2, "nothing by its name");
        assert_eq!((has(&kept[0].join("whole/src")), has(&kept[1].join("src"))), (3, 3));
        for (r, at) in errors.into_iter().zip(&kept) {
            let e = r.unwrap_err().to_string();
            assert!(e.ends_with(&crate::t!("err.kept_unnamed", "path" => at.display()).to_string()), "{e}");
            assert!(left().iter().any(|l| l.path == *at && l.whole));
        }
        // The run ends there, and the next start finds its list under another run's name.
        let mut text = String::new();
        {
            let mut j = JOURNAL.lock().unwrap();
            let f = &mut j.as_mut().unwrap().file;
            f.seek(std::io::SeekFrom::Start(0)).unwrap();
            f.read_to_string(&mut text).unwrap();
        }
        let lines: Vec<String> = text.lines().filter(|l| read_line(l.as_bytes()).is_some_and(|l| l.path.starts_with(&into))).map(|l| l.replace(run(), "4254")).collect();
        let renamed = kept.map(|p| {
            let to = p.with_file_name(p.file_name().unwrap().to_string_lossy().replace(run(), "4254"));
            std::fs::rename(&p, &to).unwrap();
            to
        });
        let lists = d.join("staging");
        sweep_lines(&lists, "4254", &(lines.join("\n") + "\n"));
        assert!(renamed.iter().all(|p| p.exists()), "kept at the start");
        // Without the word that it is kept, the start takes it: the note alone does not save it.
        if lines.iter().any(|l| read_line(l.as_bytes()).is_some_and(|l| l.made)) {
            let lines: String = lines.iter().filter(|l| !read_line(l.as_bytes()).is_some_and(|l| l.kept)).map(|l| l.clone() + "\n").collect();
            sweep_lines(&lists, "4254", &lines);
            assert!(renamed.iter().all(|p| !p.exists()));
        }
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// A crash while what came out is moved one by one (the folder itself could not be renamed): the
    /// next start takes neither half, and names the one left behind. Where that cannot be noted
    /// first, nothing is moved (#2101).
    #[test]
    fn a_crash_between_two_moves_loses_neither_half() {
        thread_local!(static MOVED: std::cell::Cell<u32> = const { std::cell::Cell::new(0) });
        let d = folder("half-moved");
        let full = |to: &Path| {
            let dir = crate::fs::passing_dir(to, true).unwrap();
            let tmp = dir.path.join(to.file_name().unwrap());
            std::fs::create_dir(&tmp).unwrap();
            for f in ["a", "b", "c"] {
                std::fs::write(tmp.join(f), f).unwrap();
            }
            (dir, tmp)
        };
        let count = |p: &Path| std::fs::read_dir(p).map_or(0, |d| d.count());

        // It cannot be noted: all stays together.
        let to = d.join("unnoted");
        let (dir, tmp) = full(&to);
        crate::fs::REFUSES.set(Some(|p| p.is_dir()));
        KEEPS_NOT.set(true);
        let e = dir.finish(&tmp, &to, Ok(())).unwrap_err().to_string();
        KEEPS_NOT.set(false);
        assert!(!to.exists() && count(&tmp) == 3 && e.contains(&*tmp.parent().unwrap().to_string_lossy()), "{e}");

        // It dies before the second move.
        let to = d.join("whole");
        let (dir, tmp) = full(&to);
        crate::fs::REFUSES.set(Some(|p| {
            assert!(p.is_dir() || MOVED.replace(MOVED.get() + 1) == 0, "a test's crash");
            p.is_dir()
        }));
        assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| dir.name(0, &tmp, &to))).is_err());
        crate::fs::REFUSES.set(None);
        assert_eq!((count(&to), count(&tmp)), (1, 2));
        drop(dir);

        // The next start finds its list under another run's name.
        let mut text = String::new();
        {
            let mut j = JOURNAL.lock().unwrap();
            let f = &mut j.as_mut().unwrap().file;
            f.seek(std::io::SeekFrom::Start(0)).unwrap();
            f.read_to_string(&mut text).unwrap();
        }
        let old = tmp.parent().unwrap();
        let lines: String = text.lines().filter(|l| read_line(l.as_bytes()).is_some_and(|l| l.path == *old || l.path == d)).map(|l| l.replace(run(), "4255") + "\n").collect();
        let now = old.with_file_name(old.file_name().unwrap().to_string_lossy().replace(run(), "4255"));
        std::fs::rename(old, &now).unwrap();
        let lists = d.join("staging");
        sweep_lines(&lists, "4255", &lines);
        assert_eq!((count(&to), count(&now.join("whole"))), (1, 2), "{lines}");
        assert!(lefts(&lists).iter().any(|(_, l)| l.path == now && l.whole), "named as kept");

        // One in a folder that goes, goes with it, and nothing is said of it.
        #[cfg(unix)]
        {
            let (dir, tmp) = full(&d.join("outer"));
            let outer = d.join(dir.path.file_name().unwrap().to_string_lossy().replace(run(), "4256"));
            std::fs::create_dir(tmp.join(".in.coxswain-tmp-4256-0")).unwrap();
            std::fs::rename(&dir.path, &outer).unwrap();
            let inner = outer.join("outer/.in.coxswain-tmp-4256-0");
            std::fs::write(inner.join("x"), "x").unwrap();
            let line = |path: &Path, made: bool| serde_json::to_string(&Line { path: path.to_path_buf(), id: id_of(path), made, kept: !made }).unwrap() + "\n";
            let lists = d.join("nested");
            sweep_lines(&lists, "4256", &(line_of(&d) + "\n" + &line(&outer, true) + &line(&inner, true) + &line(&inner, false)));
            assert!(!outer.exists() && lefts(&lists).is_empty());
        }

        // A list that takes no more lines goes: after a crash it would have the folder removed. What
        // is made later is in a new one, held as the first was.
        let list = d.join("4257");
        std::fs::write(&list, "what it said\n").unwrap();
        let mut j = Journal { file: std::fs::File::open(&list).unwrap(), seen: [d.clone()].into() };
        assert!(note_kept(&mut j, "{}", Some(list.clone())).is_err());
        j.file.write_all(b"later\n").unwrap();
        assert!(j.seen.is_empty() && held(&list) == Some(true));
        drop(j);
        assert_eq!(std::fs::read_to_string(&list).unwrap(), "later\n");
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// Another app that looks for a run's list while it is made finds none, or one that is held:
    /// a free one would say that the run ended, and have its work folders cleared.
    #[test]
    fn a_list_is_never_seen_free_while_it_is_made() {
        thread_local!(static THEIRS: std::cell::RefCell<Vec<std::fs::File>> = const { std::cell::RefCell::new(vec![]) });
        let d = folder("list-made");
        let list = d.join("4258");
        UNHELD.set(Some(|list| {
            assert_eq!(held(list), None, "no list yet");
            // One that could be opened now would be locked by them, and ours would not be.
            if let Ok(f) = std::fs::OpenOptions::new().read(true).write(true).open(list)
                && f.try_lock().is_ok()
            {
                THEIRS.with_borrow_mut(|t| t.push(f));
            }
        }));
        let j = open_list(&list);
        UNHELD.set(None);
        let mut j = j.expect("a list");
        assert_eq!(held(&list), Some(true));
        j.file.write_all(b"x\n").unwrap();
        drop(j);
        assert_eq!(std::fs::read_to_string(&list).unwrap(), "x\n");
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 1, "no other name left");
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// A copy out whose name is taken meanwhile says so and leaves nothing: its source is still
    /// there. Only Extract takes the next free name (#2101).
    #[test]
    fn a_copy_out_whose_name_is_taken_meanwhile_leaves_nothing() {
        let d = folder("taken");
        let (src, a) = (d.join("src"), d.join("whole.zip"));
        std::fs::create_dir(&src).unwrap();
        std::fs::write(src.join("a"), "a").unwrap();
        crate::archive::create(&a, &[src]).unwrap();
        let into = d.join("into");
        std::fs::create_dir(&into).unwrap();
        // A folder that cannot be renamed ends the same.
        for refuses in [None, Some((|p| p.is_dir()) as fn(&Path) -> bool)] {
            crate::fs::REFUSES.set(refuses);
            crate::fs::MEANWHILE.set(Some(|to| {
                if to.parent().is_some_and(|p| p.ends_with("into")) {
                    let _ = std::fs::create_dir(to);
                }
            }));
            let r = crate::archive::copy_out(&a, "src", &into, None, false);
            crate::fs::MEANWHILE.set(None);
            crate::fs::REFUSES.set(None);
            let e = r.unwrap_err();
            assert_eq!(e.kind(), std::io::ErrorKind::AlreadyExists, "{e}");
            assert!(!e.to_string().contains("coxswain-tmp"), "{e}");
            let names: Vec<_> = std::fs::read_dir(&into).unwrap().map(|e| e.unwrap().file_name()).collect();
            assert_eq!(names, ["src"], "theirs alone");
            std::fs::remove_dir(into.join("src")).unwrap();
        }
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// On Windows a passing folder is noted while only this user, SYSTEM and Administrators may
    /// write to it, and goes at the start after a crash with all in it; one made where others may
    /// (`Everyone`, here), and one opened to them since, stay and are named.
    #[test]
    #[cfg(windows)]
    fn on_windows_a_run_s_folder_goes_unless_others_may_write_to_it() {
        let d = folder("dacl");
        let (closed, open, lists) = (d.join("closed"), d.join("open"), d.join("staging"));
        let acl = |p: &Path, args: &[&str]| assert!(std::process::Command::new("icacls").arg(p).args(args).status().unwrap().success(), "{args:?}");
        for f in [&closed, &open] {
            std::fs::create_dir(f).unwrap();
            let me = format!("{}:(OI)(CI)F", std::env::var("USERNAME").unwrap());
            acl(f, &["/inheritance:r", "/grant:r", &me, "*S-1-5-18:(OI)(CI)F", "*S-1-5-32-544:(OI)(CI)F", "*S-1-3-0:(OI)(CI)(IO)F", "*S-1-1-0:(OI)(CI)RX"]);
        }
        acl(&open, &["/grant", "*S-1-1-0:(OI)(CI)M"]);
        let made: Vec<PathBuf> = [closed.join("gone"), closed.join("opened"), open.join("kept")]
            .iter()
            .map(|to| {
                let p = crate::fs::passing_dir(to, true).unwrap().path;
                std::fs::create_dir(p.join("sub")).unwrap();
                std::fs::write(p.join("sub/x"), "x").unwrap();
                p
            })
            .collect();
        let mut read_only = std::fs::metadata(made[0].join("sub/x")).unwrap().permissions();
        read_only.set_readonly(true);
        std::fs::set_permissions(made[0].join("sub/x"), read_only).unwrap();
        let mut text = String::new();
        {
            let mut j = JOURNAL.lock().unwrap();
            let f = &mut j.as_mut().unwrap().file;
            f.seek(std::io::SeekFrom::Start(0)).unwrap();
            f.read_to_string(&mut text).unwrap();
        }
        let noted: Vec<_> = text.lines().filter_map(|l| read_line(l.as_bytes())).filter(|l| l.made && l.path.starts_with(&d)).map(|l| l.path).collect();
        assert_eq!(noted, made[..2], "{text}");
        // The run ends there, and the next start finds its list under another run's name.
        acl(&made[1], &["/grant", "*S-1-1-0:(OI)(CI)M"]);
        let lines: String = text.lines().filter(|l| read_line(l.as_bytes()).is_some_and(|l| l.path.starts_with(&d))).map(|l| l.replace(run(), "4253") + "\n").collect();
        let made: Vec<PathBuf> = made
            .iter()
            .map(|p| {
                let to = p.with_file_name(p.file_name().unwrap().to_string_lossy().replace(run(), "4253"));
                std::fs::rename(p, &to).unwrap();
                to
            })
            .collect();
        sweep_lines(&lists, "4253", &lines);
        assert_eq!(made.iter().map(|p| p.join("sub/x").exists()).collect::<Vec<_>>(), [false, true, true]);
        assert!(!made[0].exists());
        assert_eq!(lefts(&lists).into_iter().map(|(_, l)| l.path).collect::<Vec<_>>(), made[1..]);
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// A line that cannot be read, a folder that is not there and another disk in its place: the
    /// list stays for a later start, and nothing it cannot say is removed.
    #[test]
    #[cfg(unix)]
    fn a_list_not_all_understood_or_a_disk_not_there_waits() {
        let d = folder("waits");
        let (target, lists) = (d.join("target"), d.join("staging"));
        let half = target.join(".a.coxswain-tmp-4252-0-a");
        std::fs::create_dir_all(half.join("sub")).unwrap();
        let line = line_of(&target);
        let other = serde_json::to_string(&Line { path: target.clone(), id: id_of(&d), made: false, kept: false }).unwrap();
        assert_ne!(line, other);
        for lines in [format!("{line}\n{{\"path\":\"/x"), format!("{line}\n{}\n", line_of(&d.join("gone"))), other] {
            sweep_lines(&lists, "4252", &lines);
            assert!(lists.join("4252").exists() && half.join("sub").exists(), "{lines}");
        }
        // Past a year it is forgotten.
        let list = std::fs::File::options().write(true).open(lists.join("4252")).unwrap();
        list.set_modified(SystemTime::now() - LIST_KEPT - DAY).unwrap();
        drop(list);
        sweep_staging_in(&lists, SWEEP_WAIT);
        assert!(!lists.join("4252").exists() && half.join("sub").exists());

        // Another folder at the place: on a disk that keeps its numbers nothing in it is touched,
        // and all is named; one that may give new ones (a FAT stick) has the run's files and empty
        // folders taken away, by their names.
        let (file, empty) = (target.join(".b.txt.coxswain-tmp-4252-1"), target.join(".c.coxswain-tmp-4252-2-a"));
        std::fs::write(&file, "half").unwrap();
        std::fs::create_dir(&empty).unwrap();
        let other = serde_json::to_string(&Line { path: target.clone(), id: id_of(&d), made: false, kept: false }).unwrap();
        for anew in [false, true] {
            crate::fs::NUMBERS_ANEW.lock().unwrap().clone_from(&anew.then(|| target.clone()));
            sweep_lines(&lists, "4252", &format!("{other}\n"));
            assert_eq!((file.exists(), empty.exists(), half.join("sub").exists()), (!anew, !anew, true), "{anew}");
            assert!(lists.join("4252").exists());
            if !anew {
                assert_eq!(lefts(&lists).into_iter().map(|l| l.1.path).collect::<Vec<_>>(), [half.clone(), file.clone(), empty.clone()]);
            }
        }
        *crate::fs::NUMBERS_ANEW.lock().unwrap() = None;
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// A folder that does not answer holds back none of the others named in the same list:
    /// they are swept within the wait, and the list stays to be tried again at the next start.
    #[test]
    fn a_hung_folder_holds_back_none_of_its_list() {
        let d = folder("hung");
        let (hung, fine, lists) = (d.join("hung"), d.join("fine"), d.join("staging"));
        for f in [&hung, &fine] {
            std::fs::create_dir_all(f).unwrap();
            std::fs::write(f.join(".a.txt.coxswain-tmp-4247-1"), "half").unwrap();
        }
        std::fs::create_dir(&lists).unwrap();
        // The hung one first, as a list read one after another would be stuck on it.
        std::fs::write(lists.join("4247"), format!("{}\n{}\n", line_of(&hung), line_of(&fine))).unwrap();
        // Hung for an hour: a sweep held back by it would take that long. The limit only
        // guards against that, however slow the machine.
        *HANG.lock().unwrap() = Some((hung.clone(), Duration::from_secs(3600)));
        let t = std::time::Instant::now();
        sweep_staging_in(&lists, Duration::from_secs(5));
        assert!(t.elapsed() < crate::test_limit(Duration::from_secs(40)), "{:?}", t.elapsed());
        assert!(!fine.join(".a.txt.coxswain-tmp-4247-1").exists());
        assert!(hung.join(".a.txt.coxswain-tmp-4247-1").exists());
        assert!(lists.join("4247").exists(), "kept for the next start");
        // At the next start it answers: swept, and the list goes.
        *HANG.lock().unwrap() = None;
        // The first sweep's list thread may still be letting go of the list's lock.
        let t = std::time::Instant::now();
        while lists.join("4247").exists() && t.elapsed() < crate::test_limit(Duration::from_secs(30)) {
            sweep_staging_in(&lists, SWEEP_WAIT);
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(!hung.join(".a.txt.coxswain-tmp-4247-1").exists());
        assert!(!lists.join("4247").exists());
        let _ = std::fs::remove_dir_all(&d);
    }

    /// What a run notes is what the next start reads: each folder once, as the sweep parses it.
    #[test]
    fn a_noted_folder_is_listed_once_in_this_runs_list() {
        // Quotes and a line break, where the system allows them in a name.
        let d = folder("noted").join(if cfg!(windows) {
            "odd name"
        } else {
            "odd \"name\"\nline"
        });
        std::fs::create_dir_all(&d).unwrap();
        staging_in(&d);
        staging_in(&d);
        staging_in(&d.join(".x.coxswain-tmp-1-0-a"));
        // Through the handle that holds it, as Windows wants.
        let mut text = String::new();
        {
            let mut j = JOURNAL.lock().unwrap();
            let f = &mut j.as_mut().unwrap().file;
            f.seek(std::io::SeekFrom::Start(0)).unwrap();
            f.read_to_string(&mut text).unwrap();
        }
        let ours: Vec<PathBuf> = text
            .lines()
            .filter_map(|l| read_line(l.as_bytes()).filter(|l| !l.made).map(|l| l.path))
            .filter(|l| l.to_string_lossy().contains("coxswain-spill-noted"))
            .collect();
        assert_eq!(ours, vec![d.clone()], "{text}");
        let _ = std::fs::remove_dir_all(d.parent().unwrap());
    }

    /// A folder's number of more than 64 bits (ReFS on Windows) comes back from a list whole.
    #[test]
    fn a_folders_long_number_is_read_back() {
        let id = crate::pinned::Id { ino: u128::MAX - 1, ..id_of(&std::env::temp_dir()).unwrap() };
        let line = serde_json::to_string(&Line { path: PathBuf::from("/a"), id: Some(id), made: false, kept: false }).unwrap();
        assert_eq!(read_line(line.as_bytes()).and_then(|l| l.id).map(|i| i.ino), Some(id.ino));
    }

    /// A folder whose name is not UTF-8 is listed as it is, so the sweep finds it.
    #[test]
    #[cfg(unix)]
    fn a_folder_not_named_in_utf8_is_swept_too() {
        use std::os::unix::ffi::OsStrExt;
        let d = folder("bytes");
        let target = d.join(std::ffi::OsStr::from_bytes(b"caf\xe9"));
        let lists = d.join("staging");
        // Some file systems (macOS's) take only UTF-8 names.
        if std::fs::create_dir(&target).is_err() {
            return;
        }
        assert_eq!(read_line(line_of(&target).as_bytes()).map(|l| l.path), Some(target.clone()));
        assert_eq!(
            read_line(line_of(Path::new("/a/ok")).as_bytes()).map(|l| l.path),
            Some(PathBuf::from("/a/ok"))
        );
        std::fs::write(target.join(".a.txt.coxswain-tmp-4245-1"), "half").unwrap();
        std::fs::create_dir(&lists).unwrap();
        std::fs::write(lists.join("4245"), format!("{}\n", line_of(&target))).unwrap();
        sweep_staging_in(&lists, SWEEP_WAIT);
        assert!(!target.join(".a.txt.coxswain-tmp-4245-1").exists());
        assert!(!lists.join("4245").exists());
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A clean exit takes this run's own work folders with it, and no other run's.
    #[test]
    fn a_clean_exit_leaves_none_of_its_own_work() {
        let d = folder("exit");
        let me = "4246_0a0b0c0d";
        for p in [
            format!("scratch/{me}-0/x"),
            format!("peek/{me}/x"),
            format!("inside-{me}/x"),
            "scratch/4246_ffffffff-0/x".into(),
            "peek/4247/x".into(),
        ] {
            std::fs::create_dir_all(d.join(p)).unwrap();
        }
        remove_own_in(&d, me);
        assert!(!d.join(format!("scratch/{me}-0")).exists());
        assert!(!d.join(format!("peek/{me}")).exists());
        assert!(!d.join(format!("inside-{me}")).exists());
        assert!(
            d.join("scratch/4246_ffffffff-0/x").exists(),
            "same pid, another run"
        );
        assert!(d.join("peek/4247/x").exists());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_runs_folders_are_known_by_their_run() {
        assert_eq!(run_of("4242"), Some("4242"));
        assert_eq!(run_of("4242-7"), Some("4242"));
        assert_eq!(run_of("4242_0a1b2c3d-7"), Some("4242_0a1b2c3d"));
        assert_eq!(run_of("inside-4242_0a1b2c3d"), Some("4242_0a1b2c3d"));
        assert_eq!(run_of("coxswain-archive-4242-0"), Some("4242"));
        assert_eq!(run_of("coxswain-replace-4242_ff-0123abcd"), Some("4242_ff"));
        assert_eq!(run_of("part-3"), None);
        assert_eq!(run_of("0123abcd.json"), None);
        assert_eq!(run_of("4242_"), None);
        assert_eq!(run_of("4242_xyz"), None);
        assert_eq!(run_of(run()), Some(run()));
    }

    /// Two launches with the same process id (a Flatpak sandbox) are two runs.
    #[test]
    fn a_run_is_more_than_its_process_id() {
        let me = run();
        let (pid, part) = me.split_once('_').unwrap();
        assert_eq!(pid, std::process::id().to_string());
        assert_eq!(part.len(), 8);
        let other = format!("{pid}_{:08x}", u32::from_str_radix(part, 16).unwrap() ^ 1);
        let lists = staging_dir().unwrap();
        crate::fs::private_dir(&lists).unwrap();
        std::fs::write(lists.join(&other), "").unwrap();
        assert_eq!(alive(&other), Some(false), "same pid, another run: ended");
        assert_eq!(alive(me), Some(true));
        let _ = std::fs::remove_file(lists.join(&other));
    }

    /// The crash case for work folders: a run that ended (its list free) loses its folder at
    /// once, a live run (its list held) keeps its own however old, and one with no list keeps
    /// it for a day.
    #[test]
    #[cfg(unix)]
    fn an_ended_runs_work_goes_and_a_live_runs_stays_however_old() {
        let lists = staging_dir().unwrap();
        crate::fs::private_dir(&lists).unwrap();
        let d = folder("ended");
        // Ids no real process of this test has: far above any pid_max.
        let (ended, live, none_new, none_old) =
            (4_000_001u32, 4_000_002u32, 4_000_003u32, 4_000_004u32);
        std::fs::write(lists.join(ended.to_string()), "").unwrap();
        std::fs::write(lists.join(live.to_string()), "").unwrap();
        let held = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(lists.join(live.to_string()))
            .unwrap();
        held.lock().unwrap();
        for pid in [ended, live, none_new, none_old] {
            std::fs::create_dir_all(d.join(format!("{pid}-0")).join("in")).unwrap();
        }
        age(&d.join(format!("{live}-0")), 3);
        age(&d.join(format!("{none_old}-0")), 3);
        std::fs::write(d.join("not-a-run"), "x").unwrap();
        clear_ended_in(&d).unwrap();
        assert!(
            !d.join(format!("{ended}-0")).exists(),
            "ended: gone at once"
        );
        assert!(
            d.join(format!("{live}-0/in")).exists(),
            "live: kept, however old"
        );
        assert!(
            d.join(format!("{none_new}-0/in")).exists(),
            "no list, new: kept"
        );
        assert!(
            !d.join(format!("{none_old}-0")).exists(),
            "no list, a day old: gone"
        );
        assert!(d.join("not-a-run").exists());
        drop(held);
        for pid in [ended, live] {
            let _ = std::fs::remove_file(lists.join(pid.to_string()));
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    /// An older version's scratch in the temp folder: a link is never followed.
    #[test]
    #[cfg(unix)]
    fn old_scratch_in_the_temp_folder_goes_but_never_through_a_link() {
        let d = folder("oldtemp");
        let outside = d.join("outside");
        std::fs::create_dir_all(outside.join("k")).unwrap();
        std::fs::create_dir_all(d.join("coxswain-archive-4000005-0/a")).unwrap();
        age(&d.join("coxswain-archive-4000005-0"), 3);
        std::os::unix::fs::symlink(&outside, d.join("coxswain-archive-4000006-0")).unwrap();
        sweep_old_temp(&d);
        assert!(!d.join("coxswain-archive-4000005-0").exists());
        assert!(outside.join("k").exists());
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A list cut short before it got its name goes at a later start; one of today stays, and one
    /// that is held, and a file of another name.
    #[test]
    fn a_list_that_never_got_its_name_goes() {
        let d = folder("unnamed");
        let list = |name: &str, days: u32| {
            let f = std::fs::File::create(d.join(name)).unwrap();
            f.set_modified(SystemTime::now() - DAY * days).unwrap();
            f
        };
        drop(list("new-4253_1f", 2));
        drop(list("new-4254_1f", 0));
        drop(list("new-things", 2));
        let held = list("new-4255_1f", 2);
        held.lock().unwrap();
        sweep_staging_in(&d, SWEEP_WAIT);
        let mut left: Vec<_> = std::fs::read_dir(&d).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        left.sort();
        assert_eq!(left, ["new-4254_1f", "new-4255_1f", "new-things"]);
        drop(held);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A link named like a passing name is removed as a link, never followed.
    #[test]
    #[cfg(unix)]
    fn a_link_with_our_name_is_never_followed() {
        let d = folder("link");
        let (target, lists, outside) = (d.join("target"), d.join("staging"), d.join("outside"));
        std::fs::create_dir_all(outside.join("keep")).unwrap();
        std::fs::write(outside.join("keep/f"), "x").unwrap();
        std::fs::create_dir_all(&target).unwrap();
        std::os::unix::fs::symlink(&outside, target.join(".x.coxswain-tmp-4244-0-a")).unwrap();
        std::fs::create_dir(&lists).unwrap();
        let line = serde_json::to_string(&target.to_string_lossy()).unwrap();
        std::fs::write(lists.join("4244"), format!("{line}\n")).unwrap();
        sweep_staging_in(&lists, SWEEP_WAIT);
        assert!(outside.join("keep/f").exists());
        let _ = std::fs::remove_dir_all(&d);
    }
}
