//! A walk pinned to what it saw: the one way find and replace (`replace`) and permissions and
//! dates (`attrs`) reach the files they change, plan and run alike.
//!
//! The plan walks the tree through folder handles: each root's folder is opened once (its real
//! path, without following a link at its end), every folder below with `openat(…, O_DIRECTORY |
//! O_NOFOLLOW)` in the folder above, listed through its handle, and every entry looked at with
//! `fstatat(AT_SYMLINK_NOFOLLOW)`: after the root nothing is looked up by path. It keeps a `Set`:
//! every entry it will touch and every folder on the way to one, each as `(device, inode, ctime
//! with nanoseconds)` and the path it was met at.
//!
//! The run walks the same way, but goes only into folders in that set and hands on only entries
//! in it: an entry or folder whose identity, ctime, kind or path is not exactly what the plan saw
//! (swapped, renamed in, renamed away, written meanwhile) is left as it is; in a set made
//! `any_ctime` the ctime does not count, as its caller checks each file's content or bits. The path counts on its
//! own: where a file system's clock ticks coarsely (OpenBSD's every 10 ms) an entry renamed in the
//! same tick keeps its ctime, but not its name. Nothing compares a ctime with the local clock. Files are opened in their held folder,
//! never through a link, never blocking on a pipe, and checked to be that very file and a file
//! or folder before a byte is read. A file is written anew only through its folder's handle: a
//! file beside it (0600, its group, then its mode) renamed over it in that folder (`renameat`).
//!
//! On Windows the same, through NT handles: each folder opened relative to the one above
//! (`NtCreateFile` with its handle as the root, `FILE_OPEN_REPARSE_POINT`, so a junction or link
//! is opened as itself and never gone into), listed through its handle
//! (`FileIdBothDirectoryInfo`), every entry known by volume serial, file index, change time, last
//! write and size. A file is written anew beside itself in its held folder and renamed over it
//! there (`FileRenameInformation` relative to the folder's handle), only with the old file's
//! owner and permissions, and never when it has other streams or extended attributes.

use crate::t;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// How deep a walk goes at most: one folder handle per level is held open, and never more than
/// a quarter of what this process may open (`deepest`).
pub const DEEPEST: usize = 256;

/// How deep a walk goes here: `DEEPEST`, or less where few files may be open (macOS allows 256).
pub fn deepest() -> usize {
    #[cfg(unix)]
    {
        // SAFETY: zeroes are a valid rlimit, which getrlimit fills in.
        let mut r: libc::rlimit = unsafe { std::mem::zeroed() };
        // SAFETY: as above.
        if unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut r) } == 0 {
            return DEEPEST.min((r.rlim_cur / 4).max(16) as usize);
        }
    }
    DEEPEST
}
/// The lines of what was left out kept at most; the rest are counted.
pub const SAID: usize = 1_000;

/// Which entry, as it was: device and inode (on Windows volume serial and 128-bit file ID), and when
/// its entry last changed (ctime; on Windows the change time), to the nanosecond.
///
/// `born`, when the system tells it, sets apart a file that got the number of one deleted before
/// it (a disk gives freed numbers out again), for the steps that change files (`same_not_reused`). It is no part of
/// `==` or of the hash, so two equal `Id`s may have other birth times: an `Id` is a key in maps
/// and in saved histories, and one made where the system does not tell it, or by an older
/// version, is still the same `Id`.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
pub struct Id {
    pub dev: u64,
    pub ino: u128,
    pub ctime: (i64, u32),
    /// When the file was made (birth time), to the nanosecond: Linux (`statx`, where the file
    /// system keeps it), the BSDs and macOS. Never on Windows, whose creation time programs copy
    /// from file to file and the file system hands on to a name made again (tunnelling).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub born: Option<(i64, u32)>,
}

impl PartialEq for Id {
    fn eq(&self, other: &Id) -> bool {
        (self.dev, self.ino, self.ctime) == (other.dev, other.ino, other.ctime)
    }
}

impl Eq for Id {}

impl std::hash::Hash for Id {
    fn hash<H: std::hash::Hasher>(&self, h: &mut H) {
        (self.dev, self.ino, self.ctime).hash(h);
    }
}

impl Id {
    /// The same file, whatever happened to it since: the same device and number. Not its birth
    /// time, which moves on the same file: FreeBSD, NetBSD and macOS pull it back to a time of
    /// last write set before it, and Linux's overlayfs gives a file copied up a new one.
    pub fn same_file(&self, other: &Id) -> bool {
        (self.dev, self.ino) == (other.dev, other.ino)
    }

    /// The same file as `was` (`same_file`), and not one that got its number after it was
    /// deleted: where both know when the file was made, not made later. A birth time pulled back
    /// still passes. For every step that deletes, moves, overwrites or changes what it checked;
    /// walks and listings ask `same_file`.
    pub fn same_not_reused(&self, was: &Id) -> bool {
        self.same_file(was) && !self.made_after(was)
    }

    /// As `same_not_reused`, also when the machine was started again since: a disk may have another
    /// number then (Btrfs, one plugged in). The file's own number and the moment it was made, to
    /// the nanosecond, say it is the same.
    pub(crate) fn same_after_restart(&self, was: &Id) -> bool {
        self.same_not_reused(was) || (self.ino == was.ino && self.born.is_some() && self.born == was.born)
    }

    /// Whether this file was made after `was`, by birth time, where both know it.
    fn made_after(&self, was: &Id) -> bool {
        self.born.zip(was.born).is_some_and(|(now, then)| now > then)
    }

    /// A file written anew that the system would not tell about afterwards: no number and no
    /// time, so undo knows it by its content alone (`replace::write_back`).
    pub(crate) fn untold(dev: u64) -> Id {
        Id { dev, ino: 0, ctime: (-1, 0), born: None }
    }

    pub(crate) fn is_untold(&self) -> bool {
        (self.ino, self.ctime) == (0, (-1, 0))
    }
}

/// What an entry is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kind {
    File,
    Dir,
    Link,
    /// A pipe, a device, a socket: never opened.
    Other,
}

/// An entry as its folder lists it, never through a link.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stat {
    pub id: Id,
    pub kind: Kind,
    /// Unix permission bits (0o7777); on Windows its attributes (read-only 1, hidden 2).
    pub mode: u32,
    pub nlink: u64,
    pub uid: u32,
    pub gid: u32,
    pub size: u64,
    /// Seconds since 1970, and nanoseconds.
    pub modified: (i64, u32),
    pub accessed: (i64, u32),
    /// The BSDs' and macOS's file flags (`chflags`: nodump, hidden, append-only …); 0 elsewhere.
    pub flags: u32,
}

/// Where a change was made, for undo: the folder (device and inode) and the file as written.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pin {
    pub dir: (u64, u128),
    pub file: Id,
    /// For a file written anew, its content (BLAKE3): undo then asks for the same file (device
    /// and inode; any file, when `file` is `Id::untold`) with that very content, not for its ctime, which some file systems move by
    /// themselves a little after a rename (FreeBSD's UFS with soft updates).
    #[serde(default)]
    pub sum: Option<String>,
}

/// The entries a plan will touch, and the folders on the way to them.
#[derive(Clone, Debug, Default)]
pub struct Set {
    touch: HashMap<Id, (PathBuf, Kind)>,
    route: HashMap<Id, (PathBuf, Kind)>,
    /// `any_ctime`: each entry's device and inode, to the Id the plan saw.
    inodes: Option<HashMap<(u64, u128), Id>>,
}

impl Set {
    /// A set whose entries are met whatever their ctime (still by device, inode, path and kind),
    /// for a caller that checks each file against the plan before it changes it: its content
    /// (`replace`), its bits and time of last change (`attrs`). FreeBSD's UFS with soft updates moves the ctime of a file renamed into its
    /// name (an editor's save, a replace's own write), and at times of its folder, by itself half
    /// a second to a few seconds later, even after fsync of both: a plan made in that time would
    /// otherwise miss the file in its run.
    pub fn any_ctime() -> Set {
        Set { inodes: Some(HashMap::new()), ..Set::default() }
    }

    /// `node` is to be touched: it, and every folder the walk went through to reach it.
    pub fn add(&mut self, node: &Node) {
        self.touch.insert(node.stat.id, (node.path.clone(), node.stat.kind));
        self.inode(node.stat.id);
        let mut up = node.chain.as_deref();
        while let Some(l) = up {
            self.inode(l.id);
            if self.route.insert(l.id, (l.path.clone(), Kind::Dir)).is_some() {
                break;
            }
            up = l.up.as_deref();
        }
    }

    fn inode(&mut self, id: Id) {
        if let Some(m) = self.inodes.as_mut() {
            m.insert((id.dev, id.ino), id);
        }
    }

    /// The Id the plan saw for `id`: in an `any_ctime` set, the one of the same device and inode.
    fn planned(&self, id: &Id) -> Id {
        self.inodes.as_ref().and_then(|m| m.get(&(id.dev, id.ino))).copied().unwrap_or(*id)
    }

    /// `id` is already to be touched (a file reached twice).
    pub fn has(&self, id: &Id) -> bool {
        self.touch.contains_key(&self.planned(id))
    }

    /// Whether `id` met at `path` as a `kind` is in `map` as the plan saw it. The kind counts on
    /// its own: a file swapped for a link within one clock tick may get the freed inode back,
    /// and with it the same ctime (OpenBSD's FFS).
    fn met(map: &HashMap<Id, (PathBuf, Kind)>, id: &Id, path: &Path, kind: Kind) -> bool {
        map.get(id).is_some_and(|(p, k)| p == path && *k == kind)
    }

    /// How many entries are to be touched.
    pub fn len(&self) -> usize {
        self.touch.len()
    }

    pub fn is_empty(&self) -> bool {
        self.touch.is_empty()
    }
}

/// The folders a node was reached through, nearest first.
struct Chain {
    id: Id,
    path: PathBuf,
    up: Option<Arc<Chain>>,
}

/// How to walk.
#[derive(Clone, Copy, Default)]
pub struct Walk<'a> {
    /// Into folders, all the way down (else only the roots).
    pub recursive: bool,
    /// Folders by these names are neither handed on nor gone into (`.git`).
    pub skip: &'a [&'a str],
    /// The run: only what this plan saw, exactly.
    pub only: Option<&'a Set>,
}

/// What a walk could not look at (`path: why`, at most `SAID`), and how many more.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Said {
    pub lines: Vec<(PathBuf, String)>,
    pub more: usize,
}

impl Said {
    pub fn say(&mut self, path: &Path, why: String) {
        if self.lines.len() < SAID {
            self.lines.push((path.to_path_buf(), why));
        } else {
            self.more += 1;
        }
    }
}

/// The error for an entry that is not what the plan saw.
pub fn changed() -> std::io::Error {
    std::io::Error::other(t!("pinned.changed"))
}

/// Whether the ctime of a file at `path` may move by itself: on FreeBSD's UFS with soft updates it
/// does, up to seconds after a rename into its name. Not on ZFS there, nor on another system.
pub(crate) fn settles_ctime(path: &Path) -> bool {
    cfg!(target_os = "freebsd") && crate::zfs::dataset_of(path).is_none()
}

/// Whether `now` is the file `old` was, neither written nor given other permissions since: size,
/// time of last write, bits, group and flags. Its ctime is not asked for.
fn untouched(old: &Stat, now: &Stat) -> bool {
    now.id.same_not_reused(&old.id) && (now.size, now.modified, now.mode, now.gid, now.flags) == (old.size, old.modified, old.mode, old.gid, old.flags)
}

// For tests: what another program does in the middle of a write, at the step named (`kept`: file
// 0 is about to be copied for Undo; `rename`: the new file is whole, not yet in place; `renamed`:
// it is; `put`: a new file is whole, not yet under its name). Once.
#[cfg(test)]
thread_local! {
    pub(crate) static MEANWHILE: std::cell::RefCell<Option<(&'static str, Box<dyn FnOnce()>)>> = const { std::cell::RefCell::new(None) };
}

// For tests: the system will not describe the next file written (`Id::untold`). Once.
#[cfg(test)]
thread_local! {
    pub(crate) static UNTOLD: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

// For tests on Windows: the rename with POSIX semantics fails, as on a disk that lacks it.
#[cfg(all(test, windows))]
thread_local! {
    static NO_POSIX: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(test)]
pub(crate) fn meanwhile(step: &str) {
    if let Some((_, act)) = MEANWHILE.with_borrow_mut(|m| m.take_if(|(s, _)| *s == step)) {
        act();
    }
}

fn other(why: String) -> std::io::Error {
    std::io::Error::other(why)
}

/// An entry the walk reached.
pub struct Node {
    pub path: PathBuf,
    pub stat: Stat,
    pub depth: usize,
    /// Where it is: its folder, held open, and its name there.
    pub place: Place,
    chain: Option<Arc<Chain>>,
}

impl Node {
    /// Where to change it and what to compare with afterwards, for undo.
    pub fn pin(&self) -> Pin {
        Pin { dir: self.place.dir_id(), file: self.stat.id, sum: None }
    }

    /// The entry, opened in its folder (never through a link, never waiting on a pipe) and
    /// checked to be this very file or folder, unchanged since it was listed.
    pub fn open(&self) -> std::io::Result<(std::fs::File, Stat)> {
        self.place.open(self.stat.id)
    }
}

/// A number of its own for each plan, so a run takes only the plan it was asked for.
pub fn token() -> u64 {
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    N.fetch_add(1, Ordering::Relaxed)
}

/// `seconds, nanoseconds` since 1970 of a time, before 1970 negative.
pub fn secs(t: std::time::SystemTime) -> (i64, u32) {
    match t.duration_since(std::time::SystemTime::UNIX_EPOCH) {
        Ok(d) => (d.as_secs() as i64, d.subsec_nanos()),
        Err(e) => (-(e.duration().as_secs() as i64), 0),
    }
}

/// Every entry under `roots`, in name order within each folder, each handed to `each` (which
/// returns false to stop); what could not be looked at goes to `said`. With `w.only` only the
/// entries in that set are handed on, and only folders in it are gone into: what is not as the
/// plan saw it is passed over without a word. Returns how many entries were handed on, so the
/// caller can tell how many it missed.
pub fn walk(roots: &[PathBuf], w: &Walk, stop: &AtomicBool, said: &mut Said, mut each: impl FnMut(&Node) -> bool) -> usize {
    let (mut handed, deepest) = (0, deepest());
    // A root's folder is opened only when its turn comes: one handle at a time, however many.
    let mut todo: Vec<Todo> = roots.iter().rev().map(|r| Todo { path: r.clone(), place: None, depth: 0, chain: None }).collect();
    while let Some(t) = todo.pop() {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        let place = match t.place.map_or_else(|| imp::root(&t.path), Ok) {
            Ok(p) => p,
            Err(e) => {
                if w.only.is_none() {
                    said.say(&t.path, e.to_string());
                }
                continue;
            }
        };
        let stat = match place.stat() {
            Ok(s) => s,
            // Gone since it was listed: nothing to say for the run, which counts what it missed.
            Err(e) => {
                if w.only.is_none() {
                    said.say(&t.path, e.to_string());
                }
                continue;
            }
        };
        let skipped = stat.kind == Kind::Dir && t.path.file_name().is_some_and(|n| w.skip.iter().any(|s| n == *s));
        if skipped {
            continue;
        }
        let (touch, route) = match w.only {
            None => (true, true),
            Some(set) => {
                let id = set.planned(&stat.id);
                (Set::met(&set.touch, &id, &t.path, stat.kind), Set::met(&set.route, &id, &t.path, stat.kind))
            }
        };
        let node = Node { path: t.path, stat, depth: t.depth, place, chain: t.chain };
        if touch {
            handed += 1;
            if !each(&node) {
                break;
            }
        }
        if !(w.recursive && route && stat.kind == Kind::Dir) {
            continue;
        }
        // Not onto another disk or mount (as `find -xdev`): a dead network mount would hang it.
        if node.chain.as_ref().is_some_and(|up| up.id.dev != stat.id.dev) {
            if w.only.is_none() {
                said.say(&node.path, t!("pinned.other_disk"));
            }
            continue;
        }
        if node.depth >= deepest {
            said.say(&node.path, t!("pinned.too_deep", "n" => deepest));
            continue;
        }
        match imp::list(&node) {
            Ok(children) => {
                let chain = Some(Arc::new(Chain { id: stat.id, path: node.path.clone(), up: node.chain.clone() }));
                todo.extend(children.into_iter().rev().map(|(path, place)| Todo { path, place: Some(place), depth: node.depth + 1, chain: chain.clone() }));
            }
            Err(e) => said.say(&node.path, e.to_string()),
        }
    }
    handed
}

/// An entry still to be looked at.
struct Todo {
    path: PathBuf,
    /// None for a root, until its turn.
    place: Option<Place>,
    depth: usize,
    chain: Option<Arc<Chain>>,
}

pub use imp::{Place, stat_of};

/// The entry at `path` in its folder, held open: its folder's real path opened as itself, the
/// entry never looked up through a link.
pub(crate) fn place(path: &Path) -> std::io::Result<Place> {
    imp::root(path)
}
/// Folders held open to make, move and remove entries in (`compare::sync`).
#[cfg(unix)]
pub mod dir;
#[cfg(windows)]
#[path = "pinned/dir_windows.rs"]
pub mod dir;
#[cfg(unix)]
pub use imp::{extra_permissions, foreign_flags, give_birth};

#[cfg(unix)]
mod imp {
    use super::*;
    use std::ffi::{CStr, CString, OsStr};
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
    use std::os::unix::ffi::OsStrExt;

    /// A folder held open, and what it is.
    pub struct Held {
        fd: OwnedFd,
        id: (u64, u128),
    }

    /// An entry's folder, held open, and its name there.
    #[derive(Clone)]
    pub struct Place {
        dir: Arc<Held>,
        name: CString,
    }

    fn last() -> std::io::Error {
        std::io::Error::last_os_error()
    }

    #[allow(clippy::unnecessary_cast)] // the stat fields differ in type between systems
    fn from_stat(st: &libc::stat) -> Stat {
        #[cfg(target_os = "netbsd")]
        let (mn, an, cn) = (st.st_mtimensec, st.st_atimensec, st.st_ctimensec);
        #[cfg(not(target_os = "netbsd"))]
        let (mn, an, cn) = (st.st_mtime_nsec, st.st_atime_nsec, st.st_ctime_nsec);
        let kind = match st.st_mode & libc::S_IFMT {
            libc::S_IFREG => Kind::File,
            libc::S_IFDIR => Kind::Dir,
            libc::S_IFLNK => Kind::Link,
            _ => Kind::Other,
        };
        Stat {
            id: Id { dev: st.st_dev as u64, ino: st.st_ino as u128, ctime: (st.st_ctime as i64, cn as u32), born: born(st) },
            kind,
            mode: st.st_mode as u32 & 0o7777,
            nlink: st.st_nlink as u64,
            uid: st.st_uid as u32,
            gid: st.st_gid as u32,
            size: st.st_size as u64,
            modified: (st.st_mtime as i64, mn as u32),
            accessed: (st.st_atime as i64, an as u32),
            #[cfg(any(target_os = "freebsd", target_os = "netbsd", target_os = "openbsd", target_os = "macos", target_os = "dragonfly"))]
            flags: st.st_flags as u32,
            #[cfg(not(any(target_os = "freebsd", target_os = "netbsd", target_os = "openbsd", target_os = "macos", target_os = "dragonfly")))]
            flags: 0,
        }
    }

    /// When the file was made, where `stat` tells it: FreeBSD, NetBSD and macOS; 0 or -1 seconds
    /// where the file system keeps none. On Linux `statx` tells it (`stat_at`). OpenBSD's FFS
    /// leaves it 0 (7.9), and illumos and Android have none.
    #[allow(clippy::unnecessary_cast)] // the stat fields differ in type between systems
    fn born(st: &libc::stat) -> Option<(i64, u32)> {
        #[cfg(any(target_os = "freebsd", target_os = "macos"))]
        let b = (st.st_birthtime as i64, st.st_birthtime_nsec as u32);
        #[cfg(target_os = "netbsd")]
        let b = (st.st_birthtime as i64, st.st_birthtimensec as u32);
        #[cfg(any(target_os = "freebsd", target_os = "netbsd", target_os = "macos"))]
        return known_birth(b);
        #[cfg(not(any(target_os = "freebsd", target_os = "netbsd", target_os = "macos")))]
        {
            let _ = st;
            None
        }
    }

    /// A birth time, or none where it says the file system keeps none (0 or -1 seconds).
    #[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "netbsd", target_os = "macos"))]
    fn known_birth(b: (i64, u32)) -> Option<(i64, u32)> {
        (b.0 != 0 && b.0 != -1).then_some(b)
    }

    /// The entry `name` in the open folder `fd`, never through a link. On Linux by `statx`, which
    /// also tells when the file was made where the file system keeps it; by `fstatat` where the
    /// kernel has no `statx` or a filter refuses it.
    pub(super) fn stat_at(fd: RawFd, name: &CStr) -> std::io::Result<Stat> {
        #[cfg(target_os = "linux")]
        if let Some(s) = statx(fd, name, libc::AT_SYMLINK_NOFOLLOW) {
            return s;
        }
        plain_stat_at(fd, name)
    }

    /// The entry `name` in the open folder `fd` by `fstatat`, never through a link.
    pub(super) fn plain_stat_at(fd: RawFd, name: &CStr) -> std::io::Result<Stat> {
        // SAFETY: zeroes are a valid stat, which fstatat fills in.
        let mut st: libc::stat = unsafe { std::mem::zeroed() };
        // SAFETY: an open folder, a NUL-terminated name, `st` ours to fill.
        if unsafe { libc::fstatat(fd, name.as_ptr(), &mut st, libc::AT_SYMLINK_NOFOLLOW) } != 0 {
            return Err(last());
        }
        Ok(from_stat(&st))
    }

    /// What the open `fd` is; on Linux by `statx`, as `stat_at`.
    pub(super) fn fstat(fd: RawFd) -> std::io::Result<Stat> {
        #[cfg(target_os = "linux")]
        if let Some(s) = statx(fd, c"", libc::AT_EMPTY_PATH) {
            return s;
        }
        plain_fstat(fd)
    }

    /// What the open `fd` is, by `fstat`.
    pub(super) fn plain_fstat(fd: RawFd) -> std::io::Result<Stat> {
        // SAFETY: zeroes are a valid stat, which fstat fills in for an open descriptor.
        let mut st: libc::stat = unsafe { std::mem::zeroed() };
        // SAFETY: as above.
        if unsafe { libc::fstat(fd, &mut st) } != 0 {
            return Err(last());
        }
        Ok(from_stat(&st))
    }

    /// `statx` is not there (an old kernel, a container's filter): not asked again.
    #[cfg(target_os = "linux")]
    static NO_STATX: AtomicBool = AtomicBool::new(false);

    // For tests: `statx` taken as not there, on this thread.
    #[cfg(all(test, target_os = "linux"))]
    thread_local! {
        pub(super) static NO_STATX_HERE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }

    /// The entry by `statx`, by the system call itself (a static musl build may lack the libc
    /// function); `None` where `statx` is not there or did not tell all `fstatat` would, so the
    /// caller asks `fstatat`.
    #[cfg(target_os = "linux")]
    #[allow(clippy::unnecessary_cast)] // the statx fields differ in type between libcs
    pub(super) fn statx(fd: RawFd, name: &CStr, flags: libc::c_int) -> Option<std::io::Result<Stat>> {
        #[cfg(test)]
        if NO_STATX_HERE.get() {
            return None;
        }
        if NO_STATX.load(Ordering::Relaxed) {
            return None;
        }
        // SAFETY: zeroes are a valid statx, which the call fills in.
        let mut sx: libc::statx = unsafe { std::mem::zeroed() };
        let want = libc::STATX_BASIC_STATS | libc::STATX_BTIME;
        // SAFETY: an open descriptor, a NUL-terminated name, `sx` ours to fill.
        // AT_NO_AUTOMOUNT, as `fstatat` does by itself: an automount point is described, not mounted.
        let r = unsafe { libc::syscall(libc::SYS_statx, fd, name.as_ptr(), flags | libc::AT_NO_AUTOMOUNT | libc::AT_STATX_SYNC_AS_STAT, want, &mut sx as *mut libc::statx) };
        if r != 0 {
            let e = last();
            match e.raw_os_error() {
                Some(libc::ENOSYS) => {
                    NO_STATX.store(true, Ordering::Relaxed);
                    return None;
                }
                // A filter that refuses `statx` says EPERM to every call, also to one with no
                // buffer, which `statx` itself answers with EFAULT (as the standard library asks).
                // Otherwise this entry is refused, and `fstatat` says why.
                Some(libc::EPERM) => {
                    // SAFETY: null pointers, which `statx` refuses (EFAULT) without touching anything.
                    let probe = unsafe { libc::syscall(libc::SYS_statx, 0, std::ptr::null::<libc::c_char>(), 0, libc::STATX_BASIC_STATS, std::ptr::null_mut::<libc::statx>()) };
                    if probe == 0 || last().raw_os_error() != Some(libc::EFAULT) {
                        NO_STATX.store(true, Ordering::Relaxed);
                    }
                    return None;
                }
                _ => return Some(Err(e)),
            }
        }
        // Everything but the blocks, or `fstatat` tells.
        let basic = libc::STATX_BASIC_STATS & !libc::STATX_BLOCKS;
        if sx.stx_mask & basic != basic {
            return None;
        }
        let mode = sx.stx_mode as u32;
        let kind = match mode & libc::S_IFMT as u32 {
            m if m == libc::S_IFREG as u32 => Kind::File,
            m if m == libc::S_IFDIR as u32 => Kind::Dir,
            m if m == libc::S_IFLNK as u32 => Kind::Link,
            _ => Kind::Other,
        };
        let t = |t: libc::statx_timestamp| (t.tv_sec as i64, t.tv_nsec as u32);
        let dev = libc::makedev(sx.stx_dev_major as u32, sx.stx_dev_minor as u32) as u64;
        let born = (sx.stx_mask & libc::STATX_BTIME != 0).then(|| t(sx.stx_btime)).and_then(known_birth).filter(|_| !overlay(dev, fd, name, flags));
        Some(Ok(Stat {
            id: Id { dev, ino: sx.stx_ino as u128, ctime: t(sx.stx_ctime), born },
            kind,
            mode: mode & 0o7777,
            nlink: sx.stx_nlink as u64,
            uid: sx.stx_uid as u32,
            gid: sx.stx_gid as u32,
            size: sx.stx_size as u64,
            modified: t(sx.stx_mtime),
            accessed: t(sx.stx_atime),
            flags: 0,
        }))
    }

    /// Whether the device `dev` is Linux's overlayfs, whose files get a new birth time when they
    /// are copied up (a rename, a write): there birth time tells nothing. Asked of the system once
    /// a device (`fstatfs` of the entry `name` in `fd`, or of `fd` itself with AT_EMPTY_PATH); where
    /// it cannot say, taken as overlayfs, so no birth time is told.
    #[cfg(target_os = "linux")]
    fn overlay(dev: u64, fd: RawFd, name: &CStr, flags: libc::c_int) -> bool {
        use std::sync::{LazyLock, RwLock};
        static OVERLAY: LazyLock<RwLock<HashMap<u64, bool>>> = LazyLock::new(Default::default);
        if let Some(&o) = OVERLAY.read().unwrap_or_else(|e| e.into_inner()).get(&dev) {
            return o;
        }
        // SAFETY: zeroes are a valid statfs, which fstatfs fills in.
        let mut sf: libc::statfs = unsafe { std::mem::zeroed() };
        let told = if flags & libc::AT_EMPTY_PATH != 0 {
            // SAFETY: an open descriptor, `sf` ours to fill.
            unsafe { libc::fstatfs(fd, &mut sf) == 0 }
        } else {
            // SAFETY: an open folder and a NUL-terminated name; O_PATH opens nothing to read and
            // never follows a link at its end.
            let at = unsafe { libc::openat(fd, name.as_ptr(), libc::O_PATH | libc::O_NOFOLLOW | libc::O_CLOEXEC) };
            // SAFETY: just opened, owned here (`at` < 0 is left alone).
            let at = (at >= 0).then(|| unsafe { OwnedFd::from_raw_fd(at) });
            // SAFETY: an open descriptor, `sf` ours to fill.
            at.is_some_and(|at| unsafe { libc::fstatfs(at.as_raw_fd(), &mut sf) == 0 })
        };
        if !told {
            return true;
        }
        #[allow(clippy::unnecessary_cast)] // f_type differs in type between libcs
        let o = sf.f_type as i64 == 0x794c_7630;
        OVERLAY.write().unwrap_or_else(|e| e.into_inner()).insert(dev, o);
        o
    }

    /// errno set to 0, so that a call which says nothing on failure (readdir) can be told apart.
    pub(super) fn clear_errno() {
        // SAFETY: each returns this thread's errno.
        unsafe {
            #[cfg(target_os = "linux")]
            let e = libc::__errno_location();
            #[cfg(target_os = "android")]
            let e = libc::__errno();
            #[cfg(any(target_os = "freebsd", target_os = "macos"))]
            let e = libc::__error();
            #[cfg(target_os = "dragonfly")]
            let e = libc::__errno_location();
            #[cfg(any(target_os = "openbsd", target_os = "netbsd"))]
            let e = libc::__errno();
            #[cfg(any(target_os = "illumos", target_os = "solaris"))]
            let e = libc::___errno();
            *e = 0;
        }
    }

    /// What the open `f` is.
    pub fn stat_of(f: &std::fs::File) -> std::io::Result<Stat> {
        fstat(f.as_raw_fd())
    }

    /// The creation date `born` of the file that the new file `f` is written to take the place
    /// of, given to `f` where the system lets one be set (#1906): macOS by its creation time;
    /// FreeBSD and NetBSD by giving it first as the time of last write, which they also take as
    /// the birth time when it is older, then the real time of last write again. Elsewhere (Linux,
    /// OpenBSD, illumos, where `born` is none or cannot be set), and on a disk that keeps no
    /// birth time or refuses, the new file keeps its own.
    pub fn give_birth(f: &std::fs::File, born: Option<(i64, u32)>) {
        let Some((secs, nanos)) = born else { return };
        #[cfg(target_os = "macos")]
        if let Ok(secs) = u64::try_from(secs) {
            use std::os::macos::fs::FileTimesExt;
            let then = std::time::UNIX_EPOCH + std::time::Duration::new(secs, nanos);
            let _ = f.set_times(std::fs::FileTimes::new().set_created(then));
        }
        #[cfg(any(target_os = "freebsd", target_os = "netbsd"))]
        {
            let Ok(written) = f.metadata().and_then(|m| m.modified()) else { return };
            let Ok(secs) = u64::try_from(secs) else { return };
            let then = std::time::UNIX_EPOCH + std::time::Duration::new(secs, nanos);
            if then < written && f.set_modified(then).is_ok() {
                let _ = f.set_modified(written);
            }
        }
        #[cfg(not(any(target_os = "macos", target_os = "freebsd", target_os = "netbsd")))]
        let _ = (f, secs, nanos);
    }

    /// The folder at `path`, opened as itself: its real path (a link on the way resolved once,
    /// here), opened as a folder without following a link at its end.
    fn open_dir(path: &Path) -> std::io::Result<Held> {
        use std::os::unix::fs::OpenOptionsExt;
        let path = if path.as_os_str().is_empty() { Path::new(".") } else { path };
        let f = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC)
            .open(std::fs::canonicalize(path)?)?;
        let fd = OwnedFd::from(f);
        let s = fstat(fd.as_raw_fd())?;
        Ok(Held { fd, id: (s.id.dev, s.id.ino) })
    }

    fn split(path: &Path) -> std::io::Result<(&Path, CString)> {
        let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
            return Err(std::io::Error::from(std::io::ErrorKind::InvalidInput));
        };
        Ok((parent, CString::new(name.as_bytes()).map_err(std::io::Error::other)?))
    }

    pub(super) fn root(path: &Path) -> std::io::Result<Place> {
        let (parent, name) = split(path)?;
        Ok(Place { dir: Arc::new(open_dir(parent)?), name })
    }

    /// The names in the folder `node` (opened in its own folder, checked to be it), in order.
    pub(super) fn list(node: &Node) -> std::io::Result<Vec<(PathBuf, Place)>> {
        let p = &node.place;
        // SAFETY: an open folder and a NUL-terminated name; never a link, never blocking.
        let fd = unsafe { libc::openat(p.dir.fd.as_raw_fd(), p.name.as_ptr(), libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC) };
        if fd < 0 {
            let e = last();
            return Err(if e.raw_os_error() == Some(libc::ELOOP) { other(t!("pinned.link")) } else { e });
        }
        // SAFETY: just opened, owned here.
        let fd = unsafe { OwnedFd::from_raw_fd(fd) };
        let s = fstat(fd.as_raw_fd())?;
        // The very folder that was looked at, not one swapped in since.
        if !s.id.same_file(&node.stat.id) {
            return Err(changed());
        }
        let mut names = vec![];
        // SAFETY: a duplicate of the folder's handle goes to fdopendir, which owns and closes it.
        unsafe {
            // Closed on exec: no program started meanwhile on another thread inherits it.
            let dup = libc::fcntl(fd.as_raw_fd(), libc::F_DUPFD_CLOEXEC, 0);
            if dup < 0 {
                return Err(last());
            }
            let d = libc::fdopendir(dup);
            if d.is_null() {
                let e = last();
                libc::close(dup);
                return Err(e);
            }
            loop {
                clear_errno();
                let e = libc::readdir(d);
                if e.is_null() {
                    // The end, or a failure: a listing cut short is said, not taken as all.
                    let err = last();
                    if err.raw_os_error().is_some_and(|n| n != 0) {
                        libc::closedir(d);
                        return Err(err);
                    }
                    break;
                }
                let n = CStr::from_ptr((*e).d_name.as_ptr());
                if n.to_bytes() != b"." && n.to_bytes() != b".." {
                    names.push(n.to_owned());
                }
            }
            libc::closedir(d);
        }
        names.sort();
        let held = Arc::new(Held { fd, id: (s.id.dev, s.id.ino) });
        Ok(names.into_iter().map(|n| (node.path.join(OsStr::from_bytes(n.as_bytes())), Place { dir: held.clone(), name: n })).collect())
    }

    impl Place {
        /// The folder `path` is in, opened again (for undo) and checked to be the folder `dir`.
        pub fn reopen(path: &Path, dir: (u64, u128)) -> std::io::Result<Place> {
            let (parent, name) = split(path)?;
            let held = open_dir(parent)?;
            if held.id != dir {
                return Err(changed());
            }
            Ok(Place { dir: Arc::new(held), name })
        }

        pub fn dir_id(&self) -> (u64, u128) {
            self.dir.id
        }

        /// The folder's handle and the name in it, for a change made through them.
        pub fn at(&self) -> (RawFd, &CStr) {
            (self.dir.fd.as_raw_fd(), &self.name)
        }

        /// The entry as it is now, never through a link.
        pub fn stat(&self) -> std::io::Result<Stat> {
            stat_at(self.dir.fd.as_raw_fd(), &self.name)
        }

        /// The entry opened read-only in its folder, checked through the handle to be `want`
        /// exactly (same file, same ctime) and a file or folder. A link, pipe, device or socket
        /// is refused before it is opened, and opening never follows a link or waits.
        pub fn open(&self, want: Id) -> std::io::Result<(std::fs::File, Stat)> {
            let before = self.stat()?;
            refuse_kind(before.kind)?;
            if before.id != want {
                return Err(changed());
            }
            // SAFETY: an open folder and a NUL-terminated name.
            let fd = unsafe { libc::openat(self.dir.fd.as_raw_fd(), self.name.as_ptr(), libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_NOCTTY | libc::O_CLOEXEC) };
            if fd < 0 {
                let e = last();
                return Err(match e.raw_os_error() {
                    Some(libc::ELOOP) => other(t!("pinned.link")),
                    Some(libc::EACCES | libc::EPERM) => other(t!("pinned.no_open")),
                    _ => e,
                });
            }
            // SAFETY: just opened, owned here.
            let f = std::fs::File::from(unsafe { OwnedFd::from_raw_fd(fd) });
            let s = fstat(f.as_raw_fd())?;
            refuse_kind(s.kind)?;
            if s.id != want {
                return Err(changed());
            }
            Ok((f, s))
        }

        /// As `open`: a handle read-only is enough to change bits and times here.
        pub fn open_to_change(&self, want: Id) -> std::io::Result<(std::fs::File, Stat)> {
            self.open(want)
        }

        /// The file written anew with `bytes`: a file beside it in the same held folder, made
        /// for this user alone (0600, never one that is there, never a link), given the old
        /// file's group and then its mode, filled, synced and renamed over
        /// it there. Only while the name is still `want` exactly (a regular file of this user's
        /// with no other hard links). What it is now, for undo.
        pub fn rewrite(&self, want: &Stat, bytes: &[u8]) -> std::io::Result<Id> {
            self.rewrite_from(want, &mut &bytes[..], true, &|| Ok(()))
        }

        /// As `rewrite`, the new content read from `from` (a proposed change kept aside). `exact`:
        /// its ctime must not have moved by the last look either (a caller that then compares the
        /// content and comes again, `replace::rewrite_same`); else a file whose ctime moved is
        /// looked at for what it was given meanwhile that a file written anew would lose. `may` is
        /// asked when the new file is whole: an error (the user's Esc) leaves the old one.
        pub fn rewrite_from(&self, want: &Stat, from: &mut dyn std::io::Read, exact: bool, may: &dyn Fn() -> std::io::Result<()>) -> std::io::Result<Id> {
            // First exactly `want`, its size and time of last write too (a coarse clock, OpenBSD's 10
            // ms, leaves the ctime of a write made in the tick of its last change as it was); right
            // before the rename still the same file, not written or
            // given other permissions meanwhile (`untouched`).
            let check = |old: Option<&Stat>| -> std::io::Result<Stat> {
                let s = self.stat()?;
                refuse_kind(s.kind)?;
                if s.kind != Kind::File || !old.map_or(s.id == want.id && untouched(want, &s), |o| untouched(o, &s) && (!exact || s.id == o.id)) {
                    return Err(changed());
                }
                if s.nlink > 1 {
                    return Err(other(t!("pinned.hard_link")));
                }
                // Set-user or set-group ID, or file flags: what a file written anew would lose.
                if s.mode & 0o6000 != 0 {
                    return Err(other(t!("pinned.setid")));
                }
                if foreign_flags(&s) {
                    return Err(other(t!("pinned.extra")));
                }
                // SAFETY: geteuid has no preconditions.
                if s.uid != unsafe { libc::geteuid() } {
                    return Err(other(t!("pinned.not_yours")));
                }
                // Its ctime moved: by itself, or with an ACL or an attribute it was given, which a
                // file written anew would lose. It may move once more between the look and the open.
                if old.is_some_and(|o| s.id != o.id) && extra_permissions(&self.open(s.id).or_else(|_| self.open(self.stat()?.id))?.0) {
                    return Err(other(t!("pinned.extra")));
                }
                Ok(s)
            };
            let old = check(None)?;
            let dir = self.dir.fd.as_raw_fd();
            // A name of its own (process, time), short whatever the file's name.
            let stem: String = String::from_utf8_lossy(self.name.as_bytes()).chars().take(40).collect();
            let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.subsec_nanos()).unwrap_or(0);
            let tmp = CString::new(format!(".{stem}.coxswain-{}-{nanos}.tmp", crate::spill::run())).map_err(std::io::Error::other)?;
            // SAFETY: an open folder and a NUL-terminated name; a new file only.
            let fd = unsafe { libc::openat(dir, tmp.as_ptr(), libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC, 0o600 as libc::c_uint) };
            if fd < 0 {
                return Err(last());
            }
            // SAFETY: just opened, owned here.
            let mut f = std::fs::File::from(unsafe { OwnedFd::from_raw_fd(fd) });
            let done = (|| {
                // Its group as the old file has it (when it is not already: changing it needs a
                // right a sandbox may lack), then its mode.
                // SAFETY: the file just made.
                if fstat(f.as_raw_fd())?.gid != old.gid && unsafe { libc::fchown(f.as_raw_fd(), u32::MAX as libc::uid_t, old.gid as libc::gid_t) } != 0 {
                    return Err(last());
                }
                // SAFETY: as above.
                if unsafe { libc::fchmod(f.as_raw_fd(), old.mode as libc::mode_t) } != 0 {
                    return Err(last());
                }
                // A folder's inherited ACL or attributes would open it to others the old file was
                // closed to: then it is not written at all.
                if extra_permissions(&f) {
                    return Err(other(t!("pinned.extra")));
                }
                std::io::copy(from, &mut f)?;
                // Its creation date: the old file's, not this write's (#1906).
                give_birth(&f, old.id.born);
                // The flags it had that a user may set (nodump, hidden; ZFS sets archive by itself).
                #[cfg(any(target_os = "freebsd", target_os = "netbsd", target_os = "openbsd", target_os = "macos", target_os = "dragonfly"))]
                // SAFETY: the file just made, and flags.
                if old.flags != 0 && unsafe { libc::fchflags(f.as_raw_fd(), old.flags as _) } != 0 {
                    return Err(last());
                }
                f.sync_all()?;
                #[cfg(test)]
                meanwhile("rename");
                may()?;
                // Still the file the plan saw, right before it is replaced. No system replaces a
                // name only if its file is unchanged: a write between this look and the rename,
                // a moment, is lost.
                check(Some(&old))?;
                // SAFETY: both names in the one held folder.
                if unsafe { libc::renameat(dir, tmp.as_ptr(), dir, self.name.as_ptr()) } != 0 {
                    return Err(last());
                }
                Ok(())
            })();
            if let Err(e) = done {
                // SAFETY: as above.
                unsafe { libc::unlinkat(dir, tmp.as_ptr(), 0) };
                return Err(e);
            }
            #[cfg(test)]
            meanwhile("renamed");
            // Written: what it is now, for undo. The file and its folder synced first, so a file
            // system that settles a rename later (FreeBSD's UFS with soft updates gives the file
            // a new ctime when the rename's link counts are written out) has done so; and never
            // an error here, which would cost the kept copy its undo. One not to be told is
            // recorded with no number and no time; undo then goes by its content alone.
            let _ = f.sync_all();
            // SAFETY: the held folder.
            unsafe { libc::fsync(dir) };
            let told = fstat(f.as_raw_fd()).ok();
            #[cfg(test)]
            let told = told.filter(|_| !UNTOLD.take());
            Ok(told.map_or(Id::untold(want.id.dev), |s| s.id))
        }
    }

    /// File flags a file written anew may carry over: nodump, archive (ZFS sets it on every
    /// write), hidden, tracked (APFS). Any other (immutable, append-only, the system's own) and
    /// the file is left as it is.
    #[cfg(target_os = "freebsd")]
    const CARRIED: u32 = 0x1 | 0x800 | 0x8000;
    #[cfg(target_os = "macos")]
    const CARRIED: u32 = 0x1 | 0x40 | 0x8000;
    #[cfg(not(any(target_os = "freebsd", target_os = "macos")))]
    const CARRIED: u32 = 0x1;

    /// File flags a file written anew could not carry over (`CARRIED`).
    pub fn foreign_flags(s: &Stat) -> bool {
        s.flags & !CARRIED != 0
    }

    pub(super) fn refuse_kind(k: Kind) -> std::io::Result<()> {
        match k {
            Kind::File | Kind::Dir => Ok(()),
            Kind::Link => Err(other(t!("pinned.link"))),
            Kind::Other => Err(other(t!("pinned.special"))),
        }
    }

    /// The file has permissions beyond its bits (an ACL) or extended attributes: written anew it
    /// would lose them. It fails closed: an error, or a system where this cannot be told, counts
    /// as extra. SELinux's own label is no reason; a file system that cannot hold extended
    /// attributes at all has none to lose.
    pub fn extra_permissions(f: &std::fs::File) -> bool {
        #[cfg(any(target_os = "linux", target_os = "android"))]
        {
            // ACLs are the xattrs `system.posix_acl_*` here: listed with the rest.
            xattrs_listed(f)
        }
        #[cfg(target_os = "macos")]
        {
            unsafe extern "C" {
                fn acl_get_fd(fd: libc::c_int) -> *mut libc::c_void;
                fn acl_free(obj: *mut libc::c_void) -> libc::c_int;
            }
            // SAFETY: an open file; the ACL got is freed at once.
            let acl = unsafe { acl_get_fd(f.as_raw_fd()) };
            if !acl.is_null() {
                // SAFETY: as above.
                unsafe { acl_free(acl) };
                return true;
            }
            // No extended ACL is ENOENT; anything else is not knowing.
            last().raw_os_error() != Some(libc::ENOENT) || xattrs_listed(f)
        }
        #[cfg(any(target_os = "freebsd", target_os = "netbsd"))]
        {
            if crate::fs::acl_fd(f.as_raw_fd()) {
                return true;
            }
            // SAFETY: an open file; no buffer, only the length is asked for.
            let n = unsafe { libc::extattr_list_fd(f.as_raw_fd(), libc::EXTATTR_NAMESPACE_USER, std::ptr::null_mut(), 0) };
            n > 0 || n < 0 && last().raw_os_error() != Some(libc::EOPNOTSUPP)
        }
        // OpenBSD has neither ACLs nor extended attributes: nothing to lose.
        #[cfg(target_os = "openbsd")]
        {
            let _ = f;
            false
        }
        #[cfg(any(target_os = "illumos", target_os = "solaris"))]
        {
            if crate::fs::acl_fd(f.as_raw_fd()) {
                return true;
            }
            // Extended attributes other than the system's own: 1 when there are, -1 not knowing.
            // SAFETY: an open file.
            unsafe { libc::fpathconf(f.as_raw_fd(), libc::_PC_XATTR_EXISTS) != 0 }
        }
        // Elsewhere it cannot be told here: left as it is.
        #[cfg(not(any(target_os = "linux", target_os = "android", target_os = "macos", target_os = "freebsd", target_os = "netbsd", target_os = "openbsd", target_os = "illumos", target_os = "solaris")))]
        {
            let _ = f;
            true
        }
    }

    /// Extended attributes on the file, SELinux's label aside; an error but "none possible here"
    /// counts as some.
    #[cfg(any(target_os = "linux", target_os = "android", target_os = "macos"))]
    fn xattrs_listed(f: &std::fs::File) -> bool {
        let mut names = vec![0u8; 64 * 1024];
        // SAFETY: an open file and a buffer of the length given.
        #[cfg(target_os = "macos")]
        let n = unsafe { libc::flistxattr(f.as_raw_fd(), names.as_mut_ptr().cast(), names.len(), 0) };
        // SAFETY: as above.
        #[cfg(not(target_os = "macos"))]
        let n = unsafe { libc::flistxattr(f.as_raw_fd(), names.as_mut_ptr().cast(), names.len()) };
        if n < 0 {
            return last().raw_os_error() != Some(libc::ENOTSUP);
        }
        // Labels the system puts on files by itself, which say nothing of who may read it:
        // SELinux's (a new file gets it again), and on macOS which app wrote the file and when it
        // was last opened (a file written anew has none until it is opened again). A downloaded
        // file's quarantine mark and where it came from do count.
        const OWN: [&[u8]; 3] = [b"security.selinux", b"com.apple.provenance", b"com.apple.lastuseddate#PS"];
        names[..n as usize].split(|&b| b == 0).any(|name| !name.is_empty() && !OWN.contains(&name))
    }
}

/// Whether the `owner` and the DACL of a folder on Windows (as the system keeps it) let no one but
/// the user `me`, SYSTEM and Administrators do more than read, in the folder or in what is made in
/// it (the entries it hands down count too). An entry of a kind not known, or a DACL that is
/// missing (everyone may do all) or not whole, counts as letting others in.
#[cfg(any(windows, test))]
fn dacl_lets_none_in(owner: &[u8], dacl: &[u8], me: &[u8]) -> bool {
    const SYSTEM: &[u8] = &[1, 1, 0, 0, 0, 0, 0, 5, 18, 0, 0, 0];
    const ADMINISTRATORS: &[u8] = &[1, 2, 0, 0, 0, 0, 0, 5, 32, 0, 0, 0, 32, 2, 0, 0];
    // In an entry handed down: whoever makes the file, who is one of these here.
    const CREATOR_OWNER: &[u8] = &[1, 1, 0, 0, 0, 0, 0, 3, 0, 0, 0, 0];
    // FILE_GENERIC_READ | FILE_GENERIC_EXECUTE | GENERIC_READ | GENERIC_EXECUTE.
    const READ: u32 = 0x0012_00A9 | 0x8000_0000 | 0x2000_0000;
    let known = |sid: &[u8]| sid == me || sid == SYSTEM || sid == ADMINISTRATORS;
    let two = |b: &[u8], at: usize| Some(usize::from(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?)));
    let none_in = || {
        let mut rest = dacl.get(8..two(dacl, 2)?)?;
        for _ in 0..two(dacl, 4)? {
            let entry = rest.get(..two(rest, 2)?)?;
            rest = &rest[entry.len()..];
            match entry.first()? {
                // ACCESS_ALLOWED: the rights, then who has them (a SID says how long it is).
                0 => {
                    let rights = u32::from_le_bytes(entry.get(4..8)?.try_into().ok()?);
                    let sid = entry.get(8..)?;
                    let sid = sid.get(..8 + 4 * usize::from(*sid.get(1)?))?;
                    if rights & !READ != 0 && !known(sid) && sid != CREATOR_OWNER {
                        return None;
                    }
                }
                // ACCESS_DENIED: lets no one in.
                1 => {}
                _ => return None,
            }
        }
        Some(())
    };
    !me.is_empty() && known(owner) && none_in().is_some()
}

#[cfg(windows)]
pub(crate) use imp::{close_for, give_rules};

#[cfg(windows)]
mod imp {
    use super::*;
    use std::ffi::OsString;
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows_sys::Wdk::Foundation::OBJECT_ATTRIBUTES;
    use windows_sys::Wdk::Storage::FileSystem::{FILE_CREATE, FILE_DIRECTORY_FILE, FILE_EA_INFORMATION, FILE_NON_DIRECTORY_FILE, FILE_OPEN, FILE_OPEN_REPARSE_POINT, FILE_SYNCHRONOUS_IO_NONALERT, FileEaInformation, FileRenameInformation, FileFsDeviceInformation, NtCreateFile, NtQueryInformationFile, NtQueryVolumeInformationFile, NtSetInformationFile};
    use windows_sys::Win32::Foundation::{HANDLE, LocalFree, RtlNtStatusToDosError, UNICODE_STRING};
    use windows_sys::Win32::Security::Authorization::{GetSecurityInfo, SE_FILE_OBJECT};
    use windows_sys::Win32::Security::{ACL, EqualSid, GetSecurityDescriptorControl, DACL_SECURITY_INFORMATION, OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID};
    use windows_sys::Win32::Storage::FileSystem::{BY_HANDLE_FILE_INFORMATION, FILE_BASIC_INFO, FILE_DISPOSITION_INFO, FILE_ID_BOTH_DIR_INFO, FILE_ID_INFO, FILE_REMOTE_PROTOCOL_INFO, FILE_RENAME_INFO, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_STREAM_INFO, FileBasicInfo, FileRemoteProtocolInfo, FileDispositionInfo, FileIdBothDirectoryInfo, FileIdBothDirectoryRestartInfo, FileIdInfo, FileStreamInfo, GetFileInformationByHandle, GetFileInformationByHandleEx, GetVolumeInformationByHandleW, SetFileInformationByHandle};
    use windows_sys::Win32::System::IO::IO_STATUS_BLOCK;

    /// FILE_FLAG_BACKUP_SEMANTICS (folders open too) | FILE_FLAG_OPEN_REPARSE_POINT (a link is
    /// opened itself, never what it points at).
    const FLAGS: u32 = 0x0200_0000 | 0x0020_0000;
    pub(super) const READ_ATTRIBUTES: u32 = 0x80;
    pub(super) const WRITE_ATTRIBUTES: u32 = 0x100;
    pub(super) const LIST_DIRECTORY: u32 = 0x1;
    pub(super) const GENERIC_READ: u32 = 0x8000_0000;
    pub(super) const GENERIC_WRITE: u32 = 0x4000_0000;
    pub(super) const DELETE: u32 = 0x1_0000;
    pub(super) const READ_CONTROL: u32 = 0x2_0000;
    pub(super) const SYNCHRONIZE: u32 = 0x10_0000;
    /// Read, write and delete: others may go on using the entry, as `std::fs` lets them.
    pub(super) const SHARE_ALL: u32 = 7;
    /// Attributes a file written anew carries over: hidden, archive, normal, not indexed. Any
    /// other (system, compressed, encrypted, sparse, read-only …) and it is left as it is.
    const CARRIED: u32 = 0x2 | 0x20 | 0x80 | 0x2000;

    /// A folder held open, and what it is.
    pub struct Held {
        h: OwnedHandle,
        id: (u64, u128),
    }

    /// An entry's folder, held open, and its name there.
    #[derive(Clone)]
    pub struct Place {
        dir: Arc<Held>,
        name: Vec<u16>,
    }

    fn last() -> std::io::Error {
        std::io::Error::last_os_error()
    }

    pub(super) fn nt(status: i32) -> std::io::Error {
        // SAFETY: a plain conversion of a status code.
        std::io::Error::from_raw_os_error(unsafe { RtlNtStatusToDosError(status) } as i32)
    }

    /// `name` opened in the folder `dir` itself, never through a link (FILE_OPEN_REPARSE_POINT):
    /// nothing is looked up by path. A name that is no plain name (a separator, a stream, `..`)
    /// is refused, so it cannot lead out of the folder.
    pub(super) fn open_in(dir: HANDLE, name: &[u16], access: u32, disposition: u32, options: u32, share: u32) -> std::io::Result<std::fs::File> {
        create_in(dir, name, access, disposition, options, share, 0x80)
    }

    /// `open_in`, a file made new getting `attributes` (encrypted, for one: EFS).
    pub(super) fn create_in(dir: HANDLE, name: &[u16], access: u32, disposition: u32, options: u32, share: u32, attributes: u32) -> std::io::Result<std::fs::File> {
        let plain = !name.is_empty() && name != [b'.' as u16] && name != [b'.' as u16, b'.' as u16] && !name.iter().any(|&c| c == b'\\' as u16 || c == b'/' as u16 || c == b':' as u16 || c == 0);
        if !plain || name.len() > 32_000 {
            return Err(std::io::Error::from(std::io::ErrorKind::InvalidInput));
        }
        let us = UNICODE_STRING { Length: (name.len() * 2) as u16, MaximumLength: (name.len() * 2) as u16, Buffer: name.as_ptr() as *mut u16 };
        // OBJ_CASE_INSENSITIVE, as CreateFile asks.
        let oa = OBJECT_ATTRIBUTES { Length: std::mem::size_of::<OBJECT_ATTRIBUTES>() as u32, RootDirectory: dir, ObjectName: &us, Attributes: 0x40, SecurityDescriptor: std::ptr::null(), SecurityQualityOfService: std::ptr::null() };
        let mut h: HANDLE = std::ptr::null_mut();
        // SAFETY: zeroes are a valid IO_STATUS_BLOCK, which the call fills in.
        let mut io: IO_STATUS_BLOCK = unsafe { std::mem::zeroed() };
        // SAFETY: an open folder handle, a name that outlives the call, `h` and `io` ours to fill;
        // synchronous, so the handle works as a std File.
        let st = unsafe { NtCreateFile(&mut h, access | SYNCHRONIZE, &oa, &mut io, std::ptr::null(), attributes, share, disposition, options | FILE_OPEN_REPARSE_POINT | FILE_SYNCHRONOUS_IO_NONALERT, std::ptr::null(), 0) };
        if st < 0 {
            return Err(nt(st));
        }
        // SAFETY: just opened, owned here.
        Ok(std::fs::File::from(unsafe { OwnedHandle::from_raw_handle(h as _) }))
    }

    /// What the open `f` is, from its handle.
    pub fn stat_of(f: &std::fs::File) -> std::io::Result<Stat> {
        let m = f.metadata()?;
        // SAFETY: zeroes are a valid BY_HANDLE_FILE_INFORMATION, which the call fills in.
        let mut i: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
        // SAFETY: the handle is open for the call and `i` outlives it.
        if unsafe { GetFileInformationByHandle(f.as_raw_handle() as _, &mut i) } == 0 {
            return Err(last());
        }
        // The 128-bit file ID (FILE_ID_INFO): ReFS's do not fit in the 64 bits of nFileIndex,
        // which NTFS's are, zero-extended. Where the call is not known, those 64 bits.
        // SAFETY: zeroes are a valid FILE_ID_INFO, which the call fills in.
        let mut fid: FILE_ID_INFO = unsafe { std::mem::zeroed() };
        // SAFETY: the handle is open for the call, `fid` outlives it and its size is given.
        let ino = if unsafe { GetFileInformationByHandleEx(f.as_raw_handle() as _, FileIdInfo, std::ptr::from_mut(&mut fid).cast(), std::mem::size_of::<FILE_ID_INFO>() as u32) } != 0 {
            u128::from_le_bytes(fid.FileId.Identifier)
        } else {
            u128::from(i.nFileIndexHigh) << 32 | u128::from(i.nFileIndexLow)
        };
        let b = basic(f)?;
        let ft = m.file_type();
        // A reparse point of any kind (link, junction, mount point, cloud placeholder) is a link.
        let kind = if ft.is_symlink() || m.file_attributes() & 0x400 != 0 {
            Kind::Link
        } else if ft.is_dir() {
            Kind::Dir
        } else if ft.is_file() {
            Kind::File
        } else {
            Kind::Other
        };
        let zero = (0, 0);
        Ok(Stat {
            // The change time, and (as NTFS may bring that up to date only later) the last write
            // and the size folded in: a file written meanwhile is not taken for the same.
            id: Id { dev: u64::from(i.dwVolumeSerialNumber), ino, ctime: (b.ChangeTime, (b.LastWriteTime as u64 ^ m.len().wrapping_mul(0x9e37_79b9)) as u32), born: None },
            kind,
            mode: m.file_attributes() & 3,
            nlink: i.nNumberOfLinks as u64,
            uid: 0,
            gid: 0,
            size: m.len(),
            modified: m.modified().map(secs).unwrap_or(zero),
            accessed: m.accessed().map(secs).unwrap_or(zero),
            flags: 0,
        })
    }

    pub(super) fn basic(f: &std::fs::File) -> std::io::Result<FILE_BASIC_INFO> {
        // SAFETY: zeroes are a valid FILE_BASIC_INFO, which the call fills in.
        let mut b: FILE_BASIC_INFO = unsafe { std::mem::zeroed() };
        // SAFETY: the handle is open for the call, `b` outlives it and its size is given.
        if unsafe { GetFileInformationByHandleEx(f.as_raw_handle() as _, FileBasicInfo, std::ptr::from_mut(&mut b).cast(), std::mem::size_of::<FILE_BASIC_INFO>() as u32) } == 0 {
            return Err(last());
        }
        Ok(b)
    }

    /// The folder at `path`, opened as itself: its real path (a link on the way resolved once,
    /// here), opened as a folder without following a link at its end.
    fn open_dir(path: &Path) -> std::io::Result<Held> {
        let path = if path.as_os_str().is_empty() { Path::new(".") } else { path };
        let f = std::fs::OpenOptions::new().access_mode(LIST_DIRECTORY | READ_ATTRIBUTES | SYNCHRONIZE).custom_flags(FLAGS).open(std::fs::canonicalize(path)?)?;
        let s = stat_of(&f)?;
        match s.kind {
            Kind::Dir => Ok(Held { h: f.into(), id: (s.id.dev, s.id.ino) }),
            Kind::Link => Err(other(t!("pinned.link"))),
            _ => Err(std::io::Error::from(std::io::ErrorKind::NotADirectory)),
        }
    }

    fn split(path: &Path) -> std::io::Result<(&Path, Vec<u16>)> {
        let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
            return Err(std::io::Error::from(std::io::ErrorKind::InvalidInput));
        };
        Ok((parent, name.encode_wide().collect()))
    }

    pub(super) fn root(path: &Path) -> std::io::Result<Place> {
        let (parent, name) = split(path)?;
        Ok(Place { dir: Arc::new(open_dir(parent)?), name })
    }

    /// The names in the folder `node` (opened in its own folder, checked to be it), listed
    /// through that handle, in order.
    pub(super) fn list(node: &Node) -> std::io::Result<Vec<(PathBuf, Place)>> {
        let p = &node.place;
        let f = open_in(p.dir.h.as_raw_handle() as _, &p.name, LIST_DIRECTORY | READ_ATTRIBUTES, FILE_OPEN, FILE_DIRECTORY_FILE, SHARE_ALL)?;
        let s = stat_of(&f)?;
        if s.kind == Kind::Link {
            return Err(other(t!("pinned.link")));
        }
        // The very folder that was looked at, not one swapped in since.
        if s.kind != Kind::Dir || !s.id.same_file(&node.stat.id) {
            return Err(changed());
        }
        let mut names: Vec<Vec<u16>> = vec![];
        // 64 KiB, aligned for the records the call writes.
        let mut buf = vec![0u64; 8 * 1024];
        let mut class = FileIdBothDirectoryRestartInfo;
        loop {
            // SAFETY: an open folder, a buffer of the length given.
            if unsafe { GetFileInformationByHandleEx(f.as_raw_handle() as _, class, buf.as_mut_ptr().cast(), (buf.len() * 8) as u32) } == 0 {
                let e = last();
                // ERROR_NO_MORE_FILES: the end. Anything else cuts the listing short: said.
                if e.raw_os_error() == Some(18) {
                    break;
                }
                return Err(e);
            }
            class = FileIdBothDirectoryInfo;
            let base = buf.as_ptr().cast::<u8>();
            let mut at = 0usize;
            loop {
                if at + std::mem::size_of::<FILE_ID_BOTH_DIR_INFO>() > buf.len() * 8 {
                    return Err(std::io::Error::from(std::io::ErrorKind::InvalidData));
                }
                // SAFETY: a record the call wrote at `at`, inside the buffer (checked above).
                let e = unsafe { base.add(at).cast::<FILE_ID_BOTH_DIR_INFO>() };
                // SAFETY: as above; unaligned reads, whatever the offsets.
                let (next, len) = unsafe { (std::ptr::addr_of!((*e).NextEntryOffset).read_unaligned(), std::ptr::addr_of!((*e).FileNameLength).read_unaligned()) };
                let name_at = at + std::mem::offset_of!(FILE_ID_BOTH_DIR_INFO, FileName);
                if name_at + len as usize > buf.len() * 8 {
                    return Err(std::io::Error::from(std::io::ErrorKind::InvalidData));
                }
                // SAFETY: the name's bytes, inside the buffer (checked above), copied out.
                let name: Vec<u16> = unsafe { std::slice::from_raw_parts(base.add(name_at), len as usize) }.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
                if name != [b'.' as u16] && name != [b'.' as u16, b'.' as u16] {
                    names.push(name);
                }
                if next == 0 {
                    break;
                }
                at += next as usize;
            }
        }
        names.sort();
        let held = Arc::new(Held { h: f.into(), id: (s.id.dev, s.id.ino) });
        Ok(names.into_iter().map(|n| (node.path.join(OsString::from_wide(&n)), Place { dir: held.clone(), name: n })).collect())
    }

    /// Something a file written anew would lose: other attributes than `CARRIED`, other data
    /// streams (the mark of the web among them), extended attributes. Fails closed.
    fn extra(f: &std::fs::File, attributes: u32) -> bool {
        if attributes & !CARRIED != 0 {
            return true;
        }
        // SAFETY: zeroes are a valid FILE_EA_INFORMATION and IO_STATUS_BLOCK, filled in by the call.
        let (mut ea, mut io): (FILE_EA_INFORMATION, IO_STATUS_BLOCK) = unsafe { (std::mem::zeroed(), std::mem::zeroed()) };
        // SAFETY: an open file, `ea` of the size given.
        let st = unsafe { NtQueryInformationFile(f.as_raw_handle() as _, &mut io, std::ptr::from_mut(&mut ea).cast(), std::mem::size_of::<FILE_EA_INFORMATION>() as u32, FileEaInformation) };
        // A file system that keeps none (STATUS_INVALID_PARAMETER, _NOT_SUPPORTED,
        // _INVALID_DEVICE_REQUEST) has none to lose; any other failure counts as some.
        if st < 0 && !matches!(st as u32, 0xC000_000D | 0xC000_00BB | 0xC000_0010) || st >= 0 && ea.EaSize != 0 {
            return true;
        }
        let mut buf = vec![0u64; 8 * 1024];
        // SAFETY: an open file, a buffer of the length given.
        if unsafe { GetFileInformationByHandleEx(f.as_raw_handle() as _, FileStreamInfo, buf.as_mut_ptr().cast(), (buf.len() * 8) as u32) } == 0 {
            // A file system with no streams at all (FAT) has none to lose.
            return !matches!(last().raw_os_error(), Some(1 | 38 | 50 | 87));
        }
        let base = buf.as_ptr().cast::<u8>();
        let mut at = 0usize;
        loop {
            if at + std::mem::size_of::<FILE_STREAM_INFO>() > buf.len() * 8 {
                return true;
            }
            // SAFETY: a record the call wrote, inside the buffer (checked above).
            let e = unsafe { base.add(at).cast::<FILE_STREAM_INFO>() };
            // SAFETY: as above.
            let (next, len) = unsafe { (std::ptr::addr_of!((*e).NextEntryOffset).read_unaligned(), std::ptr::addr_of!((*e).StreamNameLength).read_unaligned()) };
            let name_at = at + std::mem::offset_of!(FILE_STREAM_INFO, StreamName);
            if name_at + len as usize > buf.len() * 8 {
                return true;
            }
            // SAFETY: the name's bytes, inside the buffer.
            let name = unsafe { std::slice::from_raw_parts(base.add(name_at), len as usize) };
            let data: Vec<u8> = "::$DATA".encode_utf16().flat_map(u16::to_le_bytes).collect();
            if name != data.as_slice() {
                return true;
            }
            if next == 0 {
                return false;
            }
            at += next as usize;
        }
    }

    /// The owner and permissions (DACL) of `f`, to compare.
    fn security(f: &std::fs::File) -> std::io::Result<(PSID, Vec<u8>, PSECURITY_DESCRIPTOR, u16)> {
        let (mut owner, mut dacl, mut sd): (PSID, *mut ACL, PSECURITY_DESCRIPTOR) = (std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut());
        // SAFETY: an open handle with READ_CONTROL; the pointers point into `sd`, freed by the caller.
        let e = unsafe { GetSecurityInfo(f.as_raw_handle() as _, SE_FILE_OBJECT, OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION, &mut owner, std::ptr::null_mut(), &mut dacl, std::ptr::null_mut(), &mut sd) };
        if e != 0 {
            return Err(std::io::Error::from_raw_os_error(e as i32));
        }
        // SAFETY: a DACL inside `sd`, `AclSize` bytes long; a null one (everyone may) is empty.
        let bytes = if dacl.is_null() { vec![] } else { unsafe { std::slice::from_raw_parts(dacl.cast::<u8>(), (*dacl).AclSize as usize) }.to_vec() };
        // Whether the DACL is protected (inheritance turned off), from the descriptor's control.
        let (mut control, mut rev) = (0u16, 0u32);
        // SAFETY: the descriptor just got, and two values to fill.
        if unsafe { GetSecurityDescriptorControl(sd, &mut control, &mut rev) } == 0 {
            // SAFETY: the descriptor GetSecurityInfo gave, not used again.
            unsafe { LocalFree(sd) };
            return Err(last());
        }
        Ok((owner, bytes, sd, control & 0x1000))
    }

    /// Whether no one but this user, SYSTEM and Administrators may put anything in the open folder
    /// `f` or change who may, nor in what is made in it: by its owner and its DACL
    /// (`dacl_lets_none_in`). `f` is open with READ_CONTROL. What cannot be read counts as others.
    pub(super) fn only_mine(f: &std::fs::File) -> bool {
        use windows_sys::Win32::Security::{GetLengthSid, GetTokenInformation, TOKEN_QUERY, TOKEN_USER, TokenUser};
        use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
        // SAFETY: `sid` is a valid SID, which says its own length.
        let bytes = |sid: PSID| unsafe { std::slice::from_raw_parts(sid.cast::<u8>(), GetLengthSid(sid) as usize) }.to_vec();
        let mut token: HANDLE = std::ptr::null_mut();
        // SAFETY: this process's own token, opened to be read into `token`.
        if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
            return false;
        }
        // SAFETY: just opened, owned here.
        let token = unsafe { OwnedHandle::from_raw_handle(token as _) };
        let (mut buf, mut len) = (vec![0u64; 64], 0u32);
        // SAFETY: an open token, a buffer of the length given, aligned for a TOKEN_USER.
        if unsafe { GetTokenInformation(token.as_raw_handle() as _, TokenUser, buf.as_mut_ptr().cast(), (buf.len() * 8) as u32, &mut len) } == 0 {
            return false;
        }
        // SAFETY: the TOKEN_USER the call wrote, whose SID lies in the same buffer.
        let me = bytes(unsafe { (*buf.as_ptr().cast::<TOKEN_USER>()).User.Sid });
        let Ok((owner, dacl, sd, _)) = security(f) else { return false };
        let owner = if owner.is_null() { vec![] } else { bytes(owner) };
        // SAFETY: the descriptor GetSecurityInfo gave, freed once; nothing of it is used after.
        unsafe { LocalFree(sd) };
        dacl_lets_none_in(&owner, &dacl, &me)
    }

    /// The file's access rules (its DACL, and whether it is protected from its folder's), with the
    /// descriptor they lie in, freed on drop.
    struct Rules(Vec<u8>, u16, PSECURITY_DESCRIPTOR);

    impl Rules {
        /// Of the file at `p`, read with the right to read them alone.
        fn of(p: &Path) -> std::io::Result<Rules> {
            security(&with_access(p, READ_CONTROL)?).map(|(_, dacl, sd, protected)| Rules(dacl, protected, sd))
        }

        /// Set on `p` as they are, what it inherits not worked out anew, and read again: whether it
        /// now has them.
        fn give(&self, p: &Path) -> bool {
            use windows_sys::Win32::Security::{SE_DACL_AUTO_INHERIT_REQ, SetKernelObjectSecurity, SetSecurityDescriptorControl};
            let Ok(f) = with_access(p, READ_CONTROL | WRITE_DAC) else { return false };
            // SAFETY: an open handle with WRITE_DAC and a descriptor not freed yet, in which the mark
            // that its entries are inherited is asked to be kept.
            let set = unsafe {
                SetSecurityDescriptorControl(self.2, SE_DACL_AUTO_INHERIT_REQ, SE_DACL_AUTO_INHERIT_REQ);
                SetKernelObjectSecurity(f.as_raw_handle() as _, DACL_SECURITY_INFORMATION, self.2) != 0
            };
            set && Rules::of(p).is_ok_and(|r| r == *self)
        }

        /// Its owner's alone.
        fn owners() -> std::io::Result<Rules> {
            use windows_sys::Win32::Security::Authorization::{ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1};
            use windows_sys::Win32::Security::GetSecurityDescriptorDacl;
            let text: Vec<u16> = "D:P(A;;FA;;;OW)\0".encode_utf16().collect();
            let mut sd: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
            // SAFETY: a NUL-ended text and a place for the descriptor made of it.
            if unsafe { ConvertStringSecurityDescriptorToSecurityDescriptorW(text.as_ptr(), SDDL_REVISION_1, &mut sd, std::ptr::null_mut()) } == 0 {
                return Err(last());
            }
            let mut rules = Rules(vec![], 0x1000, sd);
            let (mut there, mut given, mut dacl) = (0, 0, std::ptr::null_mut::<ACL>());
            // SAFETY: the descriptor just made, and its DACL inside it, `AclSize` bytes long.
            unsafe {
                if GetSecurityDescriptorDacl(sd, &mut there, &mut dacl, &mut given) == 0 || dacl.is_null() {
                    return Err(last());
                }
                rules.0 = std::slice::from_raw_parts(dacl.cast::<u8>(), (*dacl).AclSize as usize).to_vec();
            }
            Ok(rules)
        }
    }

    impl PartialEq for Rules {
        fn eq(&self, other: &Self) -> bool {
            (&self.0, self.1) == (&other.0, other.1)
        }
    }

    impl Drop for Rules {
        fn drop(&mut self) {
            // SAFETY: the descriptor the system gave, freed once.
            unsafe { LocalFree(self.2) };
        }
    }

    const WRITE_DAC: u32 = 0x4_0000;

    fn with_access(p: &Path, access: u32) -> std::io::Result<std::fs::File> {
        std::fs::OpenOptions::new().access_mode(access).open(p)
    }

    /// `new`, empty yet, made its owner's alone when its rules, from its folder, are not those of
    /// `old`, which it is to replace, and `old`'s can be set there and read back. Where they cannot
    /// (no right to, a share that makes rules up from Unix modes, a disk without any), it keeps
    /// its folder's.
    pub(crate) fn close_for(old: &Path, new: &Path) {
        let (Ok(had), Ok(now), Ok(owners)) = (Rules::of(old), Rules::of(new), Rules::owners()) else { return };
        if had != now && !(had.give(new) && owners.give(new)) {
            now.give(new);
        }
    }

    /// `new`, whole now, with the rules of `old` if `close_for` closed it. An error when they were
    /// taken then and are not now.
    pub(crate) fn give_rules(old: &Path, new: &Path) -> std::io::Result<()> {
        let (Ok(now), Ok(owners)) = (Rules::of(new), Rules::owners()) else { return Ok(()) };
        if now != owners || Rules::of(old)?.give(new) { Ok(()) } else { Err(std::io::ErrorKind::PermissionDenied.into()) }
    }

    /// Whether `new` has the very owner and permissions `old` has: a file written anew must not
    /// be opened to others, or given to another owner.
    fn same_security(old: &std::fs::File, new: &std::fs::File) -> bool {
        let (a, b) = (security(old), security(new));
        // SAFETY: two SIDs inside their descriptors, still held.
        let same = matches!((&a, &b), (Ok(a), Ok(b)) if !a.0.is_null() && !b.0.is_null() && unsafe { EqualSid(a.0, b.0) } != 0 && a.1 == b.1 && !a.1.is_empty() && a.3 == b.3);
        // SAFETY: each descriptor GetSecurityInfo gave, freed once.
        for sd in [a, b].into_iter().flatten() {
            unsafe { LocalFree(sd.2) };
        }
        same
    }

    /// Whether the folder `dir` is on a local disk that NTFS or ReFS keeps, where an open relative
    /// to a handle stays one. Fails closed: anything not known to be so is not.
    pub(super) fn local_disk(dir: HANDLE) -> bool {
        let (st, dev, remote, fs) = disk(dir);
        // FILE_DEVICE_DISK and not FILE_REMOTE_DEVICE (a network redirector's volume is neither),
        // no network protocol answering for it, and a file system known to open by handle
        // (never FUSE's or Dokan's, whatever else they say). FILE_DEVICE_SECURE_OPEN is no test:
        // a local NTFS volume does not report it (0x20020 on GitHub's Windows runner).
        st >= 0 && dev[0] == 0x07 && dev[1] & 0x10 == 0 && !remote && (fs == "NTFS" || fs == "ReFS")
    }

    /// What `local_disk` goes by: the device query's status, its device type and
    /// characteristics, whether a network protocol answers, and the file system's name.
    fn disk(dir: HANDLE) -> (i32, [u32; 2], bool, String) {
        // FILE_FS_DEVICE_INFORMATION: device type, characteristics.
        let mut dev = [0u32; 2];
        // SAFETY: zeroes are a valid IO_STATUS_BLOCK.
        let mut io: IO_STATUS_BLOCK = unsafe { std::mem::zeroed() };
        // SAFETY: the held folder, `dev` of the size given.
        let st = unsafe { NtQueryVolumeInformationFile(dir, &mut io, dev.as_mut_ptr().cast(), 8, FileFsDeviceInformation) };
        // SAFETY: zeroes are a valid FILE_REMOTE_PROTOCOL_INFO, which the call fills in.
        let mut info: FILE_REMOTE_PROTOCOL_INFO = unsafe { std::mem::zeroed() };
        // SAFETY: the held folder, `info` of the size given; it succeeds only on a network share.
        let remote = unsafe { GetFileInformationByHandleEx(dir, FileRemoteProtocolInfo, std::ptr::from_mut(&mut info).cast(), std::mem::size_of::<FILE_REMOTE_PROTOCOL_INFO>() as u32) } != 0;
        let mut fs = [0u16; 64];
        // SAFETY: the held folder, and a buffer for the file system's name of the length given.
        let named = unsafe { GetVolumeInformationByHandleW(dir, std::ptr::null_mut(), 0, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), fs.as_mut_ptr(), fs.len() as u32) } != 0;
        let fs = if named { String::from_utf16_lossy(&fs[..fs.iter().position(|&c| c == 0).unwrap_or(fs.len())]) } else { String::new() };
        (st, dev, remote, fs)
    }

    #[cfg(test)]
    #[test]
    fn the_temp_folder_is_a_local_disk() {
        let held = open_dir(&std::env::temp_dir()).unwrap();
        let h = held.h.as_raw_handle() as HANDLE;
        assert!(local_disk(h), "{:x?}", disk(h));
    }

    impl Place {
        /// The folder `path` is in, opened again (for undo) and checked to be the folder `dir`.
        pub fn reopen(path: &Path, dir: (u64, u128)) -> std::io::Result<Place> {
            let (parent, name) = split(path)?;
            let held = open_dir(parent)?;
            if held.id != dir {
                return Err(changed());
            }
            Ok(Place { dir: Arc::new(held), name })
        }

        pub fn dir_id(&self) -> (u64, u128) {
            self.dir.id
        }

        fn open_in(&self, access: u32, disposition: u32, options: u32, share: u32) -> std::io::Result<std::fs::File> {
            open_in(self.dir.h.as_raw_handle() as _, &self.name, access, disposition, options, share)
        }

        /// The entry as it is now, opened in its folder, never through a link.
        pub fn stat(&self) -> std::io::Result<Stat> {
            stat_of(&self.open_in(READ_ATTRIBUTES, FILE_OPEN, 0, SHARE_ALL)?)
        }

        /// The entry opened to read in its folder, as itself (a link is opened as the link), and
        /// checked through that handle to be `want` exactly and a file or folder.
        pub fn open(&self, want: Id) -> std::io::Result<(std::fs::File, Stat)> {
            self.open_with(want, GENERIC_READ | READ_ATTRIBUTES)
        }

        /// As `open`, to change its attributes and times, not to read.
        pub fn open_to_change(&self, want: Id) -> std::io::Result<(std::fs::File, Stat)> {
            self.open_with(want, READ_ATTRIBUTES | WRITE_ATTRIBUTES)
        }

        fn open_with(&self, want: Id, access: u32) -> std::io::Result<(std::fs::File, Stat)> {
            let f = self.open_in(access, FILE_OPEN, 0, SHARE_ALL).map_err(|e| if e.kind() == std::io::ErrorKind::PermissionDenied { other(t!("pinned.no_open")) } else { e })?;
            let s = stat_of(&f)?;
            match s.kind {
                Kind::Link => return Err(other(t!("pinned.link"))),
                Kind::Other => return Err(other(t!("pinned.special"))),
                _ => {}
            }
            if s.id != want {
                return Err(changed());
            }
            Ok((f, s))
        }

        /// The file written anew with `bytes`: a new file beside it, made in the same held folder
        /// (never one that is there, never through a link), with the old file's owner and
        /// permissions (else not written), its attributes and creation time, filled, flushed and
        /// renamed over it in that folder (`FileRenameInformation` relative to the folder's
        /// handle). Only while the name is still `want` exactly (a plain file with no other hard
        /// links). What it is now, for undo.
        pub fn rewrite(&self, want: &Stat, bytes: &[u8]) -> std::io::Result<Id> {
            self.rewrite_from(want, &mut &bytes[..], true, &|| Ok(()))
        }

        /// As `rewrite`, the new content read from `from` (a proposed change kept aside). `exact`:
        /// its ctime must not have moved by the last look either (a caller that then compares the
        /// content and comes again, `replace::rewrite_same`); else a file whose ctime moved is
        /// looked at for what it was given meanwhile that a file written anew would lose. `may` is
        /// asked when the new file is whole: an error (the user's Esc) leaves the old one.
        pub fn rewrite_from(&self, want: &Stat, from: &mut dyn std::io::Read, exact: bool, may: &dyn Fn() -> std::io::Result<()>) -> std::io::Result<Id> {
            // First exactly `want`, its size and time of last write too (a coarse clock, OpenBSD's 10
            // ms, leaves the ctime of a write made in the tick of its last change as it was); right
            // before the rename still the same file, not written or
            // given other attributes meanwhile (`untouched`).
            let check = |s: Stat, old: Option<&Stat>| -> std::io::Result<Stat> {
                match s.kind {
                    Kind::Link => return Err(other(t!("pinned.link"))),
                    Kind::Other => return Err(other(t!("pinned.special"))),
                    _ => {}
                }
                if s.kind != Kind::File || !old.map_or(s.id == want.id && untouched(want, &s), |o| untouched(o, &s) && (!exact || s.id == o.id)) {
                    return Err(changed());
                }
                if s.nlink > 1 {
                    return Err(other(t!("pinned.hard_link")));
                }
                Ok(s)
            };
            let seen = check(self.stat()?, None)?;
            // Only on a local NTFS or ReFS disk: a network share's server, or a file system in user
            // mode (WinFsp, Dokan), opens by path and could follow a junction swapped in there.
            if !local_disk(self.dir.h.as_raw_handle() as _) {
                return Err(other(t!("pinned.remote")));
            }
            let old = self.open_in(READ_CONTROL | READ_ATTRIBUTES, FILE_OPEN, FILE_NON_DIRECTORY_FILE, SHARE_ALL)?;
            if stat_of(&old)?.id != want.id {
                return Err(changed());
            }
            let was = basic(&old)?;
            if extra(&old, was.FileAttributes) {
                return Err(other(t!("pinned.extra")));
            }
            let dir = self.dir.h.as_raw_handle() as HANDLE;
            // A name of its own (process, time), short whatever the file's name.
            let stem: String = String::from_utf16_lossy(&self.name).chars().filter(|c| !matches!(c, '\\' | '/' | ':')).take(40).collect();
            let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.subsec_nanos()).unwrap_or(0);
            let tmp: Vec<u16> = format!(".{stem}.coxswain-{}-{nanos}.tmp", crate::spill::run()).encode_utf16().collect();
            // A new file only, shared with no one while it is made.
            let mut f = open_in(dir, &tmp, GENERIC_WRITE | READ_ATTRIBUTES | DELETE | READ_CONTROL, FILE_CREATE, FILE_NON_DIRECTORY_FILE, 0)?;
            // The folder's inherited permissions would open it to others the old file was closed
            // to, or the old file is someone else's: then it is not written at all.
            let same = same_security(&old, &f);
            // Closed before the rename, which an open old file would stop.
            drop(old);
            let done = (|| {
                if !same {
                    return Err(other(t!("pinned.extra")));
                }
                std::io::copy(from, &mut f)?;
                // Its attributes and creation time as the old file has them; times of 0 are
                // left as they are.
                let info = FILE_BASIC_INFO { CreationTime: was.CreationTime, LastAccessTime: 0, LastWriteTime: 0, ChangeTime: 0, FileAttributes: if was.FileAttributes & CARRIED == 0 { 0x80 } else { was.FileAttributes & CARRIED } };
                // SAFETY: the file just made, `info` of the size given.
                if unsafe { SetFileInformationByHandle(f.as_raw_handle() as _, FileBasicInfo, std::ptr::from_ref(&info).cast(), std::mem::size_of::<FILE_BASIC_INFO>() as u32) } == 0 {
                    return Err(last());
                }
                f.sync_all()?;
                #[cfg(test)]
                meanwhile("rename");
                may()?;
                // Still the file the plan saw, right before it is replaced. Opened to read and
                // shared with no writer, from here to the rename: NTFS may bring the time of
                // last write up to date only when the writer closes the file, so one that has it
                // open to write stops this (a sharing violation), one that closed it shows in
                // the time, and none can start. Not told: a writer through a mapping of the
                // file whose handle is closed already.
                let look = || -> std::io::Result<std::fs::File> {
                    let still = self.open_in(GENERIC_READ | READ_ATTRIBUTES, FILE_OPEN, FILE_NON_DIRECTORY_FILE, FILE_SHARE_READ | FILE_SHARE_DELETE)?;
                    let now = check(stat_of(&still)?, Some(&seen))?;
                    // Its change time moved: by itself, or with permissions, attributes or a stream
                    // it was given, which a file written anew would lose.
                    if now.id != seen.id {
                        let attributes = basic(&still)?.FileAttributes;
                        if attributes != was.FileAttributes || extra(&still, attributes) || !same_security(&still, &f) {
                            return Err(other(t!("pinned.extra")));
                        }
                    }
                    Ok(still)
                };
                let mut still = Some(look()?);
                // FILE_RENAME_INFORMATION: replace, in the held folder, under the old name.
                let head = std::mem::offset_of!(FILE_RENAME_INFO, FileName);
                let size = head + self.name.len() * 2;
                let mut buf = vec![0u64; size.div_ceil(8) + 1];
                // SAFETY: the buffer holds the struct and the name (sized above), aligned for it.
                unsafe {
                    let r = buf.as_mut_ptr().cast::<FILE_RENAME_INFO>();
                    (*r).RootDirectory = dir;
                    (*r).FileNameLength = (self.name.len() * 2) as u32;
                    std::ptr::copy_nonoverlapping(self.name.as_ptr(), buf.as_mut_ptr().cast::<u8>().add(head).cast::<u16>(), self.name.len());
                }
                let rename = |buf: &mut [u64], class: i32, flags: u32| -> i32 {
                    // SAFETY: as above; Flags overlays ReplaceIfExists (its low byte).
                    unsafe { (*buf.as_mut_ptr().cast::<FILE_RENAME_INFO>()).Anonymous.Flags = flags };
                    // SAFETY: zeroes are a valid IO_STATUS_BLOCK.
                    let mut io: IO_STATUS_BLOCK = unsafe { std::mem::zeroed() };
                    // SAFETY: the file just made (opened with DELETE), the rename record of the size given.
                    // Never shorter than the record itself (a one-letter name).
                    unsafe { NtSetInformationFile(f.as_raw_handle() as _, &mut io, buf.as_ptr().cast(), size.max(std::mem::size_of::<FILE_RENAME_INFO>()) as u32, class) }
                };
                // POSIX semantics first (FILE_RENAME_REPLACE_IF_EXISTS | FILE_RENAME_POSIX_SEMANTICS):
                // the old file goes even while a scanner, or `still` here, holds it open.
                #[cfg(test)]
                let posix = !NO_POSIX.get();
                #[cfg(not(test))]
                let posix = true;
                if posix && rename(&mut buf, 65, 0x1 | 0x2) >= 0 {
                    return Ok(());
                }
                // An older Windows or a file system that lacks it, or refused it for our own handle:
                // once more by the plain rename that replaces, with that handle let go. The file is
                // looked at again between the two.
                drop(still.take());
                #[cfg(test)]
                meanwhile("plain");
                drop(look()?);
                let st = rename(&mut buf, FileRenameInformation, 0x1);
                if st < 0 { Err(nt(st)) } else { Ok(()) }
            })();
            if let Err(e) = done {
                // Deleted through its own handle, never by name.
                let gone = FILE_DISPOSITION_INFO { DeleteFile: 1 };
                // SAFETY: the file just made, opened with DELETE.
                unsafe { SetFileInformationByHandle(f.as_raw_handle() as _, FileDispositionInfo, std::ptr::from_ref(&gone).cast(), std::mem::size_of::<FILE_DISPOSITION_INFO>() as u32) };
                return Err(e);
            }
            #[cfg(test)]
            meanwhile("renamed");
            // Written: what it is now, for undo; never an error here, which would cost the kept
            // copy its undo. One not to be told is recorded with no number and no time; undo then
            // goes by its content alone.
            let told = stat_of(&f).ok();
            #[cfg(test)]
            let told = told.filter(|_| !UNTOLD.take());
            Ok(told.map_or(Id::untold(want.id.dev), |s| s.id))
        }
    }
}

/// For tests: `link` made a link to the folder `target`: a symbolic link, on Windows a junction
/// (which needs no right of its own).
#[cfg(test)]
pub(crate) fn link_dir(target: &Path, link: &Path) {
    #[cfg(unix)]
    std::os::unix::fs::symlink(target, link).unwrap();
    #[cfg(windows)]
    assert!(std::process::Command::new("cmd").arg("/C").arg("mklink").arg("/J").arg(link).arg(target).output().unwrap().status.success());
}

/// For tests: an extended attribute of the user's given to `path`; false where this system or disk
/// keeps none, or no test does it here.
#[cfg(all(test, unix))]
pub(crate) fn give_attribute(path: &Path) -> bool {
    let p = std::ffi::CString::new(path.as_os_str().as_encoded_bytes()).unwrap();
    #[cfg(target_os = "linux")]
    // SAFETY: NUL-terminated path and name, a value of the length given.
    return unsafe { libc::setxattr(p.as_ptr(), c"user.coxswain-test".as_ptr(), b"x".as_ptr().cast(), 1, 0) } == 0;
    #[cfg(target_os = "freebsd")]
    // SAFETY: as above.
    return unsafe { libc::extattr_set_file(p.as_ptr(), libc::EXTATTR_NAMESPACE_USER, c"coxswain-test".as_ptr(), b"x".as_ptr().cast(), 1) } == 1;
    #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
    {
        let _ = p;
        false
    }
}

/// For tests: another program writes the file in place, its time of last write another however
/// coarse the clock.
#[cfg(test)]
pub(crate) fn written_in_place(path: &Path, text: &str) {
    std::fs::write(path, text).unwrap();
    std::fs::File::options().write(true).open(path).unwrap().set_modified(std::time::UNIX_EPOCH).unwrap();
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Who a folder's DACL on Windows lets do more than read: this user, SYSTEM, Administrators
    /// and, in what is handed down, the one who makes a file are none of the others; anything not
    /// understood is.
    #[test]
    fn a_dacl_that_lets_others_in_is_seen() {
        let sid = |auth: u8, sub: &[u32]| [&[1, sub.len() as u8, 0, 0, 0, 0, 0, auth][..], &sub.iter().flat_map(|s| s.to_le_bytes()).collect::<Vec<_>>()].concat();
        let ace = |kind: u8, flags: u8, rights: u32, sid: &[u8]| [&[kind, flags][..], &(8 + sid.len() as u16).to_le_bytes(), &rights.to_le_bytes(), sid].concat();
        let acl = |aces: &[Vec<u8>]| {
            let all = aces.concat();
            [&[2, 0][..], &(8 + all.len() as u16).to_le_bytes(), &(aces.len() as u16).to_le_bytes(), &[0, 0], &all].concat()
        };
        let (me, other) = (sid(5, &[21, 1, 2, 3, 1001]), sid(5, &[21, 1, 2, 3, 1002]));
        let (system, admins, everyone, creator) = (sid(5, &[18]), sid(5, &[32, 544]), sid(1, &[0]), sid(3, &[0]));
        let (all, read) = (0x001F_01FF, 0x0012_00A9);
        let good = acl(&[ace(0, 3, all, &me), ace(0, 3, all, &system), ace(0, 3, all, &admins), ace(0, 0xB, all, &creator), ace(0, 3, read, &everyone), ace(1, 0, all, &other)]);
        for owner in [&me, &system, &admins] {
            assert!(dacl_lets_none_in(owner, &good, &me));
        }
        assert!(!dacl_lets_none_in(&other, &good, &me) && !dacl_lets_none_in(&[], &good, &me) && !dacl_lets_none_in(&[], &good, &[]));
        // Adding a file (2) or a folder (4), taking out (0x40), another DACL or owner, all of it.
        for rights in [2, 4, 0x40, 0x4_0000, 0x8_0000, 0x1_0000, 0x1000_0000, 0x4000_0000, all] {
            assert!(!dacl_lets_none_in(&me, &acl(&[ace(0, 3, all, &me), ace(0, 0, rights, &everyone)]), &me), "{rights:x}");
        }
        // Only handed down, to what is made in it.
        assert!(!dacl_lets_none_in(&me, &acl(&[ace(0, 0xB, all, &other)]), &me));
        // The owner's own rights, and the group of whoever makes a file: not known, so others.
        for sid in [sid(3, &[4]), sid(3, &[1])] {
            assert!(!dacl_lets_none_in(&me, &acl(&[ace(0, 0xB, all, &sid)]), &me));
        }
        assert!(dacl_lets_none_in(&me, &acl(&[ace(0, 0xB, 0x1000_0000, &me)]), &me));
        // An entry of another kind, no DACL at all, and every way of one cut short.
        assert!(!dacl_lets_none_in(&me, &acl(&[ace(9, 0, read, &me)]), &me));
        assert!(!dacl_lets_none_in(&me, &[], &me));
        for n in 0..good.len() {
            assert!(!dacl_lets_none_in(&me, &good[..n], &me), "{n}");
        }
        // One whose entry says it has no length does not hang.
        assert!(!dacl_lets_none_in(&me, &[2, 0, 16, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0], &me));
    }

    fn plan(roots: &[PathBuf], recursive: bool, mut want: impl FnMut(&Node) -> bool) -> (Set, Said) {
        let (stop, mut said, mut set) = (AtomicBool::new(false), Said::default(), Set::default());
        walk(roots, &Walk { recursive, ..Default::default() }, &stop, &mut said, |n| {
            if want(n) {
                set.add(n);
            }
            true
        });
        (set, said)
    }

    fn run(roots: &[PathBuf], set: &Set) -> (Vec<PathBuf>, Said) {
        let (stop, mut said, mut seen) = (AtomicBool::new(false), Said::default(), vec![]);
        walk(roots, &Walk { recursive: true, only: Some(set), ..Default::default() }, &stop, &mut said, |n| {
            seen.push(n.path.clone());
            true
        });
        (seen, said)
    }

    fn files(n: &Node) -> bool {
        n.stat.kind == Kind::File
    }

    /// A later birth time tells a file that got a deleted one's number, only where both sides
    /// know it; an earlier one (pulled back with its time of last write) does not. It is no part
    /// of `same_file`, `==` or the hash: a key made without it is the same key.
    #[test]
    fn a_later_birth_time_tells_a_new_file_only_where_both_know_it() {
        use std::hash::BuildHasher;
        let id = |born| Id { dev: 1, ino: 2, ctime: (3, 4), born };
        let (old, reused) = (id(Some((10, 0))), id(Some((20, 0))));
        assert!(reused.made_after(&old) && id(Some((10, 1))).made_after(&old));
        assert!(!old.made_after(&reused) && !old.made_after(&old));
        assert!(!id(None).made_after(&old) && !reused.made_after(&id(None)) && !id(None).made_after(&id(None)));
        assert!(old.same_file(&reused) && !old.same_file(&Id { ino: 3, ..old }));
        let h = std::collections::hash_map::RandomState::new();
        assert!(old == reused && old == id(None) && h.hash_one(old) == h.hash_one(id(None)));
    }

    /// A history saved before birth time was kept still loads, and one saved where it is unknown
    /// has no field for it.
    #[test]
    fn an_id_saved_without_birth_time_still_loads() {
        let pin: Pin = serde_json::from_str(r#"{"dir":[1,2],"file":{"dev":1,"ino":5,"ctime":[3,4]},"sum":"s"}"#).unwrap();
        assert_eq!(pin.file.born, None);
        let now = Id { dev: 1, ino: 5, ctime: (9, 9), born: Some((7, 8)) };
        assert!(now.same_file(&pin.file) && !now.made_after(&pin.file));
        assert!(!serde_json::to_string(&pin).unwrap().contains("born"));
        let id = Id { born: Some((7, 8)), ..pin.file };
        assert_eq!(serde_json::from_str::<Id>(&serde_json::to_string(&id).unwrap()).unwrap().born, Some((7, 8)));
    }

    /// Linux: `statx` describes an entry as `fstatat` and `fstat` do, and where it is not there,
    /// they describe it, with no birth time.
    #[cfg(target_os = "linux")]
    #[test]
    fn statx_describes_an_entry_as_fstatat_does_and_fstatat_stands_in() {
        use std::os::fd::AsRawFd;
        let d = crate::fs::Scratch::named("pinned-statx");
        let a = d.join("a");
        std::fs::write(&a, "abc").unwrap();
        let p = place(&a).unwrap();
        let (fd, name) = p.at();
        let f = std::fs::File::open(&a).unwrap();
        let same = |x: &Stat, y: &Stat| {
            assert_eq!((x.id.dev, x.id.ino, x.id.ctime, x.kind, x.mode, x.nlink, x.uid, x.gid, x.size, x.modified, x.accessed, x.flags), (y.id.dev, y.id.ino, y.id.ctime, y.kind, y.mode, y.nlink, y.uid, y.gid, y.size, y.modified, y.accessed, y.flags));
        };
        // Where a filter refuses `statx` (a container), there is nothing to compare.
        let Some(by_x) = imp::statx(fd, name, libc::AT_SYMLINK_NOFOLLOW) else { return };
        let by_x = by_x.unwrap();
        same(&by_x, &imp::plain_stat_at(fd, name).unwrap());
        let by_fx = imp::statx(f.as_raw_fd(), c"", libc::AT_EMPTY_PATH).expect("statx told the entry, so the handle too").unwrap();
        same(&by_fx, &imp::plain_fstat(f.as_raw_fd()).unwrap());
        same(&by_x, &by_fx);
        imp::NO_STATX_HERE.set(true);
        let (plain, fplain) = (p.stat().unwrap(), stat_of(&f).unwrap());
        imp::NO_STATX_HERE.set(false);
        same(&plain, &by_x);
        same(&fplain, &by_x);
        assert!(plain.id.born.is_none() && fplain.id.born.is_none());
        assert!(imp::statx(fd, c"missing", libc::AT_SYMLINK_NOFOLLOW).is_some_and(|r| r.is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)));
    }

    /// An entry as described here is the one the standard library describes, its birth time
    /// too where both tell it (Linux by `statx`, the BSDs and macOS by `stat`).
    #[cfg(unix)]
    #[test]
    fn an_entry_is_described_as_the_system_describes_it() {
        use std::os::unix::fs::MetadataExt;
        let d = crate::fs::Scratch::named("pinned-born");
        let a = d.join("a");
        std::fs::write(&a, "abc").unwrap();
        for path in [&a, &d.to_path_buf()] {
            let m = std::fs::symlink_metadata(path).unwrap();
            let s = place(path).unwrap().stat().unwrap();
            let f = stat_of(&std::fs::File::open(path).unwrap()).unwrap();
            for s in [s, f] {
                assert_eq!((s.id.dev, s.id.ino, s.id.ctime), (m.dev(), u128::from(m.ino()), (m.ctime(), m.ctime_nsec() as u32)));
                assert_eq!((s.mode, s.nlink, s.uid, s.gid, s.size), (m.mode() & 0o7777, m.nlink(), m.uid(), m.gid(), m.size()));
                assert_eq!((s.modified, s.accessed.0), ((m.mtime(), m.mtime_nsec() as u32), m.atime()));
                if let (Some(b), Ok(c)) = (s.id.born, m.created()) {
                    let c = c.duration_since(std::time::UNIX_EPOCH).unwrap();
                    assert_eq!(b, (c.as_secs() as i64, c.subsec_nanos()));
                }
            }
        }
    }

    #[test]
    fn the_marked_entries_are_met_and_only_unchanged() {
        let d = crate::fs::Scratch::named("pinned-roots");
        std::fs::create_dir(d.join("sub")).unwrap();
        std::fs::write(d.join("sub/f"), "x").unwrap();
        std::fs::write(d.join("g"), "x").unwrap();
        let roots = [d.join("g"), d.join("sub")];
        let (set, said) = plan(&roots, false, |_| true);
        assert_eq!((set.len(), said.lines.len()), (2, 0));
        assert_eq!(run(&roots, &set).0.len(), 2);
        let (set, said) = plan(&[d.to_path_buf()], true, files);
        assert_eq!((set.len(), said.lines.len()), (2, 0));
    }

    #[test]
    fn the_run_meets_only_what_the_plan_saw() {
        let d = crate::fs::Scratch::named("pinned-1");
        std::fs::create_dir_all(d.join("a/b")).unwrap();
        std::fs::write(d.join("a/b/f"), "x").unwrap();
        std::fs::write(d.join("a/g"), "x").unwrap();
        std::fs::write(d.join("h"), "x").unwrap();
        let (set, said) = plan(&[d.to_path_buf()], true, files);
        assert_eq!((set.len(), said.lines.len()), (3, 0));
        let (seen, _) = run(&[d.to_path_buf()], &set);
        assert_eq!(seen.len(), 3);
    }

    /// Time enough for a file system's timestamps (a tick of the clock) to move on.
    fn tick() {
        std::thread::sleep(std::time::Duration::from_millis(30));
    }

    #[test]
    fn what_changed_since_the_plan_is_not_met() {
        let d = crate::fs::Scratch::named("pinned-1b");
        std::fs::create_dir_all(d.join("a/b")).unwrap();
        std::fs::write(d.join("a/b/f"), "x").unwrap();
        std::fs::write(d.join("a/g"), "x").unwrap();
        std::fs::write(d.join("h"), "x").unwrap();
        // A file added later is not met; a file written meanwhile is not met either.
        std::fs::write(d.join("a/new"), "x").unwrap();
        let (set, _) = plan(&[d.to_path_buf()], true, files);
        tick();
        std::fs::write(d.join("h"), "changed").unwrap();
        std::fs::write(d.join("a/later"), "x").unwrap();
        let (seen, _) = run(&[d.to_path_buf()], &set);
        // `a` changed (a name came in): nothing under it is met; `h` was written.
        assert!(seen.is_empty(), "{seen:?}");
    }

    #[test]
    fn a_folder_swapped_for_a_link_after_the_plan_leads_nowhere() {
        let (d, out) = (crate::fs::Scratch::named("pinned-swap"), crate::fs::Scratch::named("pinned-swap-out"));
        std::fs::create_dir(d.join("sub")).unwrap();
        std::fs::write(d.join("sub/f"), "x").unwrap();
        std::fs::write(out.join("f"), "x").unwrap();
        let (set, _) = plan(&[d.to_path_buf()], true, files);
        std::fs::rename(d.join("sub"), d.join("moved")).unwrap();
        link_dir(&out, &d.join("sub"));
        let (seen, _) = run(&[d.to_path_buf()], &set);
        assert!(seen.is_empty(), "{seen:?}");
        // The root itself swapped: passed over.
        let (set, _) = plan(&[d.join("moved")], true, files);
        std::fs::rename(d.join("moved"), d.join("moved2")).unwrap();
        link_dir(&out, &d.join("moved"));
        let (seen, _) = run(&[d.join("moved")], &set);
        assert!(seen.is_empty(), "{seen:?}");
    }

    #[test]
    fn a_folder_renamed_in_after_the_plan_is_not_gone_into() {
        let (d, out) = (crate::fs::Scratch::named("pinned-in"), crate::fs::Scratch::named("pinned-in-out"));
        std::fs::create_dir(d.join("sub")).unwrap();
        std::fs::write(d.join("sub/f"), "x").unwrap();
        std::fs::create_dir(out.join("sub")).unwrap();
        std::fs::write(out.join("sub/f"), "x").unwrap();
        // Only `sub/f` planned; its folder then swapped for another of the same name.
        let (set, _) = plan(&[d.join("sub")], true, files);
        std::fs::rename(d.join("sub"), out.join("old")).unwrap();
        std::fs::rename(out.join("sub"), d.join("sub")).unwrap();
        let (seen, _) = run(&[d.join("sub")], &set);
        assert!(seen.is_empty(), "{seen:?}");
    }

    #[test]
    fn a_folder_swapped_between_listing_and_opening_is_refused() {
        let (d, out) = (crate::fs::Scratch::named("pinned-race"), crate::fs::Scratch::named("pinned-race-out"));
        std::fs::create_dir(d.join("sub")).unwrap();
        std::fs::create_dir(out.join("sub")).unwrap();
        std::fs::write(out.join("sub/secret"), "x").unwrap();
        let (stop, mut said, mut seen) = (AtomicBool::new(false), Said::default(), vec![]);
        let mut swapped = false;
        walk(&[d.to_path_buf()], &Walk { recursive: true, ..Default::default() }, &stop, &mut said, |n| {
            seen.push(n.path.clone());
            // Swapped right after it was looked at, before it is gone into.
            if n.path.ends_with("sub") && !swapped {
                std::fs::rename(d.join("sub"), d.join("gone")).unwrap();
                std::fs::rename(out.join("sub"), d.join("sub")).unwrap();
                swapped = true;
            }
            true
        });
        assert!(!seen.iter().any(|p| p.ends_with("secret")), "{seen:?}");
        assert_eq!(said.lines.len(), 1, "{said:?}");
        // A link (on Windows a junction) swapped in at that moment: never gone into.
        let (stop, mut said, mut seen) = (AtomicBool::new(false), Said::default(), vec![]);
        let d = crate::fs::Scratch::named("pinned-race-2");
        std::fs::write(out.join("secret"), "x").unwrap();
        std::fs::create_dir(d.join("sub2")).unwrap();
        let mut swapped = false;
        walk(&[d.to_path_buf()], &Walk { recursive: true, ..Default::default() }, &stop, &mut said, |n| {
            seen.push(n.path.clone());
            if n.path.ends_with("sub2") && !swapped {
                std::fs::remove_dir(d.join("sub2")).unwrap();
                link_dir(&out, &d.join("sub2"));
                swapped = true;
            }
            true
        });
        assert!(swapped && !seen.iter().any(|p| p.ends_with("secret")), "{seen:?}");
        assert_eq!(said.lines.len(), 1, "{said:?}");
    }

    #[test]
    fn links_are_met_as_links_and_never_opened_or_gone_into() {
        let (d, out) = (crate::fs::Scratch::named("pinned-links"), crate::fs::Scratch::named("pinned-links-out"));
        std::fs::write(out.join("secret"), "x").unwrap();
        link_dir(&out, &d.join("j"));
        std::fs::write(d.join("f"), "x").unwrap();
        let (stop, mut said, mut met) = (AtomicBool::new(false), Said::default(), vec![]);
        walk(&[d.to_path_buf()], &Walk { recursive: true, ..Default::default() }, &stop, &mut said, |n| {
            met.push((n.path.file_name().unwrap().to_string_lossy().into_owned(), n.stat.kind, n.open().is_ok()));
            true
        });
        met.retain(|m| m.0 != d.file_name().unwrap().to_string_lossy());
        met.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(met, [("f".to_string(), Kind::File, true), ("j".to_string(), Kind::Link, false)]);
        // A file's name swapped for a link after the plan: not met.
        let (set, _) = plan(&[d.join("f")], false, files);
        std::fs::remove_file(d.join("f")).unwrap();
        link_dir(&out, &d.join("f"));
        assert!(run(&[d.join("f")], &set).0.is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn pipes_devices_and_links_are_never_opened() {
        let d = crate::fs::Scratch::named("pinned-fifo");
        let fifo = std::ffi::CString::new(d.join("pipe").as_os_str().as_encoded_bytes()).unwrap();
        // SAFETY: a NUL-terminated path.
        assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
        std::os::unix::fs::symlink("/dev/null", d.join("null")).unwrap();
        std::fs::write(d.join("f"), "x").unwrap();
        let (stop, mut said) = (AtomicBool::new(false), Said::default());
        let mut opened = vec![];
        walk(&[d.to_path_buf()], &Walk { recursive: true, ..Default::default() }, &stop, &mut said, |n| {
            if n.depth > 0 {
                opened.push((n.path.file_name().unwrap().to_owned(), n.stat.kind, n.open().is_ok()));
            }
            true
        });
        opened.sort_by(|a, b| a.0.cmp(&b.0));
        let names: Vec<_> = opened.iter().map(|(n, k, ok)| (n.to_str().unwrap(), *k, *ok)).collect();
        assert_eq!(names, [("f", Kind::File, true), ("null", Kind::Link, false), ("pipe", Kind::Other, false)]);
        // A file swapped for a pipe after it was listed: refused, never waited on.
        let (set, _) = plan(&[d.join("f")], false, files);
        std::fs::remove_file(d.join("f")).unwrap();
        std::fs::rename(d.join("pipe"), d.join("f")).unwrap();
        let (seen, _) = run(&[d.join("f")], &set);
        assert!(seen.is_empty());
    }

    /// Another program's write in place while the new file is written: as long as the old one (its
    /// time of last write tells) or longer. Its file stays, and nothing is left beside it.
    #[test]
    fn a_write_made_while_the_new_file_is_written_is_not_lost() {
        let d = crate::fs::Scratch::named("pinned-lost-write");
        let a = d.join("a");
        for theirs in ["THEIRS", "theirs, longer"] {
            std::fs::write(&a, "before").unwrap();
            let p = place(&a).unwrap();
            MEANWHILE.set(Some(("rename", Box::new({
                let a = a.clone();
                move || written_in_place(&a, theirs)
            }))));
            assert_eq!(p.rewrite(&p.stat().unwrap(), b"ours").unwrap_err().to_string(), t!("pinned.changed"));
            assert_eq!(std::fs::read_to_string(&a).unwrap(), theirs);
            assert_eq!(std::fs::read_dir(&*d).unwrap().count(), 1);
        }
    }

    /// Written since it was seen, in the same tick of a coarse clock (OpenBSD's: 10 ms) as its last
    /// change, a file keeps its ctime: its size or time of last write still tells at the first look.
    #[test]
    fn a_file_whose_size_or_time_is_not_as_seen_is_not_written_whatever_its_ctime() {
        let d = crate::fs::Scratch::named("pinned-coarse-clock");
        let a = d.join("a");
        std::fs::write(&a, "before").unwrap();
        let p = place(&a).unwrap();
        let now = p.stat().unwrap();
        for seen in [Stat { size: now.size + 1, ..now }, Stat { modified: (0, 0), ..now }] {
            assert_eq!(p.rewrite(&seen, b"ours").unwrap_err().to_string(), t!("pinned.changed"));
        }
        assert_eq!(std::fs::read_to_string(&a).unwrap(), "before");
        assert_eq!(std::fs::read_dir(&*d).unwrap().count(), 1);
    }

    /// Made read-only while the new file is written: not replaced by one that may be written.
    #[test]
    fn a_file_made_read_only_while_the_new_one_is_written_is_left() {
        let d = crate::fs::Scratch::named("pinned-lost-mode");
        let a = d.join("a");
        std::fs::write(&a, "before").unwrap();
        let p = place(&a).unwrap();
        let was = std::fs::metadata(&a).unwrap().permissions();
        MEANWHILE.set(Some(("rename", Box::new({
            let a = a.clone();
            move || {
                let mut m = std::fs::metadata(&a).unwrap().permissions();
                m.set_readonly(true);
                std::fs::set_permissions(&a, m).unwrap();
            }
        }))));
        assert!(p.rewrite(&p.stat().unwrap(), b"ours").is_err());
        assert_eq!(std::fs::read_to_string(&a).unwrap(), "before");
        std::fs::set_permissions(&a, was).unwrap();
    }

    /// A file Find and replace writes anew keeps its creation date (#1906), where the system can
    /// set one; skipped on a disk that keeps no birth time.
    #[cfg(any(target_os = "freebsd", target_os = "netbsd", target_os = "macos"))]
    #[test]
    fn a_file_written_anew_keeps_its_creation_date() {
        use std::os::unix::fs::MetadataExt;
        let d = crate::fs::Scratch::named("pinned-keeps-born");
        let a = d.join("a");
        std::fs::write(&a, "before").unwrap();
        let old = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000);
        std::fs::File::options().write(true).open(&a).unwrap().set_modified(old).unwrap();
        let before = std::fs::metadata(&a).unwrap();
        if before.created().ok() != Some(old) {
            eprintln!("this disk keeps no birth time that can be set: skipped");
            return;
        }
        let p = place(&a).unwrap();
        p.rewrite(&p.stat().unwrap(), b"ours").unwrap();
        let after = std::fs::metadata(&a).unwrap();
        assert_ne!(after.ino(), before.ino(), "written anew");
        assert_eq!(after.created().unwrap(), old);
    }

    /// Where the rename with POSIX semantics fails, the plain one does it, with our own handle let go;
    /// a write between the two is not lost.
    #[cfg(windows)]
    #[test]
    fn a_disk_without_posix_renames_is_written_by_the_plain_one() {
        let d = crate::fs::Scratch::named("pinned-plain-rename");
        let a = d.join("a");
        std::fs::write(&a, "before").unwrap();
        let p = place(&a).unwrap();
        NO_POSIX.set(true);
        p.rewrite(&p.stat().unwrap(), b"ours").unwrap();
        assert_eq!(std::fs::read_to_string(&a).unwrap(), "ours");
        MEANWHILE.set(Some(("plain", Box::new({
            let a = a.clone();
            move || written_in_place(&a, "THEM")
        }))));
        assert_eq!(p.rewrite(&p.stat().unwrap(), b"more").unwrap_err().to_string(), t!("pinned.changed"));
        NO_POSIX.set(false);
        assert_eq!(std::fs::read_to_string(&a).unwrap(), "THEM");
        assert_eq!(std::fs::read_dir(&*d).unwrap().count(), 1);
    }

    /// Windows may bring the time of last write up to date only when the writer closes the file:
    /// while one holds it open to write, it is not replaced.
    #[cfg(windows)]
    #[test]
    fn a_file_another_program_holds_open_to_write_is_left() {
        use std::io::Write;
        let d = crate::fs::Scratch::named("pinned-open-writer");
        let a = d.join("a");
        std::fs::write(&a, "before").unwrap();
        let p = place(&a).unwrap();
        let held = std::rc::Rc::new(std::cell::RefCell::new(None));
        MEANWHILE.set(Some(("rename", Box::new({
            let (a, held) = (a.clone(), held.clone());
            move || {
                let mut f = std::fs::OpenOptions::new().write(true).open(&a).unwrap();
                f.write_all(b"THEIRS").unwrap();
                *held.borrow_mut() = Some(f);
            }
        }))));
        // ERROR_SHARING_VIOLATION: Windows' own words for it.
        assert_eq!(p.rewrite(&p.stat().unwrap(), b"ours").unwrap_err().raw_os_error(), Some(32));
        assert_eq!(std::fs::read_to_string(&a).unwrap(), "THEIRS");
        drop(held.borrow_mut().take());
        // One that only reads it stops nothing.
        let reader = std::fs::File::open(&a).unwrap();
        p.rewrite(&p.stat().unwrap(), b"ours").unwrap();
        drop(reader);
        assert_eq!(std::fs::read_to_string(&a).unwrap(), "ours");
        assert_eq!(std::fs::read_dir(&*d).unwrap().count(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn rewriting_goes_beside_keeps_the_mode_and_never_through_a_hard_link() {
        use std::os::unix::fs::PermissionsExt;
        let d = crate::fs::Scratch::named("pinned-rewrite");
        std::fs::write(d.join("a"), "old").unwrap();
        std::fs::set_permissions(d.join("a"), std::fs::Permissions::from_mode(0o640)).unwrap();
        let (stop, mut said) = (AtomicBool::new(false), Said::default());
        let mut pins = vec![];
        walk(&[d.join("a")], &Walk::default(), &stop, &mut said, |n| {
            let new = n.place.rewrite(&n.stat, b"new").unwrap();
            assert!(!new.same_file(&n.stat.id));
            pins.push(Pin { dir: n.place.dir_id(), file: new, sum: None });
            // Not twice: it is not the file it was.
            assert!(n.place.rewrite(&n.stat, b"again").is_err());
            true
        });
        assert_eq!(std::fs::read_to_string(d.join("a")).unwrap(), "new");
        assert_eq!(std::fs::metadata(d.join("a")).unwrap().permissions().mode() & 0o777, 0o640);
        // Undo: back in the same folder, only to the file as written.
        let p = Place::reopen(&d.join("a"), pins[0].dir).unwrap();
        let now = p.stat().unwrap();
        assert!(now.id.same_file(&pins[0].file));
        // Its ctime may move by itself between the look and the write (`settles_ctime`): once more.
        p.rewrite(&now, b"old").or_else(|e| if settles_ctime(&d) { p.rewrite(&p.stat()?, b"old") } else { Err(e) }).unwrap();
        assert_eq!(std::fs::read_to_string(d.join("a")).unwrap(), "old");
        // A hard link to someone else's file swapped in: refused.
        std::fs::write(d.join("theirs"), "theirs").unwrap();
        let id = p.stat().unwrap();
        std::fs::remove_file(d.join("a")).unwrap();
        std::fs::hard_link(d.join("theirs"), d.join("a")).unwrap();
        assert!(p.rewrite(&id, b"ours").is_err());
        assert!(p.rewrite(&p.stat().unwrap(), b"ours").is_err());
        assert_eq!(std::fs::read_to_string(d.join("theirs")).unwrap(), "theirs");
        // No file beside is left behind.
        assert_eq!(std::fs::read_dir(&*d).unwrap().count(), 2);
        // A setgid file is not written anew (it would lose the bit, or keep it for new content).
        std::fs::write(d.join("s"), "old").unwrap();
        // A sandbox may refuse the bit (Nix's build sandbox): then no such file can be there.
        let _ = std::fs::set_permissions(d.join("s"), std::fs::Permissions::from_mode(0o2755));
        let p = Place::reopen(&d.join("s"), pins[0].dir).unwrap();
        if p.stat().unwrap().mode & 0o2000 != 0 {
            assert!(p.rewrite(&p.stat().unwrap(), b"new").is_err());
            assert_eq!(std::fs::read_to_string(d.join("s")).unwrap(), "old");
        }
    }

    #[cfg(windows)]
    #[test]
    fn rewriting_on_windows_goes_beside_keeps_hidden_and_created_and_refuses_streams_and_hard_links() {
        use std::os::windows::fs::MetadataExt;
        let d = crate::fs::Scratch::named("pinned-rewrite-win");
        let a = d.join("a");
        std::fs::write(&a, "old").unwrap();
        assert!(std::process::Command::new("attrib").arg("+h").arg(&a).output().unwrap().status.success());
        let created = std::fs::metadata(&a).unwrap().creation_time();
        tick();
        let (stop, mut said) = (AtomicBool::new(false), Said::default());
        let mut pins = vec![];
        walk(std::slice::from_ref(&a), &Walk::default(), &stop, &mut said, |n| {
            let new = n.place.rewrite(&n.stat, b"new").unwrap();
            assert!(!new.same_file(&n.stat.id));
            pins.push(Pin { dir: n.place.dir_id(), file: new, sum: None });
            // Not twice: it is not the file it was.
            assert!(n.place.rewrite(&n.stat, b"again").is_err());
            true
        });
        assert_eq!(std::fs::read_to_string(&a).unwrap(), "new");
        let m = std::fs::metadata(&a).unwrap();
        assert!(m.file_attributes() & 2 != 0, "{:x}", m.file_attributes());
        assert_eq!(m.creation_time(), created);
        // Undo: back in the same folder, only to the file as written.
        let p = Place::reopen(&a, pins[0].dir).unwrap();
        let now = p.stat().unwrap();
        assert!(now.id.same_file(&pins[0].file));
        p.rewrite(&now, b"old").unwrap();
        assert_eq!(std::fs::read_to_string(&a).unwrap(), "old");
        // Another data stream (as the mark of a download): refused, it would be lost.
        std::fs::write(d.join("s"), "old").unwrap();
        std::fs::write(PathBuf::from(format!("{}:Zone.Identifier", d.join("s").display())), "[ZoneTransfer]\r\nZoneId=3\r\n").unwrap();
        let p = Place::reopen(&d.join("s"), pins[0].dir).unwrap();
        assert_eq!(p.rewrite(&p.stat().unwrap(), b"new").unwrap_err().to_string(), t!("pinned.extra"));
        assert_eq!(std::fs::read_to_string(d.join("s")).unwrap(), "old");
        // A hard link: refused, never written through.
        std::fs::write(d.join("b"), "b").unwrap();
        std::fs::hard_link(d.join("b"), d.join("c")).unwrap();
        let p = Place::reopen(&d.join("b"), pins[0].dir).unwrap();
        assert!(p.rewrite(&p.stat().unwrap(), b"x").is_err());
        assert_eq!(std::fs::read_to_string(d.join("c")).unwrap(), "b");
        // A junction in a file's place: refused.
        std::fs::create_dir(d.join("t")).unwrap();
        link_dir(&d.join("t"), &d.join("j"));
        let p = Place::reopen(&d.join("j"), pins[0].dir).unwrap();
        assert!(p.rewrite(&p.stat().unwrap(), b"x").is_err());
        // No file beside is left behind: a, s, b, c, t, j.
        assert_eq!(std::fs::read_dir(&*d).unwrap().count(), 6);
    }

    #[test]
    fn undo_refuses_another_folder() {
        let (d, out) = (crate::fs::Scratch::named("pinned-undo"), crate::fs::Scratch::named("pinned-undo-out"));
        std::fs::create_dir(d.join("sub")).unwrap();
        std::fs::write(d.join("sub/a"), "x").unwrap();
        std::fs::write(out.join("a"), "x").unwrap();
        let (stop, mut said, mut pin) = (AtomicBool::new(false), Said::default(), None);
        walk(&[d.join("sub/a")], &Walk::default(), &stop, &mut said, |n| {
            pin = Some(n.pin());
            true
        });
        let pin = pin.unwrap();
        std::fs::rename(d.join("sub"), d.join("moved")).unwrap();
        link_dir(&out, &d.join("sub"));
        assert!(Place::reopen(&d.join("sub/a"), pin.dir).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_s_inherited_acl_stops_a_rewrite() {
        let d = crate::fs::Scratch::named("pinned-inherit");
        std::fs::create_dir(d.join("sub")).unwrap();
        std::fs::write(d.join("sub/f"), "old").unwrap();
        // A default ACL given to the folder after the file was made: the file has none, a new one would.
        let given = std::process::Command::new("setfacl").args(["-d", "-m", "u:nobody:r"]).arg(d.join("sub")).output().is_ok_and(|o| o.status.success());
        if !given {
            return;
        }
        let (stop, mut said) = (AtomicBool::new(false), Said::default());
        walk(&[d.join("sub/f")], &Walk::default(), &stop, &mut said, |n| {
            assert!(!extra_permissions(&n.open().unwrap().0));
            assert!(n.place.rewrite(&n.stat, b"new").is_err());
            true
        });
        assert_eq!(std::fs::read_to_string(d.join("sub/f")).unwrap(), "old");
        assert_eq!(std::fs::read_dir(d.join("sub")).unwrap().count(), 1);
    }

    #[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "illumos"))]
    #[test]
    fn extra_attributes_are_seen() {
        let d = crate::fs::Scratch::named("pinned-xattr");
        std::fs::write(d.join("a"), "x").unwrap();
        let f = std::fs::File::open(d.join("a")).unwrap();
        assert!(!extra_permissions(&f));
        if give_attribute(&d.join("a")) {
            assert!(extra_permissions(&f));
        }
        // An ACL entry for someone else, as the system's own tool writes it.
        std::fs::write(d.join("b"), "x").unwrap();
        let entries: &[&[&str]] = if cfg!(target_os = "illumos") { &[&["chmod", "A+user:nobody:read_data:allow"]] } else { &[&["setfacl", "-m", "u:nobody:r"], &["setfacl", "-m", "u:nobody:read_data::allow"]] };
        let given = entries.iter().any(|c| std::process::Command::new(c[0]).args(&c[1..]).arg(d.join("b")).output().is_ok_and(|o| o.status.success()));
        if given {
            assert!(extra_permissions(&std::fs::File::open(d.join("b")).unwrap()));
        }
    }

    #[test]
    fn stop_and_depth() {
        let d = crate::fs::Scratch::named("pinned-deep");
        let mut p = d.to_path_buf();
        for _ in 0..deepest() + 2 {
            p = p.join("d");
        }
        std::fs::create_dir_all(&p).unwrap();
        let (set, said) = plan(&[d.to_path_buf()], true, |_| true);
        assert_eq!(set.len(), deepest() + 1);
        assert_eq!(said.lines.len(), 1, "{said:?}");
        let stop = AtomicBool::new(true);
        let mut said = Said::default();
        assert_eq!(walk(&[d.to_path_buf()], &Walk::default(), &stop, &mut said, |_| true), 0);
    }
}
