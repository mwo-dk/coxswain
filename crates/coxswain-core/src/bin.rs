//! The system's bin (en-CA: trash) as a place the panels show: `<home>/@bin` lists what is in
//! it, each entry by its real path inside the bin (so the preview, F3 and Copy work), with the
//! folder it was deleted from and the date it was deleted. Its files are restored, deleted for
//! good, or all emptied, in both apps.
//!
//! - Linux, the BSDs, illumos and Termux: the freedesktop.org bin, the home one
//!   (`$XDG_DATA_HOME/Trash`) and each disk's (`.Trash/<uid>`, `.Trash-<uid>`): `files/<name>`
//!   with its `info/<name>.trashinfo`. In a Flatpak only the app's own home bin.
//! - Windows: the Recycle Bin of every drive, through the shell (`os_bin`).
//! - macOS: `~/.Trash`, which needs Full Disk Access to be listed; the system gives apps no way
//!   to put a file back, and the whole bin is emptied by Finder.

use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::Serialize;

use crate::fs::Entry;

/// The last segment of the bin's path: `<home>/@bin`.
pub const MARKER: &str = "@bin";

/// Where the panels show the bin.
pub fn path() -> Option<PathBuf> {
    crate::dirs::home_dir().map(|h| h.join(MARKER))
}

/// Whether `dir` is the bin's path (and not a real folder of that name), however the home is
/// spelled: through a link to it, too.
pub fn is_bin(dir: &Path) -> bool {
    dir.file_name().is_some_and(|n| n == MARKER)
        && fs::symlink_metadata(dir).is_err()
        && path().is_some_and(|p| p == dir || same_folder(p.parent(), dir.parent()))
}

fn same_folder(a: Option<&Path>, b: Option<&Path>) -> bool {
    let real = |p: Option<&Path>| p.and_then(|p| fs::canonicalize(p).ok());
    real(a).is_some_and(|a| real(b).is_some_and(|b| a == b))
}

/// A real folder named `@bin` in the home: it hides the bin, which the panels then cannot show.
pub fn shadowed() -> Option<PathBuf> {
    path().filter(|p| fs::symlink_metadata(p).is_ok())
}

/// Whether `path` is the bin's path or under it: nothing is put there, as a real `@bin` folder
/// made by a copy would hide the bin from then on.
pub fn inside(path: &Path) -> bool {
    path.ancestors().any(is_bin)
}

/// Where `..` leads from `dir` when it is an item of a freedesktop bin (`<bin>/files/<item>`):
/// back to the bin.
pub fn up_from(dir: &Path) -> Option<PathBuf> {
    let files = dir.parent()?;
    let bin = files.parent()?;
    let name = bin.file_name()?.to_string_lossy();
    let named = name == "Trash"
        || name.starts_with(".Trash-")
        || bin
            .parent()
            .and_then(Path::file_name)
            .is_some_and(|n| n == ".Trash");
    (files.file_name()? == "files" && named && bin.join("info").is_dir()).then(path)?
}

/// One thing in the bin.
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    /// Its name where it came from.
    pub name: String,
    /// Where it is now, inside the bin.
    pub path: PathBuf,
    /// Where it was: the folder and the name. Empty where the system does not say (macOS).
    pub origin: PathBuf,
    /// When it was deleted, in seconds since the epoch.
    pub deleted: i64,
    pub is_dir: bool,
    pub is_symlink: bool,
    /// Its bytes, a folder's all of them.
    pub size: u64,
}

/// Files can be put back where they were: not on a Mac.
pub fn restores() -> bool {
    !cfg!(any(target_os = "macos", target_os = "ios"))
}

/// Set when the bin was looked at where Coxswain sees only part of it, or none: the notice
/// says why, once.
pub static LIMITED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// A disk's bin with items that `fd::real` refused (another user may have made it or may lead
/// it elsewhere): the notice says once why its items are not listed.
pub static UNTRUSTED: Mutex<Option<PathBuf>> = Mutex::new(None);

/// Why the last listing did not follow the home bin, or its `info` or `files`, a link
/// (`fd::leads_away`): the notice says it.
pub static AWAY: Mutex<Option<String>> = Mutex::new(None);

/// The tops of the disks that may answer from another machine (NFS, SMB, FUSE) whose bins the
/// last listing left out, as they did not answer in time (`fd::Far`): the notice names each.
/// Each listing sets it anew, so a disk that answers again is no longer named.
pub static SILENT: Mutex<Vec<fd::Silent>> = Mutex::new(vec![]);

/// The bins a question counted (`question`): its restore, delete for good or Empty acts on
/// these only, so it never reaches a bin the question left out (a disk that did not answer
/// then), and one of them that does not answer now is said, not waited for. Empty off the
/// freedesktop.org bin (Windows, a Mac), where the system's own bin is asked.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Asked(pub Vec<PathBuf>);

// As bytes, so a bin's folder whose name is not UTF-8 goes to the desktop app's page and back
// as it is.
impl Serialize for Asked {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        #[cfg(unix)]
        let bytes = |p: &PathBuf| std::os::unix::ffi::OsStrExt::as_bytes(p.as_os_str()).to_vec();
        #[cfg(not(unix))]
        let bytes = |p: &PathBuf| p.to_string_lossy().into_owned().into_bytes();
        s.collect_seq(self.0.iter().map(bytes))
    }
}

impl<'de> serde::Deserialize<'de> for Asked {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let all = <Vec<Vec<u8>> as serde::Deserialize>::deserialize(d)?;
        #[cfg(unix)]
        let path = |b: Vec<u8>| PathBuf::from(<std::ffi::OsString as std::os::unix::ffi::OsStringExt>::from_vec(b));
        #[cfg(not(unix))]
        let path = |b: Vec<u8>| PathBuf::from(String::from_utf8_lossy(&b).into_owned());
        Ok(Asked(all.into_iter().map(path).collect()))
    }
}

/// What is in the bin, newest first. A folder's `size` is 0: `list_sized` measures it.
pub fn list() -> io::Result<Vec<Item>> {
    listed(false)
}

/// `list`, each folder's bytes measured too (once per item, `measured`): for the counts the
/// sidebar and the questions show.
pub fn list_sized() -> io::Result<Vec<Item>> {
    listed(true)
}

/// The folders that change when something goes in or out of the bin, watched where they can
/// be: worked out without listing the bin, once when a panel enters it.
pub fn watch() -> Vec<PathBuf> {
    sys::watch()
}

fn listed(sized: bool) -> io::Result<Vec<Item>> {
    asked_list(sized).map(|(items, ..)| items)
}

/// `listed`, the bins it listed, and the far disks it left out.
fn asked_list(sized: bool) -> io::Result<(Vec<Item>, Asked, Vec<fd::Silent>)> {
    if limited_here() {
        LIMITED.store(true, std::sync::atomic::Ordering::Relaxed);
    }
    #[cfg(all(unix, not(target_os = "macos"), not(target_os = "ios")))]
    let (mut items, asked, silent) = sys::list_asked(sized);
    #[cfg(not(all(unix, not(target_os = "macos"), not(target_os = "ios"))))]
    let (mut items, asked, silent) = (sys::list(sized)?, Asked::default(), vec![]);
    items.sort_by(|a, b| b.deleted.cmp(&a.deleted).then_with(|| a.name.cmp(&b.name)));
    Ok((items, asked, silent))
}

/// A Flatpak sees its own bin only; a Mac's bin is the user's but cannot be put back from.
fn limited_here() -> bool {
    crate::tools::flatpak().is_some() || !restores()
}

/// The bin as `fs::list` gives a folder: `..` back home, then each item.
pub fn entries(show_hidden: bool) -> io::Result<Vec<Entry>> {
    let up = Entry {
        name: "..".into(),
        path: crate::dirs::home_dir().unwrap_or_default(),
        is_dir: true,
        ..Entry::default()
    };
    Ok(std::iter::once(up)
        .chain(list()?.into_iter().filter_map(|i| {
            let hidden = i.name.starts_with('.');
            (show_hidden || !hidden).then(|| Entry {
                hidden,
                is_dir: i.is_dir,
                is_symlink: i.is_symlink,
                // A folder's size is measured, as on disk.
                size: if i.is_dir { 0 } else { i.size },
                modified: i.deleted.max(0) as u64,
                origin: i.origin.parent().map(Path::to_path_buf).unwrap_or_default(),
                name: i.name,
                path: i.path,
                ..Entry::default()
            })
        }))
        .collect())
}

/// Find in the bin: every word of `query` in an item's name, case aside; the snippet says
/// where it was deleted from.
pub fn find(query: &str, max: usize) -> crate::find::Group {
    let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    let hits: Vec<crate::index::Hit> = list()
        .unwrap_or_default()
        .into_iter()
        .filter(|i| {
            let low = i.name.to_lowercase();
            !words.is_empty() && words.iter().all(|w| low.contains(w.as_str()))
        })
        .map(|i| crate::index::Hit {
            is_dir: i.is_dir,
            snippet: Some(i.origin.display().to_string()).filter(|s| !s.is_empty()),
            path: i.path,
            similar: None,
            game: None,
            away: None,
        })
        .collect();
    let total = hits.len();
    crate::find::Group {
        hits: hits.into_iter().take(max).collect(),
        total,
    }
}

/// What the sidebar's row says: how many items, their bytes, and whether the bin can be
/// listed here (`false`: a Mac without Full Disk Access, where the row opens Finder).
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Summary {
    pub count: usize,
    pub bytes: u64,
    pub open: bool,
    /// Files can be put back (`restores`).
    pub restores: bool,
    /// The bin's path in the panels (`path`).
    pub path: PathBuf,
    /// The folders that change when something goes in or out: watched where they can be.
    pub watch: Vec<PathBuf>,
}

pub fn summary() -> Summary {
    let path = path().unwrap_or_default();
    match list_sized() {
        Ok(items) => Summary {
            count: items.len(),
            bytes: items.iter().map(|i| i.size).sum(),
            open: true,
            restores: restores(),
            path,
            watch: sys::watch(),
        },
        Err(_) => Summary {
            path,
            ..Summary::default()
        },
    }
}

/// The row's text: "3 items · 1.2 MB", or "Empty".
pub fn summary_text(s: &Summary) -> String {
    if s.count == 0 {
        crate::t!("bin.empty")
    } else {
        format!(
            "{} · {}",
            crate::tn!("items", s.count),
            crate::settings::human(s.bytes)
        )
    }
}

/// A folder's bytes, measured once per item: the bin is listed every half minute.
fn measured(path: &Path, deleted: i64) -> u64 {
    static SIZES: Mutex<Option<HashMap<(PathBuf, i64), u64>>> = Mutex::new(None);
    let key = (path.to_path_buf(), deleted);
    if let Some(n) = SIZES
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get_or_insert_default()
        .get(&key)
    {
        return *n;
    }
    let n = crate::fs::dir_size(path).0;
    SIZES
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get_or_insert_default()
        .insert(key, n);
    n
}

/// Whether `path` is a folder, a link, and its bytes: a folder's measured only when `measure`.
fn sized(path: &Path, deleted: i64, measure: bool) -> (bool, bool, u64) {
    match fs::symlink_metadata(path) {
        Ok(m) if m.is_dir() => (true, false, if measure { measured(path, deleted) } else { 0 }),
        Ok(m) => (false, m.file_type().is_symlink(), m.len()),
        Err(_) => (false, false, 0),
    }
}

/// What a question is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Op {
    Restore,
    Delete,
    Empty,
}

/// The question asked before `op` on `paths` (the bin's items; all of them to empty it):
/// how many, their size, and that it cannot be undone; and the bins it counted, which the
/// answer's `restore`, `delete` or `empty` is given. `None` when none of them is in the bin.
pub fn question(op: Op, paths: &[PathBuf]) -> Option<(String, Asked)> {
    let (all, asked, silent) = asked_list(true).ok()?;
    let paths: std::collections::HashSet<&PathBuf> = paths.iter().collect();
    let chosen: Vec<&Item> = all
        .iter()
        .filter(|i| op == Op::Empty || paths.contains(&i.path))
        .collect();
    if chosen.is_empty() {
        return None;
    }
    let what = if chosen.len() == 1 {
        chosen[0].name.clone()
    } else {
        crate::tn!("items", chosen.len())
    };
    let size = crate::settings::human(chosen.iter().map(|i| i.size).sum());
    let text = match op {
        Op::Restore => crate::t!("bin.ask_restore", "what" => what, "size" => size),
        Op::Delete => crate::t!("bin.ask_delete", "what" => what, "size" => size),
        // Finder empties every disk's bin, not only the one listed (`~/.Trash`).
        Op::Empty if cfg!(target_os = "macos") => format!(
            "{} {}",
            crate::t!("bin.ask_empty", "what" => what, "size" => size),
            crate::t!("bin.finder_all_disks")
        ),
        Op::Empty => crate::t!("bin.ask_empty", "what" => what, "size" => size),
    };
    // What it does not count: the far disks that did not answer.
    let text = std::iter::once(text)
        .chain(silent.iter().map(|s| crate::t!("notice.bin_silent", "path" => s.top.display())))
        .collect::<Vec<_>>()
        .join(" ");
    Some((text, asked))
}

/// What a restore did: how many came back, the items whose place is taken (left in the bin,
/// to be asked about), and what failed, each with its name.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Done {
    pub done: usize,
    pub taken: Vec<PathBuf>,
    pub failed: Vec<String>,
}

/// Put `paths` (items of the bin) back where they were. One whose place is taken stays, and is
/// listed in `taken`; with `free_name` it comes back beside it, as `name (2)`. Only from the
/// bins `asked` (the question's).
pub fn restore(paths: &[PathBuf], free_name: bool, asked: &Asked) -> Done {
    if !restores() {
        return Done {
            failed: vec![crate::t!("bin.no_restore")],
            ..Done::default()
        };
    }
    #[cfg(all(unix, not(target_os = "macos"), not(target_os = "ios")))]
    return sys::restore(paths, free_name, asked);
    #[cfg(not(all(unix, not(target_os = "macos"), not(target_os = "ios"))))]
    {
        let _ = asked;
        sys::restore(paths, free_name)
    }
}

/// Delete `paths` (items of the bin `asked`) for good; how many went, and what failed.
pub fn delete(paths: &[PathBuf], asked: &Asked) -> Done {
    #[cfg(all(unix, not(target_os = "macos"), not(target_os = "ios")))]
    return sys::delete(paths, asked);
    #[cfg(not(all(unix, not(target_os = "macos"), not(target_os = "ios"))))]
    {
        let _ = asked;
        sys::delete(paths)
    }
}

/// Everything in the bins `asked` (the question's, which counted it) deleted for good.
pub fn empty(asked: &Asked) -> Done {
    #[cfg(all(unix, not(target_os = "macos"), not(target_os = "ios")))]
    return sys::empty(asked);
    #[cfg(not(all(unix, not(target_os = "macos"), not(target_os = "ios"))))]
    {
        let _ = asked;
        sys::empty()
    }
}

/// The free name for `name` in `dir`: itself, else `name (2)`, `name (3)` … (`fs::numbered`, as
/// bytes, so a name that is not UTF-8 keeps them).
fn free_in(dir: &Path, name: &std::ffi::OsStr) -> PathBuf {
    std::iter::once(name.to_os_string())
        .chain(crate::fs::numbered(name, false))
        .map(|n| dir.join(n))
        .find(|p| fs::symlink_metadata(p).is_err())
        .expect("some name is free")
}

fn failed(path: &Path, e: impl std::fmt::Display) -> String {
    format!(
        "{}: {e}",
        path.file_name().unwrap_or_default().to_string_lossy()
    )
}

// ---------------------------------------------------------------- freedesktop.org

/// The freedesktop.org bin: Linux, the BSDs, illumos, Termux.
#[cfg_attr(any(windows, target_os = "macos", target_os = "ios"), allow(dead_code))]
pub(crate) mod fd {
    use super::*;

    #[cfg(test)]
    thread_local! {
        /// A test's other program: runs where one could act in the middle of an operation.
        pub(crate) static MIDWAY: std::cell::RefCell<Option<Box<dyn FnMut()>>> =
            const { std::cell::RefCell::new(None) };
        /// A test's disk without hard links (Termux, where Android refuses them; FAT).
        pub(crate) static NO_LINK: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
        /// A test's disk that says "other disks" to a link or rename in a held folder on its own
        /// device (overlayfs, a bind mount, project quotas).
        pub(crate) static EXDEV: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
        /// A test's count of the looks at an item (`item`, `id`): Empty's work, counted.
        pub(crate) static LOOKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
        /// A test's far disks, in place of this machine's (`far_looks`).
        pub(crate) static FAR_LOOKS: std::cell::Cell<Option<&'static Far>> = const { std::cell::Cell::new(None) };
    }

    pub(crate) fn midway() {
        #[cfg(test)]
        MIDWAY.with_borrow_mut(|f| {
            if let Some(f) = f {
                f()
            }
        });
    }

    /// The lock file in a bin that a put, a restore, a delete for good or an Empty holds.
    pub const LOCK: &str = ".coxswain-lock";

    /// Held while this program restores, deletes for good or empties `bins`, so no other
    /// Coxswain takes an item away between this one's look at it and its removal, after which
    /// the item's name may hold a file put in since, and no Coxswain's put copies an item in
    /// meanwhile. Let go when dropped or when the program dies. A bin where no lock file can be
    /// made goes unlocked. When another Coxswain holds it: `bin.busy`, at once (the terminal
    /// app runs these on its UI thread).
    pub fn hold(bins: &[Bin]) -> io::Result<Vec<Held>> {
        lock_all(bins, false)
    }

    /// `hold`, waiting while another Coxswain holds it, until Stop (`stop::check`'s error): for
    /// a put and an undo, which run as jobs. A put may copy into a bin (from another disk), and
    /// a copy half made is listed: an Empty then would delete it, and the put the original.
    pub fn wait(bins: &[Bin]) -> io::Result<Vec<Held>> {
        lock_all(bins, true)
    }

    pub use crate::fs::Held;

    fn lock_all(bins: &[Bin], wait: bool) -> io::Result<Vec<Held>> {
        let mut held = vec![];
        for b in bins.iter().filter(|b| real(b)) {
            let mut o = fs::OpenOptions::new();
            o.write(true).create(true).truncate(false);
            #[cfg(unix)]
            // Non-blocking: a pipe planted under the lock's name would block the open for ever.
            std::os::unix::fs::OpenOptionsExt::custom_flags(&mut o, libc::O_NOFOLLOW | libc::O_NONBLOCK);
            let Ok(f) = o.open(b.dir.join(LOCK)) else {
                continue;
            };
            loop {
                match f.try_lock() {
                    Ok(()) => {
                        held.push(Held(f));
                        break;
                    }
                    Err(fs::TryLockError::WouldBlock) if wait => {
                        crate::stop::check()?;
                        std::thread::sleep(std::time::Duration::from_millis(50));
                    }
                    Err(fs::TryLockError::WouldBlock) => {
                        return Err(io::Error::new(
                            io::ErrorKind::WouldBlock,
                            crate::t!("bin.busy"),
                        ));
                    }
                    Err(_) => break,
                }
            }
        }
        Ok(held)
    }

    fn busy(e: io::Error) -> Done {
        Done {
            failed: vec![e.to_string()],
            ..Done::default()
        }
    }

    /// The item in `files/` at `path` has no info file: none, or an empty one (a put that died
    /// before writing it). One that does not parse is someone's item still: never a stray.
    fn unlisted(path: &Path) -> bool {
        fs::symlink_metadata(info_of(path)).map_or(true, |m| m.len() == 0)
    }

    /// Its device, inode and change time: a file freed and another made since may get the
    /// same inode number.
    pub(crate) type Id = (u64, u64, i64, i64);

    /// What tells one file from another that took its name since.
    pub(crate) fn id(path: &Path) -> Option<Id> {
        #[cfg(test)]
        LOOKS.set(LOOKS.get() + 1);
        fs::symlink_metadata(path).ok().map(|m| id_of(&m))
    }

    fn id_of(m: &fs::Metadata) -> Id {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            (m.dev(), m.ino(), m.ctime(), m.ctime_nsec())
        }
        #[cfg(not(unix))]
        (0, m.len(), 0, 0)
    }

    /// A bin folder and the top of the disk it is on, which the paths in its info files are
    /// relative to (`None`: the home bin, whose paths are whole).
    #[derive(Clone, Debug, PartialEq)]
    pub struct Bin {
        pub dir: PathBuf,
        pub top: Option<PathBuf>,
    }

    impl Bin {
        /// The bin `dir` is, with its top told by its name: `<top>/.Trash-<uid>`,
        /// `<top>/.Trash/<uid>`, else the home bin.
        pub fn at(dir: PathBuf) -> Bin {
            let name = dir
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let top = if name.starts_with(".Trash-") {
                dir.parent().map(Path::to_path_buf)
            } else if dir
                .parent()
                .and_then(Path::file_name)
                .is_some_and(|n| n == ".Trash")
            {
                dir.parent().and_then(Path::parent).map(Path::to_path_buf)
            } else {
                None
            };
            Bin { dir, top }
        }
    }

    /// The bins a put of `path` may go to, sorted as `bins` is: the home one and its own disk's
    /// (the top of the folders on its device). Never another mount's, which may hang (a dead
    /// network share).
    #[cfg(any(target_os = "android", target_os = "illumos", target_os = "solaris"))]
    pub fn bins_for(path: &Path) -> Vec<Bin> {
        use std::os::unix::fs::MetadataExt;
        let mut dirs: Vec<PathBuf> = crate::dirs::data_dir()
            .map(|d| d.join("Trash"))
            .into_iter()
            .collect();
        if let (Ok(m), Ok(abs)) = (fs::symlink_metadata(path), std::path::absolute(path)) {
            let top = abs
                .ancestors()
                .skip(1)
                .take_while(|a| fs::metadata(a).is_ok_and(|a| a.dev() == m.dev()))
                .last()
                .map(Path::to_path_buf);
            dirs.extend(disk_bins(top.into_iter()));
        }
        dirs.sort();
        dirs.dedup();
        dirs.into_iter().map(Bin::at).collect()
    }

    /// The bins of this machine: the home one, then each disk's, sorted by folder (the order
    /// their locks are taken in). A disk that may answer from another machine and did not in
    /// time is left out, and named in `SILENT` for the notice.
    pub fn bins() -> Vec<Bin> {
        looked().bins
    }

    /// A far disk that did not answer in time: its top, and when the look it did not answer
    /// began (seconds since 1970), which tells one silence from the next for the notice.
    #[derive(Clone, Debug, PartialEq)]
    pub struct Silent {
        pub top: PathBuf,
        pub since: u64,
    }

    /// What one look at the bins found (`looked`).
    #[derive(Clone, Debug, Default)]
    pub struct Looked {
        pub bins: Vec<Bin>,
        /// The far disks that did not answer in time.
        pub silent: Vec<Silent>,
        /// The top of the far disk that did not answer which the home bin is on (it, or its `info`,
        /// may be a link there): that bin was left out. Asked here, never of the looks later, which
        /// may have ended since.
        pub home_on: Option<PathBuf>,
        /// Why the home bin is not followed (`leads_away`): nothing in it is listed or undone from.
        pub away: Option<String>,
    }

    impl Looked {
        fn is_silent(&self, top: &Path) -> bool {
            self.silent.iter().any(|s| s.top == top)
        }

        /// The top of the far disk that did not answer because of which the bin `dir` was left out.
        pub fn left_out(&self, dir: &Path) -> Option<PathBuf> {
            match Bin::at(dir.to_path_buf()).top {
                Some(top) => Some(top).filter(|t| self.is_silent(t)),
                None => self.home_on.clone(),
            }
        }

        /// The home bin left out when it is on one of the disks found silent, before anything asks it.
        fn without_silent_home(&mut self) {
            let tops: Vec<&PathBuf> = self.silent.iter().map(|s| &s.top).collect();
            self.home_on = crate::fs::home_on(&tops).or_else(crate::fs::silent_home);
            if self.home_on.is_some() {
                self.bins.retain(|b| b.top.is_some());
            }
        }
    }

    /// `bins`, and the far disks left out. Sets `UNTRUSTED` and `SILENT` for the notices; each
    /// look sets them anew, so a bin put right since, or a disk that answers again, is no
    /// longer named.
    pub fn looked() -> Looked {
        looked_for(&[])
    }

    /// `looked` for an undo out of the bins `wanted`: one on a far disk whose answer does not have
    /// it is asked for again (`afresh`), as that answer may be from before the put that made it.
    pub fn looked_for(wanted: &[Bin]) -> Looked {
        let mut dirs: Vec<PathBuf> = crate::dirs::data_dir()
            .map(|d| d.join("Trash"))
            .into_iter()
            .collect();
        #[allow(unused_mut)]
        let mut far: Vec<FarTop> = vec![];
        // The disks' bins, at each mount point's top. A Flatpak sees only its own.
        #[cfg(all(unix, not(any(target_os = "macos", target_os = "ios", target_os = "android"))))]
        if lists_disks() && crate::tools::flatpak().is_none() {
            let (near, f) = split_far(bin_tops(crate::machine::mount_table()));
            dirs.extend(disk_candidates(near.into_iter()));
            far = f;
        }
        let (mut looked, refused) = looked_with(dirs, &far, far_looks());
        afresh(&mut looked, &far, far_looks(), wanted);
        // A look that Stop cut short says nothing of the disks.
        if crate::stop::check().is_ok() {
            *UNTRUSTED.lock().unwrap_or_else(|e| e.into_inner()) = refused;
            *AWAY.lock().unwrap_or_else(|e| e.into_inner()) = looked.away.clone();
            *SILENT.lock().unwrap_or_else(|e| e.into_inner()) = looked.silent.clone();
        }
        looked
    }

    /// Never in tests, which have a home of their own and must not look at the machine's disks:
    /// only at those of the mount table a test made itself (`machine::TABLE`).
    #[cfg(all(unix, not(any(target_os = "macos", target_os = "ios", target_os = "android"))))]
    fn lists_disks() -> bool {
        #[cfg(all(test, not(any(target_os = "illumos", target_os = "solaris"))))]
        return crate::machine::TABLE.with_borrow(Option::is_some);
        #[cfg(not(all(test, not(any(target_os = "illumos", target_os = "solaris")))))]
        !cfg!(any(test, feature = "test-home"))
    }

    /// The bins `wanted` that `looked` has not, on far disks that answered: each such disk looked at
    /// by a look that began after this call. Its bins are then in `looked`, or it is silent there,
    /// so an item is never said to be gone from a bin nobody looked at since (#2050).
    fn afresh(looked: &mut Looked, far: &[FarTop], looks: &Far, wanted: &[Bin]) {
        for f in far {
            let lacks = |b: &Bin| b.top.as_ref() == Some(&f.0) && !looked.bins.contains(b);
            if looked.is_silent(&f.0) || !wanted.iter().any(lacks) {
                continue;
            }
            match looks.afresh(f) {
                Ok((ok, _)) => looked.bins.extend(ok.into_iter().filter(|b| wanted.contains(b))),
                Err(since) => {
                    // Its other bins too: their locks are on the disk that does not answer.
                    looked.bins.retain(|b| b.top.as_ref() != Some(&f.0));
                    looked.silent.push(Silent { top: f.0.clone(), since });
                    looked.without_silent_home();
                }
            }
        }
        looked.bins.sort_by(|a, b| a.dir.cmp(&b.dir));
        looked.bins.dedup();
    }

    /// The bins of `dirs` (on this machine's own disks) and of the far disks `far`, each of
    /// those looked at by `looks`; and one refused with items in it, for the notice.
    pub(crate) fn looked_with(mut dirs: Vec<PathBuf>, far: &[FarTop], looks: &Far) -> (Looked, Option<PathBuf>) {
        dirs.sort();
        dirs.dedup();
        let (mut looked, mut far_refused) = (Looked::default(), None);
        for ((top, _), answer) in far.iter().zip(looks.answers(far)) {
            match answer {
                Ok((ok, r)) => {
                    looked.bins.extend(ok);
                    far_refused = far_refused.or(r);
                }
                Err(since) => looked.silent.push(Silent { top: top.clone(), since }),
            }
        }
        // After the looks: a home bin on a far disk they found silent is left out, not waited for,
        // as a put refuses it.
        looked.without_silent_home();
        if looked.home_on.is_some() {
            dirs.retain(|d| Bin::at(d.clone()).top.is_some());
        }
        looked.away = dirs.iter().filter(|d| Bin::at(d.to_path_buf()).top.is_none()).find_map(|d| leads_away(d));
        let (near, refused) = judged(dirs);
        looked.bins.extend(near);
        looked.bins.sort_by(|a, b| a.dir.cmp(&b.dir));
        looked.bins.dedup();
        (looked, refused.or(far_refused))
    }

    /// A far disk: its top, and what tells this mount from another made there since
    /// (`machine::mount_table`), so a look that hangs on a share that is gone does not keep out
    /// the one mounted at its place after.
    pub(crate) type FarTop = (PathBuf, String);

    /// The tops of the disks on this machine (`.0`) and the far ones (`.1`: NFS, SMB, FUSE;
    /// `machine::is_network`), whose bins are looked at under a time limit (`Far`). A top
    /// mounted more than once (one disk mounted over another) is far when any of its mounts is,
    /// as a look at it may reach that one, and so is one mounted under a far disk, reached
    /// through it; each top once, with its last mount's identity, the one in sight.
    #[cfg(all(unix, not(any(target_os = "macos", target_os = "ios", target_os = "android"))))]
    pub(crate) fn split_far(tops: Vec<(PathBuf, String, String)>) -> (Vec<PathBuf>, Vec<FarTop>) {
        let far_points: std::collections::HashSet<PathBuf> = tops.iter().filter(|t| crate::machine::is_network(&t.1)).map(|t| t.0.clone()).collect();
        // A disk mounted under a far one is reached through it: far too.
        let far_points: std::collections::HashSet<PathBuf> = tops.iter().map(|t| t.0.clone()).filter(|p| far_points.iter().any(|f| p.starts_with(f))).collect();
        let (mut near, mut far): (Vec<PathBuf>, Vec<FarTop>) = (vec![], vec![]);
        for (top, _, id) in tops {
            if far_points.contains(&top) {
                match far.iter_mut().find(|f| f.0 == top) {
                    Some(f) => f.1 = id,
                    None => far.push((top, id)),
                }
            } else if !near.contains(&top) {
                near.push(top);
            }
        }
        (near, far)
    }

    /// What a look at a far disk's top found: its bins that pass `real`, and one refused with
    /// items in it (`judged`).
    pub(crate) type Answer = (Vec<Bin>, Option<PathBuf>);

    /// How long a listing waits for a far disk (NFS, SMB, FUSE) to show its bins. One that has
    /// not answered by then is left out and named in a notice (`SILENT`); its look goes on, and
    /// no other look at that disk starts until it ends, so a server that is gone costs a
    /// listing this wait once, not each time.
    pub(crate) const FAR_LIMIT: std::time::Duration = std::time::Duration::from_secs(2);

    /// How long a far disk whose last look answered, but after its deadline (a slow share, not
    /// a gone one), is given by the look after: listings meanwhile show that last answer at
    /// once, and the disk is silent only when this look too runs past it.
    pub(crate) const FAR_SLOW_LIMIT: std::time::Duration = std::time::Duration::from_secs(10);

    /// The looks at the far disks of this machine.
    pub(crate) fn far_looks() -> &'static Far {
        #[cfg(test)]
        if let Some(far) = FAR_LOOKS.get() {
            return far;
        }
        static FAR: std::sync::LazyLock<Far> = std::sync::LazyLock::new(|| Far::new(FAR_LIMIT, FAR_SLOW_LIMIT, std::sync::Arc::new(far_look)));
        &FAR
    }

    /// A far disk's look, on a thread of its own: everything a listing then asks of its bins'
    /// folders (the candidates, `.Trash`, `info`, `files`, the top), and the first info file
    /// in each bin opened and read, which NFS asks its server for (it may answer a folder's
    /// look from its cache), so a listing after it finds the server there. Not every item.
    fn far_look(top: &Path) -> Answer {
        #[cfg(unix)]
        let (ok, refused) = judged(disk_candidates(std::iter::once(top.to_path_buf())));
        #[cfg(not(unix))]
        let (ok, refused): Answer = (vec![], { let _ = top; None });
        for b in &ok {
            let first = fs::read_dir(b.dir.join("info")).ok().and_then(|mut rd| rd.find_map(|e| e.ok()));
            if let Some(e) = first {
                let _ = fs::File::open(e.path()).and_then(|mut f| io::Read::read(&mut f, &mut [0u8; 64]));
            }
        }
        (ok, refused)
    }

    /// The looks at far disks: one at a time per disk, each on a thread of its own, every caller
    /// that comes during it waiting for that same look until its deadline and given the same
    /// answer, so a healthy disk is never left out of one listing and kept in another by two
    /// looks. A look still under way at its deadline: the disk is silent, for every caller,
    /// until that look ends (a hung look's thread is the only one left behind per disk).
    pub(crate) struct Far {
        limit: std::time::Duration,
        slow_limit: std::time::Duration,
        look: std::sync::Arc<dyn Fn(&Path) -> Answer + Send + Sync>,
        disks: Mutex<HashMap<FarTop, std::sync::Arc<FarDisk>>>,
    }

    #[derive(Default)]
    pub(crate) struct FarDisk {
        state: Mutex<FarState>,
        done: std::sync::Condvar,
    }

    #[derive(Default)]
    struct FarState {
        /// The deadline of the look under way; `None` when none is.
        until: Option<std::time::Instant>,
        /// When the look under way, or the last one, began: seconds since 1970.
        since: u64,
        /// The answer of the last look that ended (`None` after one that ended with none).
        answer: Option<Answer>,
        /// The last look ended with an answer after its deadline: a slow disk, whose answer
        /// listings take while the next look is under way and on time.
        late: bool,
        /// No thread could be started for the look: silent, and the next caller tries again.
        unstarted: bool,
        /// How many looks were started: a test's count.
        started: usize,
    }

    /// Ends a look whatever its thread does, a panic too: its answer, if any, kept, and every
    /// caller waiting for it woken.
    struct Ending(std::sync::Arc<FarDisk>, Option<Answer>);

    impl Drop for Ending {
        fn drop(&mut self) {
            let mut s = self.0.state.lock().unwrap_or_else(|e| e.into_inner());
            s.answer = self.1.take();
            s.late = s.answer.is_some() && s.until.is_some_and(|u| std::time::Instant::now() > u);
            s.until = None;
            self.0.done.notify_all();
        }
    }

    impl Far {
        pub(crate) fn new(limit: std::time::Duration, slow_limit: std::time::Duration, look: std::sync::Arc<dyn Fn(&Path) -> Answer + Send + Sync>) -> Far {
            Far { limit, slow_limit, look, disks: Mutex::new(HashMap::new()) }
        }

        /// Each of `tops` as its look found it, or when the look it did not answer by its
        /// deadline began: every look started first, then waited for, so silent disks cost one
        /// wait of the limit, not one each (a caller that joins a look another started later
        /// may wait a little longer).
        pub(crate) fn answers(&self, tops: &[FarTop]) -> Vec<Result<Answer, u64>> {
            let disks: Vec<_> = tops.iter().map(|t| self.start(t)).collect();
            let by = std::time::Instant::now() + self.limit;
            disks.iter().map(|d| Far::wait(d, true, by)).collect()
        }

        /// `top` as a look that began after this call found it: one under way is waited for first,
        /// and an earlier answer is never given. It has a slow disk's time: an undo waits for its file.
        fn afresh(&self, top: &FarTop) -> Result<Answer, u64> {
            let by = || std::time::Instant::now() + self.slow_limit.max(self.limit);
            let before = Far::wait(&self.disk(top), false, by());
            if self.silent(top) || crate::stop::check().is_err() {
                return before;
            }
            Far::wait(&self.start_with(top, true), false, by())
        }

        fn disk(&self, top: &FarTop) -> std::sync::Arc<FarDisk> {
            self.disks.lock().unwrap_or_else(|e| e.into_inner()).entry(top.clone()).or_default().clone()
        }

        /// A look at `top` started, unless one is under way (on time or not), which the caller
        /// then waits for.
        pub(crate) fn start(&self, top: &FarTop) -> std::sync::Arc<FarDisk> {
            self.start_with(top, false)
        }

        /// `start`; `slow`: given a slow disk's time, whether or not its last look was late.
        pub(crate) fn start_with(&self, top: &FarTop, slow: bool) -> std::sync::Arc<FarDisk> {
            let d = self.disk(top);
            let mut s = d.state.lock().unwrap_or_else(|e| e.into_inner());
            if s.until.is_none() || s.unstarted {
                let now = std::time::Instant::now();
                s.until = Some(now + if slow || s.late { self.slow_limit.max(self.limit) } else { self.limit });
                s.since = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |t| t.as_secs());
                s.unstarted = false;
                s.started += 1;
                let (disk, look, at) = (d.clone(), self.look.clone(), top.0.clone());
                let spawned = std::thread::Builder::new().name("bin-far-look".into()).spawn(move || {
                    let mut ending = Ending(disk, None);
                    ending.1 = Some(look(&at));
                });
                // No thread: no answer; silent now (a put keeps out of it too), tried again next.
                if spawned.is_err() {
                    s.until = Some(now);
                    s.unstarted = true;
                }
            }
            drop(s);
            d
        }

        /// The answer of the look `d` started or joined, or when it began if it is not in by its
        /// deadline, or by `by`, the caller's own: a listing never waits as long as an undo it met may.
        /// Stop ends the wait of an operation. `last`: a slow disk's last answer will do while its look
        /// is on time.
        pub(crate) fn wait(d: &FarDisk, last: bool, by: std::time::Instant) -> Result<Answer, u64> {
            let mut s = d.state.lock().unwrap_or_else(|e| e.into_inner());
            loop {
                let Some(until) = s.until else { return s.answer.clone().ok_or(s.since) };
                let now = std::time::Instant::now();
                if now >= until {
                    return Err(s.since);
                }
                // A slow disk's last answer, while its next look is on time.
                if last
                    && s.late
                    && let Some(a) = &s.answer
                {
                    return Ok(a.clone());
                }
                if now >= by || crate::stop::check().is_err() {
                    return Err(s.since);
                }
                let turn = std::time::Duration::from_millis(50);
                s = d.done.wait_timeout(s, turn.min(until.min(by) - now)).unwrap_or_else(|e| e.into_inner()).0;
            }
        }

        /// Whether `top`'s look is under way past its deadline: a disk that did not answer, and
        /// is left out of every listing until that look ends.
        pub(crate) fn silent(&self, top: &FarTop) -> bool {
            let Some(d) = self.disks.lock().unwrap_or_else(|e| e.into_inner()).get(top).cloned() else { return false };
            let until = d.state.lock().unwrap_or_else(|e| e.into_inner()).until;
            until.is_some_and(|u| std::time::Instant::now() >= u)
        }

        /// Far disks of a test whose looks at `tops` never answer: silent, by the state of the
        /// look and no clock. Its threads wait for the end of the tests.
        #[cfg(all(test, unix, not(any(target_os = "macos", target_os = "ios", target_os = "android"))))]
        pub(crate) fn hung(tops: &[&Path]) -> &'static Far {
            let far = Far::new(std::time::Duration::ZERO, std::time::Duration::ZERO, std::sync::Arc::new(|_: &Path| loop { std::thread::park() }));
            let _ = far.answers(&tops.iter().map(|t| (t.to_path_buf(), String::new())).collect::<Vec<_>>());
            Box::leak(Box::new(far))
        }

        #[cfg(test)]
        pub(crate) fn started(&self, top: &FarTop) -> usize {
            self.disk(top).state.lock().unwrap().started
        }
    }

    /// The bins of `asked` (a question's) among those `now` found, and a line for each asked
    /// bin not among them: never one the question did not count, never a wait for one that is
    /// silent, and none counted and passed over without a word.
    pub fn asked_in(asked: &Asked, now: Looked) -> (Vec<Bin>, Vec<String>) {
        let mut lines: Vec<String> = asked
            .0
            .iter()
            .filter(|d| !now.bins.iter().any(|b| &b.dir == *d))
            .map(|d| match now.left_out(d) {
                Some(t) => crate::t!("notice.bin_silent", "path" => t.display()),
                None => crate::t!("bin.asked_gone", "path" => d.display()),
            })
            .collect();
        lines.sort();
        lines.dedup();
        let bins = now.bins.into_iter().filter(|b| asked.0.contains(&b.dir)).collect();
        (bins, lines)
    }

    /// `usable` without the notice: the bins that pass, and one refused with items in it.
    pub(crate) fn judged(dirs: Vec<PathBuf>) -> (Vec<Bin>, Option<PathBuf>) {
        let (ok, refused): (Vec<Bin>, Vec<Bin>) = dirs.into_iter().map(Bin::at).partition(real);
        // Never through a link: it may lead anywhere.
        let folder = |p: &Path| fs::symlink_metadata(p).is_ok_and(|m| m.is_dir());
        let named = refused
            .into_iter()
            .find(|b| {
                // The home bin's link is told by its own words (`Looked::away`).
                (b.top.is_some() || leads_away(&b.dir).is_none())
                    && folder(&b.dir)
                    && folder(&b.dir.join("info"))
                    && fs::read_dir(b.dir.join("info")).is_ok_and(|mut rd| rd.next().is_some())
            })
            .map(|b| b.dir);
        (ok, named)
    }

    /// A bin that can be used: the bin folder, its `info` and its `files` (when there; none is
    /// an empty bin) are real folders, never links, and so is `.Trash` above `.Trash/<uid>`. A
    /// link there (a stick with `.Trash-1000/files -> /home/you`) would have Empty delete
    /// whatever it points at. A disk's bin passes the spec's checks too, as a put's does
    /// (`crate::fs::trusted_disk_bin`): another user of the disk could have made it, to have
    /// their items listed and put back where they choose (#1077). The home bin, or its
    /// `info`, may be the user's own link (`own_link`): a put goes through it. Never `files`: a file
    /// saved in the folder it leads to, under the name of an info file left without its item, would
    /// be listed, and Empty would delete it.
    pub fn real(b: &Bin) -> bool {
        let files = b.dir.join("files");
        let folder = |p: &Path| fs::symlink_metadata(p).is_ok_and(|m| m.is_dir()) || (b.top.is_none() && *p != files && own_link(p));
        let shared = match b.dir.parent() {
            Some(p) if p.file_name().is_some_and(|n| n == ".Trash") => folder(p),
            _ => true,
        };
        shared
            && folder(&b.dir)
            && folder(&b.dir.join("info"))
            && (folder(&files) || fs::symlink_metadata(&files).is_err())
            && trusted(b)
    }

    /// Whether `p` is a link to a folder of this user's that no one else can change or lead
    /// elsewhere: every folder and link on the way is the user's or root's and closed to others.
    /// Never into another disk's bin, whose items are named another way and whose lock is its own.
    #[cfg(unix)]
    fn own_link(p: &Path) -> bool {
        use std::os::unix::fs::MetadataExt;
        // SAFETY: getuid cannot fail.
        let uid = unsafe { libc::getuid() };
        fs::symlink_metadata(p).is_ok_and(|m| m.is_symlink())
            && crate::fs::own_way(p, uid).is_some_and(|to| {
                !to.components().any(|c| c.as_os_str().to_string_lossy().starts_with(".Trash"))
                    && fs::symlink_metadata(&to).is_ok_and(|m| m.is_dir() && m.uid() == uid && m.mode() & 0o1000 == 0)
            })
    }

    #[cfg(not(unix))]
    fn own_link(_: &Path) -> bool {
        false
    }

    fn linked(p: &Path) -> bool {
        fs::symlink_metadata(p).is_ok_and(|m| m.is_symlink())
    }

    /// Why the home bin `dir` is not followed by the listing and undo (`real`), when it, its `info`
    /// or its `files` is a link: a put there would go where no list shows it.
    pub fn leads_away(dir: &Path) -> Option<String> {
        let files = dir.join("files");
        if linked(&files) {
            return Some(crate::t!("bin.files_link", "path" => files.display(), "bin" => dir.display()));
        }
        [dir.to_path_buf(), dir.join("info")].into_iter().find(|p| linked(p) && !own_link(p)).map(|p| crate::t!("bin.home_link", "path" => p.display()))
    }

    /// A disk's bin no other user can have made or lead elsewhere; the home bin is the user's.
    #[cfg(unix)]
    fn trusted(b: &Bin) -> bool {
        use std::os::unix::fs::MetadataExt;
        let Some(top) = &b.top else { return true };
        // SAFETY: getuid cannot fail.
        let uid = unsafe { libc::getuid() };
        fs::symlink_metadata(top).is_ok_and(|m| crate::fs::trusted_disk_bin(top, &b.dir, uid, m.dev(), false))
    }

    #[cfg(not(unix))]
    fn trusted(_: &Bin) -> bool {
        true
    }

    /// The bins on these disks' tops that are there and pass `real`: `.Trash/<uid>` and
    /// `.Trash-<uid>`.
    #[cfg(unix)]
    #[cfg_attr(
        any(
            test,
            feature = "test-home",
            not(any(target_os = "illumos", target_os = "solaris"))
        ),
        allow(dead_code)
    )]
    pub fn disk_bins(tops: impl Iterator<Item = PathBuf>) -> Vec<PathBuf> {
        let mut out = disk_candidates(tops);
        out.retain(|d| real(&Bin::at(d.clone())));
        out
    }

    /// Where these disks' tops may have a bin of this user's, whether or not it passes `real`:
    /// for `usable`, which judges them and names a refused one with items in the notice.
    #[cfg(unix)]
    #[cfg_attr(target_os = "android", allow(dead_code))]
    pub fn disk_candidates(tops: impl Iterator<Item = PathBuf>) -> Vec<PathBuf> {
        // SAFETY: getuid cannot fail.
        let uid = unsafe { libc::getuid() };
        let mut out = vec![];
        for top in tops {
            out.push(top.join(".Trash").join(uid.to_string()));
            out.push(top.join(format!(".Trash-{uid}")));
        }
        out
    }

    /// The tops of the disks in the mount `table` that may hold a bin, with their file system's
    /// type: never the kernel's own file systems, which hold no file of the user's (`/proc`,
    /// `/sys`, cgroups) or would mount what an automounter serves when looked into, nor one that is
    /// out of sight under a later mount. The put
    /// looks for its disk's top among the same (`fs::put_bin`), and leaves out a far disk the
    /// listing finds silent (`Far::silent`), so no put goes into a bin a listing leaves out.
    #[cfg(all(unix, not(any(target_os = "macos", target_os = "ios", target_os = "android"))))]
    pub(crate) fn bin_tops(table: Vec<(PathBuf, String, String)>) -> Vec<(PathBuf, String, String)> {
        // One under a folder that another disk was mounted over later is out of sight: a path there
        // is on that later disk. Told by the order of the mounts, as is the one in sight of several
        // at one top (`split_far`): asking for its device would hang on a dead share. Not by a later
        // `/`, which a system started from a boot image has.
        // shortcut: a mount moved (`mount --move`) under a later one, or one whose parent was
        // mounted beneath another since (`MOVE_MOUNT_BENEATH`), reads as out of sight, so no bin
        // there is used; tell it by Linux's parent mount ids when one is met.
        let mut later: std::collections::HashSet<PathBuf> = std::collections::HashSet::new();
        let mut tops: Vec<_> = (table.into_iter().rev())
            .filter(|t| {
                let hidden = t.0.ancestors().skip(1).any(|a| a.parent().is_some() && later.contains(a));
                later.insert(t.0.clone());
                !hidden && !crate::machine::kernel_fs(&t.1)
            })
            .collect();
        tops.reverse();
        tops
    }

    /// The bins' `info` folders: what changes when something goes in or comes out.
    pub fn watch() -> Vec<PathBuf> {
        bins()
            .into_iter()
            .map(|b| b.dir.join("info"))
            .filter(|d| d.is_dir())
            .collect()
    }

    /// Everything in `bins`: each info file whose item is there. A folder's size is 0.
    pub fn list_in(bins: &[Bin]) -> Vec<Item> {
        list_with(bins, false)
    }

    /// `list_in`, each folder's bytes measured.
    pub fn list_sized_in(bins: &[Bin]) -> Vec<Item> {
        list_with(bins, true)
    }

    fn list_with(bins: &[Bin], sized: bool) -> Vec<Item> {
        let mut out = vec![];
        for b in bins.iter().filter(|b| real(b)) {
            let Ok(rd) = fs::read_dir(b.dir.join("info")) else {
                continue;
            };
            for e in rd.flatten() {
                // As bytes: a name that is not UTF-8 (another program's put of a Latin-1 file)
                // names its item and info file only as it is (#900).
                let file = PathBuf::from(e.file_name());
                if file.extension() == Some("trashinfo".as_ref()) {
                    out.extend(file.file_stem().and_then(|name| item(b, name, sized)));
                }
            }
        }
        out
    }

    /// The item `name` of bin `b`: its info file, read, and its item in `files/`.
    fn item(b: &Bin, name: &std::ffi::OsStr, measure: bool) -> Option<Item> {
        #[cfg(test)]
        LOOKS.set(LOOKS.get() + 1);
        // `.`, `..` or nothing would name `files` or the bin itself.
        if ["", ".", ".."].iter().any(|n| name == *n) {
            return None;
        }
        let path = b.dir.join("files").join(name);
        fs::symlink_metadata(&path).ok()?;
        let (origin, deleted) = read_info(&info_of(&path), b.top.as_deref())?;
        let (is_dir, is_symlink, size) = sized(&path, deleted, measure);
        Some(Item {
            name: origin
                .file_name()
                .unwrap_or(name)
                .to_string_lossy()
                .into_owned(),
            path,
            origin,
            deleted,
            is_dir,
            is_symlink,
            size,
        })
    }

    /// The most an info file may hold: a `Path` of 4,096 bytes, every one escaped, with room.
    const INFO_MOST: u64 = 64 << 10;

    /// The info file `info` read and parsed (`parse`): whole even when not UTF-8 (an older
    /// program's raw `Path=`), so listed, counted and seen before an Empty. Only a plain file
    /// of `INFO_MOST` at most: a foreign disk's FIFO or link to a device there would hang every
    /// listing (the sidebar's row, the Go-to menu), a huge one fill memory (#1817).
    pub fn read_info(info: &Path, top: Option<&Path>) -> Option<(PathBuf, i64)> {
        let mut text = vec![];
        io::Read::read_to_end(&mut io::Read::take(crate::fs::open_regular(info).ok()?, INFO_MOST + 1), &mut text).ok()?;
        if text.len() as u64 > INFO_MOST {
            return None;
        }
        parse(&String::from_utf8_lossy(&text), top)
    }

    /// An info file's `Path` (whole: joined to `top` when relative) and `DeletionDate` (the
    /// local time it says; 0 when it says none).
    pub fn parse(text: &str, top: Option<&Path>) -> Option<(PathBuf, i64)> {
        let mut path = None;
        let mut date = 0;
        for l in text.lines() {
            if let Some(p) = l.strip_prefix("Path=") {
                path = Some(decode(p.trim_end()));
            } else if let Some(d) = l.strip_prefix("DeletionDate=") {
                date = crate::clock::parse_local(d.trim(), "%Y-%m-%dT%H:%M:%S").unwrap_or(0);
            }
        }
        let path = path?;
        let path = if path.is_absolute() {
            path
        } else {
            top.unwrap_or(Path::new("/")).join(path)
        };
        Some((path, date))
    }

    /// The spec's URI escaping undone: `%XX` is that byte.
    pub fn decode(s: &str) -> PathBuf {
        let b = s.as_bytes();
        let mut out = Vec::with_capacity(b.len());
        let mut i = 0;
        while i < b.len() {
            let hex = |c: u8| (c as char).to_digit(16);
            match (
                b[i],
                b.get(i + 1).copied().and_then(hex),
                b.get(i + 2).copied().and_then(hex),
            ) {
                (b'%', Some(h), Some(l)) => {
                    out.push((h * 16 + l) as u8);
                    i += 3;
                }
                (c, ..) => {
                    out.push(c);
                    i += 1;
                }
            }
        }
        #[cfg(unix)]
        return PathBuf::from(<std::ffi::OsStr as std::os::unix::ffi::OsStrExt>::from_bytes(&out));
        #[cfg(not(unix))]
        PathBuf::from(String::from_utf8_lossy(&out).into_owned())
    }

    /// The item at `path`, if it is one of `bins`' (never a path elsewhere), and its bin.
    fn find<'a>(bins: &'a [Bin], path: &Path) -> Option<(&'a Bin, Item)> {
        let b = bins
            .iter()
            .find(|b| path.parent() == Some(b.dir.join("files").as_path()) && real(b))?;
        // That item alone: listing the whole bin for each one made Empty and a restore of
        // many items quadratic.
        item(b, path.file_name()?, false).filter(|i| i.path == path).map(|i| (b, i))
    }

    /// Where an item of `b` goes back to: `origin`, its info file's `Path=`, with the folders on
    /// the way made when `make` (else a missing one is taken as to be made). The home bin's
    /// places are the user's own: a path. A disk's bin: only a name under that disk's top,
    /// never through `..`, reached folder by folder from the top through no link and no other
    /// disk (a stick another machine wrote may hold `docs -> ~/.config`), each folder held open
    /// and each missing one made inside the one held, so nothing is made or put where a link
    /// another user swapped in since leads. An info file is text whoever wrote the disk chose;
    /// one that names a place elsewhere is listed (and emptied) but never put back there:
    /// `bin.bad_origin`. A folder on the way that someone else could change: `bin.open_folder`;
    /// a plain file where a folder should be: `bin.not_a_folder`.
    pub(crate) fn place(b: &Bin, origin: &Path, make: bool) -> io::Result<Place> {
        walk(b, origin, make, false)
    }

    /// Whether a restore could put `path` back from the disk's bin `b`: the walk of `place`,
    /// before the put, so nothing goes into a bin it could not come back from (#1136). A folder
    /// on the way that someone else could change: `bin.put_open_folder`. A link or a file where
    /// a folder was, or another disk on the way, is reached only when the folders change under
    /// the put (its path is resolved before), and keeps the restore's text.
    #[cfg_attr(any(target_os = "android", target_os = "illumos", target_os = "solaris"), allow(dead_code))]
    pub(crate) fn way_back(b: &Bin, path: &Path) -> io::Result<()> {
        walk(b, path, false, true).map(drop)
    }

    /// `place`; `put`: asked before a put, which the refusal's text says.
    fn walk(b: &Bin, origin: &Path, make: bool, put: bool) -> io::Result<Place> {
        let Some(top) = &b.top else {
            if make {
                origin.parent().map_or(Ok(()), fs::create_dir_all)?;
            }
            return Ok(Place::new(origin));
        };
        let bad = || io::Error::new(io::ErrorKind::InvalidInput, crate::t!("bin.bad_origin"));
        let rest = origin.strip_prefix(top).map_err(|_| bad())?;
        let Some(name) = rest.file_name() else { return Err(bad()) };
        if rest.components().any(|c| !matches!(c, std::path::Component::Normal(_))) {
            return Err(bad());
        }
        #[cfg(unix)]
        {
            use crate::fs::{NoWay, Way, Why};
            use std::os::unix::ffi::OsStrExt;
            let c = |s: &std::ffi::OsStr| std::ffi::CString::new(s.as_bytes()).map_err(|_| bad());
            // SAFETY: getuid cannot fail.
            let uid = unsafe { libc::getuid() };
            let said = |n: NoWay| match n.why {
                Why::Link | Why::OtherDisk => bad(),
                Why::File => io::Error::new(io::ErrorKind::InvalidInput, crate::t!("bin.not_a_folder", "folder" => n.folder.display())),
                // The folder named: "Permission denied" alone does not say where (#1264).
                Why::Error => io::Error::new(n.error.kind(), format!("{}: {}", n.folder.display(), n.error)),
            };
            // Each folder one that only the user or root can change (the top's rule; for root,
            // also a user's folder only its owner may write: `crate::fs::passable`).
            let ours = |w: Way| {
                if w.passes(uid) {
                    return Ok(w);
                }
                let text = if put {
                    crate::t!("bin.put_open_folder", "folder" => w.folder.display())
                } else {
                    crate::t!("bin.open_folder", "folder" => w.folder.display())
                };
                Err(io::Error::new(io::ErrorKind::InvalidInput, text))
            };
            let mut way = Way::top(top).map_err(said).and_then(ours)?;
            for part in rest.parent().into_iter().flat_map(Path::components) {
                let open = || way.into_folder(part.as_os_str()).map_err(said).and_then(ours);
                way = match open() {
                    Ok(w) => w,
                    Err(e) if e.kind() == io::ErrorKind::NotFound && !make => {
                        return Ok(Place::new(origin));
                    }
                    Err(e) if e.kind() == io::ErrorKind::NotFound => {
                        // Inside the folder held, never through a link at the name (mkdirat
                        // fails on one). Writable by the user alone, so it passes the rule above;
                        // the umask may close it further.
                        let part = c(part.as_os_str())?;
                        // SAFETY: a held folder and a valid C string.
                        let made = unsafe { libc::mkdirat(way.fd(), part.as_ptr(), 0o755) } == 0;
                        if !made {
                            let e = io::Error::last_os_error();
                            if e.kind() != io::ErrorKind::AlreadyExists {
                                return Err(e);
                            }
                        }
                        // One made here that fails the rule all the same (a default ACL that
                        // lets the group write, an owner a network disk squashes): taken away
                        // again, so nothing is left past a refusal.
                        open().inspect_err(|_| {
                            if made {
                                // SAFETY: a held folder and a valid C string.
                                unsafe { libc::unlinkat(way.fd(), part.as_ptr(), libc::AT_REMOVEDIR) };
                            }
                        })?
                    }
                    Err(e) => return Err(e),
                };
            }
            Ok(Place { path: origin.to_path_buf(), at: Some((way.held.into(), c(name)?)) })
        }
        #[cfg(not(unix))]
        {
            let _ = (name, put);
            Ok(Place::new(origin))
        }
    }

    /// Where `move_new` puts an item: a path, or (a disk's bin) a name in a folder held open,
    /// which every step reaches without looking the folders up again.
    pub(crate) struct Place {
        path: PathBuf,
        #[cfg(unix)]
        at: Option<(std::os::fd::OwnedFd, std::ffi::CString)>,
    }

    impl Place {
        pub(crate) fn new(path: &Path) -> Place {
            Place {
                path: path.to_path_buf(),
                #[cfg(unix)]
                at: None,
            }
        }

        #[cfg(unix)]
        fn at(&self) -> Option<(libc::c_int, *const libc::c_char)> {
            self.at.as_ref().map(|(d, n)| (std::os::fd::AsRawFd::as_raw_fd(d), n.as_ptr()))
        }

        #[cfg(unix)]
        fn from_c(from: &Path) -> io::Result<std::ffi::CString> {
            std::ffi::CString::new(std::os::unix::ffi::OsStrExt::as_bytes(from.as_os_str()))
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))
        }

        #[cfg(unix)]
        fn ok(r: libc::c_int) -> io::Result<()> {
            if r == 0 { Ok(()) } else { Err(io::Error::last_os_error()) }
        }

        fn id(&self) -> Option<Id> {
            #[cfg(unix)]
            if let Some((d, n)) = self.at() {
                // SAFETY: zeroed is a valid `stat`, filled by fstatat.
                let mut st: libc::stat = unsafe { std::mem::zeroed() };
                // SAFETY: a held folder, a valid C string, a `stat` to fill.
                if unsafe { libc::fstatat(d, n, &mut st, libc::AT_SYMLINK_NOFOLLOW) } != 0 {
                    return None;
                }
                #[cfg(target_os = "netbsd")]
                let nsec = st.st_ctimensec;
                #[cfg(not(target_os = "netbsd"))]
                let nsec = st.st_ctime_nsec;
                #[allow(clippy::unnecessary_cast)]
                return Some((st.st_dev as u64, st.st_ino as u64, st.st_ctime as i64, nsec as i64));
            }
            id(&self.path)
        }

        fn link(&self, from: &Path) -> io::Result<()> {
            #[cfg(test)]
            if NO_LINK.get() {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            #[cfg(unix)]
            if let Some((d, n)) = self.at() {
                let f = Self::from_c(from)?;
                // SAFETY: valid C strings and a held folder; links are not followed.
                return Self::ok(unsafe { libc::linkat(libc::AT_FDCWD, f.as_ptr(), d, n, 0) });
            }
            fs::hard_link(from, &self.path)
        }

        fn rename(&self, from: &Path) -> io::Result<()> {
            #[cfg(unix)]
            if let Some((d, n)) = self.at() {
                let f = Self::from_c(from)?;
                // SAFETY: valid C strings and a held folder.
                return Self::ok(unsafe { libc::renameat(libc::AT_FDCWD, f.as_ptr(), d, n) });
            }
            fs::rename(from, &self.path)
        }

        /// `rename`, never over what is there.
        fn rename_new(&self, from: &Path) -> io::Result<()> {
            #[cfg(unix)]
            if let Some((d, n)) = &self.at {
                let (f, d) = (Self::from_c(from)?, std::os::fd::AsRawFd::as_raw_fd(d));
                return crate::pinned::dir::rename_new(libc::AT_FDCWD, &f, d, n)
                    .map_err(|e| if e.kind() == io::ErrorKind::AlreadyExists { crate::fs::exists(&self.path) } else { e });
            }
            crate::fs::rename_new(from, &self.path)
        }

        fn remove(&self) -> io::Result<()> {
            #[cfg(unix)]
            if let Some((d, n)) = self.at() {
                // SAFETY: a held folder and a valid C string.
                return Self::ok(unsafe { libc::unlinkat(d, n, 0) });
            }
            fs::remove_file(&self.path)
        }

        /// An empty file made at the place, failing when anything is there (a link too): its id
        /// from the handle.
        fn claim(&self) -> io::Result<Option<Id>> {
            #[cfg(unix)]
            if let Some((d, n)) = self.at() {
                let flags = libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC;
                // SAFETY: a held folder and a valid C string.
                let fd = unsafe { libc::openat(d, n, flags, 0o666 as libc::c_uint) };
                if fd < 0 {
                    return Err(io::Error::last_os_error());
                }
                // SAFETY: a descriptor just opened, owned here alone.
                let f = fs::File::from(unsafe { <std::os::fd::OwnedFd as std::os::fd::FromRawFd>::from_raw_fd(fd) });
                return Ok(f.metadata().ok().map(|m| id_of(&m)));
            }
            Ok(fs::OpenOptions::new().write(true).create_new(true).open(&self.path)?.metadata().ok().map(|m| id_of(&m)))
        }

        /// `from`, an item of the user's own bin, copied to the name in the held folder, for when
        /// a link or rename there says "other disks" on one device (overlayfs, a bind mount,
        /// project quotas; #1104): made anew there, never through a link, whole and synced
        /// before the item leaves the bin; one that fails leaves nothing made. `was` and the
        /// answer as in `move_to`. The bin's `files` no one else may enter, so its side is read
        /// by path; a file item is copied from a handle that is still the one looked at.
        // shortcut: a folder item is looked at before and after the copy, not read by one handle;
        // one another program puts under its name in that instant is copied instead and both
        // stay (the #726 instant).
        #[cfg(unix)]
        fn copy(&self, from: &Path, was: Option<Id>) -> io::Result<bool> {
            let inode = |i: Option<Id>| i.map(|i| (i.0, i.1));
            let Some((d, n)) = self.at() else { return Err(io::ErrorKind::CrossesDevices.into()) };
            if inode(id(from)) != inode(was) {
                return Err(io::Error::new(io::ErrorKind::NotFound, crate::t!("err.not_in_trash")));
            }
            // SAFETY: `n` is the held name's C string, alive with `self`.
            let n = unsafe { std::ffi::CStr::from_ptr(n) };
            copy_at(from, d, n, inode(was))?;
            // The new name itself written through to the disk (a folder read-only to us cannot
            // be opened for that: its copy is synced all the same).
            // SAFETY: a held folder and a valid C string.
            let dot = unsafe { libc::openat(d, c".".as_ptr(), libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC) };
            if dot >= 0 {
                // SAFETY: a descriptor just opened, owned here alone.
                let _ = fs::File::from(unsafe { <std::os::fd::OwnedFd as std::os::fd::FromRawFd>::from_raw_fd(dot) }).sync_all();
            }
            midway();
            if inode(id(from)) != inode(was) {
                return Ok(false);
            }
            // A folder in it read-only to the user (a module cache's) would keep what is in it:
            // opened for the removal, now that the copy is whole.
            fn writable(p: &Path) {
                use std::os::unix::fs::PermissionsExt;
                if let Ok(m) = fs::symlink_metadata(p)
                    && m.is_dir()
                {
                    if m.permissions().mode() & 0o700 != 0o700 {
                        let _ = fs::set_permissions(p, fs::Permissions::from_mode(m.permissions().mode() | 0o700));
                    }
                    for e in fs::read_dir(p).into_iter().flatten().flatten() {
                        writable(&e.path());
                    }
                }
            }
            writable(from);
            remove(from).map(|_| true)
        }

        /// Whether a step that fails here may be done again as a move across disks: never for a
        /// name in a held folder, which is on the bin's disk.
        fn by_path(&self) -> bool {
            #[cfg(unix)]
            return self.at.is_none();
            #[cfg(not(unix))]
            true
        }
    }

    /// `from` (in the user's own bin) copied as the new name `n` in the folder `d`: a file by
    /// its bytes, a link as a link, a folder with all in it, each with its mode and date and
    /// synced; a folder is the user's alone until whole. Fails leaving nothing made. `was`: the
    /// file's device and inode when looked at, which the handle read from must have.
    #[cfg(unix)]
    fn copy_at(from: &Path, d: libc::c_int, n: &std::ffi::CStr, was: Option<(u64, u64)>) -> io::Result<()> {
        use std::os::unix::ffi::OsStrExt;
        use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
        let ok = |r: libc::c_int| if r == 0 { Ok(()) } else { Err(io::Error::last_os_error()) };
        let opened = |fd: libc::c_int| -> io::Result<fs::File> {
            if fd < 0 {
                return Err(io::Error::last_os_error());
            }
            // SAFETY: a descriptor just opened, owned here alone.
            Ok(fs::File::from(unsafe { <std::os::fd::OwnedFd as std::os::fd::FromRawFd>::from_raw_fd(fd) }))
        };
        let m = fs::symlink_metadata(from)?;
        // SAFETY: getuid cannot fail.
        let uid = unsafe { libc::getuid() };
        // The copy is the user's: a file keeps no set-user or set-group bit another owner gave
        // it; a folder of the user's keeps its sticky and set-group bits.
        let bits = if m.is_dir() && m.uid() == uid { 0o3777 } else { 0o777 };
        let kept = |f: &fs::File| {
            // A system that refuses the set-group bit (a seccomp filter, as in Nix's builds)
            // gets the folder without it rather than no restore.
            if let Err(e) = f.set_permissions(fs::Permissions::from_mode(m.mode() & bits)) {
                if e.kind() != io::ErrorKind::PermissionDenied || m.mode() & bits & 0o6000 == 0 {
                    return Err(e);
                }
                f.set_permissions(fs::Permissions::from_mode(m.mode() & bits & !0o6000))?;
            }
            let _ = m.modified().and_then(|t| f.set_modified(t));
            f.sync_all()
        };
        let t = m.file_type();
        if t.is_symlink() {
            let to = Place::from_c(&fs::read_link(from)?)?;
            // SAFETY: valid C strings and a held folder; fails when anything is at the name.
            ok(unsafe { libc::symlinkat(to.as_ptr(), d, n.as_ptr()) })
        } else if t.is_file() {
            // Never waiting on a pipe swapped in since the look: the handle must be a plain file.
            let mut src = fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(from)?;
            let held = src.metadata()?;
            if !held.is_file() {
                return Err(io::ErrorKind::Unsupported.into());
            }
            // The file looked at, not one put under its name since.
            if was.is_some_and(|w| w != (held.dev(), held.ino())) {
                return Err(io::Error::new(io::ErrorKind::NotFound, crate::t!("err.not_in_trash")));
            }
            let flags = libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC;
            // SAFETY: a held folder and a valid C string.
            let mut dst = opened(unsafe { libc::openat(d, n.as_ptr(), flags, 0o600 as libc::c_uint) })?;
            io::copy(&mut src, &mut dst).and_then(|_| kept(&dst)).inspect_err(|_| {
                // SAFETY: a held folder and a valid C string: the file made just now.
                unsafe { libc::unlinkat(d, n.as_ptr(), 0) };
            })
        } else if t.is_dir() {
            // Read by path, as no one else may swap what is in a folder of the user's that only
            // they can change; one of another's (which the removal after could not empty either)
            // or that others may change: not copied, the item stays in the bin.
            if m.uid() != uid || !crate::fs::only_ours(m.uid(), m.gid(), m.mode(), uid, || crate::fs::acl(from)) {
                return Err(io::Error::new(io::ErrorKind::PermissionDenied, crate::t!("bin.copy_refused", "folder" => from.display())));
            }
            // SAFETY: a held folder and a valid C string; fails when anything is at the name.
            ok(unsafe { libc::mkdirat(d, n.as_ptr(), 0o700) })?;
            let flags = libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC;
            let mut made = vec![];
            // SAFETY: a held folder and a valid C string.
            let r = opened(unsafe { libc::openat(d, n.as_ptr(), flags) }).and_then(|dst| {
                let at = std::os::fd::AsRawFd::as_raw_fd(&dst);
                let r = fs::read_dir(from).and_then(|entries| {
                    for e in entries {
                        let e = e?;
                        let name = std::ffi::CString::new(e.file_name().as_bytes()).map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
                        copy_at(&e.path(), at, &name, None)?;
                        made.push((e.path(), name));
                    }
                    kept(&dst)
                });
                if r.is_err() {
                    // Open again for the removal, should `kept` have closed it.
                    // SAFETY: a descriptor held here.
                    unsafe { libc::fchmod(at, 0o700) };
                    for (p, name) in made.iter().rev() {
                        unmake(p, at, name);
                    }
                }
                r
            });
            if r.is_err() {
                // SAFETY: a held folder and a valid C string: the folder made just now.
                unsafe { libc::unlinkat(d, n.as_ptr(), libc::AT_REMOVEDIR) };
            }
            r
        } else {
            // A pipe, a socket or a device: nothing to copy.
            Err(io::ErrorKind::Unsupported.into())
        }
    }

    /// A whole copy `copy_at` made of `from` as `n` in `d` taken away again, by what `from`
    /// holds: inside a folder only the user may enter until the copy is whole.
    #[cfg(unix)]
    fn unmake(from: &Path, d: libc::c_int, n: &std::ffi::CStr) {
        use std::os::unix::ffi::OsStrExt;
        if fs::symlink_metadata(from).is_ok_and(|m| m.is_dir()) {
            let flags = libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC;
            // SAFETY: a held folder and a valid C string.
            let fd = unsafe { libc::openat(d, n.as_ptr(), flags) };
            if fd >= 0 {
                // SAFETY: a descriptor just opened, owned here alone.
                let dir = unsafe { <std::os::fd::OwnedFd as std::os::fd::FromRawFd>::from_raw_fd(fd) };
                let at = std::os::fd::AsRawFd::as_raw_fd(&dir);
                // A copy of a folder read-only to its owner: opened again for the removal.
                // SAFETY: a descriptor held here.
                unsafe { libc::fchmod(at, 0o700) };
                for e in fs::read_dir(from).into_iter().flatten().flatten() {
                    if let Ok(name) = std::ffi::CString::new(e.file_name().as_bytes()) {
                        unmake(&e.path(), at, &name);
                    }
                }
            }
            // SAFETY: a held folder and a valid C string.
            unsafe { libc::unlinkat(d, n.as_ptr(), libc::AT_REMOVEDIR) };
        } else {
            // SAFETY: a held folder and a valid C string.
            unsafe { libc::unlinkat(d, n.as_ptr(), 0) };
        }
    }

    /// An item's file and its info file, as `id` tells them: looked at again before each removal,
    /// as other programs (the desktop's own trash) take no lock of ours (#726).
    type Ids = (Option<Id>, Option<Id>);

    fn ids(path: &Path) -> Ids {
        (id(path), id(&info_of(path)))
    }

    /// The info file of `path`, removed only while it is still `was`: another program may have
    /// removed it and a put made a new one under the name since.
    fn remove_info(path: &Path, was: Option<Id>) {
        let i = info_of(path);
        if id(&i) == was {
            let _ = fs::remove_file(i);
        }
    }

    fn info_of(path: &Path) -> PathBuf {
        let bin = path
            .parent()
            .and_then(Path::parent)
            .unwrap_or(Path::new(""));
        let mut name = path.file_name().unwrap_or_default().to_os_string();
        name.push(".trashinfo");
        bin.join("info").join(name)
    }

    pub fn restore_in(bins: &[Bin], paths: &[PathBuf], free_name: bool) -> Done {
        let _held = match hold(bins) {
            Ok(h) => h,
            Err(e) => return busy(e),
        };
        restore_held(bins, paths, free_name)
    }

    /// `restore_in`, its caller holding `bins`' locks already (an undo, which waits for them
    /// once for all its items).
    pub(crate) fn restore_held(bins: &[Bin], paths: &[PathBuf], free_name: bool) -> Done {
        let mut done = Done::default();
        for p in paths {
            let Some((b, item)) = find(bins, p) else {
                done.failed.push(failed(p, crate::t!("err.not_in_trash")));
                continue;
            };
            // Its place looked at, making nothing yet.
            if let Err(e) = place(b, &item.origin, false) {
                done.failed.push(failed(p, e));
                continue;
            }
            let was = ids(&item.path);
            let mut to = item.origin.clone();
            if fs::symlink_metadata(&to).is_ok() {
                if !free_name {
                    done.taken.push(p.clone());
                    continue;
                }
                to = free_in(
                    to.parent().unwrap_or(Path::new("/")),
                    item.origin.file_name().unwrap_or(item.name.as_ref()),
                );
            }
            midway();
            // Still the item found: another program may have taken it away, and a put another
            // file under its name, since.
            if id(&item.path) != was.0 {
                done.failed.push(failed(p, crate::t!("err.not_in_trash")));
                continue;
            }
            // The folders on the way made, and held, right before the move.
            let moved = place(b, &to, true).and_then(|at| move_to(&item.path, &at, was.0));
            match moved {
                Ok(ours) => {
                    if ours {
                        remove_info(&item.path, was.1);
                    }
                    done.done += 1;
                }
                // Not the item found any more (#901): said of the item, not of its place.
                Err(e) if e.kind() == io::ErrorKind::NotFound => done.failed.push(failed(p, e)),
                Err(e) if e.kind() == io::ErrorKind::InvalidInput => done.failed.push(failed(p, e)),
                Err(e) => done.failed.push(failed(&to, e)),
            }
        }
        done
    }

    /// `from` to `to`, never over what is there by then: a file by a hard link, which fails when
    /// `to` exists, then its name in the bin taken away; where no hard link is made (Termux,
    /// where Android refuses them; FAT), by a rename onto an empty file made at `to` with
    /// `create_new`, which fails when `to` exists; a folder by a rename that replaces nothing
    /// (`fs::rename_new`). Across disks (the home bin holds what was moved in
    /// from another), the move F6 does. `false`: the file was moved, but its name in the bin was
    /// taken away by another program meanwhile (or holds another's file now), so its info file
    /// is that program's to remove. `was`: `from`'s id when it was looked at; a file linked that
    /// is not that one is another program's, put under the name since: it stays in the bin,
    /// and `err.not_in_trash`.
    // shortcut: where the system or the disk has no rename that replaces nothing
    // (`pinned::dir::rename_new`), a folder's rename and F6's move look first, and an empty folder
    // (F6's: a file too) made in that instant at `to` is replaced. Windows restores through the
    // shell, with the same check first.
    pub fn move_new(from: &Path, to: &Path, was: Option<Id>) -> io::Result<bool> {
        move_to(from, &Place::new(to), was)
    }

    /// `move_new` to `to`, a path or a name in a held folder.
    pub(crate) fn move_to(from: &Path, to: &Place, was: Option<Id>) -> io::Result<bool> {
        let across = |e: &io::Error| {
            #[cfg(test)]
            if crate::fs::ACROSS.get() {
                return true;
            }
            matches!(
                e.kind(),
                io::ErrorKind::CrossesDevices
                    | io::ErrorKind::PermissionDenied
                    | io::ErrorKind::Unsupported
            )
        };
        #[cfg(test)]
        let simulated = || {
            if (crate::fs::ACROSS.get() && to.by_path()) || (EXDEV.get() && !to.by_path()) {
                Err(io::Error::from(io::ErrorKind::CrossesDevices))
            } else {
                Ok(())
            }
        };
        #[cfg(not(test))]
        let simulated = || Ok(());
        let first = if fs::symlink_metadata(from)?.is_dir() {
            if to.id().is_some() {
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    crate::t!("err.exists", "path" => to.path.display()),
                ));
            }
            simulated().and_then(|_| to.rename_new(from)).map(|_| true)
        } else {
            match simulated().and_then(|_| to.link(from)) {
                Ok(()) => {
                    let now = to.id();
                    // The file looked at, not one put under its name between that look and the
                    // link (#901). A link changes the change time: device and inode only.
                    // shortcut: a file freed and another given its inode in that instant goes
                    // unseen; closing it needs a link by handle (linkat AT_EMPTY_PATH), Linux only.
                    let inode = |i: Option<Id>| i.map(|i| (i.0, i.1));
                    if now.is_some() && inode(now) != inode(was) {
                        // Its link at `to` taken away again while `to` and `from` are still one
                        // file (device, inode, change time), so nothing leaves the disk: a file
                        // saved at `to` since, after another program put this one in its bin,
                        // stays (#923). `to` is read last, just before its removal. Elsewhere `id`
                        // is only a length, which cannot tell.
                        midway();
                        #[cfg(unix)]
                        if let bin @ Some(_) = id(from)
                            && to.id() == bin
                        {
                            let _ = to.remove();
                        }
                        return Err(io::Error::new(
                            io::ErrorKind::NotFound,
                            crate::t!("err.not_in_trash"),
                        ));
                    }
                    // `from` still the file now at `to`, else another program's since (or
                    // gone): left.
                    if id(from) != now {
                        return Ok(false);
                    }
                    return match fs::remove_file(from) {
                        Ok(()) => Ok(true),
                        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
                        Err(e) => Err(e),
                    };
                }
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::PermissionDenied | io::ErrorKind::Unsupported
                    ) =>
                {
                    // No hard link here (Termux, FAT, or Linux's fs.protected_hardlinks on a file
                    // not ours): the empty file claims `to`, and the rename replaces only that.
                    // Its id from the handle, not the name: a file saved at `to` in between is
                    // never taken for it.
                    let made = to.claim()?;
                    // The empty file, removed only while it is still the one made here: a file
                    // saved at `to` since stays.
                    let unclaim = || {
                        if made.is_some() && to.id() == made {
                            let _ = to.remove();
                        }
                    };
                    midway();
                    // The file looked at, not one put under its name since (#901), as with the
                    // link above. Elsewhere `id` is only a length, which cannot tell: renamed
                    // as before.
                    #[cfg(unix)]
                    {
                        let inode = |i: Option<Id>| i.map(|i| (i.0, i.1));
                        if inode(id(from)) != inode(was) {
                            unclaim();
                            return Err(io::Error::new(
                                io::ErrorKind::NotFound,
                                crate::t!("err.not_in_trash"),
                            ));
                        }
                    }
                    to.rename(from).inspect_err(|_| unclaim()).map(|_| true)
                }
                Err(e) => Err(e),
            }
        };
        match first {
            Err(e) if e.kind() != io::ErrorKind::AlreadyExists && to.by_path() && across(&e) => {
                crate::fs::rename(from, &to.path).map(|_| true)
            }
            #[cfg(unix)]
            Err(e) if e.kind() == io::ErrorKind::CrossesDevices && !to.by_path() => to.copy(from, was),
            r => r,
        }
    }

    fn remove(path: &Path) -> io::Result<()> {
        match fs::symlink_metadata(path) {
            Ok(m) if m.is_dir() => fs::remove_dir_all(path),
            Ok(_) => fs::remove_file(path),
            Err(e) => Err(e),
        }
    }

    pub fn delete_in(bins: &[Bin], paths: &[PathBuf]) -> Done {
        let _held = match hold(bins) {
            Ok(h) => h,
            Err(e) => return busy(e),
        };
        let mut failed_ = vec![];
        let found: Vec<(PathBuf, Ids)> = paths
            .iter()
            .filter_map(|p| match find(bins, p) {
                Some(_) => Some((p.clone(), ids(p))),
                None => {
                    failed_.push(failed(p, crate::t!("err.not_in_trash")));
                    None
                }
            })
            .collect();
        let mut done = delete_listed(&found);
        done.failed.splice(0..0, failed_);
        done
    }

    /// Each item as it was listed: its file, then its info file, each removed only while still
    /// the one listed. One gone already (another program took it away) is done; another file
    /// under its name since is not the user's to lose: left, and said.
    fn delete_listed(items: &[(PathBuf, Ids)]) -> Done {
        let mut done = Done::default();
        for (p, (file, info)) in items {
            midway();
            match id(p) {
                None => {
                    done.done += 1;
                    continue;
                }
                now if now != *file => {
                    done.failed.push(failed(p, crate::t!("err.not_in_trash")));
                    continue;
                }
                _ => {}
            }
            // The item first: an info file left without it is no item.
            match remove(p) {
                Ok(()) => {
                    remove_info(p, *info);
                    done.done += 1;
                }
                Err(e) if e.kind() == io::ErrorKind::NotFound => done.done += 1,
                Err(e) => done.failed.push(failed(p, e)),
            }
        }
        done
    }

    /// What was listed, and the strays: an item with no info file, or an empty one (left by a
    /// crash), then and still, and still the same file. Nothing put in while it runs
    /// goes: a put, by a move or by a copy, writes its info file before the item is in `files/`,
    /// and Coxswain's own put waits for the lock. Info files without their item stay, as one may
    /// be such a put under way.
    pub fn empty_in(bins: &[Bin]) -> Done {
        let _held = match hold(bins) {
            Ok(h) => h,
            Err(e) => return busy(e),
        };
        let all: Vec<(PathBuf, Ids)> = list_in(bins)
            .into_iter()
            .map(|i| {
                let was = ids(&i.path);
                (i.path, was)
            })
            .collect();
        let strays: Vec<(PathBuf, Option<Id>)> = bins
            .iter()
            // Through a link there may be files that never were in a bin (`Trash -> ~/Documents`,
            // with a `files` of its own): only what the bin lists goes.
            .filter(|b| real(b) && !linked(&b.dir))
            .flat_map(|b| {
                fs::read_dir(b.dir.join("files"))
                    .into_iter()
                    .flatten()
                    .flatten()
            })
            .map(|e| e.path())
            .filter(|p| unlisted(p))
            .map(|p| {
                let id = id(&p);
                (p, id)
            })
            .collect();
        let mut done = delete_listed(&all);
        midway();
        for (p, was) in strays {
            if unlisted(&p) && id(&p) == was && remove(&p).is_ok() {
                done.done += 1;
            }
        }
        for b in bins.iter().filter(|b| real(b)) {
            let _ = fs::remove_file(b.dir.join("directorysizes"));
        }
        done
    }
}

#[cfg(all(unix, not(target_os = "macos"), not(target_os = "ios")))]
mod sys {
    use super::*;

    pub fn list_asked(sized: bool) -> (Vec<Item>, Asked, Vec<fd::Silent>) {
        let looked = fd::looked();
        let items = if sized { fd::list_sized_in(&looked.bins) } else { fd::list_in(&looked.bins) };
        (items, Asked(looked.bins.into_iter().map(|b| b.dir).collect()), looked.silent)
    }
    pub fn watch() -> Vec<PathBuf> {
        fd::watch()
    }
    pub fn restore(paths: &[PathBuf], free_name: bool, asked: &Asked) -> Done {
        in_asked(asked, |bins| fd::restore_in(bins, paths, free_name))
    }
    pub fn delete(paths: &[PathBuf], asked: &Asked) -> Done {
        in_asked(asked, |bins| fd::delete_in(bins, paths))
    }
    pub fn empty(asked: &Asked) -> Done {
        in_asked(asked, fd::empty_in)
    }
    /// `act` on the bins `asked` that answer now, and a line for each that does not.
    fn in_asked(asked: &Asked, act: impl FnOnce(&[fd::Bin]) -> Done) -> Done {
        let (bins, silent) = fd::asked_in(asked, fd::looked());
        let mut done = act(&bins);
        done.failed.extend(silent);
        done
    }
}

// ---------------------------------------------------------------- Windows

#[cfg(windows)]
mod sys {
    use super::*;
    use crate::os_bin::{self, Entry};

    /// Each item of every drive's Recycle Bin, with its place there.
    fn items(sized: bool) -> io::Result<Vec<(Entry, Item)>> {
        Ok(os_bin::list()?
            .into_iter()
            .map(|e| {
                let path = PathBuf::from(&e.id);
                let (is_dir, is_symlink, size) = super::sized(&path, e.deleted, sized);
                let item = Item {
                    name: e.name.to_string_lossy().into_owned(),
                    path,
                    origin: e.parent.join(&e.name),
                    deleted: e.deleted,
                    is_dir,
                    is_symlink,
                    size,
                };
                (e, item)
            })
            .collect())
    }

    pub fn list(sized: bool) -> io::Result<Vec<Item>> {
        Ok(items(sized)?.into_iter().map(|(_, i)| i).collect())
    }
    // ponytail: the Recycle Bin's folders are named by the user's SID; listed again on focus
    // and every half minute instead of watched.
    pub fn watch() -> Vec<PathBuf> {
        vec![]
    }

    fn chosen(paths: &[PathBuf]) -> Result<Vec<(Entry, Item)>, String> {
        let paths: std::collections::HashSet<&PathBuf> = paths.iter().collect();
        Ok(items(false)
            .map_err(|e| e.to_string())?
            .into_iter()
            .filter(|(_, i)| paths.contains(&i.path))
            .collect())
    }

    pub fn restore(paths: &[PathBuf], free_name: bool) -> Done {
        let mut done = Done::default();
        let list = match chosen(paths) {
            Ok(l) => l,
            Err(e) => {
                return Done {
                    failed: vec![e],
                    ..Done::default()
                };
            }
        };
        for (e, i) in list {
            let mut to = i.origin.clone();
            if fs::symlink_metadata(&to).is_ok() {
                if !free_name {
                    done.taken.push(i.path);
                    continue;
                }
                to = free_in(&e.parent, &e.name);
            }
            // Restored under the name asked for, which is also what the clash check looks at.
            match os_bin::restore(&e, to.file_name().unwrap_or_default()) {
                Ok(()) => done.done += 1,
                Err(err) if err.kind() == io::ErrorKind::AlreadyExists && !free_name => done.taken.push(i.path),
                Err(err) => done.failed.push(failed(&to, err)),
            }
        }
        done
    }

    fn purged(l: &[Entry]) -> Done {
        match os_bin::purge(l) {
            Ok(()) => Done {
                done: l.len(),
                ..Done::default()
            },
            Err(e) => Done {
                failed: vec![e.to_string()],
                ..Done::default()
            },
        }
    }

    pub fn delete(paths: &[PathBuf]) -> Done {
        match chosen(paths) {
            Ok(l) => purged(&l.into_iter().map(|(e, _)| e).collect::<Vec<_>>()),
            Err(e) => Done {
                failed: vec![e],
                ..Done::default()
            },
        }
    }

    pub fn empty() -> Done {
        match os_bin::list() {
            Ok(l) => purged(&l),
            Err(e) => Done {
                failed: vec![e.to_string()],
                ..Done::default()
            },
        }
    }
}

// ---------------------------------------------------------------- macOS

/// What runs Finder: to open the bin in a window, and to empty it (macOS asks once whether
/// Coxswain may tell Finder what to do).
pub fn finder(empty: bool) -> (&'static str, Vec<&'static str>) {
    let script = if empty {
        "tell application \"Finder\" to empty trash"
    } else {
        "tell application \"Finder\"\nopen trash\nactivate\nend tell"
    };
    ("osascript", vec!["-e", script])
}

/// Run `finder`: on a Mac only.
pub fn run_finder(empty: bool) -> Result<(), String> {
    if !cfg!(target_os = "macos") {
        return Err(crate::t!("bin.finder_mac_only"));
    }
    let (program, args) = finder(empty);
    let mut c = crate::tools::command(Path::new(program));
    c.args(args);
    let out = crate::tools::capture(c, std::time::Duration::from_secs(120), 1 << 16)
        .map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}

#[cfg(any(target_os = "macos", target_os = "ios"))]
mod sys {
    use super::*;

    fn dir() -> Option<PathBuf> {
        crate::dirs::home_dir().map(|h| h.join(".Trash"))
    }

    /// `~/.Trash`'s entries; without Full Disk Access the folder cannot be read.
    pub fn list(sized: bool) -> io::Result<Vec<Item>> {
        use std::os::unix::fs::MetadataExt;
        let d = dir().ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no home folder"))?;
        let mut out = vec![];
        // None yet is an empty bin; one that cannot be read needs Full Disk Access.
        let rd = match fs::read_dir(&d) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(vec![]),
            r => r?,
        };
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if name == ".DS_Store" {
                continue;
            }
            let path = e.path();
            // Put in the bin: the moment its entry last changed.
            let deleted = fs::symlink_metadata(&path).map_or(0, |m| m.ctime());
            let (is_dir, is_symlink, size) = super::sized(&path, deleted, sized);
            out.push(Item {
                name,
                path,
                origin: PathBuf::new(),
                deleted,
                is_dir,
                is_symlink,
                size,
            });
        }
        Ok(out)
    }
    pub fn watch() -> Vec<PathBuf> {
        dir()
            .into_iter()
            .filter(|d| fs::read_dir(d).is_ok())
            .collect()
    }
    pub fn restore(_: &[PathBuf], _: bool) -> Done {
        Done {
            failed: vec![crate::t!("bin.no_restore")],
            ..Done::default()
        }
    }
    pub fn delete(paths: &[PathBuf]) -> Done {
        let mut done = Done::default();
        // Only what the bin lists: never a path elsewhere, nor `.DS_Store`.
        let listed: std::collections::HashSet<PathBuf> = list(false)
            .map(|l| l.into_iter().map(|i| i.path).collect())
            .unwrap_or_default();
        for p in paths {
            let r = if !listed.contains(p) {
                Err(io::Error::new(
                    io::ErrorKind::NotFound,
                    crate::t!("err.not_in_trash"),
                ))
            } else if fs::symlink_metadata(p).is_ok_and(|m| m.is_dir()) {
                fs::remove_dir_all(p)
            } else {
                fs::remove_file(p)
            };
            match r {
                Ok(()) => done.done += 1,
                Err(e) => done.failed.push(failed(p, e)),
            }
        }
        done
    }
    /// By Finder, which empties every disk's bin and knows what is locked.
    pub fn empty() -> Done {
        let n = list(false).map_or(0, |l| l.len());
        match run_finder(true) {
            Ok(()) => Done {
                done: n,
                ..Done::default()
            },
            Err(e) => Done {
                failed: vec![e],
                ..Done::default()
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::fd::*;
    use super::*;

    /// A bin in `dir` with `items` (name in the bin, original path, date), as the spec lays
    /// it out.
    fn bin(dir: &Path, items: &[(&str, &str, &str)]) -> Bin {
        let b = dir.join("Trash");
        fs::create_dir_all(b.join("files")).unwrap();
        fs::create_dir_all(b.join("info")).unwrap();
        for (name, path, date) in items {
            if name.ends_with('/') {
                fs::create_dir_all(b.join("files").join(name).join("sub")).unwrap();
                fs::write(b.join("files").join(name).join("sub/x"), "12345").unwrap();
            } else {
                fs::write(b.join("files").join(name), "abc").unwrap();
            }
            let name = name.trim_end_matches('/');
            fs::write(
                b.join("info").join(format!("{name}.trashinfo")),
                format!("[Trash Info]\nPath={path}\nDeletionDate={date}\n"),
            )
            .unwrap();
        }
        Bin::at(b)
    }

    /// An info file that is a FIFO, a link to a device or huge, as a foreign disk may have, is
    /// never waited on nor read to its end (#1817): the listing returns, without those items.
    #[cfg(unix)]
    #[test]
    fn a_bin_listing_never_waits_on_a_pipe_nor_reads_without_end() {
        let d = crate::fs::Scratch::named("bin-fifo");
        let home = format!("{}/home", d.display());
        let items: Vec<(String, String)> = ["ok", "pipe", "zero", "huge"].iter().map(|n| (n.to_string(), format!("{home}/{n}"))).collect();
        let refs: Vec<(&str, &str, &str)> = items.iter().map(|(n, p)| (n.as_str(), p.as_str(), "2026-10-01T12:00:00")).collect();
        let b = bin(&d, &refs);
        let info = |n: &str| b.dir.join("info").join(format!("{n}.trashinfo"));
        fs::remove_file(info("pipe")).unwrap();
        crate::fs::fifo(&info("pipe"));
        fs::remove_file(info("zero")).unwrap();
        std::os::unix::fs::symlink("/dev/zero", info("zero")).unwrap();
        fs::File::options().append(true).open(info("huge")).unwrap().set_len(1 << 20).unwrap();
        let names = crate::fs::returns(move || list_in(&[b]).into_iter().map(|i| i.name).collect::<Vec<_>>());
        assert_eq!(names, ["ok"]);
    }

    #[test]
    fn bin_lists_names_places_dates_and_sizes() {
        let d = crate::fs::Scratch::named("bin-list");
        let home = format!("{}/home", d.display());
        let b = bin(
            &d,
            &[
                (
                    "a.txt",
                    &format!("{home}/docs/a.txt"),
                    "2026-10-01T12:00:00",
                ),
                (
                    "a.2.txt",
                    &format!("{home}/other/a%20b.txt"),
                    "2026-10-02T08:30:00",
                ),
                ("dir/", &format!("{home}/dir"), "2026-10-03T00:00:00"),
            ],
        );
        // An info file without its item, and an item without its info file: neither is listed.
        fs::write(
            b.dir.join("info/gone.trashinfo"),
            "[Trash Info]\nPath=/x/gone\n",
        )
        .unwrap();
        fs::write(b.dir.join("files/stray"), "").unwrap();
        let mut l = list_sized_in(std::slice::from_ref(&b));
        l.sort_by_key(|i| i.deleted);
        assert_eq!(
            l.iter().map(|i| i.name.as_str()).collect::<Vec<_>>(),
            ["a.txt", "a b.txt", "dir"]
        );
        assert_eq!(l[1].origin, Path::new(&home).join("other/a b.txt"));
        assert_eq!(l[1].path, b.dir.join("files/a.2.txt"));
        assert_eq!((l[0].size, l[2].size, l[2].is_dir), (3, 5, true));
        let bare = list_in(std::slice::from_ref(&b));
        assert_eq!(bare.iter().find(|i| i.is_dir).map(|i| i.size), Some(0), "a folder not measured");
        let want =
            crate::clock::parse_local("2026-10-01T12:00:00", "%Y-%m-%dT%H:%M:%S").unwrap();
        assert_eq!(l[0].deleted, want);
    }

    #[test]
    fn bin_on_a_disk_takes_paths_from_its_top() {
        let d = crate::fs::Scratch::named("bin-top");
        let b = Bin::at(d.join(".Trash-1000"));
        assert_eq!(b.top.as_deref(), Some(&*d as &Path));
        assert_eq!(
            Bin::at(d.join(".Trash/1000")).top.as_deref(),
            Some(&*d as &Path)
        );
        assert_eq!(Bin::at(d.join("Trash")).top, None);
        assert_eq!(
            parse("Path=photos/x%2Fy.jpg\n", Some(&d)).unwrap().0,
            d.join("photos/x/y.jpg")
        );
        assert_eq!(
            parse(
                "[Trash Info]\nPath=/a/%C3%B8\nDeletionDate=nonsense\n",
                None
            ),
            Some((PathBuf::from("/a/ø"), 0))
        );
        assert_eq!(parse("[Trash Info]\n", None), None);
    }

    /// A program another thread starts holds a copy of every handle until it runs (fork, then
    /// exec); the lock is let go all the same, so the next restore does not find the bin busy
    /// (#797). `try_clone` is that copy: the same open file, which the lock belongs to.
    #[cfg(unix)]
    #[test]
    fn bin_lock_is_let_go_while_a_started_program_holds_a_copy() {
        let d = crate::fs::Scratch::named("bin-held-copy");
        let bins = [bin(&d, &[])];
        let held = hold(&bins).unwrap();
        assert_eq!(held.len(), 1);
        let copy = held[0].0.try_clone().unwrap();
        drop(held);
        assert!(hold(&bins).is_ok());
        drop(copy);
    }

    #[test]
    fn bin_restores_and_asks_when_the_place_is_taken() {
        let d = crate::fs::Scratch::named("bin-restore");
        let home = d.join("home");
        fs::create_dir_all(home.join("docs")).unwrap();
        let b = bin(
            &d,
            &[
                (
                    "a.txt",
                    &format!("{}/docs/a.txt", home.display()),
                    "2026-10-01T12:00:00",
                ),
                (
                    "n.txt",
                    &format!("{}/new/deep/n.txt", home.display()),
                    "2026-10-01T12:00:00",
                ),
            ],
        );
        let bins = [b.clone()];
        fs::write(home.join("docs/a.txt"), "here now").unwrap();
        let (a, n) = (b.dir.join("files/a.txt"), b.dir.join("files/n.txt"));
        let r = restore_in(&bins, &[a.clone(), n.clone()], false);
        assert_eq!(
            (r.done, r.taken.clone(), r.failed.len()),
            (1, vec![a.clone()], 0)
        );
        // Its folder made again.
        assert_eq!(
            fs::read_to_string(home.join("new/deep/n.txt")).unwrap(),
            "abc"
        );
        assert!(!b.dir.join("info/n.txt.trashinfo").exists());
        // Never over what is there: beside it, under a free name.
        let r = restore_in(&bins, &[a], true);
        assert_eq!(r.done, 1);
        assert_eq!(
            fs::read_to_string(home.join("docs/a.txt")).unwrap(),
            "here now"
        );
        assert_eq!(
            fs::read_to_string(home.join("docs/a (2).txt")).unwrap(),
            "abc"
        );
        assert!(list_in(&bins).is_empty());
        // A path outside the bin is none of its items.
        let r = restore_in(&bins, &[home.join("docs/a.txt")], true);
        assert_eq!((r.done, r.failed.len()), (0, 1));
    }

    #[test]
    fn bin_deletes_for_good_only_its_own_items_and_empties() {
        let d = crate::fs::Scratch::named("bin-delete");
        let b = bin(
            &d,
            &[
                ("a.txt", "/x/a.txt", "2026-10-01T12:00:00"),
                ("b.txt", "/x/b.txt", "2026-10-01T12:00:00"),
                ("dir/", "/x/dir", "2026-10-01T12:00:00"),
            ],
        );
        let bins = [b.clone()];
        let outside = d.join("keep.txt");
        fs::write(&outside, "keep").unwrap();
        let r = delete_in(
            &bins,
            &[
                b.dir.join("files/a.txt"),
                outside.clone(),
                b.dir.join("files/dir"),
            ],
        );
        assert_eq!((r.done, r.failed.len()), (2, 1));
        assert!(outside.exists(), "nothing outside the bin is touched");
        assert!(
            !b.dir.join("files/a.txt").exists() && !b.dir.join("info/a.txt.trashinfo").exists()
        );
        assert!(!b.dir.join("files/dir").exists());
        assert_eq!(list_in(&bins).len(), 1);
        fs::write(b.dir.join("files/stray"), "").unwrap();
        let r = empty_in(&bins);
        assert_eq!(r.done, 2);
        assert_eq!(
            fs::read_dir(b.dir.join("files")).unwrap().count()
                + fs::read_dir(b.dir.join("info")).unwrap().count(),
            0
        );
        assert!(outside.exists());
    }

    /// Empty takes what it listed and what had no info file then, never a file put in while
    /// it ran (#720).
    #[test]
    fn bin_empty_keeps_what_is_put_in_meanwhile() {
        let d = crate::fs::Scratch::named("bin-empty-meanwhile");
        let b = bin(&d, &[("a.txt", "/x/a.txt", "2026-10-01T12:00:00")]);
        fs::write(b.dir.join("files/stray"), "").unwrap();
        let bins = [b.clone()];
        let dir = b.dir.clone();
        let mut calls = 0;
        MIDWAY.set(Some(Box::new(move || {
            // After a.txt went (the second call): another program's put, the info file, then
            // the file.
            calls += 1;
            if calls != 2 {
                return;
            }
            fs::write(
                dir.join("info/a.txt.trashinfo"),
                "[Trash Info]\nPath=/y/a.txt\nDeletionDate=2026-10-02T12:00:00\n",
            )
            .unwrap();
            fs::write(dir.join("files/a.txt"), "new").unwrap();
        })));
        let r = empty_in(&bins);
        MIDWAY.set(None);
        assert_eq!(r.done, 2, "a.txt as listed, and the stray");
        assert!(!b.dir.join("files/stray").exists());
        let l = list_in(&bins);
        assert_eq!(l.len(), 1);
        assert_eq!(l[0].origin, Path::new("/y/a.txt"));
        assert_eq!(fs::read_to_string(&l[0].path).unwrap(), "new");
    }

    /// Another program takes no lock of ours (the desktop's own trash): it empties an item and
    /// puts another file under its name between Coxswain's look at the item and its removal.
    /// The new file is left, with its info file; one simply gone is done (#726).
    #[cfg(unix)]
    #[test]
    fn bin_leaves_what_another_program_put_under_an_items_name() {
        let d = crate::fs::Scratch::named("bin-outside");
        let other = |dir: PathBuf, put: bool| -> Box<dyn FnMut()> {
            let mut once = true;
            let mut kept = vec![];
            Box::new(move || {
                if std::mem::take(&mut once) {
                    // Held open, so the new file cannot get its inode number.
                    kept.push(fs::File::open(dir.join("files/a.txt")).unwrap());
                    fs::remove_file(dir.join("files/a.txt")).unwrap();
                    if put {
                        fs::remove_file(dir.join("info/a.txt.trashinfo")).unwrap();
                        fs::write(
                            dir.join("info/a.txt.trashinfo"),
                            "[Trash Info]\nPath=/y/a.txt\nDeletionDate=2026-10-02T12:00:00\n",
                        )
                        .unwrap();
                        fs::write(dir.join("files/a.txt"), "new").unwrap();
                    }
                }
            })
        };
        let new_one_stays = |b: &Bin| {
            let l = list_in(std::slice::from_ref(b));
            assert_eq!(l.len(), 1);
            assert_eq!(l[0].origin, Path::new("/y/a.txt"));
            assert_eq!(fs::read_to_string(&l[0].path).unwrap(), "new");
        };
        let not_in_bin = |r: &Done| r.failed.len() == 1 && r.done == 0;
        for op in 0..3 {
            let at = d.join(format!("{op}"));
            let origin = at.join("home/a.txt");
            let b = bin(&at, &[("a.txt", &origin.to_string_lossy(), "2026-10-01T12:00:00")]);
            let bins = [b.clone()];
            let a = b.dir.join("files/a.txt");
            MIDWAY.set(Some(other(b.dir.clone(), true)));
            let r = match op {
                0 => delete_in(&bins, std::slice::from_ref(&a)),
                1 => empty_in(&bins),
                _ => restore_in(&bins, std::slice::from_ref(&a), true),
            };
            MIDWAY.set(None);
            assert!(not_in_bin(&r), "{op}: {r:?}");
            assert!(!origin.exists(), "{op}: the new file is not restored in its place");
            new_one_stays(&b);
        }
        // Only gone (another program's delete, its info file next): done, and its info file
        // is the other program's to remove.
        let b = bin(&d.join("gone"), &[("a.txt", "/x/a.txt", "2026-10-01T12:00:00")]);
        MIDWAY.set(Some(other(b.dir.clone(), false)));
        let r = delete_in(std::slice::from_ref(&b), &[b.dir.join("files/a.txt")]);
        MIDWAY.set(None);
        assert_eq!((r.done, r.failed.len()), (1, 0));
        assert!(b.dir.join("info/a.txt.trashinfo").exists());
    }

    /// Empty looks at each item alone, not by listing the whole bin again for each: 8 times
    /// the items cost 8 times the looks, not 64 (3400 items took minutes on a phone). Counted,
    /// not timed: a clock failed it once on a busy macOS runner (#1161).
    #[test]
    fn bin_empty_is_linear() {
        let d = crate::fs::Scratch::named("bin-empty-linear");
        let empty = |n: usize| {
            let names: Vec<String> = (0..n).map(|i| format!("f{i}")).collect();
            let items: Vec<(&str, &str, &str)> =
                names.iter().map(|n| (n.as_str(), "/x/f", "2026-10-01T12:00:00")).collect();
            let b = bin(&d, &items);
            LOOKS.set(0);
            assert_eq!(empty_in(std::slice::from_ref(&b)).done, n);
            LOOKS.get()
        };
        let (few, many) = (empty(150), empty(1200));
        assert!(few >= 150 && many <= 8 * few, "{many} looks for 1200 items against {few} for 150");
    }

    /// Between its look at an item and its removal, a delete for good or an Empty holds the
    /// bin's lock, so another Coxswain cannot free the name for a new file to take (#720).
    #[test]
    fn bin_delete_and_empty_hold_the_bin() {
        let d = crate::fs::Scratch::named("bin-held");
        let b = bin(&d, &[("a.txt", "/x/a.txt", "2026-10-01T12:00:00")]);
        let bins = [b.clone()];
        let lock = b.dir.join(LOCK);
        let seen = std::rc::Rc::new(std::cell::RefCell::new(vec![]));
        let s = seen.clone();
        MIDWAY.set(Some(Box::new(move || {
            let other = fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(false)
                .open(&lock)
                .unwrap();
            s.borrow_mut().push(matches!(
                other.try_lock(),
                Err(fs::TryLockError::WouldBlock)
            ));
        })));
        delete_in(&bins, &[b.dir.join("files/a.txt")]);
        empty_in(&bins);
        MIDWAY.set(None);
        assert_eq!(*seen.borrow(), [true, true]);
    }

    /// While another Coxswain holds the bin, restore, delete for good and Empty say so at once
    /// and touch nothing: the terminal app runs them on its UI thread.
    #[test]
    fn bin_busy_says_so_and_waits_for_nothing() {
        let d = crate::fs::Scratch::named("bin-busy");
        let b = bin(&d, &[("a.txt", "/x/a.txt", "2026-10-01T12:00:00")]);
        let bins = [b.clone()];
        let other = hold(&bins).unwrap();
        let a = b.dir.join("files/a.txt");
        let busy = vec![crate::t!("bin.busy").to_string()];
        assert_eq!(delete_in(&bins, std::slice::from_ref(&a)).failed, busy);
        assert_eq!(
            restore_in(&bins, std::slice::from_ref(&a), true).failed,
            busy
        );
        assert_eq!(empty_in(&bins).failed, busy);
        assert_eq!(list_in(&bins).len(), 1);
        drop(other);
        assert_eq!(empty_in(&bins).done, 1);
    }

    /// A stray (no info file, or an empty one) goes with Empty, but not a file that
    /// took its name after the listing. Unix: the freedesktop.org bin's systems, where a file
    /// is told by its inode.
    #[cfg(unix)]
    #[test]
    fn bin_empty_takes_strays_it_saw_only() {
        let d = crate::fs::Scratch::named("bin-strays");
        let b = bin(&d, &[]);
        let bins = [b.clone()];
        fs::write(b.dir.join("files/broken"), "x").unwrap();
        fs::write(b.dir.join("info/broken.trashinfo"), "").unwrap();
        // An info file that does not parse is someone's: its item stays.
        fs::write(b.dir.join("files/odd"), "x").unwrap();
        fs::write(b.dir.join("info/odd.trashinfo"), "not an info file").unwrap();
        fs::write(b.dir.join("files/swapped"), "old").unwrap();
        let dir = b.dir.clone();
        MIDWAY.set(Some(Box::new(move || {
            // Another program's file takes the stray's name: made first, so a new file.
            fs::write(dir.join("new"), "new").unwrap();
            fs::rename(dir.join("new"), dir.join("files/swapped")).unwrap();
        })));
        let r = empty_in(&bins);
        MIDWAY.set(None);
        assert_eq!(r.done, 1);
        assert!(!b.dir.join("files/broken").exists());
        assert!(b.dir.join("files/odd").exists());
        assert_eq!(
            fs::read_to_string(b.dir.join("files/swapped")).unwrap(),
            "new"
        );
    }

    /// An info file whose `Path=` is not UTF-8 (an older program's) names an item all the same:
    /// listed, so seen and counted before an Empty.
    #[cfg(unix)]
    #[test]
    fn bin_lists_an_item_whose_info_is_not_utf8() {
        let d = crate::fs::Scratch::named("bin-raw");
        let b = bin(&d, &[]);
        fs::write(b.dir.join("files/r.txt"), "x").unwrap();
        fs::write(
            b.dir.join("info/r.txt.trashinfo"),
            b"[Trash Info]\nPath=/x/r\xff.txt\nDeletionDate=2026-10-01T12:00:00\n",
        )
        .unwrap();
        let bins = [b.clone()];
        let l = list_in(&bins);
        assert_eq!(l.len(), 1);
        assert_eq!(l[0].path, b.dir.join("files/r.txt"));
    }

    /// A put waiting for a busy bin hears Stop.
    #[test]
    fn bin_wait_hears_stop() {
        let d = crate::fs::Scratch::named("bin-wait-stop");
        let bins = [bin(&d, &[])];
        let _other = hold(&bins).unwrap();
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
        let e = crate::stop::during(&stop, || wait(&bins)).unwrap_err();
        assert!(crate::stop::is(&e), "{e}");
    }

    /// A bin whose `files` is a link to a folder outside it (a stick with
    /// `.Trash-1000/files -> /home/you`): nothing done in the bin reaches that folder.
    #[cfg(unix)]
    #[test]
    fn bin_never_reaches_through_a_link() {
        use std::os::unix::fs::{symlink, PermissionsExt};
        let mode = |p: &Path, m: u32| fs::set_permissions(p, fs::Permissions::from_mode(m)).unwrap();
        // SAFETY: getuid cannot fail.
        let uid = unsafe { libc::getuid() };
        let d = crate::fs::Scratch::named("bin-link");
        mode(&d, 0o755);
        let outside = d.join("outside");
        fs::create_dir_all(outside.join("docs")).unwrap();
        fs::write(outside.join("docs/keep.txt"), "keep").unwrap();
        fs::write(outside.join("a.txt"), "keep").unwrap();
        // The user's own bin, which passes every other check (so only the link refuses it).
        let b = d.join(format!(".Trash-{uid}"));
        fs::create_dir_all(b.join("info")).unwrap();
        fs::create_dir_all(b.join("files")).unwrap();
        mode(&b, 0o700);
        mode(&b.join("info"), 0o700);
        mode(&b.join("files"), 0o700);
        let kept = |dir: PathBuf| real(&Bin::at(dir));
        assert!(kept(b.clone()), "a bin, without the link");
        fs::remove_dir(b.join("files")).unwrap();
        symlink(&outside, b.join("files")).unwrap();
        fs::write(b.join("info/docs.trashinfo"), "[Trash Info]\nPath=docs\n").unwrap();
        fs::write(
            b.join("info/a.txt.trashinfo"),
            "[Trash Info]\nPath=back/a.txt\n",
        )
        .unwrap();
        let bins = [Bin::at(b.clone())];
        assert!(list_in(&bins).is_empty());
        restore_in(&bins, &[b.join("files/a.txt")], true);
        delete_in(&bins, &[b.join("files/docs")]);
        empty_in(&bins);
        assert_eq!(
            fs::read_to_string(outside.join("docs/keep.txt")).unwrap(),
            "keep"
        );
        assert_eq!(fs::read_to_string(outside.join("a.txt")).unwrap(), "keep");
        // `info` a link, the bin itself a link, `.Trash` above `<uid>` a link: none is a bin.
        assert!(!kept(b.clone()));
        let c = d.join(format!("c/.Trash-{uid}"));
        fs::create_dir_all(c.join("files")).unwrap();
        mode(&d.join("c"), 0o755);
        mode(&c, 0o700);
        mode(&c.join("files"), 0o700);
        symlink(&outside, c.join("info")).unwrap();
        assert!(!kept(c));
        let t = d.join("t");
        fs::create_dir_all(&t).unwrap();
        mode(&t, 0o755);
        let linked = t.join(format!(".Trash-{uid}"));
        fs::create_dir_all(d.join("real/info")).unwrap();
        mode(&d.join("real"), 0o700);
        mode(&d.join("real/info"), 0o700);
        symlink(d.join("real"), &linked).unwrap();
        assert!(!kept(linked));
        let shared = d.join("t-shared");
        fs::create_dir_all(shared.join(format!("{uid}/info"))).unwrap();
        mode(&shared, 0o1777);
        mode(&shared.join(uid.to_string()), 0o700);
        mode(&shared.join(format!("{uid}/info")), 0o700);
        let t2 = d.join("t2");
        fs::create_dir_all(&t2).unwrap();
        mode(&t2, 0o755);
        symlink(&shared, t2.join(".Trash")).unwrap();
        assert!(!kept(t2.join(format!(".Trash/{uid}"))));
        // The same layout without the link: a bin; one with no `files` yet is a bin, and empty.
        fs::remove_file(t2.join(".Trash")).unwrap();
        fs::rename(&shared, t2.join(".Trash")).unwrap();
        assert!(kept(t2.join(format!(".Trash/{uid}"))));
        fs::rename(t2.join(".Trash"), &shared).unwrap();
        symlink(&shared, t2.join(".Trash")).unwrap();
        assert!(disk_bins([d.join("c"), t2.clone(), t.clone()].into_iter()).is_empty());
    }

    /// The machine's disk bins reach the judge unfiltered: a stick whose `.Trash-<uid>/files`
    /// leads to the home is refused and named for the notice, not left out unsaid.
    #[cfg(unix)]
    #[test]
    fn a_refused_disk_bin_is_named_for_the_notice() {
        use std::os::unix::fs::{symlink, PermissionsExt};
        let d = crate::fs::Scratch::named("bin-named");
        let d = fs::canonicalize(&*d).unwrap();
        fs::set_permissions(&d, fs::Permissions::from_mode(0o755)).unwrap();
        // SAFETY: getuid cannot fail.
        let uid = unsafe { libc::getuid() };
        let bin = d.join(format!(".Trash-{uid}"));
        fs::create_dir_all(bin.join("info")).unwrap();
        fs::write(bin.join("info/x.trashinfo"), "[Trash Info]\nPath=x\n").unwrap();
        fs::create_dir(d.join("elsewhere")).unwrap();
        symlink(d.join("elsewhere"), bin.join("files")).unwrap();
        let (ok, named) = judged(disk_candidates([d.clone()].into_iter()));
        assert!(ok.is_empty());
        assert_eq!(named, Some(bin));
    }

    /// A disk's bin another user could have made, or could lead elsewhere, is no bin: nothing
    /// in it is listed, put back, deleted or emptied, and the notice names it (#1077). The
    /// spec's checks, as a put's (`crate::fs::trusted_disk_bin`). A bin of another owner needs
    /// root to make: one named for another uid stands in (its owner is not that uid).
    #[cfg(unix)]
    #[test]
    fn bin_takes_no_disk_bin_another_user_could_have_made() {
        use std::os::unix::fs::{symlink, PermissionsExt};
        let mode = |p: &Path, m: u32| fs::set_permissions(p, fs::Permissions::from_mode(m)).unwrap();
        let d = crate::fs::Scratch::named("bin-planted");
        // SAFETY: getuid cannot fail.
        let uid = unsafe { libc::getuid() };
        let top = d.join("top");
        let make = |b: &Path| {
            fs::create_dir_all(b.join("files")).unwrap();
            fs::create_dir_all(b.join("info")).unwrap();
            for p in [b, &b.join("files"), &b.join("info")] {
                mode(p, 0o700);
            }
            fs::write(b.join("files/a.txt"), "planted").unwrap();
            fs::write(b.join("info/a.txt.trashinfo"), "[Trash Info]\nPath=docs/a.txt\n").unwrap();
        };
        let own = top.join(format!(".Trash-{uid}"));
        make(&own);
        mode(&top, 0o755);
        let bins = [Bin::at(own.clone())];
        let listed = || list_in(&bins).len();
        assert_eq!(listed(), 1, "the user's own bin");
        // Writable by others, the bin, its info or its files: no bin.
        for p in [own.clone(), own.join("info"), own.join("files")] {
            mode(&p, 0o777);
            assert_eq!(listed(), 0, "{} writable by others", p.display());
            assert_eq!(restore_in(&bins, &[own.join("files/a.txt")], true).done, 0);
            assert_eq!(empty_in(&bins).done, 0);
            assert!(own.join("files/a.txt").exists() && !top.join("docs/a.txt").exists());
            assert_eq!(judged(vec![own.clone()]), (vec![], Some(own.clone())), "the notice names it");
            mode(&p, 0o700);
        }
        assert_eq!(judged(vec![own.clone()]), (bins.to_vec(), None));
        // A top others may write without the sticky bit: anyone could swap the bin; with it,
        // a bin.
        mode(&top, 0o777);
        assert_eq!(listed(), 0);
        mode(&top, 0o1777);
        assert_eq!(listed(), 1);
        mode(&top, 0o755);
        // A bin named for another user: not this user's, whoever owns it.
        let other = top.join(format!(".Trash-{}", uid + 1));
        make(&other);
        assert_eq!(list_in(&[Bin::at(other.clone())]).len(), 0);
        // Of another owner: refused, as a put's (us seen as someone else).
        use std::os::unix::fs::MetadataExt;
        let dev = fs::metadata(&top).unwrap().dev();
        assert!(crate::fs::trusted_disk_bin(&top, &own, uid, dev, false));
        assert!(!crate::fs::trusted_disk_bin(&top, &other, uid + 1, dev, false));
        // Nothing made by a look: a bin with no `files` yet is an empty bin, and stays so.
        let shared = top.join(".Trash");
        let mine = shared.join(uid.to_string());
        fs::create_dir_all(mine.join("info")).unwrap();
        mode(&mine, 0o700);
        mode(&mine.join("info"), 0o700);
        // A shared .Trash that is not sticky: anyone could swap the user's folder in it.
        mode(&shared, 0o777);
        assert!(!real(&Bin::at(mine.clone())));
        mode(&shared, 0o1777);
        assert!(real(&Bin::at(mine.clone())));
        assert!(!mine.join("files").exists(), "a look makes nothing");
        // The user's folder in it a link: no bin.
        fs::remove_dir_all(&mine).unwrap();
        fs::create_dir_all(d.join("elsewhere/info")).unwrap();
        symlink(d.join("elsewhere"), &mine).unwrap();
        assert!(!real(&Bin::at(mine.clone())));
    }

    /// An info file's `Path=` that leads out of its disk (`..`, or a whole path elsewhere) is
    /// listed, and goes with Empty, but is never put back there (#1077).
    #[cfg(unix)]
    #[test]
    fn bin_restores_only_under_its_disks_top() {
        use std::os::unix::fs::PermissionsExt;
        let d = crate::fs::Scratch::named("bin-origin");
        // SAFETY: getuid cannot fail.
        let uid = unsafe { libc::getuid() };
        let top = d.join("top");
        let b = top.join(format!(".Trash-{uid}"));
        fs::create_dir_all(b.join("files")).unwrap();
        fs::create_dir_all(b.join("info")).unwrap();
        for p in [&top, &b, &b.join("files"), &b.join("info")] {
            fs::set_permissions(p, fs::Permissions::from_mode(0o700)).unwrap();
        }
        let outside = d.join("outside");
        fs::create_dir(&outside).unwrap();
        // A folder on the way that is a link off the disk (a stick another machine wrote).
        std::os::unix::fs::symlink(&outside, top.join("link")).unwrap();
        for (name, path) in [
            ("linked.txt", "link/linked.txt".to_string()),
            ("top.txt", String::new()),
            ("up.txt", "../outside/up.txt".to_string()),
            ("deep.txt", "docs/../../outside/deep.txt".to_string()),
            ("whole.txt", format!("{}/whole.txt", outside.display())),
            ("ok.txt", "docs/ok.txt".to_string()),
            ("in.txt", format!("{}/docs/in.txt", top.display())),
        ] {
            fs::write(b.join("files").join(name), name).unwrap();
            fs::write(b.join("info").join(format!("{name}.trashinfo")), format!("[Trash Info]\nPath={path}\n")).unwrap();
        }
        let bins = [Bin::at(b.clone())];
        // A folder on the way others may write without the sticky bit: they could swap it;
        // with the sticky bit, what is the user's stays.
        fs::create_dir_all(top.join("open/in")).unwrap();
        fs::set_permissions(top.join("open/in"), fs::Permissions::from_mode(0o755)).unwrap();
        fs::set_permissions(top.join("open"), fs::Permissions::from_mode(0o777)).unwrap();
        assert!(!place(&bins[0], &top.join("open/in/x.txt"), false).is_ok());
        fs::set_permissions(top.join("open"), fs::Permissions::from_mode(0o1777)).unwrap();
        assert!(place(&bins[0], &top.join("open/in/x.txt"), false).is_ok());
        fs::remove_dir_all(top.join("open")).unwrap();
        // A link planted where a folder on the way was missing, after the look: nothing is
        // made or put inside where it leads.
        fs::write(b.join("files/planted.txt"), "planted").unwrap();
        fs::write(b.join("info/planted.txt.trashinfo"), "[Trash Info]\nPath=gone/sub/planted.txt\n").unwrap();
        MIDWAY.set(Some(Box::new({
            let (top, outside) = (top.clone(), outside.clone());
            move || {
                let _ = std::os::unix::fs::symlink(&outside, top.join("gone"));
            }
        })));
        let r = restore_in(&bins, &[b.join("files/planted.txt")], true);
        MIDWAY.set(None);
        assert_eq!((r.done, r.failed.len()), (0, 1), "{:?}", r.failed);
        assert!(r.failed[0].ends_with(&crate::t!("bin.bad_origin")), "{:?}", r.failed);
        assert!(b.join("files/planted.txt").exists());
        assert_eq!(fs::read_dir(&outside).unwrap().count(), 0, "nothing made through the link");
        fs::remove_file(top.join("gone")).unwrap();
        fs::remove_file(b.join("files/planted.txt")).unwrap();
        fs::remove_file(b.join("info/planted.txt.trashinfo")).unwrap();
        assert_eq!(list_in(&bins).len(), 7, "listed all the same");
        let item = |n: &str| b.join("files").join(n);
        let all = ["linked.txt", "top.txt", "up.txt", "deep.txt", "whole.txt", "ok.txt", "in.txt"].map(item);
        let r = restore_in(&bins, &all, true);
        assert_eq!(r.done, 2, "{:?}", r.failed);
        assert_eq!(r.failed.len(), 5);
        assert!(r.failed.iter().all(|f| f.ends_with(&crate::t!("bin.bad_origin"))), "{:?}", r.failed);
        assert_eq!(fs::read_dir(&outside).unwrap().count(), 0, "nothing put outside the top");
        assert!(top.join("docs/ok.txt").exists() && top.join("docs/in.txt").exists());
        let mut beside: Vec<_> = fs::read_dir(&*d).unwrap().map(|e| e.unwrap().file_name()).collect();
        beside.sort();
        assert_eq!(beside, ["outside", "top"], "nothing put beside the top");
        // The home bin's places are the user's own, whole paths anywhere.
        let home = Bin { dir: d.join("Trash"), top: None };
        assert!(place(&home, Path::new("/srv/a.txt"), false).is_ok());
        assert_eq!(empty_in(&bins).done, 5, "Empty takes them");
        // Into a held folder: without hard links (claimed, then renamed), and a folder.
        fs::write(b.join("files/nolink.txt"), "n").unwrap();
        fs::write(b.join("info/nolink.txt.trashinfo"), "[Trash Info]\nPath=new/deep/nolink.txt\n").unwrap();
        fs::create_dir_all(b.join("files/dir/sub")).unwrap();
        fs::write(b.join("info/dir.trashinfo"), "[Trash Info]\nPath=new/dir\n").unwrap();
        NO_LINK.set(true);
        let r = restore_in(&bins, &[item("nolink.txt"), item("dir")], false);
        NO_LINK.set(false);
        assert_eq!((r.done, r.failed), (2, Vec::<String>::new()));
        assert_eq!(fs::read_to_string(top.join("new/deep/nolink.txt")).unwrap(), "n");
        assert!(top.join("new/dir/sub").is_dir() && list_in(&bins).is_empty());
    }

    /// A disk with a bin of the user's, for the tests below: its top, its bin.
    #[cfg(unix)]
    fn disk(d: &Path, top_mode: u32) -> (PathBuf, Bin) {
        use std::os::unix::fs::PermissionsExt;
        // SAFETY: getuid cannot fail.
        let uid = unsafe { libc::getuid() };
        let top = d.join("top");
        let b = top.join(format!(".Trash-{uid}"));
        fs::create_dir_all(b.join("files")).unwrap();
        fs::create_dir_all(b.join("info")).unwrap();
        for p in [&b, &b.join("files"), &b.join("info")] {
            fs::set_permissions(p, fs::Permissions::from_mode(0o700)).unwrap();
        }
        fs::set_permissions(&top, fs::Permissions::from_mode(top_mode)).unwrap();
        (top, Bin::at(b))
    }

    #[cfg(unix)]
    fn trashed(b: &Bin, name: &str, path: &str) -> PathBuf {
        fs::write(b.dir.join("info").join(format!("{name}.trashinfo")), format!("[Trash Info]\nPath={path}\n")).unwrap();
        b.dir.join("files").join(name)
    }

    /// A folder its group may write (`775`) is on the way only when that group is the user's
    /// own (named as the user, their primary group, no other member): put, list and restore
    /// agree. Any other group, or others writing it, is refused with its own text; a plain file
    /// where a folder should be, too.
    #[cfg(unix)]
    #[test]
    fn bin_restores_through_a_folder_of_the_users_own_group() {
        use crate::fs::PERSONAL_GID;
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let d = crate::fs::Scratch::named("bin-group");
        // SAFETY: getuid cannot fail.
        let uid = unsafe { libc::getuid() };
        let (top, b) = disk(&d, 0o775);
        let gid = fs::metadata(&top).unwrap().gid();
        let dev = fs::metadata(&top).unwrap().dev();
        fs::create_dir(top.join("team")).unwrap();
        fs::set_permissions(top.join("team"), fs::Permissions::from_mode(0o775)).unwrap();
        let item = trashed(&b, "a.txt", "team/a.txt");
        fs::write(&item, "a").unwrap();
        let bins = [b.clone()];
        // Another group's (or one the user shares): the top's bin is not the user's alone, and
        // the folder on the way is refused, by name.
        PERSONAL_GID.set(Some(Some(gid.wrapping_add(1))));
        assert!(!crate::fs::trusted_disk_bin(&top, &b.dir, uid, dev, false));
        fs::set_permissions(&top, fs::Permissions::from_mode(0o755)).unwrap();
        let r = restore_in(&bins, std::slice::from_ref(&item), false);
        let text = crate::t!("bin.open_folder", "folder" => top.join("team").display());
        assert_eq!(r.failed, [format!("a.txt: {text}")]);
        assert!(item.exists());
        // The user's own group: all through.
        PERSONAL_GID.set(Some(Some(gid)));
        fs::set_permissions(&top, fs::Permissions::from_mode(0o775)).unwrap();
        assert!(crate::fs::trusted_disk_bin(&top, &b.dir, uid, dev, false));
        assert_eq!(list_in(&bins).len(), 1);
        let r = restore_in(&bins, std::slice::from_ref(&item), false);
        assert_eq!((r.done, r.failed), (1, Vec::<String>::new()));
        assert_eq!(fs::read_to_string(top.join("team/a.txt")).unwrap(), "a");
        // Others writing it, without the sticky bit: refused all the same.
        fs::set_permissions(top.join("team"), fs::Permissions::from_mode(0o777)).unwrap();
        fs::write(&item, "a").unwrap();
        let item = trashed(&b, "a.txt", "team/b.txt");
        assert_eq!(restore_in(&bins, std::slice::from_ref(&item), false).failed, [format!("a.txt: {text}")]);
        // The bin's own folders writable by the group: listed when it is the user's own (a bin
        // made under umask 002 by 2.37), refused for any other.
        fs::set_permissions(b.dir.join("files"), fs::Permissions::from_mode(0o770)).unwrap();
        assert!(crate::fs::trusted_disk_bin(&top, &b.dir, uid, dev, false));
        PERSONAL_GID.set(Some(Some(gid.wrapping_add(1))));
        assert!(!crate::fs::trusted_disk_bin(&top, &b.dir, uid, dev, false));
        PERSONAL_GID.set(Some(Some(gid)));
        fs::set_permissions(b.dir.join("files"), fs::Permissions::from_mode(0o700)).unwrap();
        // A plain file where a folder should be.
        fs::write(top.join("plain"), "").unwrap();
        let item = trashed(&b, "a.txt", "plain/a.txt");
        let text = crate::t!("bin.not_a_folder", "folder" => top.join("plain").display());
        assert_eq!(restore_in(&bins, std::slice::from_ref(&item), false).failed, [format!("a.txt: {text}")]);
        PERSONAL_GID.set(None);
    }

    /// A put into a disk's bin takes only what a restore can put back: an item under a folder
    /// others may write stays where it is, refused with why (#1136); under a folder of the
    /// user's alone it goes, and comes back.
    #[cfg(all(unix, not(any(target_os = "macos", target_os = "ios"))))]
    #[test]
    fn bin_takes_only_what_it_can_put_back() {
        use std::os::unix::fs::PermissionsExt;
        let d = crate::fs::Scratch::named("bin-put-way");
        let (top, b) = disk(&d, 0o755);
        let open = top.join("open");
        fs::create_dir(&open).unwrap();
        fs::write(open.join("a.txt"), "a").unwrap();
        fs::set_permissions(&open, fs::Permissions::from_mode(0o777)).unwrap();
        let e = crate::xdg_trash::put_in_bin(&b.dir, &open.join("a.txt")).unwrap_err();
        assert_eq!(e.to_string(), crate::t!("bin.put_open_folder", "folder" => open.display()));
        assert!(open.join("a.txt").exists());
        assert!(list_in(std::slice::from_ref(&b)).is_empty());
        fs::set_permissions(&open, fs::Permissions::from_mode(0o755)).unwrap();
        let name = crate::xdg_trash::put_in_bin(&b.dir, &open.join("a.txt")).unwrap();
        assert!(!open.join("a.txt").exists());
        let item = b.dir.join("files").join(name);
        let r = restore_in(std::slice::from_ref(&b), std::slice::from_ref(&item), false);
        assert_eq!((r.done, r.failed), (1, Vec::<String>::new()));
        assert_eq!(fs::read_to_string(open.join("a.txt")).unwrap(), "a");
    }

    /// A link or rename in a held folder that says "other disks" on one device (overlayfs, a
    /// bind mount, project quotas): the item is copied there by handle, a file, a link and a
    /// folder with all in it, and leaves the bin only when whole (#1104). One that cannot be
    /// copied whole leaves nothing at its place and stays in the bin.
    #[cfg(unix)]
    #[test]
    fn bin_restores_by_copy_when_a_disk_will_not_rename() {
        use std::os::unix::fs::PermissionsExt;
        let d = crate::fs::Scratch::named("bin-exdev");
        let (top, b) = disk(&d, 0o755);
        let bins = [b.clone()];
        let file = trashed(&b, "f.txt", "docs/f.txt");
        fs::write(&file, "file").unwrap();
        // A set-user bit stays behind: the copy is a new file of the user's. A system that
        // refuses the bit (Nix's build sandbox) tests the rest with a plain mode.
        if fs::set_permissions(&file, fs::Permissions::from_mode(0o4750)).is_err() {
            fs::set_permissions(&file, fs::Permissions::from_mode(0o750)).unwrap();
        }
        let link = trashed(&b, "l", "docs/l");
        std::os::unix::fs::symlink("../elsewhere", &link).unwrap();
        let dir = trashed(&b, "dir", "docs/dir");
        fs::create_dir_all(dir.join("sub/ro")).unwrap();
        fs::write(dir.join("sub/ro/x.txt"), "x").unwrap();
        std::os::unix::fs::symlink("x.txt", dir.join("sub/ro/y")).unwrap();
        fs::set_permissions(dir.join("sub/ro"), fs::Permissions::from_mode(0o555)).unwrap();
        EXDEV.set(true);
        let r = restore_in(&bins, &[file.clone(), link.clone(), dir.clone()], false);
        assert_eq!((r.done, &r.failed), (3, &Vec::<String>::new()));
        let docs = top.join("docs");
        assert_eq!(fs::read_to_string(docs.join("f.txt")).unwrap(), "file");
        assert_eq!(fs::metadata(docs.join("f.txt")).unwrap().permissions().mode() & 0o7777, 0o750);
        assert_eq!(fs::read_link(docs.join("l")).unwrap(), Path::new("../elsewhere"));
        assert_eq!(fs::read_to_string(docs.join("dir/sub/ro/x.txt")).unwrap(), "x");
        assert_eq!(fs::read_link(docs.join("dir/sub/ro/y")).unwrap(), Path::new("x.txt"));
        assert_eq!(fs::metadata(docs.join("dir/sub/ro")).unwrap().permissions().mode() & 0o777, 0o555);
        assert!(list_in(&bins).is_empty() && !file.exists() && fs::symlink_metadata(&link).is_err() && !dir.exists());
        // A pipe inside cannot be copied: nothing at the place, the item still listed whole.
        // Made first, and five read-only folders after it, so that in any order of the listing
        // (a tmpfs lists the newest first) some are copied whole before the pipe fails.
        let dir = trashed(&b, "dir", "docs/again");
        fs::create_dir(&dir).unwrap();
        let fifo = std::ffi::CString::new(dir.join("pipe").as_os_str().as_encoded_bytes()).unwrap();
        // SAFETY: a valid C string.
        assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
        let ro: Vec<_> = (0..5).map(|i| dir.join(format!("a{i}/ro"))).collect();
        for p in &ro {
            fs::create_dir_all(p).unwrap();
            fs::write(p.join("x.txt"), "x").unwrap();
            fs::set_permissions(p, fs::Permissions::from_mode(0o555)).unwrap();
        }
        let r = restore_in(&bins, std::slice::from_ref(&dir), false);
        assert_eq!((r.done, r.failed.len()), (0, 1), "{:?}", r.failed);
        assert!(fs::symlink_metadata(docs.join("again")).is_err(), "nothing left at the place");
        assert_eq!(list_in(&bins).len(), 1);
        assert_eq!(fs::read_to_string(ro[4].join("x.txt")).unwrap(), "x");
        // A folder in it that others may change: refused by name, nothing made, the item stays.
        fs::remove_file(dir.join("pipe")).unwrap();
        fs::set_permissions(dir.join("a0"), fs::Permissions::from_mode(0o777)).unwrap();
        let r = restore_in(&bins, std::slice::from_ref(&dir), false);
        EXDEV.set(false);
        let text = crate::t!("bin.copy_refused", "folder" => dir.join("a0").display());
        assert_eq!(r.failed, [format!("again: {text}")]);
        assert!(fs::symlink_metadata(docs.join("again")).is_err() && list_in(&bins).len() == 1);
        for p in ro.iter().chain([&docs.join("dir/sub/ro")]) {
            fs::set_permissions(p, fs::Permissions::from_mode(0o755)).unwrap();
        }
    }

    /// The disks whose bins are looked at, and where a put looks for its disk's top: never the
    /// kernel's own file systems or an automounter's trigger; every disk that can hold a file
    /// (`/dev`'s devtmpfs, tmpfs, a network share) stays.
    #[cfg(all(unix, not(any(target_os = "macos", target_os = "ios", target_os = "android"))))]
    #[test]
    fn bins_are_looked_for_on_disks_not_on_the_kernels_file_systems() {
        let table: Vec<(PathBuf, String, String)> = [("/", "ext4"), ("/proc", "proc"), ("/sys/fs/cgroup", "cgroup2"), ("/net", "autofs"), ("/dev", "devtmpfs"), ("/mnt/nas", "nfs4"), ("/mnt/drive", "fuse.rclone"), ("/media/usb", "vfat"), ("/tmp", "tmpfs"), ("/mnt/test", "")]
            .iter()
            .map(|(p, t)| (PathBuf::from(p), t.to_string(), String::new()))
            .collect();
        let tops = bin_tops(table);
        assert_eq!(tops.iter().map(|t| t.0.clone()).collect::<Vec<_>>(), ["/", "/dev", "/mnt/nas", "/mnt/drive", "/media/usb", "/tmp", "/mnt/test"].map(PathBuf::from));
        // The network share and the FUSE disk are looked at under a time limit (`Far`).
        let (near, far) = split_far(tops);
        assert_eq!(near, ["/", "/dev", "/media/usb", "/tmp", "/mnt/test"].map(PathBuf::from));
        assert_eq!(far, ["/mnt/nas", "/mnt/drive"].map(|p| (PathBuf::from(p), String::new())));
        // A share mounted over a local folder, twice at one top: far, once, as the mount in
        // sight; a stick read by ntfs-3g is this machine's.
        let table = [("/", "ext4", "1"), ("/srv", "ext4", "2"), ("/srv", "nfs4", "3"), ("/srv", "nfs4", "4"), ("/media/stick", "fuseblk", "5"), ("/", "ext4", "6")]
            .iter()
            .map(|(p, t, i)| (PathBuf::from(p), t.to_string(), i.to_string()))
            .collect();
        let (near, far) = split_far(bin_tops(table));
        assert_eq!(near, ["/", "/media/stick"].map(PathBuf::from));
        assert_eq!(far, vec![(PathBuf::from("/srv"), "4".to_string())]);
        // A disk mounted later over a share's parent hides it; one mounted over a folder beside it,
        // and the root after them all, do not.
        let table = [("/mnt/a/nas", "nfs", "1"), ("/srv/nas", "nfs", "2"), ("/mnt/a", "ext4", "3"), ("/srv/nas2", "ext4", "4"), ("/", "ext4", "5"), ("/mnt/a/new", "nfs", "6")]
            .iter()
            .map(|(p, t, i)| (PathBuf::from(p), t.to_string(), i.to_string()))
            .collect();
        assert_eq!(bin_tops(table).iter().map(|t| t.2.as_str()).collect::<Vec<_>>(), ["2", "3", "4", "5", "6"]);
        // A disk mounted under a share is reached through it: far.
        let table = [("/", "ext4", "1"), ("/mnt/nas", "nfs", "2"), ("/mnt/nas/usb", "ext4", "3"), ("/mnt/nasty", "ext4", "4")]
            .iter()
            .map(|(p, t, i)| (PathBuf::from(p), t.to_string(), i.to_string()))
            .collect();
        let (near, far) = split_far(bin_tops(table));
        assert_eq!(near, ["/", "/mnt/nasty"].map(PathBuf::from));
        assert_eq!(far, [("/mnt/nas", "2"), ("/mnt/nas/usb", "3")].map(|(p, i)| (PathBuf::from(p), i.to_string())));
    }

    /// An info file named `..`, `.` or nothing names `files` or the bin itself: never an item.
    #[cfg(unix)]
    #[test]
    fn bin_odd_names_are_no_items() {
        let d = crate::fs::Scratch::named("bin-dots");
        let b = bin(&d, &[("a.txt", "/x/a.txt", "2026-10-01T12:00:00")]);
        for n in ["", ".", ".."] {
            fs::write(
                b.dir.join(format!("info/{n}.trashinfo")),
                "[Trash Info]\nPath=/x/y\n",
            )
            .unwrap();
        }
        let bins = [b.clone()];
        assert_eq!(list_in(&bins).len(), 1);
        empty_in(&bins);
        assert!(
            b.dir.join("files").is_dir() && b.dir.join("info").is_dir(),
            "the bin stays"
        );
    }

    /// Restore never replaces what is at the place by the time it moves.
    #[test]
    fn bin_move_never_replaces() {
        let d = crate::fs::Scratch::named("bin-noreplace");
        fs::write(d.join("from"), "bin").unwrap();
        fs::write(d.join("to"), "new").unwrap();
        assert_eq!(
            move_new(&d.join("from"), &d.join("to"), id(&d.join("from")))
                .unwrap_err()
                .kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(fs::read_to_string(d.join("to")).unwrap(), "new");
        assert_eq!(fs::read_to_string(d.join("from")).unwrap(), "bin");
        fs::create_dir_all(d.join("dir/x")).unwrap();
        assert_eq!(
            move_new(&d.join("dir"), &d.join("to"), id(&d.join("dir")))
                .unwrap_err()
                .kind(),
            io::ErrorKind::AlreadyExists
        );
        move_new(&d.join("from"), &d.join("back"), id(&d.join("from"))).unwrap();
        assert!(!d.join("from").exists() && fs::read_to_string(d.join("back")).unwrap() == "bin");
    }

    /// A folder's restore never takes the place of an empty folder another program makes there
    /// after the look at it (#1526).
    #[test]
    fn bin_folder_restore_leaves_a_folder_made_meanwhile() {
        let d = crate::fs::Scratch::named("bin-folder-meanwhile");
        fs::create_dir_all(d.join("dir/x")).unwrap();
        crate::fs::MEANWHILE.set(Some(|to| fs::create_dir(to).unwrap()));
        let r = move_new(&d.join("dir"), &d.join("to"), id(&d.join("dir")));
        crate::fs::MEANWHILE.set(None);
        assert_eq!(r.unwrap_err().to_string(), crate::fs::exists(&d.join("to")).to_string());
        assert!(d.join("dir/x").exists() && !d.join("to/x").exists());
    }

    /// Another program empties the item and puts another file under its name between restore's
    /// look and its link: that file is not taken out of the bin (#901), and its link at the
    /// place is taken away again (#923).
    #[cfg(unix)]
    #[test]
    fn bin_move_takes_only_the_file_looked_at() {
        let d = crate::fs::Scratch::named("bin-move-looked-at");
        let from = d.join("from");
        fs::write(&from, "item").unwrap();
        let was = id(&from);
        // Held open, so the new file cannot get its inode number.
        let _kept = fs::File::open(&from).unwrap();
        fs::remove_file(&from).unwrap();
        fs::write(&from, "another's").unwrap();
        let to = d.join("to");
        assert_eq!(
            move_new(&from, &to, was).unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
        assert_eq!(fs::read_to_string(&from).unwrap(), "another's", "still in the bin");
        assert!(fs::symlink_metadata(&to).is_err(), "no link left at the place");
    }

    /// The same on a disk without hard links (Termux, FAT): the file put under the item's name
    /// stays in the bin, and the empty file that claimed the place is taken away again (#931);
    /// a file saved at the place meanwhile stays.
    #[cfg(unix)]
    #[test]
    fn bin_move_without_links_takes_only_the_file_looked_at() {
        for saved in [false, true] {
            let d = crate::fs::Scratch::named("bin-move-no-link");
            let from = d.join("from");
            fs::write(&from, "item").unwrap();
            let was = id(&from);
            let _kept = fs::File::open(&from).unwrap();
            let (f, to) = (from.clone(), d.join("to"));
            let (t, away) = (to.clone(), d.join("away"));
            // Another program's swap between restore's re-check and the rename.
            MIDWAY.set(Some(Box::new(move || {
                fs::remove_file(&f).unwrap();
                fs::write(&f, "another's").unwrap();
                if saved {
                    fs::rename(&t, &away).unwrap();
                    fs::write(&t, "").unwrap();
                }
            })));
            NO_LINK.set(true);
            let r = move_new(&from, &to, was);
            NO_LINK.set(false);
            MIDWAY.set(None);
            assert_eq!(r.unwrap_err().kind(), io::ErrorKind::NotFound);
            assert_eq!(fs::read_to_string(&from).unwrap(), "another's", "still in the bin");
            assert_eq!(fs::symlink_metadata(&to).is_ok(), saved, "only a saved file at the place");
        }
    }

    /// The same, but another program puts the linked file in its bin and the user saves a new
    /// file at the place before the link is taken away: the new file stays (#923).
    #[cfg(unix)]
    #[test]
    fn bin_move_leaves_a_file_saved_at_the_place() {
        let d = crate::fs::Scratch::named("bin-move-saved-since");
        let from = d.join("from");
        fs::write(&from, "item").unwrap();
        let was = id(&from);
        let _kept = fs::File::open(&from).unwrap();
        fs::remove_file(&from).unwrap();
        fs::write(&from, "another's").unwrap();
        let to = d.join("to");
        let (t, away) = (to.clone(), d.join("away"));
        MIDWAY.set(Some(Box::new(move || {
            fs::rename(&t, &away).unwrap();
            fs::write(&t, "saved since").unwrap();
        })));
        let r = move_new(&from, &to, was);
        MIDWAY.set(None);
        assert_eq!(r.unwrap_err().kind(), io::ErrorKind::NotFound);
        assert_eq!(fs::read_to_string(&to).unwrap(), "saved since");
        assert_eq!(fs::read_to_string(&from).unwrap(), "another's");
    }

    /// An item whose name is not UTF-8 (another program's put of a Latin-1 file) is listed,
    /// deleted for good and emptied by its name as it is (#900).
    // macOS refuses a file name that is not UTF-8; its bin is not this one anyway.
    #[cfg(all(unix, not(target_os = "macos")))]
    #[test]
    fn bin_lists_and_empties_an_item_named_in_latin_1() {
        use std::os::unix::ffi::OsStrExt;
        let d = crate::fs::Scratch::named("bin-latin-1");
        let b = bin(&d, &[]);
        let bins = [b.clone()];
        let put = |name: &[u8]| {
            let name = std::ffi::OsStr::from_bytes(name);
            fs::write(b.dir.join("files").join(name), "abc").unwrap();
            let mut info = name.to_os_string();
            info.push(".trashinfo");
            fs::write(
                b.dir.join("info").join(info),
                "[Trash Info]\nPath=/x/caf%E9\nDeletionDate=2026-10-01T12:00:00\n",
            )
            .unwrap();
            b.dir.join("files").join(name)
        };
        let a = put(b"caf\xe9");
        put(b"caf\xe9 (2)");
        let l = list_in(&bins);
        assert_eq!(l.len(), 2);
        assert!(l.iter().any(|i| i.path == a));
        assert_eq!(delete_in(&bins, std::slice::from_ref(&a)).done, 1);
        assert_eq!(list_in(&bins).len(), 1);
        assert_eq!(empty_in(&bins).done, 1);
        for f in ["files", "info"] {
            assert_eq!(fs::read_dir(b.dir.join(f)).unwrap().count(), 0, "{f}");
        }
    }

    /// Restore under a free name keeps a name's bytes, and numbers it before its extension.
    // macOS refuses a file name that is not UTF-8; its bin is not this one anyway.
    #[cfg(all(unix, not(target_os = "macos")))]
    #[test]
    fn bin_free_name_keeps_the_bytes() {
        use std::os::unix::ffi::OsStrExt;
        let d = crate::fs::Scratch::named("bin-free-name");
        let name = std::ffi::OsStr::from_bytes(b"caf\xe9.txt");
        fs::write(d.join(name), "").unwrap();
        assert_eq!(
            free_in(&d, name),
            d.join(std::ffi::OsStr::from_bytes(b"caf\xe9 (2).txt"))
        );
        fs::write(d.join(".bashrc"), "").unwrap();
        assert_eq!(free_in(&d, ".bashrc".as_ref()), d.join(".bashrc (2)"));
        assert_eq!(free_in(&d, "new".as_ref()), d.join("new"));
    }

    /// The home bin holds what was moved in from another disk: it goes back across.
    #[cfg(unix)]
    #[test]
    fn bin_restores_across_disks() {
        let d = crate::fs::Scratch::named("bin-across");
        // Another file system when there is one here (Linux's /dev/shm), else as across.
        let shm = Path::new("/dev/shm");
        use std::os::unix::fs::MetadataExt;
        let real = shm.is_dir()
            && fs::metadata(shm).ok().map(|m| m.dev()) != fs::metadata(&*d).ok().map(|m| m.dev());
        let home = if real {
            shm.join(format!("coxswain-test-bin-{}", std::process::id()))
        } else {
            d.join("home")
        };
        fs::create_dir_all(&home).unwrap();
        let b = bin(
            &d,
            &[
                (
                    "a.txt",
                    &format!("{}/a.txt", home.display()),
                    "2026-10-01T12:00:00",
                ),
                (
                    "dir/",
                    &format!("{}/dir", home.display()),
                    "2026-10-01T12:00:00",
                ),
            ],
        );
        crate::fs::ACROSS.set(!real);
        let r = restore_in(
            &[b.clone()],
            &[b.dir.join("files/a.txt"), b.dir.join("files/dir")],
            false,
        );
        crate::fs::ACROSS.set(false);
        let got = (
            fs::read_to_string(home.join("a.txt")).ok(),
            fs::read_to_string(home.join("dir/sub/x")).ok(),
        );
        if real {
            let _ = fs::remove_dir_all(&home);
        }
        assert_eq!((r.done, r.failed), (2, Vec::<String>::new()));
        assert_eq!(got, (Some("abc".into()), Some("12345".into())));
        assert!(list_in(&[b]).is_empty());
    }

    /// Nothing is put into the bin's panel: a real `@bin` would hide the bin.
    #[test]
    fn bin_takes_no_copy_move_or_pack() {
        let d = crate::fs::Scratch::named("bin-into");
        fs::write(d.join("a.txt"), "a").unwrap();
        let bin = path().unwrap();
        assert!(inside(&bin) && inside(&bin.join("x.zip")) && !inside(&d));
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        for op in [
            crate::undo::Op::Copy,
            crate::undo::Op::Move,
            crate::undo::Op::Pack { hide_names: false },
        ] {
            let to = if matches!(op, crate::undo::Op::Pack { .. }) {
                bin.join("a.zip")
            } else {
                bin.clone()
            };
            let r = crate::undo::run(op, &[d.join("a.txt")], &to, None, &stop, |_| {});
            assert_eq!(r.failed.len(), 1);
        }
        assert!(fs::symlink_metadata(&bin).is_err(), "no @bin made");
        assert!(d.join("a.txt").exists());
        assert!(
            crate::fs::copy(&d.join("a.txt"), &bin).is_err()
                && crate::fs::mkdir(&bin.join("n")).is_err()
        );
        assert!(fs::symlink_metadata(&bin).is_err());
        assert_eq!(crate::drag::read_only(&bin), Some("bin.read_only"));
    }

    #[cfg(unix)]
    #[test]
    fn bin_finds_a_disks_own_bins() {
        use std::os::unix::fs::PermissionsExt;
        let d = crate::fs::Scratch::named("bin-disks");
        // SAFETY: getuid cannot fail.
        let uid = unsafe { libc::getuid() };
        let (a, b, c) = (d.join("a"), d.join("b"), d.join("c"));
        let mode = |p: &Path, m: u32| fs::set_permissions(p, fs::Permissions::from_mode(m)).unwrap();
        fs::create_dir_all(a.join(format!(".Trash-{uid}/info"))).unwrap();
        fs::create_dir_all(b.join(format!(".Trash/{uid}/info"))).unwrap();
        // Not sticky: anyone could have put it there; left out.
        fs::create_dir_all(c.join(format!(".Trash/{uid}/info"))).unwrap();
        // As the spec asks, whatever the umask: tops no one else writes, bins the user's alone.
        for t in [&a, &b, &c] {
            mode(t, 0o755);
        }
        for p in [a.join(format!(".Trash-{uid}")), b.join(format!(".Trash/{uid}")), c.join(format!(".Trash/{uid}"))] {
            mode(&p, 0o700);
            mode(&p.join("info"), 0o700);
        }
        mode(&b.join(".Trash"), 0o1777);
        mode(&c.join(".Trash"), 0o777);
        let found = disk_bins([a.clone(), b.clone(), c].into_iter());
        assert_eq!(
            found,
            [
                a.join(format!(".Trash-{uid}")),
                b.join(format!(".Trash/{uid}"))
            ]
        );
    }

    /// The home reached through a link to it is the same home: its `@bin` is the bin, and
    /// nothing is put there.
    #[cfg(unix)]
    #[test]
    fn bin_is_found_through_a_link_to_the_home() {
        let d = crate::fs::Scratch::named("bin-link-home");
        let home = crate::dirs::home_dir().unwrap();
        let link = d.join("home");
        std::os::unix::fs::symlink(&home, &link).unwrap();
        let bin = link.join(MARKER);
        assert!(is_bin(&bin) && inside(&bin.join("a.txt")));
        assert!(!is_bin(&d.join(MARKER)) && !inside(&d.join("a.txt")));
        assert!(crate::fs::mkdir(&bin.join("n")).is_err());
        assert!(fs::symlink_metadata(&bin).is_err(), "no @bin made");
    }

    #[test]
    fn bin_path_is_home_and_lists_as_a_folder() {
        let p = path().unwrap();
        assert!(is_bin(&p) && !is_bin(p.parent().unwrap()));
        // The test home's bin: `..` first, then what is in it.
        let e = entries(true).unwrap();
        assert!(e[0].is_parent());
    }

    #[test]
    fn bin_finder_commands() {
        assert_eq!(
            finder(true),
            (
                "osascript",
                vec!["-e", "tell application \"Finder\" to empty trash"]
            )
        );
        let (p, a) = finder(false);
        assert_eq!(p, "osascript");
        assert!(a[1].contains("open trash") && a[1].contains("activate"));
    }

    /// A far disk's look the test lets go of: says when it starts, then waits for the word.
    fn held_look(answer: Answer) -> (std::sync::Arc<dyn Fn(&Path) -> Answer + Send + Sync>, std::sync::mpsc::Receiver<()>, std::sync::mpsc::Sender<()>) {
        let (started, heard) = std::sync::mpsc::channel();
        let (go, wait) = std::sync::mpsc::channel::<()>();
        let (started, wait) = (Mutex::new(started), Mutex::new(wait));
        let look = move |_: &Path| {
            let _ = started.lock().unwrap().send(());
            let _ = wait.lock().unwrap().recv();
            answer.clone()
        };
        (std::sync::Arc::new(look), heard, go)
    }

    /// A caller's own deadline that never ends its wait.
    fn far_off() -> std::time::Instant {
        std::time::Instant::now() + crate::test_limit(std::time::Duration::from_secs(60))
    }

    /// A listing that meets an undo's look, which has a slow disk's time, waits its own time only
    /// (none here), and leaves the disk out without calling it silent; the undo's wait goes on.
    #[test]
    fn a_listing_that_joins_an_undos_look_waits_its_own_time_only() {
        let top = (PathBuf::from("/mnt/nas"), String::new());
        let bin = Bin::at(top.0.join(".Trash-1000"));
        let (look, _heard, go) = held_look((vec![bin.clone()], None));
        let far = Far::new(std::time::Duration::ZERO, crate::test_limit(std::time::Duration::from_secs(60)), look);
        let undo = far.start_with(&top, true);
        assert!(far.answers(std::slice::from_ref(&top))[0].is_err());
        assert_eq!((far.started(&top), far.silent(&top)), (1, false));
        go.send(()).unwrap();
        assert_eq!(Far::wait(&undo, false, far_off()), Ok((vec![bin], None)));
    }

    /// A home bin that is not followed is told by why (`leads_away`), never as one another user may
    /// have made: its `files` a link, deleted files in it or not, or the whole bin or `info` a link
    /// to nothing.
    #[cfg(unix)]
    #[test]
    fn a_home_bin_that_is_a_link_not_followed_is_named_as_that() {
        for part in ["files", "info", ""] {
            let d = crate::fs::Scratch::named("bin-away");
            let (home, other) = (d.join("Trash"), d.join("other"));
            if part.is_empty() {
                std::os::unix::fs::symlink(&other, &home).unwrap();
            } else {
                fs::create_dir_all(home.join(if part == "files" { "info" } else { "files" })).unwrap();
                std::os::unix::fs::symlink(&other, home.join(part)).unwrap();
            }
            if part == "files" {
                fs::create_dir(&other).unwrap();
                fs::write(other.join("a.txt"), "a").unwrap();
                fs::write(home.join("info/a.txt.trashinfo"), "[Trash Info]\nPath=/a.txt\nDeletionDate=2026-01-01T00:00:00\n").unwrap();
            }
            let (l, refused) = looked_with(vec![home.clone()], &[], far_looks());
            assert_eq!((l.bins, refused), (vec![], None), "{part}");
            assert_eq!(l.away, leads_away(&home), "{part}");
            assert!(l.away.is_some(), "{part}");
        }
    }

    /// Two listings at once wait for one look at a far disk and get its one answer: the second
    /// never leaves out a disk the first finds answering (#1949). Counted: one look started.
    #[test]
    fn far_disks_one_look_is_waited_for_by_every_listing_during_it() {
        let top = (PathBuf::from("/mnt/nas"), "7".to_string());
        let bin = Bin::at(top.0.join(".Trash-1000"));
        let (look, heard, go) = held_look((vec![bin.clone()], None));
        let far = std::sync::Arc::new(Far::new(crate::test_limit(std::time::Duration::from_secs(10)), std::time::Duration::ZERO, look));
        let first = {
            let (far, top) = (far.clone(), top.clone());
            std::thread::spawn(move || far.answers(&[top]))
        };
        heard.recv_timeout(crate::test_limit(std::time::Duration::from_secs(10))).unwrap();
        // The second comes while the look is under way: it joins it.
        let second = far.start(&top);
        assert_eq!(far.started(&top), 1);
        go.send(()).unwrap();
        let want = Ok((vec![bin], None));
        assert_eq!(Far::wait(&second, true, far_off()), want);
        assert_eq!(first.join().unwrap(), vec![want]);
        assert_eq!(far.started(&top), 1);
        assert!(!far.silent(&top));
    }

    /// A far disk that has not answered by its look's deadline is left out and silent for
    /// every listing after, which starts no other look on it while that one hangs; once it
    /// answers, the next listing looks anew and lists it.
    #[test]
    fn a_silent_far_disk_is_left_out_and_looked_at_once_while_it_hangs() {
        let top = (PathBuf::from("/mnt/gone"), "8".to_string());
        let bin = Bin::at(top.0.join(".Trash-1000"));
        let (look, heard, go) = held_look((vec![bin.clone()], None));
        // A deadline already passed when it is looked at: no clock in the proof.
        let far = Far::new(std::time::Duration::ZERO, std::time::Duration::ZERO, look);
        let Some(Err(since)) = far.answers(std::slice::from_ref(&top)).pop() else { panic!("answered") };
        heard.recv_timeout(crate::test_limit(std::time::Duration::from_secs(10))).unwrap();
        assert!(far.silent(&top));
        assert_eq!(far.answers(std::slice::from_ref(&top)), vec![Err(since)]);
        assert_eq!(far.started(&top), 1);
        // Another share mounted at its place since is looked at on its own.
        let other = (top.0.clone(), "9".to_string());
        assert!(!far.silent(&other));
        let _ = far.answers(std::slice::from_ref(&other));
        assert_eq!(far.started(&other), 1);
        go.send(()).unwrap();
        // It answers: the hung look ends.
        go.send(()).unwrap();
        let limit = std::time::Instant::now() + crate::test_limit(std::time::Duration::from_secs(10));
        while far.silent(&top) {
            assert!(std::time::Instant::now() < limit, "the look never ended");
            std::thread::yield_now();
        }
        assert!(!far.silent(&top));
        // The next listing starts a look of its own.
        go.send(()).unwrap();
        let _ = far.answers(std::slice::from_ref(&top));
        assert_eq!(far.started(&top), 2);
    }

    /// A listing has the bins of this machine's disks and of each far disk that answered, and
    /// names the far disk that did not; those of the far disks are judged as the others are.
    #[cfg(unix)]
    #[test]
    fn a_listing_has_the_answering_far_disks_and_names_the_silent_one() {
        let d = crate::fs::Scratch::named("bin-far");
        let (near_top, near) = disk(&d.join("near"), 0o755);
        let (far_top, far_bin) = disk(&d.join("far"), 0o755);
        let gone = d.join("gone/top");
        fs::create_dir_all(&gone).unwrap();
        let (look, _heard, _go) = held_look((vec![], None));
        let (far_top, gone) = ((far_top, String::new()), (gone, String::new()));
        let real_look: std::sync::Arc<dyn Fn(&Path) -> Answer + Send + Sync> = {
            let gone = gone.clone();
            std::sync::Arc::new(move |t: &Path| {
                if t == gone.0 {
                    look(t)
                } else {
                    judged(disk_candidates(std::iter::once(t.to_path_buf())))
                }
            })
        };
        let far = Far::new(std::time::Duration::ZERO, std::time::Duration::ZERO, real_look);
        // The answering far disk is looked at by a look that ends at once: given the time a
        // look needs (no deadline passed yet), it is listed.
        let far_ok = Far::new(crate::test_limit(std::time::Duration::from_secs(10)), std::time::Duration::ZERO, std::sync::Arc::new(|t: &Path| judged(disk_candidates(std::iter::once(t.to_path_buf())))));
        let (l, refused) = looked_with(disk_candidates(std::iter::once(near_top.clone())), std::slice::from_ref(&far_top), &far_ok);
        assert_eq!((l.bins, l.silent, refused), (vec![far_bin.clone(), near.clone()], vec![], None));
        let (l, _) = looked_with(disk_candidates(std::iter::once(near_top)), std::slice::from_ref(&gone), &far);
        assert_eq!((l.bins, l.silent.into_iter().map(|s| s.top).collect::<Vec<_>>()), (vec![near], vec![gone.0]));
    }

    /// Delete for good and Empty act on the bins the question counted only: a bin it did not
    /// count keeps its items, and one it counted on a disk now silent is said, not waited for.
    #[cfg(unix)]
    #[test]
    fn empty_takes_only_the_bins_the_question_counted() {
        let d = crate::fs::Scratch::named("bin-asked");
        let (_, counted) = disk(&d.join("a"), 0o755);
        let (gone_top, later) = disk(&d.join("b"), 0o755);
        let a = trashed(&counted, "a.txt", "a.txt");
        let b = trashed(&later, "b.txt", "b.txt");
        fs::write(&a, "a").unwrap();
        fs::write(&b, "b").unwrap();
        let asked = Asked(vec![counted.dir.clone()]);
        // The disk the question left out answers now: it is not emptied.
        let (bins, lines) = asked_in(&asked, Looked { bins: vec![counted.clone(), later.clone()], ..Looked::default() });
        assert_eq!((bins.clone(), lines), (vec![counted.clone()], vec![]));
        assert_eq!(empty_in(&bins).done, 1);
        assert!(!a.exists() && b.exists());
        // Delete for good of an item in a bin the question did not count: not in the bin.
        let done = delete_in(&bins, std::slice::from_ref(&b));
        assert_eq!((done.done, done.failed.len()), (0, 1));
        assert!(b.exists());
        // A counted disk that does not answer now: left, and said.
        let asked = Asked(vec![counted.dir.clone(), later.dir.clone()]);
        let (bins, lines) = asked_in(&asked, Looked { bins: vec![counted.clone()], silent: vec![Silent { top: gone_top.clone(), since: 1 }], ..Looked::default() });
        assert_eq!(bins, vec![counted.clone()]);
        assert_eq!(lines, vec![crate::t!("notice.bin_silent", "path" => gone_top.display())]);
        // One that answered with no bin (unmounted, refused now): left, and said too.
        let (bins, lines) = asked_in(&asked, Looked { bins: vec![counted.clone()], ..Looked::default() });
        assert_eq!(bins, vec![counted]);
        assert_eq!(lines, vec![crate::t!("bin.asked_gone", "path" => later.dir.display())]);
    }

    /// A look whose thread panics ends all the same: its callers are not kept waiting, and the
    /// next listing looks anew.
    #[test]
    fn a_far_look_that_panics_ends_and_is_tried_again() {
        let top = (PathBuf::from("/mnt/odd"), String::new());
        let tries = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let look: std::sync::Arc<dyn Fn(&Path) -> Answer + Send + Sync> = {
            let tries = tries.clone();
            std::sync::Arc::new(move |_: &Path| {
                if tries.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0 {
                    panic!("a look that fails");
                }
                (vec![], None)
            })
        };
        let far = Far::new(crate::test_limit(std::time::Duration::from_secs(10)), std::time::Duration::ZERO, look);
        assert!(far.answers(std::slice::from_ref(&top))[0].is_err());
        assert!(!far.silent(&top));
        assert_eq!(far.answers(std::slice::from_ref(&top)), vec![Ok((vec![], None))]);
        assert_eq!(far.started(&top), 2);
    }

    /// A slow share, whose look answers after its deadline: the next listing shows that answer
    /// at once while its next look runs, on a longer deadline, so it is listed, not silent.
    #[test]
    fn a_slow_far_disk_is_listed_with_its_last_answer() {
        let top = (PathBuf::from("/mnt/slow"), String::new());
        let bin = Bin::at(top.0.join(".Trash-1000"));
        let (look, heard, go) = held_look((vec![bin.clone()], None));
        let far = Far::new(std::time::Duration::ZERO, crate::test_limit(std::time::Duration::from_secs(10)), look);
        assert!(far.answers(std::slice::from_ref(&top))[0].is_err());
        heard.recv_timeout(crate::test_limit(std::time::Duration::from_secs(10))).unwrap();
        // It answers, late.
        go.send(()).unwrap();
        let limit = std::time::Instant::now() + crate::test_limit(std::time::Duration::from_secs(10));
        while far.silent(&top) {
            assert!(std::time::Instant::now() < limit, "the look never ended");
            std::thread::yield_now();
        }
        // The next look is under way (held), on its longer deadline: the last answer, at once.
        assert_eq!(far.answers(std::slice::from_ref(&top)), vec![Ok((vec![bin], None))]);
        assert_eq!(far.started(&top), 2);
        assert!(!far.silent(&top));
        drop(go);
    }
}
