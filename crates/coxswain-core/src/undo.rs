//! Undo (Ctrl+Z) for the last file operations: a short history, for the app run, of what each
//! operation left, and the way back. Before anything goes back, each item is checked to be still
//! as the operation left it; what changed since is refused, with a reason, and the rest is
//! undone. Nothing is overwritten, and what undo takes away goes to the trash.

use crate::pinned::Id;
use crate::{fs as cfs, t, tn};
use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::SystemTime;

/// How many operations the history keeps.
pub const KEEP: usize = 20;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Copy,
    /// Moved or renamed, one by one (F6, drag and drop, cut and paste).
    Move,
    /// Renamed together in one folder (batch rename): undone together, so swaps go back too.
    Rename,
    Mkdir,
    Trash,
    Pack,
    Extract,
    /// Text replaced in files (`replace`): `from` is the file as it was, kept aside, `to` the file.
    Replace,
    /// Permissions and dates changed (`attrs`): each item keeps what its file had before.
    Attrs,
    /// One folder made like another (`compare::sync`): what it made and what it set aside.
    Sync,
    /// A file changed by a preview's proposal, saved (`preview::propose`): as `Replace`, the file
    /// as it was kept aside.
    Edit,
    /// A new file a preview's proposal made beside the file previewed: undo puts it in the bin.
    New,
}

/// What a file or folder was. `deep` (for what undo would take away): every entry inside a
/// folder counts too, so a file changed in a copied folder is noticed.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Stamp {
    size: u64,
    modified: Option<SystemTime>,
    entries: u64,
}

fn stamp(path: &Path, deep: bool) -> Option<Stamp> {
    let m = fs::symlink_metadata(path).ok()?;
    let mut s = Stamp {
        size: m.len(),
        modified: m.modified().ok(),
        entries: 1,
    };
    if deep && m.is_dir() {
        for e in fs::read_dir(path).ok()?.flatten() {
            let inner = stamp(&e.path(), true)?;
            s.size += inner.size;
            s.entries += inner.entries;
            s.modified = s.modified.max(inner.modified);
        }
    }
    Some(s)
}

#[derive(Clone, Debug)]
struct Item {
    /// Where it came from (for a new folder, a pack or a copy: what was made).
    from: PathBuf,
    /// What the operation left: the new place, the copy, the archive, the folder. For the trash,
    /// its name in Coxswain's own trash (Termux, illumos), its info file on the BSDs and Linux,
    /// else empty.
    to: PathBuf,
    stamp: Option<Stamp>,
    /// For `Attrs`: the bits and times the file had before.
    was: Option<(crate::attrs::Was, crate::attrs::Was)>,
    /// Where a change in place was made (`pinned`): the folder, and the file as it was left.
    /// Undo goes back only in that folder, and only to that very file, unchanged since.
    pin: Option<crate::pinned::Pin>,
    /// For a file written anew (`replace`, `preview::propose`): which file that took the place of.
    took: Option<Id>,
    /// Its file was there in its folder when an undo last refused it, or it was not tried yet: a
    /// kept change that is, holds back an older operation that would take its file away
    /// (`History::turn`). Looked at on the undo's thread, so that the label of the next undo reads
    /// nothing from disk.
    there: bool,
}

/// One operation, as far as it can be undone.
#[derive(Clone, Debug)]
pub struct Record {
    kind: Kind,
    items: Vec<Item>,
    /// Folders a move across disks made and that it left with something in them when it ended
    /// half way: removed by undo once empty again, the innermost first.
    made: Vec<PathBuf>,
    /// When it started, in seconds since the epoch: what the trash holds from before is not its.
    since: i64,
    /// For `Sync`: the folder made like `items[0].from`, and how to undo it.
    sync: Option<std::sync::Arc<crate::compare::sync::Undo>>,
    /// How many undos in a row were refused something in it.
    tried: u32,
    /// Its place in the history: `History::pushed` when it came.
    at: u64,
    /// Out of the history to be undone: its items that wait for a newer record, not tried.
    waiting: Vec<Item>,
    /// Out of the history to be undone, for an operation that would take files away: the files of
    /// newer kept changes in its way that were not there at their last try, each with its record's
    /// `at` and folder. Looked at again on the undo's thread: one back by then holds it after all.
    recheck: Vec<(u64, PathBuf, (u64, u128))>,
}

fn name(p: &Path) -> String {
    p.file_name().map_or_else(
        || p.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    )
}

/// The trash gives back what went into it: Windows, the freedesktop.org trash (Linux, the
/// BSDs), and Coxswain's own (Termux, illumos). Not on a Mac, where the system offers no way back to an app,
/// nor in a Flatpak, whose trash is the host's.
pub fn trash_restores() -> bool {
    !cfg!(any(target_os = "macos", target_os = "ios")) && crate::tools::flatpak().is_none()
}

/// Put `path` back from the trash; `name`: its name in Coxswain's own trash (Termux, illumos),
/// its info file on the BSDs and Linux.
#[cfg(any(
    windows,
    all(
        unix,
        not(target_os = "macos"),
        not(target_os = "ios"),
        not(target_os = "android"),
        not(target_os = "illumos"),
        not(target_os = "solaris")
    )
))]
fn restore(path: &Path, name: &Path, since: i64) -> io::Result<()> {
    let want = comparable(path);
    // Put by Coxswain's own put, which named its info file (#997): that very item.
    #[cfg(not(windows))]
    if name.is_absolute() {
        return restore_item(name, &want);
    }
    #[cfg(windows)]
    let _ = name;
    // Found by place and time instead: on the BSDs and Linux a put that named no info file, which
    // a Flatpak's `gio trash` does (`fs::trash_named` gives no name there), so its history has an
    // empty name; on Windows every put.
    let gone = || io::Error::new(io::ErrorKind::NotFound, t!("undo.not_in_trash"));
    // ponytail: two trashings of one path within a second are told apart by nothing; the newest
    // listed wins.
    let item = LISTED.with_borrow_mut(|kept| -> io::Result<Option<Found>> {
        Ok(match kept {
            // In an undo (`Listing`): the bins listed once for all its items. An item not among
            // them has the bins listed afresh once in the undo, as its folder may resolve
            // otherwise now (made again by an item restored before it, under a link).
            Some(listed) => match listed {
                Some(l) => match l.take(&want, since) {
                    None if !l.again => {
                        let l = listed.insert(Listed::now()?);
                        l.again = true;
                        l.take(&want, since)
                    }
                    found => found,
                },
                None => listed.insert(Listed::now()?).take(&want, since),
            },
            None => Listed::now()?.take(&want, since),
        })
    })?;
    let item = item.ok_or_else(gone)?;
    #[cfg(not(windows))]
    return restore_item(&item, &want);
    // Never over anything at the place, a link to nothing included.
    #[cfg(windows)]
    crate::os_bin::restore(&item, &item.name)
}

/// What an item found by its place is: its info file on the BSDs and Linux, the shell's entry
/// on Windows.
#[cfg(windows)]
type Found = crate::os_bin::Entry;
#[cfg(all(unix, not(any(target_os = "macos", target_os = "ios", target_os = "android", target_os = "illumos", target_os = "solaris"))))]
type Found = PathBuf;

#[cfg(any(
    windows,
    all(
        unix,
        not(target_os = "macos"),
        not(target_os = "ios"),
        not(target_os = "android"),
        not(target_os = "illumos"),
        not(target_os = "solaris")
    )
))]
thread_local! {
    /// The bins listed for the undo under way on this thread (`Listing`): `Some(None)` until
    /// the first item found by its place needs them.
    static LISTED: std::cell::RefCell<Option<Option<Listed>>> = const { std::cell::RefCell::new(None) };
}

/// The bins listed at most once in an undo, however many items it finds by their place: one
/// listing per item read every info file of every bin (and on Windows asked the shell for the
/// whole Recycle Bin) for each one. Items another program puts in the bin meanwhile are not
/// among them, and each found is handed out once.
#[cfg(any(
    windows,
    all(
        unix,
        not(target_os = "macos"),
        not(target_os = "ios"),
        not(target_os = "android"),
        not(target_os = "illumos"),
        not(target_os = "solaris")
    )
))]
struct Listing;

#[cfg(any(
    windows,
    all(
        unix,
        not(target_os = "macos"),
        not(target_os = "ios"),
        not(target_os = "android"),
        not(target_os = "illumos"),
        not(target_os = "solaris")
    )
))]
impl Listing {
    fn start() -> Option<Listing> {
        LISTED.with_borrow_mut(|l| l.is_none().then(|| *l = Some(None))).map(|_| Listing)
    }
}

#[cfg(any(
    windows,
    all(
        unix,
        not(target_os = "macos"),
        not(target_os = "ios"),
        not(target_os = "android"),
        not(target_os = "illumos"),
        not(target_os = "solaris")
    )
))]
impl Drop for Listing {
    fn drop(&mut self) {
        LISTED.set(None);
    }
}

/// The bins' items by the place each came from (`comparable`), with when it was deleted.
#[cfg(any(
    windows,
    all(
        unix,
        not(target_os = "macos"),
        not(target_os = "ios"),
        not(target_os = "android"),
        not(target_os = "illumos"),
        not(target_os = "solaris")
    )
))]
#[derive(Default)]
struct Listed {
    by_place: HashMap<PathBuf, Vec<(i64, Found)>>,
    /// Listed afresh after a miss already: not again in this undo.
    again: bool,
}

#[cfg(any(
    windows,
    all(
        unix,
        not(target_os = "macos"),
        not(target_os = "ios"),
        not(target_os = "android"),
        not(target_os = "illumos"),
        not(target_os = "solaris")
    )
))]
impl Listed {
    /// Every item in the bins now, each folder resolved once.
    fn now() -> io::Result<Listed> {
        let mut folders = HashMap::new();
        let mut listed = Listed::default();
        #[cfg(test)]
        LISTINGS.set(LISTINGS.get() + 1);
        // Each bin's info files, read only (the bin's own list measures every folder in it): the
        // bins this undo holds, else the bins now.
        #[cfg(not(windows))]
        for b in HELD.with_borrow(|h| h.as_ref().map(|h| h.bins.clone())).unwrap_or_else(crate::bin::fd::bins) {
            for e in std::fs::read_dir(b.dir.join("info")).into_iter().flatten().flatten() {
                let info = e.path();
                if info.extension() != Some("trashinfo".as_ref()) {
                    continue;
                }
                let Some(stem) = info.file_stem() else { continue };
                if std::fs::symlink_metadata(b.dir.join("files").join(stem)).is_err() {
                    continue;
                }
                let Some((origin, deleted)) = crate::bin::fd::read_info(&info, b.top.as_deref()) else { continue };
                listed.by_place.entry(comparable_in(&origin, &mut folders)).or_default().push((deleted, info));
            }
        }
        #[cfg(windows)]
        for e in crate::os_bin::list()? {
            let place = comparable_in(&e.parent.join(&e.name), &mut folders);
            listed.by_place.entry(place).or_default().push((e.deleted, e));
        }
        Ok(listed)
    }

    /// The newest item from `want` deleted at `since` or later, taken out of the list.
    fn take(&mut self, want: &Path, since: i64) -> Option<Found> {
        let all = self.by_place.get_mut(want)?;
        let newest = (0..all.len()).filter(|&i| all[i].0 >= since).max_by_key(|&i| all[i].0)?;
        Some(all.swap_remove(newest).1)
    }
}

#[cfg(test)]
thread_local! {
    /// How often the bins were listed to find items by their place, on this thread.
    static LISTINGS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(all(unix, not(target_os = "macos"), not(target_os = "ios")))]
thread_local! {
    /// The bins whose locks the undo under way on this thread holds (`Holding`), found by one
    /// look: the only bins it lists and restores from, so no item comes out of a bin unlocked
    /// (one on a disk that did not answer when the undo began is refused).
    static HELD: std::cell::RefCell<Option<crate::bin::fd::Looked>> = const { std::cell::RefCell::new(None) };
    /// Set when the last restore was refused as the undo's look left its bin out (`left_out`):
    /// the item is still in the bin, so the record keeps it for a later undo.
    static SILENT_BIN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Why the undo's look left out the bin that holds the item `name` (its info file, or in Coxswain's
/// own trash its name there), when the item is still in it and a later undo may reach it: the bin's
/// disk did not answer, or the home bin is a link that is not followed. As that look found it,
/// whatever has changed since.
#[cfg(all(unix, not(target_os = "macos"), not(target_os = "ios")))]
fn left_out(name: &Path) -> Option<String> {
    let home = crate::xdg_trash::dir();
    let bin = if name.is_absolute() { name.parent()?.parent()? } else { home.as_deref()? };
    HELD.with_borrow(|h| {
        let h = h.as_ref()?;
        let away = || h.away.clone().filter(|_| home.as_deref() == Some(bin));
        h.left_out(bin).map(|top| t!("notice.bin_silent", "path" => top.display())).or_else(away)
    })
}

/// `restore`'s refusal for `left_out`: the record keeps the item.
#[cfg(all(unix, not(target_os = "macos"), not(target_os = "ios")))]
fn wait_for(why: String) -> io::Error {
    SILENT_BIN.set(true);
    io::Error::new(io::ErrorKind::TimedOut, why)
}

/// `HELD` for as long as the undo holds those bins' locks.
#[cfg(all(unix, not(target_os = "macos"), not(target_os = "ios")))]
struct Holding(#[allow(dead_code)] Vec<crate::bin::fd::Held>);

#[cfg(all(unix, not(target_os = "macos"), not(target_os = "ios")))]
impl Holding {
    /// The bins of one look, waited for (until Stop), those of the info files `infos` asked for
    /// again when it did not see them.
    fn wait<'a>(infos: impl Iterator<Item = &'a Path>) -> io::Result<Holding> {
        let mut wanted: Vec<_> = infos.filter_map(|i| Some(crate::bin::fd::Bin::at(i.parent()?.parent()?.to_path_buf()))).collect();
        wanted.dedup();
        let looked = crate::bin::fd::looked_for(&wanted);
        // Stopped at a disk that is slow to answer: that look is not a whole one.
        crate::stop::check()?;
        let held = crate::bin::fd::wait(&looked.bins)?;
        HELD.set(Some(looked));
        Ok(Holding(held))
    }
}

#[cfg(all(unix, not(target_os = "macos"), not(target_os = "ios")))]
impl Drop for Holding {
    fn drop(&mut self) {
        HELD.set(None);
    }
}

/// The freedesktop.org bin's item whose info file is `info` (`<bin>/info/<name>.trashinfo`) put
/// back as the bin's Restore does (`bin::fd`): never over a file, and across disks too, never
/// leaving an empty file at the place (#977). The undo holds the locks.
#[cfg(all(unix, not(any(target_os = "macos", target_os = "ios", target_os = "android", target_os = "illumos", target_os = "solaris"))))]
fn restore_item(info: &Path, want: &Path) -> io::Result<()> {
    let gone = || io::Error::new(io::ErrorKind::NotFound, t!("undo.not_in_trash"));
    let (Some(bin), Some(name)) = (info.parent().and_then(Path::parent), info.file_stem()) else {
        return Err(gone());
    };
    let bin = crate::bin::fd::Bin::at(bin.to_path_buf());
    // Only out of a bin this undo holds (before its info file is read, which on a silent disk
    // would hang); outside an undo, its lock taken for this item alone.
    // One the undo's look left out for now stays for a later undo.
    let held = HELD.with_borrow(|h| h.as_ref().map(|h| h.bins.contains(&bin))).map(|ok| (ok, left_out(info)));
    let _own = match held {
        Some((true, _)) => None,
        Some((false, Some(why))) => return Err(wait_for(why)),
        Some((false, None)) => return Err(gone()),
        None => Some(crate::bin::fd::wait(std::slice::from_ref(&bin))?),
    };
    // Put back where the bin's info file says, which must be the place undo asks for (an info
    // file with a relative path is read against its disk's top).
    let origin = crate::bin::fd::read_info(info, bin.top.as_deref());
    if origin.is_none_or(|(o, _)| comparable(&o) != want) {
        return Err(gone());
    }
    let at = bin.dir.join("files").join(name);
    let done = crate::bin::fd::restore_held(&[bin], &[at], false);
    if done.done == 1 {
        Ok(())
    } else if !done.taken.is_empty() {
        Err(io::Error::new(io::ErrorKind::AlreadyExists, t!("undo.taken")))
    } else {
        Err(io::Error::other(done.failed.join("; ")))
    }
}

#[cfg(any(target_os = "android", target_os = "illumos", target_os = "solaris"))]
fn restore(path: &Path, name: &Path, _since: i64) -> io::Result<()> {
    // The undo's look left the home bin out: not asked, and kept for later.
    if let Some(why) = left_out(name) {
        return Err(wait_for(why));
    }
    crate::xdg_trash::restore(&name.to_string_lossy(), path)
}

#[cfg(any(target_os = "macos", target_os = "ios"))]
fn restore(_path: &Path, _name: &Path, _since: i64) -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        t!("undo.no_restore"),
    ))
}

/// A path as the trash records it: the folder resolved, as `os_bin` and the bins do; on Windows
/// without `\\?\` and in one case.
#[cfg(any(
    windows,
    all(
        unix,
        not(target_os = "macos"),
        not(target_os = "ios"),
        not(target_os = "android"),
        not(target_os = "illumos"),
        not(target_os = "solaris")
    )
))]
fn comparable(p: &Path) -> PathBuf {
    comparable_in(p, &mut HashMap::new())
}

/// `comparable`, each folder resolved once in `folders`.
#[cfg(any(
    windows,
    all(
        unix,
        not(target_os = "macos"),
        not(target_os = "ios"),
        not(target_os = "android"),
        not(target_os = "illumos"),
        not(target_os = "solaris")
    )
))]
fn comparable_in(p: &Path, folders: &mut HashMap<PathBuf, Option<PathBuf>>) -> PathBuf {
    let p = cfs::resolved_in(p, folders);
    #[cfg(windows)]
    let p = {
        let s = p.to_string_lossy();
        let s = s
            .strip_prefix(r"\\?\UNC\")
            .map(|r| format!(r"\\{r}"))
            .or_else(|| s.strip_prefix(r"\\?\").map(str::to_string))
            .unwrap_or_else(|| s.to_string());
        PathBuf::from(s.to_lowercase())
    };
    p
}

impl Record {
    pub fn new(kind: Kind) -> Record {
        Record {
            kind,
            items: vec![],
            made: vec![],
            since: crate::fs::now() as i64 - 1,
            sync: None,
            tried: 0,
            at: 0,
            waiting: vec![],
            recheck: vec![],
        }
    }

    /// It without its items.
    fn bare(&self) -> Record {
        Record { items: vec![], made: vec![], sync: None, tried: 0, waiting: vec![], recheck: vec![], ..*self }
    }

    pub fn kind(&self) -> Kind {
        self.kind
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty() && self.made.is_empty()
    }

    /// One item done: `from` is where it came from (what was made, for a new folder or a pack),
    /// `to` what the operation left (nothing for the trash). Kept when it can be undone.
    pub fn done(&mut self, from: &Path, to: &Path) {
        let stamp = match self.kind {
            Kind::Trash => None,
            k => match stamp(to, matches!(k, Kind::Copy | Kind::Pack | Kind::Extract)) {
                Some(s) => Some(s),
                None => return,
            },
        };
        self.items.push(Item {
            from: from.to_path_buf(),
            to: to.to_path_buf(),
            stamp,
            was: None,
            pin: None,
            took: None,
            there: true,
        });
    }

    /// A file written anew (`replace`, `preview::propose`): `from` what undo takes back (the file
    /// as it was, kept aside), `file` the file, `pin` where and what it is now, `took` which file
    /// it was before.
    pub fn done_pinned(&mut self, from: &Path, file: &Path, pin: crate::pinned::Pin, took: Id) {
        self.items.push(Item { from: from.to_path_buf(), to: file.to_path_buf(), stamp: None, was: None, pin: Some(pin), took: Some(took), there: true });
    }

    /// A file whose bits or times were changed (`attrs`), and what it had before.
    pub fn done_attrs(&mut self, path: &Path, before: crate::attrs::Was, after: crate::attrs::Was, pin: crate::pinned::Pin) {
        self.items.push(Item { from: path.to_path_buf(), to: path.to_path_buf(), stamp: None, was: Some((before, after)), pin: Some(pin), took: None, there: true });
    }

    /// `to` made like `from` (`compare::sync`), and how to undo it.
    pub fn done_sync(&mut self, from: &Path, u: std::sync::Arc<crate::compare::sync::Undo>) {
        self.items.push(Item { from: from.to_path_buf(), to: u.touched(), stamp: None, was: None, pin: None, took: None, there: true });
        self.sync = Some(u);
    }

    /// `src` to the bin (`Kind::Trash`); `ready` is asked right before the move (`fs::trash_when`).
    pub(crate) fn trash(&mut self, src: &Path, ready: &dyn Fn() -> io::Result<()>) -> io::Result<()> {
        // Before its disk is asked for anything.
        cfs::answering(src)?;
        let real = fs::symlink_metadata(src).is_ok();
        let name = cfs::trash_when(src, ready)?.unwrap_or_default();
        if real && trash_restores() {
            self.done(src, &name);
        }
        Ok(())
    }

    /// Undo the last item alone, at once, and forget it; whether it is back.
    pub(crate) fn take_back(&mut self) -> bool {
        let Some(item) = self.items.pop() else { return false };
        let back = Record { items: vec![item.clone()], ..self.bare() }.undo(|_| {}).done == 1;
        if !back {
            self.items.push(item);
        }
        back
    }

    /// The operation on `src`, as `fs` and `archive` do it (`dst`: where to, for a copy, a move
    /// or an extract), keeping what it left when that can be undone: not what went into or came
    /// out of an archive for a move, not what was merged into a folder that was there. Stopped
    /// or failed half way, what it did so far is kept too: a folder copied or extracted in part,
    /// the files a move across disks moved.
    pub fn run(&mut self, src: &Path, dst: &Path, password: Option<&str>) -> io::Result<()> {
        let on_disk = |p: &Path| fs::symlink_metadata(p).is_ok();
        match self.kind {
            Kind::Copy => {
                // Only what the copy says it made: a folder that was there, or that another
                // program made meanwhile, is not the copy's (#1331).
                let mut made = None;
                let r = cfs::copy_locked_noting(src, dst, password, &mut made);
                if let Some(to) = made {
                    self.done(src, &to);
                }
                r?;
            }
            Kind::Move | Kind::Rename => {
                let real = on_disk(src);
                let mut log = cfs::Moved::default();
                match cfs::rename_locked_logged(src, dst, password, &mut log) {
                    Ok(to) if real && on_disk(&to) => self.done(src, &to),
                    Ok(_) => {}
                    Err(e) => {
                        for (from, to) in &log.done {
                            self.done(from, to);
                        }
                        self.made.extend(std::mem::take(&mut log.made));
                        return Err(e);
                    }
                }
            }
            Kind::Extract => {
                let mut made = None;
                let r = crate::archive::extract_locked_noting(src, dst, password, &mut made);
                if let Some(to) = made {
                    self.done(src, &to);
                }
                r?;
            }
            Kind::Trash => self.trash(src, &|| Ok(()))?,
            Kind::Mkdir => {
                // Each folder made, the outermost first, so undo removes the innermost first.
                let mut made: Vec<PathBuf> = src
                    .ancestors()
                    .take_while(|a| !a.as_os_str().is_empty() && !on_disk(a))
                    .map(Path::to_path_buf)
                    .collect();
                cfs::mkdir_locked(src, password)?;
                if src.is_dir() {
                    made.reverse();
                    made.iter().for_each(|p| self.done(p, p));
                }
            }
            Kind::Pack | Kind::Replace | Kind::Attrs | Kind::Sync | Kind::Edit | Kind::New => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "a pack is done with archive::create_locked, a replace with replace::apply",
                ));
            }
        }
        Ok(())
    }

    /// The paths an undo of it changes, to measure again after it: of a copy only what it made.
    pub fn touched(&self) -> Vec<PathBuf> {
        let only_to = matches!(self.kind, Kind::Copy | Kind::Pack | Kind::Extract | Kind::New | Kind::Replace | Kind::Edit);
        self.items
            .iter()
            .flat_map(|i| [(!only_to).then(|| i.from.clone()), (self.kind != Kind::Trash).then(|| i.to.clone())])
            .flatten()
            .collect()
    }

    /// What it was, for "Undo: …" and "Undone: …": *rename a.txt → b.txt*, *move 3 items to
    /// Documents*.
    pub fn label(&self) -> String {
        self.label_of(&self.items.iter().collect::<Vec<_>>())
    }

    /// `label`, of these of its items alone.
    fn label_of(&self, items: &[&Item]) -> String {
        let n = items.len();
        let what = |p: &Path| {
            if n == 1 {
                format!("\"{}\"", name(p))
            } else {
                tn!("items", n)
            }
        };
        let Some(first) = items.first() else {
            return String::new();
        };
        let into = |p: &Path| p.parent().map(name).unwrap_or_default();
        match self.kind {
            Kind::Move | Kind::Rename
                if items.iter().all(|i| i.from.parent() == i.to.parent()) =>
            {
                if n == 1 {
                    t!("undo.what.rename_one", "from" => name(&first.from), "to" => name(&first.to))
                } else {
                    t!("undo.what.rename", "what" => what(&first.from))
                }
            }
            Kind::Move | Kind::Rename => {
                t!("undo.what.move", "what" => what(&first.from), "dir" => into(&first.to))
            }
            Kind::Copy => {
                t!("undo.what.copy", "what" => what(&first.from), "dir" => into(&first.to))
            }
            Kind::Mkdir => t!("undo.what.mkdir", "what" => format!("\"{}\"", name(&first.from))),
            Kind::Trash => t!("undo.what.trash", "what" => what(&first.from)),
            Kind::Pack => t!("undo.what.pack", "what" => format!("\"{}\"", name(&first.to))),
            Kind::Attrs => t!("undo.what.attrs", "what" => what(&first.to)),
            Kind::Extract => {
                t!("undo.what.extract", "what" => what(&first.from), "dir" => into(&first.to))
            }
            Kind::Replace => t!("undo.what.replace", "what" => what(&first.to)),
            Kind::Edit => t!("undo.what.edit", "what" => what(&first.to)),
            Kind::New => t!("undo.what.new", "what" => what(&first.to)),
            Kind::Sync => t!("undo.what.sync", "dir" => name(&first.to), "from" => name(&first.from)),
        }
    }

    /// What it kept aside to be undone (a replace's files as they were), removed: once it can
    /// no longer be undone.
    pub fn forget(&self) {
        if matches!(self.kind, Kind::Replace | Kind::Edit) {
            for i in &self.items {
                let _ = fs::remove_file(&i.from);
                if let Some(dir) = i.from.parent() {
                    crate::replace::release(dir);
                    let _ = fs::remove_file(dir.join(".lock"));
                    let _ = fs::remove_dir(dir);
                }
            }
        }
    }

    /// `undo`, with `stop` as its Stop: a wait for a busy bin ends there, and so does the rest.
    pub fn undo_until(&self, stop: &Arc<AtomicBool>, at: impl FnMut(usize)) -> Undone {
        crate::stop::during(stop, || crate::machine::mounts_once(|| self.undo(at)))
    }

    /// Undo it, the last item first; `at` hears which item is next. What is no longer as the
    /// operation left it is refused, each with a line saying why.
    pub fn undo(&self, at: impl FnMut(usize)) -> Undone {
        cfs::waits_once(|| self.undo_items(at))
    }

    fn undo_items(&self, mut at: impl FnMut(usize)) -> Undone {
        #[cfg(any(windows, all(unix, not(any(target_os = "macos", target_os = "ios", target_os = "android", target_os = "illumos", target_os = "solaris")))))]
        let _listing = Listing::start();
        let mut refused = vec![];
        let mut done = 0;
        // What came back where it was, for the apps to put the cursor on.
        let mut back = vec![];
        let mut again = None;
        let (mut renewed, mut dead) = (HashMap::new(), Dead { rec: self.bare(), last: false });
        // A kept change's file is back since its last try: this would take it away, so it waits
        // after all, untried; `History::undone` marks the file there, and the status line names
        // the change as the next undo.
        let found: Vec<(u64, PathBuf)> = (self.recheck.iter())
            .filter(|(_, to, dir)| crate::pinned::Place::reopen(to, *dir).and_then(|p| p.stat()).is_ok())
            .map(|(at, to, _)| (*at, to.clone()))
            .collect();
        if !found.is_empty() {
            return Undone {
                label: self.label(),
                done: 0,
                refused: vec![],
                back: vec![],
                touched: vec![],
                again: Some(Record { recheck: vec![], ..self.clone() }),
                next: None,
                waits: None,
                renewed,
                dead,
                found,
                freed: false,
            };
        }
        // Out of the bin: no other Coxswain deletes or empties between a listing and its move,
        // after which the name may hold another file. Taken once, waiting, so a busy bin
        // refuses nothing.
        // Stopped while waiting: nothing is done unlocked, and the record is kept for a later undo.
        #[cfg(all(unix, not(target_os = "macos"), not(target_os = "ios")))]
        let _held = match matches!(self.kind, Kind::Trash | Kind::Sync).then(|| {
            Holding::wait(self.items.iter().map(|i| i.to.as_path()).chain(self.sync.iter().filter_map(|u| u.trashed())))
        }) {
            Some(Err(e)) => {
                return Undone {
                    label: self.label(),
                    done: 0,
                    refused: vec![e.to_string()],
                    back: vec![],
                    touched: vec![],
                    again: Some(self.clone()),
                    next: None,
                    waits: None,
                    renewed: HashMap::new(),
                    dead: Dead { rec: self.bare(), last: false },
                    found: vec![],
                    freed: false,
                };
            }
            held => held,
        };
        if let Some(u) = self.sync.as_ref().filter(|_| self.kind == Kind::Sync) {
            // Its folder aside in a bin the undo's look left out: the whole undo waits for a later
            // one, the record kept.
            #[cfg(all(unix, not(target_os = "macos"), not(target_os = "ios")))]
            if let Some(why) = u.trashed().and_then(left_out) {
                return Undone {
                    label: self.label(),
                    done: 0,
                    refused: vec![why],
                    back: vec![],
                    touched: vec![],
                    again: Some(Record { tried: self.tried + 1, ..self.clone() }),
                    next: None,
                    waits: None,
                    renewed: HashMap::new(),
                    dead: Dead { rec: self.bare(), last: false },
                    found: vec![],
                    freed: false,
                };
            }
            (done, refused) = u.undo(|path, name| restore(path, name, self.since));
        } else if self.kind == Kind::Rename {
            let (n, r) = self.undo_renames();
            (done, refused) = (n, r);
            // Back under its old name: that name is there and the new one is not.
            back = (self.items.iter())
                .filter(|i| {
                    fs::symlink_metadata(&i.from).is_ok()
                        && (fs::symlink_metadata(&i.to).is_err() || cfs::same_file(&i.from, &i.to))
                })
                .map(|i| i.from.clone())
                .collect();
        } else {
            let kept = matches!(self.kind, Kind::Replace | Kind::Edit);
            // Refused for now, and the copies of the others.
            let (mut later, mut gone) = (vec![], vec![]);
            for (i, item) in self.items.iter().enumerate().rev() {
                at(self.items.len() - 1 - i);
                let r = if kept {
                    // Handed on only when it went over the very file this change wrote; over
                    // another, the file it took is gone for good, whatever number the new one got.
                    self.write_back(item).map(|(now, own)| renewed.extend(took(item).zip(item.took).map(|(t, taken)| (t, (taken, own.then_some(now))))))
                } else {
                    #[cfg(all(unix, not(target_os = "macos"), not(target_os = "ios")))]
                    SILENT_BIN.set(false);
                    // A far disk that did not answer: its item waits for a later undo.
                    #[cfg(all(unix, not(target_os = "macos"), not(target_os = "ios")))]
                    let waits = || self.kind == Kind::Trash && SILENT_BIN.replace(false);
                    #[cfg(not(all(unix, not(target_os = "macos"), not(target_os = "ios"))))]
                    let waits = || false;
                    self.undo_one(item).map_err(|why| (why, waits()))
                };
                match r {
                    Err((_, true)) => {
                        let there = item.pin.as_ref().is_some_and(|p| crate::pinned::Place::reopen(&item.to, p.dir).and_then(|p| p.stat()).is_ok());
                        later.push(Item { there, ..item.clone() });
                    }
                    Err(_) if kept => dead.rec.items.push(item.clone()),
                    Ok(()) if kept => gone.push(&item.from),
                    _ => {}
                }
                match r {
                    Ok(()) => {
                        done += 1;
                        if matches!(self.kind, Kind::Move | Kind::Trash) {
                            back.push(item.from.clone());
                        }
                    }
                    Err((why, _)) => refused.push(why),
                }
            }
            later.reverse();
            dead.last = later.is_empty() && self.waiting.is_empty();
            if dead.last && dead.rec.items.is_empty() {
                // Undone: what it kept aside for that goes.
                self.forget();
            } else {
                for copy in gone {
                    let _ = fs::remove_file(copy);
                }
            }
            if !dead.last {
                // Counted also when some went back: a file that stays refused must not take every
                // other turn before the older ones (#1547).
                let tried = if later.is_empty() { 0 } else { self.tried + 1 };
                later.extend(self.waiting.iter().cloned());
                again = Some(Record { items: later, waiting: vec![], recheck: vec![], made: self.made.clone(), sync: None, tried, ..*self });
            }
            for m in self.made.iter().rev() {
                let _ = fs::remove_dir(m);
            }
        }
        Undone {
            label: self.label(),
            done,
            refused,
            back,
            touched: self.touched(),
            next: None,
            waits: None,
            again,
            freed: keeps(self.kind) && self.tried >= 2 && done > 0,
            renewed,
            dead,
            found: vec![],
        }
    }

    /// Whether `item`'s result is still as the operation left it.
    fn unchanged(&self, item: &Item) -> Result<(), String> {
        let deep = matches!(self.kind, Kind::Copy | Kind::Pack | Kind::Extract);
        match stamp(&item.to, deep) {
            None => Err(format!("{}: {}", item.to.display(), t!("undo.gone"))),
            Some(s) if Some(s) != item.stamp => {
                Err(format!("{}: {}", item.to.display(), t!("undo.changed")))
            }
            Some(_) => Ok(()),
        }
    }

    fn free(path: &Path) -> Result<(), String> {
        if fs::symlink_metadata(path).is_ok() {
            Err(format!("{}: {}", path.display(), t!("undo.taken")))
        } else {
            Ok(())
        }
    }

    /// Where `item` goes back to is free, or is the item itself: a rename that changed only the
    /// case, where case does not count.
    fn free_for(item: &Item) -> Result<(), String> {
        if cfs::same_file(&item.from, &item.to) {
            Ok(())
        } else {
            Self::free(&item.from)
        }
    }

    fn undo_one(&self, item: &Item) -> Result<(), String> {
        let err = |p: &Path, e: io::Error| format!("{}: {e}", p.display());
        match self.kind {
            Kind::Move | Kind::Rename => {
                self.unchanged(item)?;
                Self::free_for(item)?;
                cfs::rename(&item.to, &item.from)
                    .map(drop)
                    .map_err(|e| err(&item.to, e))
            }
            Kind::Copy | Kind::Pack | Kind::Extract | Kind::New => {
                self.unchanged(item)?;
                if !cfs::trash_takes(std::slice::from_ref(&item.to)) {
                    // The shell's code for why, on Windows: a probe that failed for another reason
                    // than a missing bin can be told apart.
                    #[cfg(windows)]
                    if let Err(hr) = crate::os_bin::has_bin(&item.to) {
                        return Err(format!("{}: {} ({:#010x})", item.to.display(), t!("undo.no_trash"), hr as u32));
                    }
                    return Err(format!("{}: {}", item.to.display(), t!("undo.no_trash")));
                }
                cfs::trash(&item.to).map_err(|e| err(&item.to, e))
            }
            Kind::Mkdir => {
                if fs::symlink_metadata(&item.to).is_err() {
                    return Err(format!("{}: {}", item.to.display(), t!("undo.gone")));
                }
                if !fs::read_dir(&item.to).is_ok_and(|mut d| d.next().is_none()) {
                    return Err(format!("{}: {}", item.to.display(), t!("undo.not_empty")));
                }
                fs::remove_dir(&item.to).map_err(|e| err(&item.to, e))
            }
            Kind::Trash => {
                Self::free(&item.from)?;
                restore(&item.from, &item.to, self.since).map_err(|e| err(&item.from, e))
            }
            Kind::Replace | Kind::Edit => self.write_back(item).map(drop).map_err(|(why, _)| why),
            // The bits and times it had, given back: only what the change changed, and only to
            // the very entry it left, unchanged since.
            Kind::Attrs => {
                let (Some((before, after)), Some(pin)) = (item.was, item.pin.clone()) else {
                    return Err(format!("{}: {}", item.to.display(), t!("undo.gone")));
                };
                crate::attrs::undo(&item.to, pin, before, after).map_err(|e| err(&item.to, e))
            }
            // Undone as a whole (`compare::sync`), never item by item.
            Kind::Sync => Err(format!("{}: {}", item.to.display(), t!("undo.changed"))),
        }
    }

    /// The file as it was, written back over it. Refused: why, and whether that can pass, so that
    /// its copy is kept for another try. Done: which file it is now, and whether the one written
    /// over was the very file the change wrote (`replace::write_back`).
    fn write_back(&self, item: &Item) -> Result<(Id, bool), (String, bool)> {
        let err = |p: &Path, e: io::Error| format!("{}: {e}", p.display());
        let pin = item.pin.clone().ok_or_else(|| (format!("{}: {}", item.to.display(), t!("undo.changed")), false))?;
        // The copy itself gone: nothing to try again with.
        let was = crate::replace::open_kept(&item.from).map_err(|e| {
            let there = e.kind() != io::ErrorKind::NotFound;
            (err(&item.from, e), there)
        })?;
        crate::replace::write_back(&item.to, &was, pin, self.kind == Kind::Edit).map_err(|r| (err(&item.to, r.why), r.passes))
    }

    /// A batch rename goes back together, through `rename::apply`, so that names that were
    /// swapped are swapped back. A name taken since is refused; one that another item gives up
    /// is free.
    fn undo_renames(&self) -> (usize, Vec<String>) {
        let mut refused = vec![];
        let ok: Vec<&Item> = self
            .items
            .iter()
            .filter(|i| self.unchanged(i).map_err(|e| refused.push(e)).is_ok())
            .collect();
        let ok = still_free(ok, |i| Self::free_for(i).is_ok(), &mut refused);
        let Some(dir) = ok.first().and_then(|i| i.to.parent()) else {
            return (0, refused);
        };
        let plan: Vec<crate::rename::Planned> = ok
            .iter()
            .map(|i| crate::rename::Planned {
                from: name(&i.to),
                to: name(&i.from),
                conflict: None,
            })
            .collect();
        match crate::rename::apply(dir, &plan) {
            Ok(()) => (ok.len(), refused),
            Err(e) => {
                refused.push(e);
                (0, refused)
            }
        }
    }
}

/// Of a batch rename's items, those whose old names are free to go back to, the others refused:
/// a name is free when `free` says so, or while an item leaving it still goes, so a dropped item
/// can drop those waiting for its name, round after round. `free` is asked once for each item
/// and each item is dropped at most once, so a cascade through all of them is linear too. The
/// refused are named round by round, each round in the items' order.
fn still_free<'a>(ok: Vec<&'a Item>, mut free: impl FnMut(&Item) -> bool, refused: &mut Vec<String>) -> Vec<&'a Item> {
    let free: Vec<bool> = ok.iter().map(|i| free(i)).collect();
    // How many items still going leave each name, and which items wait for it.
    let mut leaving: HashMap<&Path, usize> = HashMap::with_capacity(ok.len());
    let mut waiting: HashMap<&Path, Vec<usize>> = HashMap::with_capacity(ok.len());
    for (n, i) in ok.iter().enumerate() {
        *leaving.entry(i.to.as_path()).or_default() += 1;
        waiting.entry(i.from.as_path()).or_default().push(n);
    }
    let held = |n: usize, leaving: &HashMap<&Path, usize>| free[n] || leaving.get(ok[n].from.as_path()).is_some_and(|&c| c > 0);
    let mut round: Vec<usize> = (0..ok.len()).filter(|&n| !held(n, &leaving)).collect();
    let mut going = vec![true; ok.len()];
    for &n in &round {
        going[n] = false;
    }
    while !round.is_empty() {
        let mut next = vec![];
        for &n in &round {
            refused.push(format!("{}: {}", ok[n].from.display(), t!("undo.taken")));
        }
        for &n in &round {
            let to = ok[n].to.as_path();
            if let Some(c) = leaving.get_mut(to) {
                *c -= 1;
            }
            for &w in waiting.get(to).into_iter().flatten() {
                if going[w] && !held(w, &leaving) {
                    going[w] = false;
                    next.push(w);
                }
            }
        }
        next.sort_unstable();
        round = next;
    }
    ok.into_iter().zip(going).filter_map(|(i, g)| g.then_some(i)).collect()
}

/// What a one-pass copy wrote, by the name each file was asked for: the name it took. Made once,
/// so every item finds its own in one look-up; the first a name was written under counts.
fn written(wrote: &[(PathBuf, PathBuf)]) -> HashMap<&Path, &PathBuf> {
    let mut by = HashMap::with_capacity(wrote.len());
    for (asked, took) in wrote {
        by.entry(asked.as_path()).or_insert(took);
    }
    by
}

/// Files that are no longer what a replace or a preview's change wrote. Their copies go with this,
/// but for those `History::undone` finds a newer change of.
#[derive(Debug)]
struct Dead {
    /// The record undone, with these of its items alone.
    rec: Record,
    /// Nothing else of their record is left: the folder of the copies goes too.
    last: bool,
}

impl Drop for Dead {
    fn drop(&mut self) {
        if self.last {
            self.rec.forget();
        } else {
            self.rec.items.iter().for_each(|i| drop(fs::remove_file(&i.from)));
        }
    }
}

/// A file operation as both apps run it on a list of items.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Op {
    Copy,
    /// Moved, or renamed in place.
    Move,
    Extract,
    Trash,
    /// Deleted for good: the one that cannot be undone.
    Forever,
    /// A new folder, the one item given.
    Mkdir,
    /// Packed into the archive `dst`; a 7z's names hidden too with `hide_names`.
    Pack {
        hide_names: bool,
    },
}

impl Op {
    fn kind(self) -> Kind {
        match self {
            Op::Copy => Kind::Copy,
            Op::Move => Kind::Move,
            Op::Extract => Kind::Extract,
            Op::Trash | Op::Forever => Kind::Trash,
            Op::Mkdir => Kind::Mkdir,
            Op::Pack { .. } => Kind::Pack,
        }
    }

    /// The folders an operation from `src` to `dst` changes the size of, to forget while it
    /// runs and measure again when it ends. A move, delete or new folder changes `src`; a
    /// copy, move or extract what is in `dst`, a pack `dst` itself.
    pub fn touches(self, src: &[PathBuf], dst: &Path) -> Vec<PathBuf> {
        let mut out = if matches!(self, Op::Move | Op::Trash | Op::Forever | Op::Mkdir) {
            src.to_vec()
        } else {
            vec![]
        };
        if !dst.as_os_str().is_empty() {
            out.push(match self {
                Op::Pack { .. } => dst.to_path_buf(),
                _ => dst.join("new"),
            });
        }
        out
    }
}

/// The title over what failed when `op` ran on `all` items (`what` names them) and `failed` of
/// them failed: for one item "Could not copy “a.txt”", for several how many went through and
/// how many did not, "3 of 4 copied; 1 could not be copied". A pack is one archive: when it
/// fails, none of its items went in.
pub fn failure_title(op: Op, what: &str, all: usize, failed: usize) -> String {
    let failed = if matches!(op, Op::Pack { .. }) { all } else { failed.min(all) };
    if all <= 1 {
        return match op {
            Op::Copy => crate::t!("error.copy", "what" => what),
            Op::Move => crate::t!("error.move", "what" => what),
            Op::Extract => crate::t!("error.extract", "what" => what),
            Op::Trash => crate::t!("error.trash", "what" => what),
            Op::Forever => crate::t!("error.delete", "what" => what),
            Op::Mkdir => crate::t!("error.create", "what" => what),
            Op::Pack { .. } => crate::t!("error.pack", "what" => what),
        };
    }
    let done = all - failed;
    match op {
        Op::Copy => crate::tn!("error.counted_copy", failed, "done" => crate::i18n::digits(done.to_string()), "all" => crate::i18n::digits(all.to_string())),
        Op::Move => crate::tn!("error.counted_move", failed, "done" => crate::i18n::digits(done.to_string()), "all" => crate::i18n::digits(all.to_string())),
        Op::Extract => crate::tn!("error.counted_extract", failed, "done" => crate::i18n::digits(done.to_string()), "all" => crate::i18n::digits(all.to_string())),
        Op::Trash => crate::tn!("error.counted_trash", failed, "done" => crate::i18n::digits(done.to_string()), "all" => crate::i18n::digits(all.to_string())),
        Op::Forever => crate::tn!("error.counted_delete", failed, "done" => crate::i18n::digits(done.to_string()), "all" => crate::i18n::digits(all.to_string())),
        Op::Mkdir => crate::t!("error.create", "what" => what),
        Op::Pack { .. } => crate::tn!("error.counted_pack", failed, "done" => crate::i18n::digits(done.to_string()), "all" => crate::i18n::digits(all.to_string())),
    }
}

/// What `run` did: what failed, with why; the record of what can be undone (empty for
/// `Forever`); and, when it was stopped, the line that says how far it got ("Stopped: 120 of
/// 400 copied").
pub struct Ran {
    pub failed: Vec<(PathBuf, io::Error)>,
    pub rec: Record,
    pub stopped: Option<String>,
}

/// Run `op` on every item in turn (`dst`: where to, or the archive for a pack), `at(i)`
/// before item `i`; `password` opens a locked archive. `stop`, set by the app's Stop, ends it
/// between items and inside a large file: the file it was on is removed (a move keeps its
/// original), what was done stays and can be undone, the rest is not started.
pub fn run(
    op: Op,
    items: &[PathBuf],
    dst: &Path,
    password: Option<&str>,
    stop: &Arc<AtomicBool>,
    at: impl FnMut(usize),
) -> Ran {
    run_counted(op, items, dst, password, stop, &Arc::default(), at)
}

/// `run`, with `bytes` counting how far it is inside an item where that is known (an
/// extract), for the apps' progress line.
pub fn run_counted(
    op: Op,
    items: &[PathBuf],
    dst: &Path,
    password: Option<&str>,
    stop: &Arc<AtomicBool>,
    bytes: &Arc<Bytes>,
    at: impl FnMut(usize),
) -> Ran {
    under(stop, bytes, || run_items(op, items, dst, password, at))
}

/// `run_counted` for an operation of its own on each item: `f`, which keeps what can be undone
/// in the record it is given.
pub(crate) fn run_each(
    op: Op,
    items: &[PathBuf],
    stop: &Arc<AtomicBool>,
    bytes: &Arc<Bytes>,
    at: impl FnMut(usize),
    f: impl FnMut(&mut Record, &Path) -> io::Result<()>,
) -> Ran {
    under(stop, bytes, || one_by_one(op, items, 0, Record::new(op.kind()), at, f))
}

fn under<T>(stop: &Arc<AtomicBool>, bytes: &Arc<Bytes>, f: impl FnOnce() -> T) -> T {
    crate::stop::during(stop, || crate::stop::counting(bytes, || crate::machine::mounts_once(|| cfs::refusals_once(|| cfs::waits_once(f)))))
}

pub use crate::stop::Bytes;

fn run_items(
    op: Op,
    items: &[PathBuf],
    dst: &Path,
    password: Option<&str>,
    mut at: impl FnMut(usize),
) -> Ran {
    let mut rec = Record::new(op.kind());
    // Nothing is copied, moved, extracted, packed or made into the bin's panel: a real `@bin`
    // folder would hide the bin from then on.
    if !matches!(op, Op::Trash | Op::Forever) && crate::bin::inside(dst) {
        let no = || io::Error::new(io::ErrorKind::PermissionDenied, crate::t!("bin.read_only"));
        let failed = if items.is_empty() { vec![(dst.to_path_buf(), no())] } else { items.iter().map(|i| (i.clone(), no())).collect() };
        return Ran { failed, rec, stopped: None };
    }
    let stopped = |done: usize| Some(stopped_line(op, done, items.len()));
    if let Op::Pack { hide_names } = op {
        at(0);
        return match crate::archive::create_locked(dst, items, password, hide_names) {
            Ok(()) => {
                rec.done(dst, dst);
                Ran { failed: vec![], rec, stopped: None }
            }
            Err(e) if crate::stop::is(&e) => Ran { failed: vec![], rec, stopped: stopped(0) },
            // Failed for a cause of its own while Stop was pressed: both are said.
            Err(e) if crate::stop::asked() => Ran { failed: vec![(dst.to_path_buf(), e)], rec, stopped: stopped(0) },
            Err(e) => Ran { failed: vec![(dst.to_path_buf(), e)], rec, stopped: None },
        };
    }
    let mut failed = vec![];
    // The items still to do, one at a time, and how many were done before them.
    let (mut rest, mut base, mut place): (Vec<PathBuf>, usize, Vec<usize>) = (items.to_vec(), 0, (0..items.len()).collect());
    // Files of one folder of an archive: unpacked in one pass, not each from the archive's start
    // (a game database unpacked beside its archive, #1821).
    if op == Op::Copy
        && cfs::writable(dst).is_ok()
        && let Some((archive, names)) = crate::archive::one_pass(items, dst)
    {
        at(0);
        let (wrote, r) = crate::archive::copy_out_files(&archive, &names, dst, password);
        let by = written(&wrote);
        let mut done = 0;
        for p in items {
            let to = cfs::target(p, dst);
            // What the pass wrote, never a file that came meanwhile; under the name it took.
            if let Some(took) = by.get(to.as_path()) {
                rec.done(p, took);
                done += 1;
            } else if let Err(e) = &r {
                failed.push((p.clone(), io::Error::new(e.kind(), e.to_string())));
            }
        }
        match r {
            Err(e) if crate::stop::is(&e) => return Ran { failed: vec![], rec, stopped: stopped(done) },
            Err(_) if crate::stop::asked() => return Ran { failed, rec, stopped: stopped(done) },
            Ok(()) => return Ran { failed, rec, stopped: None },
            // Failed on one entry (locked, broken) of an archive whose entries are read apart:
            // the rest that did not come out go one at a time, so each healthy file still comes
            // out and the bad one says why. A broken stream would break again for each.
            Err(_) if !crate::archive::entries_apart(&archive) => return Ran { failed, rec, stopped: None },
            Err(_) => {
                (rest, place) = items.iter().enumerate().filter(|(_, p)| !by.contains_key(cfs::target(p, dst).as_path())).map(|(i, p)| (p.clone(), i)).unzip();
                base = done;
                failed.clear();
            }
        }
    }
    let items = &rest[..];
    // Items whose job writes one archive: written once for them all, not once each (#1821).
    if let Some(each) = in_one_archive(op, items, dst, password, &mut at) {
        let (mut done, mut stop) = (0, false);
        for (p, r) in items.iter().zip(each) {
            match r {
                Some(Ok(())) => done += 1,
                Some(Err(e)) if crate::stop::is(&e) => stop = true,
                Some(Err(e)) => failed.push((p.clone(), e)),
                None => {}
            }
        }
        // Stopped only when it left one undone: Stop pressed after the last is done is late.
        let stopped = (stop || done + failed.len() < items.len()).then(|| stopped_line(op, base + done, base + items.len()));
        return Ran { failed, rec, stopped };
    }
    // Finder is started once for a list of items, not for each. Nothing to undo: a Mac's Trash
    // gives nothing back (`trash_restores`). Only a copy has items done before these (`base`).
    #[cfg(target_os = "macos")]
    if op == Op::Trash {
        let (failed, stopped) = put_lists(items, at, cfs::trash_many);
        return Ran { failed, rec, stopped };
    }
    one_by_one(op, items, base, rec, |i| at(place[i]), |rec, p| match op {
        Op::Forever => cfs::delete_locked(p, password),
        _ => rec.run(p, dst, password),
    })
}

/// `f` on every item in turn, `at(i)` before item `i`, until Stop, whose line counts the `base`
/// items done before these too.
fn one_by_one(
    op: Op,
    items: &[PathBuf],
    base: usize,
    mut rec: Record,
    mut at: impl FnMut(usize),
    mut f: impl FnMut(&mut Record, &Path) -> io::Result<()>,
) -> Ran {
    let stopped = |done: usize| Some(stopped_line(op, base + done, base + items.len()));
    let mut failed = vec![];
    for (i, p) in items.iter().enumerate() {
        if crate::stop::asked() {
            return Ran { stopped: stopped(i - failed.len()), failed, rec };
        }
        at(i);
        match f(&mut rec, p) {
            Err(e) if crate::stop::is(&e) => {
                return Ran { stopped: stopped(i - failed.len()), failed, rec };
            }
            // Failed for a cause of its own while Stop was pressed: both are said.
            Err(e) if crate::stop::asked() => {
                let done = i - failed.len();
                failed.push((p.clone(), e));
                return Ran { stopped: stopped(done), failed, rec };
            }
            Err(e) => failed.push((p.clone(), e)),
            Ok(()) => {}
        }
    }
    Ran { failed, rec, stopped: None }
}

/// `items` put in the bin a list at a time (`put`, which gives a result for each), `at` before
/// each list: what failed, and the line for one that was stopped. Stop ends it between the lists,
/// and inside one where `put` looks at it. A list that Finder did not answer in time ends it too: the
/// items of the lists after it are not sent, and each is said to have failed for that.
#[cfg(any(target_os = "macos", all(unix, test)))]
fn put_lists(items: &[PathBuf], mut at: impl FnMut(usize), mut put: impl FnMut(&[PathBuf]) -> Vec<io::Result<()>>) -> (Vec<(PathBuf, io::Error)>, Option<String>) {
    let (mut failed, mut done, mut tried) = (vec![], 0, 0);
    let mut late = None;
    for list in items.chunks(crate::os_bin::LIST) {
        if let Some(late) = &late {
            tried += list.len();
            failed.extend(list.iter().map(|p| (p.clone(), io::Error::other(String::clone(late)))));
            continue;
        }
        if crate::stop::asked() {
            break;
        }
        at(tried);
        tried += list.len();
        for (p, r) in list.iter().zip(put(list)) {
            match r {
                Ok(()) => done += 1,
                // Not tried.
                Err(e) if crate::stop::is(&e) => tried -= 1,
                Err(e) => {
                    if crate::os_bin::timed_out(&e) {
                        late = Some(e.to_string());
                    }
                    failed.push((p.clone(), e));
                }
            }
        }
    }
    let stopped = (tried < items.len()).then(|| stopped_line(Op::Trash, done, items.len()));
    (failed, stopped)
}

/// Each item's outcome in a job that writes one archive (`in_one_archive`): `None`, not started
/// (stopped before it).
type Each = Vec<Option<io::Result<()>>>;

/// The outcome of one writing of an archive, for the items `idx` that went into it: the error
/// to the first, and said again for the rest; Stop's to the first alone, the rest not started.
fn spread(each: &mut Each, idx: &[usize], r: io::Result<()>) {
    let Err(e) = r else {
        idx.iter().for_each(|&i| each[i] = Some(Ok(())));
        return;
    };
    let (kind, said, stop) = (e.kind(), e.to_string(), crate::stop::is(&e));
    let mut first = Some(e);
    for &i in idx {
        each[i] = match first.take() {
            Some(e) => Some(Err(e)),
            None if stop => None,
            None => Some(Err(io::Error::new(kind, said.clone()))),
        };
    }
}

/// A job of many items that writes one archive: deleted from it, copied or moved into it from
/// the disk (or from another archive), moved out of it. That archive is written once for them
/// all, not once each, which for 300 files in a 2 GB zip was 300 copies of it, a `.tar.xz` or
/// 7z unpacked and packed 300 times (#1821). Each item's outcome; `None` for a job that goes an
/// item at a time (one item, a move within one archive, items of several archives).
fn in_one_archive(op: Op, items: &[PathBuf], dst: &Path, password: Option<&str>, at: &mut impl FnMut(usize)) -> Option<Each> {
    if items.len() < 2 || !matches!(op, Op::Copy | Op::Move | Op::Forever) {
        return None;
    }
    let n = items.len();
    // All of them in one archive: it, and their names in it.
    let one = || -> Option<(PathBuf, Vec<String>)> {
        let mut a = None;
        let mut names = vec![];
        for p in items {
            let (archive, inner) = cfs::out_of_archive(p)?;
            if a.get_or_insert_with(|| archive.clone()) != &archive {
                return None;
            }
            names.push(inner);
        }
        a.map(|a| (a, names))
    };
    let into = || cfs::into_archive(dst);
    let mut each: Each = (0..n).map(|_| None).collect();
    let all = (0..n).collect::<Vec<_>>();
    // Into a folder of the archive (or its top): each source under its own name. Into a new name,
    // each goes as a copy one at a time takes it (the first takes the name, the next go into it).
    let into_folder = || into().filter(|(a, inner)| crate::archive::is_folder(a, inner).unwrap_or(false));
    match op {
        // Never `Op::Trash`: there is no bin in an archive, and each is refused (`fs::trash_when`).
        Op::Forever => {
            let (a, names) = one()?;
            at(0);
            let mut idx = vec![];
            for i in 0..n {
                match cfs::writable(&items[i]) {
                    Ok(()) => idx.push(i),
                    Err(e) => each[i] = Some(Err(e)),
                }
            }
            if !idx.is_empty() {
                let names: Vec<String> = idx.iter().map(|&i| names[i].clone()).collect();
                spread(&mut each, &idx, crate::archive::remove(&a, &names, password));
            }
        }
        Op::Copy => {
            into_folder()?;
            at(0);
            match cfs::copy_into_archive_each(items, dst, password, false) {
                Ok(rs) => each = rs.into_iter().map(|r| Some(r.map(drop))).collect(),
                Err(e) => spread(&mut each, &all, Err(e)),
            }
        }
        Op::Move => match one() {
            Some((a, names)) => {
                // Within one archive: renamed there, one at a time.
                if into().is_some_and(|(b, _)| b == a) {
                    return None;
                }
                // Out of it first, each whole, on the disk or into the other archive.
                if into().is_some() {
                    into_folder()?;
                    at(0);
                    // Each must be one that may be taken out of its archive, as a move of it alone
                    // asks first: never copied into the other when it cannot then be taken out.
                    let mut idx = vec![];
                    for (i, p) in items.iter().enumerate() {
                        // A disk image, a mailbox, a nested archive, the bin: refused here.
                        match cfs::writable(p) {
                            Ok(()) => idx.push(i),
                            Err(e) => each[i] = Some(Err(e)),
                        }
                    }
                    let srcs: Vec<PathBuf> = idx.iter().map(|&i| items[i].clone()).collect();
                    match cfs::copy_into_archive_each(&srcs, dst, password, true) {
                        Ok(rs) => idx.iter().zip(rs).for_each(|(&i, r)| each[i] = Some(r.map(drop))),
                        Err(e) => {
                            spread(&mut each, &idx, Err(e));
                            return Some(each);
                        }
                    }
                } else {
                    for (i, p) in items.iter().enumerate() {
                        if crate::stop::asked() {
                            break;
                        }
                        at(i);
                        let r = cfs::move_out_of_archive(p, dst, password).map(drop);
                        let stopped = r.as_ref().is_err_and(crate::stop::is);
                        each[i] = Some(r);
                        if stopped {
                            break;
                        }
                    }
                }
                // Then taken out of it, all at once: what is out whole goes, Stop or not, never
                // in two places.
                let idx: Vec<usize> = (0..n).filter(|&i| matches!(each[i], Some(Ok(())))).collect();
                if !idx.is_empty() {
                    let names: Vec<String> = idx.iter().map(|&i| names[i].clone()).collect();
                    let r = crate::stop::during(&Default::default(), || crate::archive::remove(&a, &names, password));
                    spread(&mut each, &idx, r);
                }
            }
            None => {
                // From the disk into an archive; never the archive itself (a new case of its
                // name is a rename, `rename_locked`).
                let (a, _) = into_folder()?;
                if items.iter().any(|p| cfs::out_of_archive(p).is_some() || cfs::same_file(p, &a)) {
                    return None;
                }
                at(0);
                let mut idx = vec![];
                // What each held before it was packed: one that changed meanwhile stays.
                let mut before = HashMap::new();
                for (i, p) in items.iter().enumerate() {
                    match cfs::movable_into_archive(p) {
                        Ok(()) => {
                            idx.push(i);
                            before.insert(i, cfs::tree_stamp(p));
                        }
                        Err(e) => each[i] = Some(Err(e)),
                    }
                }
                let srcs: Vec<PathBuf> = idx.iter().map(|&i| items[i].clone()).collect();
                match cfs::copy_into_archive_each(&srcs, dst, password, true) {
                    // Each that went in whole is deleted from the disk.
                    Ok(rs) => {
                        for (&i, r) in idx.iter().zip(rs) {
                            each[i] = Some(r.and_then(|_| cfs::delete_moved_in(&items[i], &before[&i])));
                        }
                    }
                    Err(e) => spread(&mut each, &idx, Err(e)),
                }
            }
        },
        _ => return None,
    }
    Some(each)
}

/// "Stopped: 120 of 400 copied": how far `op` got of `all` items when it was stopped.
pub fn stopped_line(op: Op, done: usize, all: usize) -> String {
    let key = match op {
        Op::Copy => "stop.done.copy",
        Op::Move => "stop.done.move",
        Op::Extract => "stop.done.extract",
        Op::Trash => "stop.done.trash",
        Op::Forever => "stop.done.delete",
        Op::Pack { .. } => "stop.done.pack",
        Op::Mkdir => return t!("stop.stopped"),
    };
    tn!(key, done, "all" => crate::i18n::digits(all.to_string()))
}

/// What undo did.
#[derive(Debug, serde::Serialize)]
pub struct Undone {
    /// What was undone, as `Record::label` says it.
    pub label: String,
    pub done: usize,
    /// One line for each item left as it is: its path and why.
    pub refused: Vec<String>,
    /// The items moved, renamed or trashed that are back where they were.
    pub back: Vec<PathBuf>,
    /// What it changed: `Record::touched`, for the sizes measured again.
    pub touched: Vec<PathBuf>,
    /// What was refused for a reason that can pass, its copies kept, and what waits for a newer
    /// record: back into the history (`History::undone`).
    #[serde(skip)]
    pub again: Option<Record>,
    /// Set when something of it went back into the history: what the next undo takes.
    pub next: Option<String>,
    /// Set with `next`: the operation that waits for it, and older ones behind (`History::held`).
    pub waits: Option<String>,
    /// The files it wrote anew: which one each change had taken the place of (as it took it, its
    /// birth time too), and which it is now; none where it went over another file than its own,
    /// so the one it had taken is gone.
    #[serde(skip)]
    renewed: HashMap<Took, (Id, Option<Id>)>,
    /// What can never be undone, as far as this undo could see.
    #[serde(skip)]
    dead: Dead,
    /// The files of kept changes found back (`Record::recheck`), with their record's `at`.
    #[serde(skip)]
    found: Vec<(u64, PathBuf)>,
    /// A change refused at least twice went back (in part): what blocked it has gone.
    #[serde(skip)]
    freed: bool,
}

/// The last operations, the newest last; for the app run only.
///
/// What a replace or a preview's change is refused for now stays, with its copy, and an older one of
/// the same file waits for it, as it can only be undone after that. Any other record neither stays
/// nor waits. The records never move; `turn` picks the one the next undo takes.
#[derive(Default, Debug)]
pub struct History {
    list: VecDeque<Record>,
    /// How many were kept so far: tells the desktop app's page that a new one came.
    pub pushed: u64,
}

type Place = ((u64, u128), OsString);

/// Where the file of a replace or a preview's change is: by the folder's own number, so a link to it
/// is the same place, and the name in small letters where the system finds it in either.
fn place(i: &Item) -> Option<Place> {
    let name = i.to.file_name()?;
    let either = cfg!(any(windows, target_os = "macos", target_os = "ios"));
    Some((i.pin.as_ref()?.dir, if either { name.to_string_lossy().to_lowercase().into() } else { name.to_owned() }))
}

/// Which file was where when a replace or a preview's change took its place.
type Took = ((u64, u128), Place);

/// A change kept with its copies, to try again when refused.
fn keeps(k: Kind) -> bool {
    matches!(k, Kind::Replace | Kind::Edit)
}

/// An operation whose undo takes away what it left, and with it what a kept change wrote there.
fn takes(k: Kind) -> bool {
    !matches!(k, Kind::Replace | Kind::Edit | Kind::Attrs | Kind::Trash)
}

fn took(i: &Item) -> Option<Took> {
    i.took.map(|t| (t.dev, t.ino)).zip(place(i))
}

/// The file such a change wrote, as a newer change of it took it.
fn wrote(i: &Item) -> Option<Took> {
    i.pin.as_ref().map(|p| (p.file.dev, p.file.ino)).zip(place(i))
}

impl History {
    /// Keep `r` when anything in it can be undone; says whether it was kept.
    pub fn push(&mut self, mut r: Record) -> bool {
        if r.is_empty() {
            return false;
        }
        while self.list.len() >= KEEP
            && let Some(old) = self.list.pop_front()
        {
            old.forget();
        }
        self.pushed += 1;
        r.at = self.pushed;
        self.list.push_back(r);
        true
    }

    /// `u` has ended: what is left of its record goes back where it was, under what was done
    /// meanwhile. Called for every undo, before the next `pop`.
    ///
    /// The files it wrote anew are still the ones the older records of them wrote, so those get
    /// to know them by their new number (`Pin::file`): only the record whose file this one had taken,
    /// so no other program's file becomes theirs. That is the newest older one that wrote a file of
    /// that number, as a disk gives freed numbers out again.
    pub fn undone(&mut self, u: &mut Undone) {
        // What blocked it often blocked other kept changes too (a hard link to several files, a
        // locked folder): those refused for long are tried again first, the newest first, so the
        // files it let go step back together, not one after another (#1562).
        if u.freed {
            for r in self.list.iter_mut().filter(|r| keeps(r.kind)) {
                r.tried = r.tried.min(1);
            }
        }
        let at = u.dead.rec.at;
        let older = self.list.iter_mut().rev().filter(|r| r.at < at && matches!(r.kind, Kind::Replace | Kind::Edit));
        for (kind, i) in older.flat_map(|r| {
            let kind = r.kind;
            r.items.iter_mut().map(move |i| (kind, i))
        }) {
            if let Some((taken, now)) = wrote(i).and_then(|w| u.renewed.remove(&w))
                && let Some(pin) = &mut i.pin
            {
                // The file the newer change took had this one's number, but was made after this
                // one wrote its file: another program's file that got the freed number. So this
                // change's file was gone already, as when the newer one went over another file.
                let now = now.filter(|_| taken.same_not_reused(&pin.file));
                match now {
                    Some(now) => {
                        pin.file = now;
                        // Written over just now: it is there.
                        i.there = true;
                    }
                    // Its file was taken and is not there any more. A find and replace knows its
                    // file by number, and takes no file there now for its own, also not one given
                    // that freed number again (#1732): it is never undone (`replace::write_back`
                    // refuses a pin with no content). (One whose file the system did not describe,
                    // `Id::untold`, is never reached here: no change took a file of number 0.)
                    None if kind == Kind::Replace => pin.sum = None,
                    // A preview's change goes by content and may still go back over what is there;
                    // the file it took is gone all the same, so the one that wrote that is told too
                    // (the loop goes on to the older ones), whatever its own stale number now says.
                    None => {
                        if let Some((t, taken)) = took(i).zip(i.took) {
                            u.renewed.insert(t, (taken, None));
                        }
                    }
                }
            }
        }
        for r in &mut self.list {
            let at = r.at;
            for i in r.items.iter_mut().filter(|i| u.found.iter().any(|(a, to)| *a == at && *to == i.to)) {
                i.there = true;
            }
        }
        // Not what it wrote any more, and a newer change of the same file was made while this was
        // out of the history: it waits for that one, as any older change does.
        let gone = &mut u.dead;
        let newer = self.list.iter().filter(|r| r.at > gone.rec.at && matches!(r.kind, Kind::Replace | Kind::Edit));
        let newer: HashSet<Place> = newer.flat_map(|r| &r.items).filter_map(place).collect();
        let waits: Vec<Item> = gone.rec.items.extract_if(.., |i| place(i).is_some_and(|p| newer.contains(&p))).collect();
        if !waits.is_empty() {
            gone.last = false;
            u.again.get_or_insert_with(|| gone.rec.bare()).items.extend(waits);
        }
        if let Some(r) = u.again.take() {
            self.keep(r);
            u.next = self.next();
            u.waits = self.held();
        }
    }

    fn keep(&mut self, r: Record) {
        let i = self.list.partition_point(|o| o.at < r.at);
        self.list.insert(i, r);
    }

    /// The record to undo, out of the history; what is left of it goes back with `keep`, before
    /// the next is taken.
    pub fn pop(&mut self) -> Option<Record> {
        let (i, waits, _) = self.turn()?;
        let mut r = self.list.remove(i)?;
        let mut waits = waits.into_iter();
        (r.waiting, r.items) = std::mem::take(&mut r.items).into_iter().partition(|_| waits.next() == Some(true));
        if takes(r.kind) {
            let to: HashSet<&Path> = r.items.iter().map(|i| i.to.as_path()).filter(|p| !p.as_os_str().is_empty()).collect();
            let newer = self.list.iter().filter(|o| o.at > r.at && keeps(o.kind) && o.tried > 0);
            r.recheck = (newer.flat_map(|o| o.items.iter().map(move |i| (o.at, i))))
                .filter(|(_, i)| !i.there && i.to.ancestors().any(|a| to.contains(a)))
                .filter_map(|(at, i)| Some((at, i.to.clone(), i.pin.as_ref()?.dir)))
                .collect();
        }
        Some(r)
    }

    /// The operation that waits for the kept change the next undo takes, as `Record::label` says
    /// it: nothing older is undone before it. One that waits for another kept change is named
    /// once that one's turn comes.
    pub fn held(&self) -> Option<String> {
        self.turn().and_then(|(_, _, held)| held).filter(|&(_, by_turn)| by_turn).map(|(i, _)| self.list[i].label())
    }

    /// What Ctrl+Z would undo, as `Record::label` says it.
    pub fn next(&self) -> Option<String> {
        let (i, waits, _) = self.turn()?;
        let r = &self.list[i];
        Some(r.label_of(&r.items.iter().zip(waits).filter(|(_, w)| !w).map(|(i, _)| i).collect::<Vec<_>>()))
    }

    /// Whose turn it is, and which of its items wait: the newest record with one that does not,
    /// refused at most once so far (so it is tried again at once); else the one refused least.
    /// Third, the record held, if one is, and whether the change whose turn it is holds it.
    ///
    /// Held is the newest move, rename, copy, pack, extract, new folder, new file or sync whose undo
    /// would take away the file of a newer kept change, or a folder it is in: the change could
    /// then never go back (#1547). Nothing older than it gets a turn, so each older one is still
    /// tried only after it, as without the hold. Only while the change has been refused and its
    /// file was there, in the very folder it was changed in, at that undo (`Item::there`), or, for
    /// one waiting behind a newer change of that file, at the newer one's: in another folder of
    /// that name, or gone, it can never go back, and holds nothing. Reads nothing from
    /// disk: the apps ask it for the label of the next undo while they draw.
    fn turn(&self) -> Option<(usize, Vec<bool>, Option<(usize, bool)>)> {
        // Each place a newer kept change has a file in, and whether that file was there.
        let mut newer = HashMap::new();
        // shortcut: paths as recorded, so a move that reaches the file by another spelling (a link
        // to its folder) is not held, and undone as before.
        // The files of the kept changes seen, each with its record's index: what is in a folder
        // comes right after the folder in this order, so it is found without a scan.
        let mut kept: BTreeSet<(&Path, usize)> = BTreeSet::new();
        let mut turn: Option<(u32, usize, Vec<bool>)> = None;
        // Whose turn it is is settled; the rest only looks for the one held.
        let mut settled = false;
        // The record held, and whether the change whose turn it is holds it.
        let mut held = None;
        // The oldest kept change refused so far: past it, with no kept file seen, none is held.
        let oldest = self.list.iter().position(|r| keeps(r.kind) && r.tried > 0);
        for (n, r) in self.list.iter().enumerate().rev() {
            if settled && kept.is_empty() && oldest.is_none_or(|o| o >= n) {
                break;
            }
            let keeps = keeps(r.kind);
            let under = |to: &Path| kept.range((to, 0)..).take_while(|(k, _)| k.starts_with(to)).map(|&(_, o)| o).collect::<Vec<_>>();
            let holders: Vec<usize> = if takes(r.kind) { r.items.iter().filter(|i| !i.to.as_os_str().is_empty()).flat_map(|i| under(&i.to)).collect() } else { vec![] };
            if !holders.is_empty() {
                held = Some((n, turn.as_ref().is_some_and(|t| holders.contains(&t.1))));
                break;
            }
            // Only one refused so far: one not tried yet is newer, so its turn comes first anyway.
            // One that waits behind a newer change of its file is there as that one found it.
            let there = |i: &Item| i.there && place(i).and_then(|p| newer.get(&p)).is_none_or(|&t| t);
            kept.extend(r.items.iter().filter(|i| keeps && r.tried > 0 && there(i)).map(|i| (i.to.as_path(), n)));
            if !settled {
                let waits: Vec<bool> = r.items.iter().map(|i| keeps && place(i).is_some_and(|p| newer.contains_key(&p))).collect();
                let tried = r.tried.max(1);
                if waits.contains(&false) && turn.as_ref().is_none_or(|t| tried < t.0) {
                    turn = Some((tried, n, waits));
                    settled = tried == 1;
                }
            }
            if keeps {
                for i in &r.items {
                    if let Some(p) = place(i) {
                        newer.entry(p).or_insert(i.there);
                    }
                }
            }
        }
        turn.map(|(_, n, waits)| (n, waits, held))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> crate::fs::Scratch {
        crate::fs::Scratch::named(&format!("undo-{name}"))
    }

    /// `super::run`, never stopped, as the tests before Stop took it.
    fn run(
        op: Op,
        items: &[PathBuf],
        dst: &Path,
        password: Option<&str>,
        at: impl FnMut(usize),
    ) -> (Vec<(PathBuf, io::Error)>, Record) {
        let r = super::run(op, items, dst, password, &Arc::default(), at);
        (r.failed, r.rec)
    }

    #[test]
    fn run_goes_on_past_a_failed_item() {
        let d = tmp("run");
        fs::create_dir(d.join("to")).unwrap();
        fs::write(d.join("a.txt"), "a").unwrap();
        let (items, missing) = (
            vec![d.join("a.txt"), d.join("gone.txt")],
            d.join("gone.txt"),
        );
        let mut seen = vec![];
        let (failed, rec) = run(Op::Copy, &items, &d.join("to"), None, |i| seen.push(i));
        assert_eq!(seen, [0, 1]);
        assert_eq!(failed.len(), 1);
        assert_eq!(failed[0].0, missing);
        assert!(d.join("to/a.txt").is_file());
        assert_eq!((rec.kind(), rec.items.len()), (Kind::Copy, 1));

        let (failed, rec) = run(Op::Move, &items, &d.join("to/sub"), None, |_| {});
        assert_eq!(failed.len(), 1);
        assert!(!d.join("a.txt").exists());
        assert_eq!((rec.kind(), rec.items.len()), (Kind::Move, 1));

        let zip = d.join("p.zip");
        let (failed, rec) = run(
            Op::Pack { hide_names: true },
            &[d.join("to")],
            &zip,
            None,
            |_| {},
        );
        assert!(failed.is_empty() && zip.is_file());
        assert_eq!((rec.kind(), rec.items.len()), (Kind::Pack, 1));
        let (failed, rec) = run(
            Op::Pack { hide_names: true },
            std::slice::from_ref(&missing),
            &d.join("q.zip"),
            None,
            |_| {},
        );
        assert_eq!(failed.len(), 1);
        assert_eq!(failed[0].0, d.join("q.zip"));
        assert!(rec.is_empty());

        let (failed, rec) = run(
            Op::Forever,
            &[zip.clone(), missing],
            Path::new(""),
            None,
            |_| {},
        );
        assert_eq!(failed.len(), 1);
        assert!(!zip.exists());
        assert!(rec.is_empty(), "for good is not undone");

        let (failed, rec) = run(
            Op::Mkdir,
            &[d.join("new/deep")],
            Path::new(""),
            None,
            |_| {},
        );
        assert!(failed.is_empty() && d.join("new/deep").is_dir());
        assert_eq!(rec.items.len(), 2);
    }

    #[test]
    fn touches_names_the_folders_that_change() {
        let (src, dst) = (vec![PathBuf::from("/a/x")], Path::new("/b"));
        assert_eq!(Op::Copy.touches(&src, dst), [PathBuf::from("/b/new")]);
        assert_eq!(
            Op::Move.touches(&src, dst),
            [PathBuf::from("/a/x"), PathBuf::from("/b/new")]
        );
        assert_eq!(Op::Forever.touches(&src, Path::new("")), src);
        assert_eq!(
            Op::Pack { hide_names: false }.touches(&src, Path::new("/b/p.zip")),
            [PathBuf::from("/b/p.zip")]
        );
    }

    #[test]
    fn undo_move_and_its_refusals() {
        let d = tmp("move");
        fs::create_dir(d.join("docs")).unwrap();
        for f in ["a.txt", "b.txt", "c.txt"] {
            fs::write(d.join(f), f).unwrap();
        }
        let mut r = Record::new(Kind::Move);
        for f in ["a.txt", "b.txt", "c.txt"] {
            r.run(&d.join(f), &d.join("docs"), None).unwrap();
        }
        assert_eq!(r.label(), "move 3 items to docs");
        // b changed since, the place c came from is taken again.
        fs::write(d.join("docs/b.txt"), "changed").unwrap();
        fs::write(d.join("c.txt"), "new c").unwrap();
        let u = r.undo(|_| {});
        assert_eq!(u.done, 1);
        assert_eq!(u.back, [d.join("a.txt")], "only what came back");
        assert_eq!(u.refused.len(), 2, "{:?}", u.refused);
        assert!(
            u.refused
                .iter()
                .any(|e| e.contains("b.txt") && e.contains(&t!("undo.changed")))
        );
        assert!(
            u.refused
                .iter()
                .any(|e| e.contains("c.txt") && e.contains(&t!("undo.taken")))
        );
        assert_eq!(fs::read_to_string(d.join("a.txt")).unwrap(), "a.txt");
        assert_eq!(
            fs::read_to_string(d.join("c.txt")).unwrap(),
            "new c",
            "never overwritten"
        );
        assert!(d.join("docs/c.txt").exists() && d.join("docs/b.txt").exists());
    }

    #[test]
    fn undo_rename_in_place() {
        let d = tmp("rename");
        fs::write(d.join("a.txt"), "x").unwrap();
        let mut r = Record::new(Kind::Move);
        r.run(&d.join("a.txt"), &d.join("b.txt"), None).unwrap();
        assert_eq!(r.label(), "rename a.txt → b.txt");
        assert_eq!(r.undo(|_| {}).done, 1);
        assert!(d.join("a.txt").exists() && !d.join("b.txt").exists());
    }

    /// A file another program makes at the old name right before undo's rename stays, the undo is
    /// refused and the file keeps its new name (#1526); so for a batch.
    #[test]
    fn undo_of_a_rename_never_replaces_a_file_made_meanwhile() {
        let d = tmp("rename-meanwhile");
        for batch in [false, true] {
            fs::write(d.join("b.txt"), "ours").unwrap();
            let mut r = Record::new(if batch { Kind::Rename } else { Kind::Move });
            r.done(&d.join("a.txt"), &d.join("b.txt"));
            cfs::MEANWHILE.set(Some(|to| if to.ends_with("a.txt") { fs::write(to, "theirs").unwrap() }));
            let u = r.undo(|_| {});
            cfs::MEANWHILE.set(None);
            assert_eq!((u.done, u.refused.len()), (0, 1), "{:?}", u.refused);
            assert_eq!(fs::read_to_string(d.join("a.txt")).unwrap(), "theirs");
            assert_eq!(fs::read_to_string(d.join("b.txt")).unwrap(), "ours");
            fs::remove_file(d.join("a.txt")).unwrap();
        }
    }

    #[test]
    fn undo_batch_rename_swaps_back() {
        let d = tmp("batch");
        fs::write(d.join("a"), "A").unwrap();
        fs::write(d.join("b"), "B").unwrap();
        fs::write(d.join("c"), "C").unwrap();
        let plan = [("a", "b"), ("b", "a"), ("c", "d")].map(|(f, t)| crate::rename::Planned {
            from: f.into(),
            to: t.into(),
            conflict: None,
        });
        crate::rename::apply(&d, &plan).unwrap();
        let mut r = Record::new(Kind::Rename);
        plan.iter()
            .for_each(|p| r.done(&d.join(&p.from), &d.join(&p.to)));
        // The name c gave up is taken since.
        fs::write(d.join("c"), "new").unwrap();
        let u = r.undo(|_| {});
        assert_eq!((u.done, u.refused.len()), (2, 1), "{:?}", u.refused);
        assert_eq!(fs::read_to_string(d.join("a")).unwrap(), "A");
        assert_eq!(fs::read_to_string(d.join("b")).unwrap(), "B");
        assert_eq!(fs::read_to_string(d.join("c")).unwrap(), "new");
        assert!(d.join("d").exists());
    }

    #[test]
    fn undo_mkdir_only_when_empty() {
        let d = tmp("mkdir");
        let mut r = Record::new(Kind::Mkdir);
        r.run(&d.join("x/y"), Path::new(""), None).unwrap();
        assert_eq!(r.label(), "new folder \"x\"");
        let u = r.undo(|_| {});
        assert_eq!(u.done, 2);
        assert!(!d.join("x").exists());
        let mut r = Record::new(Kind::Mkdir);
        r.run(&d.join("z"), Path::new(""), None).unwrap();
        fs::write(d.join("z/f"), "").unwrap();
        let u = r.undo(|_| {});
        assert_eq!(u.done, 0);
        assert!(u.refused[0].contains(&t!("undo.not_empty")));
        assert!(d.join("z/f").exists());
    }

    /// Many items go to the bin a list at a time (#1945), each failure named, and Stop says how
    /// many went: between two lists, and in the middle of one.
    #[cfg(unix)]
    #[test]
    fn items_go_to_the_bin_in_lists() {
        let n = crate::os_bin::LIST;
        let items: Vec<PathBuf> = (0..2 * n + 3).map(|i| PathBuf::from(i.to_string())).collect();
        let no = || Err(io::Error::other("no"));
        let mut starts = vec![];
        let (failed, stopped) = put_lists(&items, |i| starts.push(i), |l| l.iter().map(|p| if p.ends_with("5") || p.ends_with("401") { no() } else { Ok(()) }).collect());
        assert_eq!(starts, [0, n, 2 * n]);
        assert_eq!(failed.iter().map(|(p, _)| p.to_str().unwrap()).collect::<Vec<_>>(), ["5", "401"]);
        assert_eq!(stopped, None);
        // Finder did not answer the second list in time: the third is not sent, and all that is
        // not in the bin is named with why.
        let mut lists = 0;
        let (failed, stopped) = put_lists(&items, |_| {}, |l| {
            lists += 1;
            l.iter().map(|_| if lists == 2 { Err(io::Error::other("Finder got an error: AppleEvent timed out. (-1712)")) } else { Ok(()) }).collect()
        });
        assert_eq!((lists, stopped), (2, None));
        assert_eq!(failed.iter().map(|(p, _)| p).collect::<Vec<_>>(), items[n..].iter().collect::<Vec<_>>());
        assert!(failed.iter().all(|(_, e)| crate::os_bin::timed_out(e)));
        for inside in [false, true] {
            let stop = Arc::new(AtomicBool::new(false));
            let mut lists = 0;
            let (failed, stopped) = crate::stop::during(&stop, || {
                put_lists(&items, |_| {}, |l| {
                    lists += 1;
                    stop.store(true, std::sync::atomic::Ordering::Relaxed);
                    l.iter().enumerate().map(|(i, _)| if i == 0 { no() } else if inside && i > 9 { crate::stop::check() } else { Ok(()) }).collect()
                })
            });
            assert_eq!((lists, failed.len()), (1, 1));
            assert_eq!(stopped, Some(stopped_line(Op::Trash, if inside { 9 } else { n - 1 }, items.len())));
        }
    }

    /// Finder's own put of a list: all go in one call, names with quotes too, and when one of the
    /// list has gone meanwhile the others still go (#1945). In the real Trash, so only in CI.
    #[cfg(target_os = "macos")]
    #[test]
    fn finder_puts_a_list_in_the_trash() {
        if !in_ci() {
            return;
        }
        // A dialog Finder puts up, which no one answers here, ends the wait by Stop.
        let (stop, done) = (Arc::new(AtomicBool::new(false)), std::sync::mpsc::channel::<()>());
        let late = stop.clone();
        std::thread::spawn(move || {
            if done.1.recv_timeout(crate::test_limit(std::time::Duration::from_secs(60))) == Err(std::sync::mpsc::RecvTimeoutError::Timeout) {
                late.store(true, std::sync::atomic::Ordering::Relaxed);
            }
        });
        crate::stop::during(&stop, finder_puts_lists);
        drop(done.0);
    }

    #[cfg(target_os = "macos")]
    fn finder_puts_lists() {
        let d = tmp("finder-list");
        let items: Vec<PathBuf> = ["cox-1945-a.txt", "cox-1945 \"b\".txt", "cox-1945-ø.txt", "cox-1945-folder"].iter().map(|n| d.join(n)).collect();
        items[..3].iter().for_each(|p| fs::write(p, "x").unwrap());
        fs::create_dir(&items[3]).unwrap();
        crate::os_bin::put_list(&items.iter().map(|p| crate::os_bin::place(p).unwrap()).collect::<Vec<_>>()).unwrap();
        assert!(items.iter().all(|p| fs::symlink_metadata(p).is_err()));
        // The folder goes as Finder is handed the list, so the call gets an item it cannot find.
        items[..3].iter().for_each(|p| fs::write(p, "x").unwrap());
        fs::create_dir(&items[3]).unwrap();
        let r = crate::os_bin::put_many(&items, |l| fs::remove_dir(&items[3]).and_then(|()| crate::os_bin::put_list(l)), cfs::trash);
        assert!(r[..3].iter().all(Result::is_ok), "{r:?}");
        assert!(items.iter().all(|p| fs::symlink_metadata(p).is_err()));
        // Through the operation: the one that is not there is the one failure.
        items[..3].iter().for_each(|p| fs::write(p, "x").unwrap());
        let (failed, rec) = run(Op::Trash, &items, Path::new(""), None, |_| {});
        assert_eq!(failed.iter().map(|(p, _)| p).collect::<Vec<_>>(), [&items[3]], "{failed:?}");
        assert!(rec.is_empty() && items.iter().all(|p| fs::symlink_metadata(p).is_err()));
    }

    /// What undo takes away goes to the trash, so these touch the real one: only in CI.
    fn in_ci() -> bool {
        std::env::var_os("CI").is_some()
    }

    /// A folder on the disk of the tests' bin, which is in their own home in the temporary folder
    /// (a disk of its own on NetBSD); on Windows, whose bin is the real one, the folder of the
    /// tests.
    fn on_bin_disk() -> PathBuf {
        if cfg!(windows) { std::env::current_dir().unwrap() } else { crate::dirs::home_dir().unwrap() }
    }

    /// Undo of a copy never deletes for good: where the bin cannot take the copy, it is refused and
    /// the copy stays. So a write into the copy that its stamp misses (the same size, within one
    /// tick of the clock file times come from) ends in the bin at worst (#1547).
    #[cfg(unix)]
    #[test]
    fn undo_of_a_copy_the_bin_cannot_take_keeps_it() {
        use std::os::unix::fs::PermissionsExt;
        // It takes the bin's lock, as the others that touch the bin, so only in CI; and root may
        // change a folder it may not write.
        // SAFETY: no arguments, nothing shared.
        if !in_ci() || unsafe { libc::geteuid() } == 0 {
            return;
        }
        let d = tmp("copy-kept");
        fs::create_dir_all(d.join("src")).unwrap();
        fs::create_dir(d.join("out")).unwrap();
        fs::write(d.join("src/f"), "one").unwrap();
        let mut r = Record::new(Kind::Copy);
        r.run(&d.join("src"), &d.join("out"), None).unwrap();
        // The copy cannot leave its folder: not into the bin, nor anywhere.
        fs::set_permissions(d.join("out"), fs::Permissions::from_mode(0o555)).unwrap();
        let u = r.undo(|_| {});
        fs::set_permissions(d.join("out"), fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!((u.done, u.refused.len()), (0, 1), "{:?}", u.refused);
        assert_eq!(fs::read_to_string(d.join("out/src/f")).unwrap(), "one");
    }

    #[test]
    fn undo_copy_refuses_a_changed_copy() {
        if !in_ci() {
            return;
        }
        let d = tmp("copy");
        if !cfs::trash_takes(std::slice::from_ref(&d.to_path_buf())) {
            return;
        }
        fs::create_dir_all(d.join("src/deep")).unwrap();
        fs::create_dir(d.join("out")).unwrap();
        fs::write(d.join("src/deep/f.txt"), "one").unwrap();
        fs::write(d.join("src/g.txt"), "two").unwrap();
        let mut r = Record::new(Kind::Copy);
        r.run(&d.join("src/deep"), &d.join("out"), None).unwrap();
        r.run(&d.join("src/g.txt"), &d.join("out"), None).unwrap();
        // A file inside the copied folder changed: that copy stays.
        fs::write(d.join("out/deep/f.txt"), "edited").unwrap();
        let u = r.undo(|_| {});
        assert_eq!(u.done, 1, "{:?}", u.refused);
        assert!(!d.join("out/g.txt").exists() && d.join("out/deep/f.txt").exists());
        assert!(d.join("src/g.txt").exists(), "the original stays");
    }

    /// `x.h` and `X.h` of one folder of a compressed tar, copied in one pass: both come out and
    /// are recorded under the names they took (`X (2).h` where the disk ignores case), so the
    /// job says nothing is missing and undo takes back both (#1048).
    #[test]
    fn a_one_pass_copy_of_names_in_two_cases_is_recorded_as_written() {
        let d = tmp("two-cases");
        let tgz = d.join("h.tar.gz");
        let mut t = tar::Builder::new(flate2::write::GzEncoder::new(fs::File::create(&tgz).unwrap(), flate2::Compression::default()));
        for (name, text) in [("inc/x.h", "lower"), ("inc/X.h", "upper")] {
            let mut h = tar::Header::new_gnu();
            h.set_size(text.len() as u64);
            h.set_mode(0o644);
            t.append_data(&mut h, name, text.as_bytes()).unwrap();
        }
        t.into_inner().unwrap().finish().unwrap();
        fs::create_dir(d.join("out")).unwrap();
        fs::write(d.join("probe"), "").unwrap();
        let ignores_case = d.join("PROBE").exists();
        let items = [tgz.join("inc/x.h"), tgz.join("inc/X.h")];
        assert!(crate::archive::one_pass(&items, &d.join("out")).is_some(), "one pass");
        let (failed, rec) = run(Op::Copy, &items, &d.join("out"), None, |_| {});
        assert!(failed.is_empty(), "{failed:?}");
        let upper = d.join("out").join(if ignores_case { "X (2).h" } else { "X.h" });
        let tos: Vec<_> = rec.items.iter().map(|i| i.to.clone()).collect();
        assert_eq!(tos, [d.join("out/x.h"), upper.clone()]);
        assert_eq!(fs::read_to_string(&upper).unwrap(), "upper");
        if in_ci() && cfs::trash_takes(std::slice::from_ref(&d.to_path_buf())) {
            let u = rec.undo(|_| {});
            assert_eq!(u.done, 2, "{:?}", u.refused);
            assert!(!d.join("out/x.h").exists() && !upper.exists());
        }
    }

    #[test]
    fn copy_into_a_folder_that_was_there_is_not_undone() {
        let d = tmp("merge");
        fs::create_dir_all(d.join("src/deep")).unwrap();
        fs::create_dir_all(d.join("out/deep")).unwrap();
        fs::write(d.join("out/deep/mine.txt"), "keep").unwrap();
        let mut r = Record::new(Kind::Copy);
        r.run(&d.join("src/deep"), &d.join("out"), None).unwrap();
        assert!(r.is_empty());
    }

    #[test]
    fn undo_trash_restores() {
        if (cfg!(windows) && !in_ci()) || !trash_restores() {
            return;
        }
        let d = on_bin_disk().join(format!("target-undo-trash-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        if !cfs::trash_takes(std::slice::from_ref(&d)) {
            return fs::remove_dir_all(&d).unwrap();
        }
        fs::write(d.join("gone.txt"), "back").unwrap();
        let mut r = Record::new(Kind::Trash);
        r.run(&d.join("gone.txt"), Path::new(""), None).unwrap();
        assert!(!d.join("gone.txt").exists());
        let u = r.undo(|_| {});
        assert_eq!(u.done, 1, "{:?}", u.refused);
        assert_eq!(
            fs::read_to_string(d.join("gone.txt")).unwrap(),
            "back",
            "back under its whole name"
        );
        // Trashed again and its place taken: refused, nothing overwritten.
        let mut r = Record::new(Kind::Trash);
        r.run(&d.join("gone.txt"), Path::new(""), None).unwrap();
        fs::write(d.join("gone.txt"), "new").unwrap();
        let u = r.undo(|_| {});
        assert_eq!((u.done, u.refused.len()), (0, 1));
        assert_eq!(fs::read_to_string(d.join("gone.txt")).unwrap(), "new");
        fs::remove_dir_all(&d).unwrap();
    }

    /// Undo of a delete made through a folder that is a link to another disk: the info file
    /// names the place from that disk's top, and undo, asked for the place as the pane named
    /// it, finds it the same and puts it back there.
    #[cfg(all(unix, not(any(target_os = "macos", target_os = "ios", target_os = "android", target_os = "illumos", target_os = "solaris"))))]
    #[test]
    fn undo_trash_through_a_linked_folder() {
        let d = crate::fs::Scratch::named("undo-link");
        let d = fs::canonicalize(&*d).unwrap();
        let big = d.join("big");
        fs::create_dir(&big).unwrap();
        fs::set_permissions(&big, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        std::os::unix::fs::symlink(&big, d.join("link")).unwrap();
        fs::write(big.join("f.txt"), "f").unwrap();
        // SAFETY: getuid cannot fail.
        let uid = unsafe { libc::getuid() };
        let bin = big.join(format!(".Trash-{uid}"));
        crate::xdg_trash::make(&bin).unwrap();
        let real = cfs::real_place(&d.join("link/f.txt")).unwrap();
        let name = crate::xdg_trash::put_in_bin(&bin, &real).unwrap();
        let info = bin.join("info").join(format!("{name}.trashinfo"));
        assert!(fs::read_to_string(&info).unwrap().contains("\nPath=f.txt\n"));
        restore_item(&info, &comparable(&d.join("link/f.txt"))).unwrap();
        assert_eq!(fs::read_to_string(big.join("f.txt")).unwrap(), "f");
        assert!(fs::symlink_metadata(&info).is_err());
    }

    /// Undo of a delete on a disk whose mount point is not UTF-8: out of that disk's bin, never out
    /// of the bin of the disk whose name is what the odd one shows as (#2046). Named by its own
    /// path, and through a link with a plain name.
    #[cfg(all(unix, not(any(target_os = "macos", target_os = "ios", target_os = "android", target_os = "illumos", target_os = "solaris"))))]
    #[test]
    fn undo_trash_on_a_disk_whose_mount_point_is_not_utf8() {
        use std::os::unix::ffi::OsStrExt;
        let d = crate::fs::Scratch::named("undo-latin1");
        let d = fs::canonicalize(&*d).unwrap();
        // SAFETY: getuid cannot fail.
        let uid = unsafe { libc::getuid() };
        let disk = d.join(std::ffi::OsStr::from_bytes(b"dr\xefve"));
        let shown = PathBuf::from(disk.to_string_lossy().into_owned());
        for top in [&disk, &shown] {
            fs::create_dir(top).unwrap();
            fs::set_permissions(top, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        }
        std::os::unix::fs::symlink(&disk, d.join("link")).unwrap();
        crate::machine::TABLE.set(Some(vec![disk.clone(), shown.clone()]));
        cfs::OFF_HOME.set(true);
        let mut got = Vec::new();
        for at in [disk.join("a.txt"), d.join("link/b.txt")] {
            let name = at.file_name().unwrap();
            // The other disk's bin has an entry of that name, from the same place on its disk.
            fs::write(shown.join(name), "other").unwrap();
            let theirs = super::run(Op::Trash, &[shown.join(name)], Path::new(""), None, &Default::default(), |_| {});
            fs::write(&at, "mine").unwrap();
            let ran = super::run(Op::Trash, std::slice::from_ref(&at), Path::new(""), None, &Default::default(), |_| {});
            let binned = disk.join(format!(".Trash-{uid}/files")).join(name).exists() && !at.exists();
            let mut h = History::default();
            h.push(ran.rec);
            let u = h.pop().map(|r| r.undo_until(&Default::default(), |_| {}));
            got.push((at, theirs.failed, ran.failed, binned, u));
        }
        crate::machine::TABLE.set(None);
        cfs::OFF_HOME.set(false);
        for (at, theirs, failed, binned, u) in got {
            assert!(theirs.is_empty() && failed.is_empty() && binned, "{at:?}: {theirs:?} {failed:?} {binned}");
            let u = u.expect("kept for undo");
            assert_eq!((u.done, fs::read_to_string(&at).ok().as_deref()), (1, Some("mine")), "{at:?}: {u:?}");
            let name = at.file_name().unwrap();
            assert!(shown.join(format!(".Trash-{uid}/files")).join(name).exists() && !shown.join(name).exists(), "the other disk's stays");
        }
    }

    /// The first file ever deleted on a slow share, whose last look came in late, from before the
    /// put made its bin: undo asks the share again and brings the file back (#2050). And when the
    /// share does not answer that look, the record is kept for a later undo.
    #[cfg(all(unix, not(any(target_os = "macos", target_os = "ios", target_os = "android", target_os = "illumos", target_os = "solaris"))))]
    #[test]
    fn undo_of_a_slow_shares_first_delete_finds_the_bin_just_made() {
        use crate::bin::fd::{Far, FAR_LOOKS};
        use std::sync::atomic::Ordering::SeqCst;
        for gone in [false, true] {
            let d = crate::fs::Scratch::named("undo-slow-share");
            let d = fs::canonicalize(&*d).unwrap();
            let share = d.join("share");
            fs::create_dir(&share).unwrap();
            fs::set_permissions(&share, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
            let f = share.join("first.txt");
            fs::write(&f, "first").unwrap();
            // SAFETY: getuid cannot fail.
            let bin = share.join(format!(".Trash-{}", unsafe { libc::getuid() }));
            // The first look is late, its deadline past from the start. The next have time, but the
            // second still finds what was there before the put, as one that began before it does;
            // with `gone` the disk is dead by then.
            let hang = Arc::new(AtomicBool::new(false));
            let (at, dead, looks) = (bin.clone(), hang.clone(), std::sync::atomic::AtomicUsize::new(0));
            let look = move |_: &Path| {
                let began = std::time::Instant::now();
                while std::time::Instant::now() <= began {
                    std::hint::spin_loop();
                }
                while dead.load(SeqCst) {
                    std::thread::park();
                }
                ((looks.fetch_add(1, SeqCst) > 1 && at.join("info").is_dir()).then(|| crate::bin::fd::Bin::at(at.clone())).into_iter().collect(), None)
            };
            let slow = if gone { std::time::Duration::from_millis(1) } else { crate::test_limit(std::time::Duration::from_secs(60)) };
            let far: &'static Far = Box::leak(Box::new(Far::new(std::time::Duration::ZERO, slow, Arc::new(look))));
            crate::machine::TABLE.set(Some(vec![share.clone()]));
            crate::machine::TABLE_FAR.set(true);
            cfs::OFF_HOME.set(true);
            FAR_LOOKS.set(Some(far));
            let top = (share.clone(), String::new());
            drop(far.start(&top));
            while far.silent(&top) {
                std::thread::yield_now();
            }
            let ran = super::run(Op::Trash, std::slice::from_ref(&f), Path::new(""), None, &Default::default(), |_| {});
            let binned = bin.join("files/first.txt").exists();
            hang.store(gone, SeqCst);
            let u = ran.rec.undo_until(&Default::default(), |_| {});
            assert!(gone || far.started(&top) == 3, "found by the look asked for again");
            crate::machine::TABLE.set(None);
            crate::machine::TABLE_FAR.set(false);
            cfs::OFF_HOME.set(false);
            FAR_LOOKS.set(None);
            assert!(ran.failed.is_empty() && binned, "{:?}", ran.failed);
            if gone {
                assert_eq!((u.done, u.refused.len()), (0, 1));
                assert!(u.again.is_some_and(|r| r.items.len() == 1), "kept: {:?}", u.refused);
                assert!(bin.join("files/first.txt").exists());
            } else {
                assert_eq!((u.done, fs::read_to_string(&f).ok().as_deref()), (1, Some("first")), "{:?}", u.refused);
            }
        }
    }

    /// The home bin on a share that did not answer the undo's look, which ends right after it: the
    /// item is refused as on a disk that did not answer, not as gone, and the next undo brings it back.
    #[cfg(all(unix, not(any(target_os = "macos", target_os = "ios", target_os = "android", target_os = "illumos", target_os = "solaris"))))]
    #[test]
    fn an_undo_keeps_its_record_when_the_home_bins_disk_answers_right_after_its_look() {
        use crate::bin::fd::{Far, FAR_LOOKS};
        let d = crate::fs::Scratch::named("undo-home-late");
        let d = fs::canonicalize(&*d).unwrap();
        let home = d.join("data");
        let f = d.join("a.txt");
        fs::write(&f, "a").unwrap();
        crate::dirs::DATA.set(Some(home.clone()));
        let ran = super::run(Op::Trash, std::slice::from_ref(&f), Path::new(""), None, &Default::default(), |_| {});
        crate::machine::TABLE.set(Some(vec![home.clone()]));
        crate::machine::TABLE_FAR.set(true);
        FAR_LOOKS.set(Some(Far::hung(&[&home])));
        // A sync's whole undo waits by the same look.
        let sync = {
            let _held = Holding::wait(std::iter::empty()).unwrap();
            FAR_LOOKS.set(None);
            left_out(&home.join("Trash/info/a.txt.trashinfo"))
        };
        FAR_LOOKS.set(Some(Far::hung(&[&home])));
        // It answers before the first item's turn.
        let u = ran.rec.undo_until(&Default::default(), |_| FAR_LOOKS.set(None));
        crate::machine::TABLE.set(None);
        crate::machine::TABLE_FAR.set(false);
        let stayed = !f.exists();
        let next = u.again.as_ref().map(|r| r.undo(|_| {}).done);
        crate::dirs::DATA.set(None);
        assert!(ran.failed.is_empty() && stayed, "{:?}", ran.failed);
        assert_eq!(sync, Some(t!("notice.bin_silent", "path" => home.display())));
        assert_eq!(u.done, 0);
        assert!(u.refused.len() == 1 && u.refused[0].contains(&t!("notice.bin_silent", "path" => home.display())), "{:?}", u.refused);
        assert_eq!((next, fs::read_to_string(&f).ok().as_deref()), (Some(1), Some("a")));
    }

    /// A home bin made a link that is not followed after the delete: undo says why and keeps the
    /// record, and brings the file back once the bin is put right.
    #[cfg(all(unix, not(any(target_os = "macos", target_os = "ios"))))]
    #[test]
    fn an_undo_out_of_a_home_bin_no_longer_followed_keeps_its_record() {
        let d = crate::fs::Scratch::named("undo-home-lost");
        let d = fs::canonicalize(&*d).unwrap();
        let (home, moved, f) = (d.join("data/Trash"), d.join("moved"), d.join("a.txt"));
        fs::write(&f, "a").unwrap();
        crate::dirs::DATA.set(Some(d.join("data")));
        let ran = super::run(Op::Trash, std::slice::from_ref(&f), Path::new(""), None, &Default::default(), |_| {});
        fs::rename(home.join("files"), &moved).unwrap();
        std::os::unix::fs::symlink(&moved, home.join("files")).unwrap();
        let u = ran.rec.undo(|_| {});
        fs::remove_file(home.join("files")).unwrap();
        fs::rename(&moved, home.join("files")).unwrap();
        let next = u.again.as_ref().map(|r| r.undo(|_| {}).done);
        crate::dirs::DATA.set(None);
        assert_eq!(u.done, 0);
        let why = t!("bin.files_link", "path" => home.join("files").display(), "bin" => home.display());
        assert!(u.refused.len() == 1 && u.refused[0].contains(&why), "{:?}", u.refused);
        assert_eq!((next, fs::read_to_string(&f).ok().as_deref()), (Some(1), Some("a")));
    }

    /// The same on a system whose put is Coxswain's own: the bin is not asked, the item kept.
    #[cfg(any(target_os = "android", target_os = "illumos", target_os = "solaris"))]
    #[test]
    fn an_undo_out_of_a_home_bin_that_did_not_answer_waits() {
        HELD.set(Some(crate::bin::fd::Looked { home_on: Some("/net/x".into()), ..Default::default() }));
        SILENT_BIN.set(false);
        let r = restore(Path::new("/a.txt"), Path::new("a.txt"), 0);
        // A sync's whole undo waits by the same look.
        let sync = left_out(Path::new("a.txt"));
        HELD.set(None);
        assert_eq!(sync, Some(t!("notice.bin_silent", "path" => "/net/x")));
        assert_eq!(r.unwrap_err().to_string(), t!("notice.bin_silent", "path" => "/net/x"));
        assert!(SILENT_BIN.replace(false));
    }

    /// Stop ends an undo's wait for a share that is slow to answer: nothing is done, and the record
    /// is kept, so the next undo brings the file back.
    #[cfg(all(unix, not(any(target_os = "macos", target_os = "ios", target_os = "android", target_os = "illumos", target_os = "solaris"))))]
    #[test]
    fn stop_ends_the_wait_for_a_slow_share_and_keeps_the_record() {
        use crate::bin::fd::{Far, FAR_LOOKS};
        let d = crate::fs::Scratch::named("undo-far-stop");
        let d = fs::canonicalize(&*d).unwrap();
        let (home, share, f) = (d.join("data"), d.join("share"), d.join("a.txt"));
        fs::create_dir(&share).unwrap();
        fs::write(&f, "a").unwrap();
        crate::dirs::DATA.set(Some(home));
        let ran = super::run(Op::Trash, std::slice::from_ref(&f), Path::new(""), None, &Default::default(), |_| {});
        // Stop is pressed once the look is under way, which never ends by itself.
        let stop = Arc::new(AtomicBool::new(false));
        let pressed = stop.clone();
        let look = move |_: &Path| {
            pressed.store(true, std::sync::atomic::Ordering::SeqCst);
            loop {
                std::thread::park()
            }
        };
        let long = crate::test_limit(std::time::Duration::from_secs(60));
        let far: &'static Far = Box::leak(Box::new(Far::new(long, long, Arc::new(look))));
        crate::machine::TABLE.set(Some(vec![share.clone()]));
        crate::machine::TABLE_FAR.set(true);
        FAR_LOOKS.set(Some(far));
        let u = ran.rec.undo_until(&stop, |_| {});
        let silent = far.silent(&(share, String::new()));
        crate::machine::TABLE.set(None);
        crate::machine::TABLE_FAR.set(false);
        FAR_LOOKS.set(None);
        let stayed = !f.exists();
        let next = u.again.as_ref().map(|r| r.undo(|_| {}).done);
        crate::dirs::DATA.set(None);
        assert!(ran.failed.is_empty() && stayed && !silent, "{:?} {silent}", ran.failed);
        assert_eq!((u.done, u.refused), (0, vec![t!("stop.stopped")]));
        assert_eq!((next, f.exists()), (Some(1), true));
    }

    /// A home bin the user linked to a folder of their own, whole or its `info` alone: a put, the
    /// list, the lock and undo all go through it (#2050). Empty takes what is listed, never a file
    /// that was in that folder before, and the folder it leads to is not itself put in the bin.
    #[cfg(all(unix, not(any(target_os = "macos", target_os = "ios"))))]
    #[test]
    fn a_home_bin_the_user_linked_is_used_by_put_list_lock_and_undo() {
        use crate::bin::fd;
        for part in ["", "info"] {
            let d = crate::fs::Scratch::named("undo-home-link");
            let d = fs::canonicalize(&*d).unwrap();
            let (home, other) = (d.join("data/Trash"), d.join("big/bin"));
            fs::create_dir_all(other.join("files")).unwrap();
            fs::create_dir_all(if part.is_empty() { d.join("data") } else { home.clone() }).unwrap();
            for p in [d.clone(), d.join("data"), d.join("big"), other.clone(), other.join("files")] {
                fs::set_permissions(p, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
            }
            std::os::unix::fs::symlink(&other, if part.is_empty() { home.clone() } else { home.join(part) }).unwrap();
            if !part.is_empty() {
                fs::set_permissions(&home, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
            }
            let mine = [other.join("mine.txt"), other.join("files/mine.txt")];
            for m in &mine {
                fs::write(m, "never in a bin").unwrap();
            }
            crate::dirs::DATA.set(Some(d.join("data")));
            let files = ["a.txt", "b.txt"].map(|n| d.join(n));
            for f in &files {
                fs::write(f, "x").unwrap();
            }
            let ran = super::run(Op::Trash, &files, Path::new(""), None, &Default::default(), |_| {});
            let went = files.iter().all(|f| !f.exists());
            let bins = fd::bins();
            let listed = fd::list_in(&bins).len();
            let held = fd::hold(&bins).map(|h| (h.len(), fd::hold(&bins).is_err()));
            let itself = cfs::trash(&d.join("big"));
            let u = ran.rec.undo(|_| {});
            fs::write(&files[0], "x").unwrap();
            let again = cfs::trash(&files[0]);
            let emptied = fd::empty_in(&fd::bins());
            crate::dirs::DATA.set(None);
            assert!(ran.failed.is_empty() && went, "{part}: {:?}", ran.failed);
            assert_eq!(listed, 2, "{part}: listed");
            assert_eq!(held.unwrap(), (1, true), "{part}: locked");
            assert_eq!(itself.unwrap_err().to_string(), t!("bin.holds_bin", "folder" => d.join("big").display()), "{part}");
            assert_eq!((u.done, files[1].exists()), (2, true), "{part}: {:?}", u.refused);
            again.unwrap();
            assert_eq!((emptied.done, emptied.failed.len()), (1, 0), "{part}: {emptied:?}");
            assert!(mine.iter().all(|m| m.exists()), "{part}: a file that was never in the bin stays");
        }
    }

    /// A home bin that is a link others could lead elsewhere, to nothing, or into another disk's
    /// bin: refused by name before anything moves or is made, as no list would show it (#2050).
    #[cfg(all(unix, not(any(target_os = "macos", target_os = "ios"))))]
    #[test]
    fn a_home_bin_linked_where_no_list_looks_refuses_the_put() {
        let mode = |p: &Path, m| fs::set_permissions(p, std::os::unix::fs::PermissionsExt::from_mode(m)).unwrap();
        for (to, part, open) in [("open/bin", "", true), ("bin", "", true), ("nowhere", "", false), ("nowhere", "info", false), (".Trash-7", "", false), ("hop/bin", "info", true), ("own", "files", false)] {
            let d = crate::fs::Scratch::named("undo-home-away");
            let d = fs::canonicalize(&*d).unwrap();
            let (home, other) = (d.join("data/Trash"), d.join(to));
            if to != "nowhere" {
                fs::create_dir_all(&other).unwrap();
                mode(&other, 0o700);
                mode(other.parent().unwrap(), 0o755);
                // The folder itself, or the one it is in, open to all.
                if open {
                    mode(if to == "bin" { &other } else { other.parent().unwrap() }, 0o777);
                }
            }
            let mut target = other.clone();
            if to.starts_with("hop") {
                // Through a link of the user's in a folder others may write.
                target = d.join("hop/link");
                fs::create_dir(d.join("safe")).unwrap();
                mode(&d.join("safe"), 0o700);
                std::os::unix::fs::symlink(d.join("safe"), &target).unwrap();
            }
            fs::create_dir_all(if part.is_empty() { d.join("data") } else { home.clone() }).unwrap();
            mode(&d, 0o755);
            let link = if part.is_empty() { home.clone() } else { home.join(part) };
            std::os::unix::fs::symlink(&target, &link).unwrap();
            let f = d.join("a.txt");
            fs::write(&f, "x").unwrap();
            crate::dirs::DATA.set(Some(d.join("data")));
            let r = cfs::trash(&f);
            crate::dirs::DATA.set(None);
            // `files` never, though the folder is the user's own: Empty would reach through it.
            let why = if part == "files" { t!("bin.files_link", "path" => link.display(), "bin" => home.display()) } else { t!("bin.home_link", "path" => link.display()) };
            assert_eq!(r.unwrap_err().to_string(), why, "{to} {part}");
            assert_eq!(fs::read_to_string(&f).unwrap(), "x");
            assert!(!other.exists() || fs::read_dir(&other).unwrap().next().is_none(), "{to} {part}: nothing made there");
        }
    }

    /// Undo of a delete whose put named no info file (a Flatpak's `gio trash`): found in the
    /// bins by its place and time, and put back; one deleted before the undo's time is not.
    #[cfg(all(unix, not(any(target_os = "macos", target_os = "ios", target_os = "android", target_os = "illumos", target_os = "solaris"))))]
    #[test]
    fn undo_trash_finds_an_unnamed_put_in_the_bins() {
        let d = crate::fs::Scratch::named("undo-unnamed");
        let d = fs::canonicalize(&*d).unwrap();
        let home = crate::xdg_trash::dir().unwrap();
        crate::xdg_trash::make(&home).unwrap();
        let f = d.join("found.txt");
        fs::write(&f, "back").unwrap();
        crate::xdg_trash::put_in_bin(&home, &f).unwrap();
        assert!(fs::symlink_metadata(&f).is_err());
        assert_eq!(restore(&f, Path::new(""), i64::MAX).unwrap_err().kind(), io::ErrorKind::NotFound);
        restore(&f, Path::new(""), 0).unwrap();
        assert_eq!(fs::read_to_string(&f).unwrap(), "back");
    }

    /// An undo restores only out of a bin whose lock it holds: an item in a bin its one look
    /// left out (a far disk that did not answer then) is refused and stays in the bin, never
    /// restored unlocked (#1949).
    #[cfg(all(unix, not(any(target_os = "macos", target_os = "ios", target_os = "android", target_os = "illumos", target_os = "solaris"))))]
    #[test]
    fn undo_restores_only_out_of_the_bins_it_holds() {
        let d = crate::fs::Scratch::named("undo-held");
        let d = fs::canonicalize(&*d).unwrap();
        let home = crate::xdg_trash::dir().unwrap();
        crate::xdg_trash::make(&home).unwrap();
        let f = d.join("held.txt");
        fs::write(&f, "held").unwrap();
        let n = crate::xdg_trash::put_in_bin(&home, &f).unwrap();
        let info = home.join("info").join(format!("{n}.trashinfo"));
        // Its one look found no bin: none held.
        HELD.set(Some(crate::bin::fd::Looked::default()));
        let r = restore(&f, &info, 0);
        HELD.set(None);
        assert_eq!(r.unwrap_err().kind(), io::ErrorKind::NotFound);
        assert!(fs::symlink_metadata(&f).is_err() && home.join("files").join(&n).exists());
        // A disk's bin whose disk did not answer: said so, and kept for a later undo.
        let (top, b) = (d.join("top"), d.join("top/.Trash-1"));
        fs::create_dir_all(b.join("info")).unwrap();
        let far_info = b.join("info/x.trashinfo");
        HELD.set(Some(crate::bin::fd::Looked { bins: vec![], silent: vec![crate::bin::fd::Silent { top: top.clone(), since: 0 }], ..Default::default() }));
        SILENT_BIN.set(false);
        // A sync's folder aside there makes the whole sync undo wait (`left_out`).
        assert_eq!(left_out(&far_info), Some(t!("notice.bin_silent", "path" => top.display())));
        let r = restore_item(&far_info, &top.join("x"));
        HELD.set(None);
        assert_eq!(r.unwrap_err().to_string(), t!("notice.bin_silent", "path" => top.display()));
        assert!(SILENT_BIN.replace(false));
        {
            let _held = Holding::wait(std::iter::empty()).unwrap();
            restore(&f, &info, 0).unwrap();
        }
        assert_eq!(fs::read_to_string(&f).unwrap(), "held");
    }

    /// An undo of many items put in the bin without a name lists the bins once, not once per
    /// item; two puts of one place come back newest first, each once.
    #[cfg(all(unix, not(any(target_os = "macos", target_os = "ios", target_os = "android", target_os = "illumos", target_os = "solaris"))))]
    #[test]
    fn undo_of_many_unnamed_puts_lists_the_bins_once() {
        let d = crate::fs::Scratch::named("undo-unnamed-many");
        let d = fs::canonicalize(&*d).unwrap();
        let home = crate::xdg_trash::dir().unwrap();
        crate::xdg_trash::make(&home).unwrap();
        let files: Vec<PathBuf> = (0..6).map(|i| d.join(format!("f{i}.txt"))).collect();
        for f in &files {
            fs::write(f, f.display().to_string()).unwrap();
            crate::xdg_trash::put_in_bin(&home, f).unwrap();
        }
        LISTINGS.set(0);
        {
            let _listing = Listing::start();
            for f in &files {
                restore(f, Path::new(""), 0).unwrap();
            }
            assert!(Listing::start().is_none(), "one listing per undo, not nested");
        }
        assert_eq!(LISTINGS.get(), 1);
        assert!(files.iter().all(|f| fs::read_to_string(f).unwrap() == f.display().to_string()));
        // Items no longer in the bin: the bins listed afresh once in the undo, not once each.
        LISTINGS.set(0);
        {
            let _listing = Listing::start();
            for f in &files {
                assert_eq!(restore(f, Path::new(""), 0).unwrap_err().kind(), io::ErrorKind::NotFound);
            }
        }
        assert_eq!(LISTINGS.get(), 2, "the first listing and one afresh");
        // Outside an undo, each restore lists afresh.
        fs::remove_file(&files[0]).unwrap();
        fs::write(&files[0], "x").unwrap();
        crate::xdg_trash::put_in_bin(&home, &files[0]).unwrap();
        restore(&files[0], Path::new(""), 0).unwrap();
        assert_eq!(LISTINGS.get(), 3);
    }

    /// Undo of a delete whose file went to the home bin from another disk: back across, with its
    /// bytes, and no empty file left at its place (#977); a place taken since is refused and
    /// kept.
    #[cfg(all(unix, not(any(target_os = "macos", target_os = "ios", target_os = "android", target_os = "illumos", target_os = "solaris"))))]
    #[test]
    fn undo_trash_restores_across_disks() {
        let d = crate::fs::Scratch::named("undo-across");
        let bin = d.join("Trash");
        fs::create_dir_all(bin.join("files")).unwrap();
        fs::create_dir_all(bin.join("info")).unwrap();
        fs::create_dir_all(d.join("place")).unwrap();
        let put = |name: &str| {
            fs::write(bin.join("files").join(name), "bytes").unwrap();
            let info = bin.join("info").join(format!("{name}.trashinfo"));
            let at = d.join("place/report.txt");
            fs::write(&info, format!("[Trash Info]\nPath={}\nDeletionDate=2026-11-18T12:00:00\n", at.display())).unwrap();
            info
        };
        let info = put("report.txt");
        cfs::ACROSS.set(true);
        let r = restore_item(&info, &comparable(&d.join("place/report.txt")));
        cfs::ACROSS.set(false);
        r.unwrap();
        assert_eq!(fs::read_to_string(d.join("place/report.txt")).unwrap(), "bytes");
        assert!(fs::symlink_metadata(bin.join("files/report.txt")).is_err());
        assert!(fs::symlink_metadata(&info).is_err());
        // Its place taken since: refused, the file there and the item both kept.
        fs::write(d.join("place/report.txt"), "new").unwrap();
        let info = put("report.txt");
        cfs::ACROSS.set(true);
        let r = restore_item(&info, &comparable(&d.join("place/report.txt")));
        cfs::ACROSS.set(false);
        assert_eq!(r.unwrap_err().kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read_to_string(d.join("place/report.txt")).unwrap(), "new");
        assert_eq!(fs::read_to_string(bin.join("files/report.txt")).unwrap(), "bytes");
    }

    /// An undo out of a bin another Coxswain is busy in waits, and Stop ends the wait: refused,
    /// with nothing done unlocked.
    #[cfg(all(unix, not(target_os = "macos"), not(target_os = "ios")))]
    #[test]
    fn undo_out_of_a_busy_bin_hears_stop() {
        let home = crate::dirs::data_dir().unwrap().join("Trash");
        fs::create_dir_all(home.join("info")).unwrap();
        fs::create_dir_all(home.join("files")).unwrap();
        // Another test in this process may hold the same bin for a moment (#1731): wait for it.
        let limit = std::time::Instant::now() + crate::test_limit(std::time::Duration::from_secs(10));
        let _other = loop {
            match crate::bin::fd::hold(&crate::bin::fd::bins()) {
                Err(e) if e.kind() == io::ErrorKind::WouldBlock && std::time::Instant::now() < limit => {
                    std::thread::sleep(std::time::Duration::from_millis(20))
                }
                held => break held.unwrap(),
            }
        };
        let stop = Arc::new(AtomicBool::new(true));
        let u = Record::new(Kind::Trash).undo_until(&stop, |_| {});
        assert_eq!((u.done, u.refused.len()), (0, 1), "{:?}", u.refused);
    }

    /// Refused once it is next again; refused twice the next undo goes on to the one before it, but
    /// not to one that changed the same file, which would find that file changed and be given up.
    #[test]
    fn a_kept_undo_is_next_and_then_lets_an_unrelated_one_by() {
        let pinned = |p: &str, at, tried| {
            let mut r = Record::new(Kind::Replace);
            r.done_pinned(Path::new("/kept/0"), Path::new(p), crate::pinned::Pin { dir: (0, 0), file: Default::default(), sum: None }, Id::default());
            Record { at, tried, ..r }
        };
        for (other, tried, next) in [("/d/b", 1, "a"), ("/d/b", 2, "b"), ("/d/a", 2, "a")] {
            let mut h = History::default();
            h.push(pinned(other, 0, 0));
            h.keep(pinned("/d/a", 2, tried));
            assert!(h.next().unwrap().contains(&format!("\"{next}\"")), "{other} {tried}: {:?}", h.next());
            assert_eq!((h.list.len(), h.pushed), (2, 1));
        }
    }

    /// `find` replaced by `with` in `files`, kept in `h`.
    fn replaced(h: &mut History, files: &[PathBuf], find: &str, with: &str) {
        use crate::replace::{Query, apply, picks, plan};
        let (stop, q) = (AtomicBool::new(false), Query { find: find.into(), with: with.into(), case: true, ..Default::default() });
        let plan = plan(files, &q, &stop, &Default::default()).unwrap();
        let done = apply(&plan, &picks(&plan), &stop, &Default::default()).unwrap();
        assert_eq!(done.files, files.len(), "{:?} {:?}", done.failed, plan.skipped);
        assert!(h.push(done.record));
    }

    /// Ctrl+Z, as the apps run it.
    fn press(h: &mut History) -> usize {
        let mut u = h.pop().expect("something to undo").undo(|_| {});
        h.undone(&mut u);
        u.done
    }

    /// Of several find and replaces on one file each goes back, the newest first (#1527): an undo
    /// writes the file anew, and the older ones know it as theirs. Not a file of that name someone
    /// else put there, also one with the very content a replace wrote.
    #[test]
    fn every_replace_of_one_file_goes_back_but_never_over_another_file() {
        let d = tmp("several");
        let (a, b) = (d.join("a"), d.join("b"));
        let text = |p: &Path| fs::read_to_string(p).unwrap();
        for foreign in [None, Some(0), Some(1), Some(2)] {
            for f in [&a, &b] {
                fs::write(f, "v").unwrap();
            }
            let mut h = History::default();
            for _ in 0..3 {
                replaced(&mut h, &[a.clone(), b.clone()], "v", "vx");
            }
            for n in 0..3 {
                // Another file with the content there now; the old one stays, so its number does too.
                if foreign == Some(n) {
                    fs::rename(&a, d.join("away")).unwrap();
                    fs::write(&a, text(d.join("away").as_path())).unwrap();
                }
                let left = foreign.is_some_and(|f| f <= n);
                let was = text(&a);
                assert_eq!(press(&mut h), if left { 1 } else { 2 }, "{foreign:?} {n}");
                assert_eq!(text(&a), if left { was } else { format!("v{}", "x".repeat(2 - n)) }, "{foreign:?} {n}");
                assert_eq!(text(&b), format!("v{}", "x".repeat(2 - n)));
            }
        }
    }

    /// A replace whose new file the system would not describe (#1589) goes back by its content, and
    /// the replaces before it go back after it.
    #[test]
    fn a_replace_the_system_did_not_describe_goes_back_and_so_do_the_older_ones() {
        let d = tmp("untold");
        let a = d.join("a");
        fs::write(&a, "v").unwrap();
        let mut h = History::default();
        for _ in 0..3 {
            replaced(&mut h, &[a.clone()], "v", "vx");
        }
        h.list[1].items[0].pin.as_mut().unwrap().file = Id::untold(0);
        for n in 0..3 {
            assert_eq!(press(&mut h), 1, "{n}");
            assert_eq!(fs::read_to_string(&a).unwrap(), format!("v{}", "x".repeat(2 - n)));
        }
    }

    /// A disk gives a freed file number out again: the file an undo wrote anew is handed to the one
    /// change whose file it had taken, not to another that once wrote a file of the same number.
    #[test]
    fn a_file_number_given_out_again_is_handed_to_one_change_only() {
        let id = |ino| Id { ino, ..Id::default() };
        let mut h = History::default();
        // Each took the last one's file; 1 and 2 in turn, and the newest, made while the undo was
        // out, wrote a 1 too.
        for (at, took, wrote) in [(1, 9, 1), (2, 1, 2), (3, 2, 1), (5, 7, 1)] {
            let mut r = Record::new(Kind::Replace);
            r.done_pinned(Path::new("/kept/0"), Path::new("/d/a"), crate::pinned::Pin { dir: (0, 0), file: id(wrote), sum: None }, id(took));
            h.list.push_back(Record { at, ..r });
        }
        let mut u = Record { at: 4, ..Record::new(Kind::Replace) }.undo(|_| {});
        u.renewed.insert(((0, 1), ((0, 0), "a".into())), (id(1), Some(id(7))));
        h.undone(&mut u);
        let now: Vec<u128> = h.list.iter().map(|r| r.items[0].pin.as_ref().unwrap().file.ino).collect();
        assert_eq!(now, [1, 2, 7, 1]);
    }

    /// A find and replace wrote a file; another program made one in its place with the same
    /// content, which got its number; a newer find and replace took that one. Undoing the newer
    /// one does not hand the file it wrote back to the older one: the file it took was made
    /// later, so the older one's file was gone already. Where birth times are not known, or the
    /// file taken is the older one's, it is handed on as before.
    #[test]
    fn a_file_made_later_with_a_written_ones_number_is_handed_to_no_older_change() {
        let id = |ino, born| Id { ino, born, ..Id::default() };
        let hand = |taken: Id| {
            let mut h = History::default();
            let mut r = Record::new(Kind::Replace);
            r.done_pinned(Path::new("/kept/0"), Path::new("/d/a"), crate::pinned::Pin { dir: (0, 0), file: id(1, Some((10, 0))), sum: Some("v".into()) }, id(9, None));
            h.list.push_back(Record { at: 1, ..r });
            let mut u = Record { at: 2, ..Record::new(Kind::Replace) }.undo(|_| {});
            u.renewed.insert(((0, 1), ((0, 0), "a".into())), (taken, Some(id(3, Some((30, 0))))));
            h.undone(&mut u);
            h.list[0].items[0].pin.clone().unwrap()
        };
        // Made after the older change wrote its file: not handed on, and never undone.
        let pin = hand(id(1, Some((20, 0))));
        assert_eq!((pin.file.ino, pin.sum), (1, None));
        // The older change's own file, also with its birth time pulled back, or with none known.
        for taken in [id(1, Some((10, 0))), id(1, Some((5, 0))), id(1, None)] {
            let pin = hand(taken);
            assert_eq!((pin.file.ino, pin.sum.as_deref()), (3, Some("v")), "{taken:?}");
        }
    }

    /// A preview's change goes back over a file with its content that someone else put there; the
    /// older find and replace does not take that file for its own.
    #[test]
    fn a_change_undone_over_another_file_hands_it_to_no_older_one() {
        let d = tmp("edit-over");
        let a = d.join("a");
        fs::write(&a, "v").unwrap();
        let mut h = History::default();
        replaced(&mut h, std::slice::from_ref(&a), "v", "vx");
        replaced(&mut h, std::slice::from_ref(&a), "v", "vx");
        h.list.back_mut().unwrap().kind = Kind::Edit;
        fs::rename(&a, d.join("away")).unwrap();
        fs::write(&a, "vxx").unwrap();
        assert_eq!([press(&mut h), press(&mut h)], [1, 0]);
        assert_eq!(fs::read_to_string(&a).unwrap(), "vx");
    }

    /// As above, where the disk gave the file the undo wrote the number of the one the older
    /// replace wrote, freed when the newer change took its place (ext4 hands out its lowest free
    /// number, so a full test run sometimes did, #1732): the older one still does not take it.
    #[test]
    fn a_change_undone_over_another_file_hands_it_to_no_older_one_of_that_number() {
        let d = tmp("edit-over-number");
        let a = d.join("a");
        fs::write(&a, "v").unwrap();
        let mut h = History::default();
        replaced(&mut h, std::slice::from_ref(&a), "v", "vx");
        replaced(&mut h, std::slice::from_ref(&a), "v", "vx");
        h.list.back_mut().unwrap().kind = Kind::Edit;
        fs::rename(&a, d.join("away")).unwrap();
        fs::write(&a, "vxx").unwrap();
        assert_eq!(press(&mut h), 1);
        let copy = h.list[0].items[0].from.clone();
        let pin = h.list[0].items[0].pin.as_mut().unwrap();
        pin.file = crate::pinned::Place::reopen(&a, pin.dir).and_then(|p| p.stat()).unwrap().id;
        assert_eq!(press(&mut h), 0);
        assert_eq!(fs::read_to_string(&a).unwrap(), "vx");
        assert!(h.list.is_empty() && !copy.exists(), "given up, its copy gone: {:?}", h.list);
    }

    /// Two previews' changes over a find and replace, the newest undone over another file with its
    /// content: the older preview's change goes back by content, and when the disk gave the file
    /// that undo wrote the number of the one the older change wrote, that change takes it for its
    /// own no more than the find and replace under it does.
    #[test]
    fn previews_changes_undone_over_another_file_hand_it_to_no_older_replace() {
        let d = tmp("edits-over-number");
        let a = d.join("a");
        fs::write(&a, "v").unwrap();
        let mut h = History::default();
        for _ in 0..3 {
            replaced(&mut h, std::slice::from_ref(&a), "v", "vx");
        }
        h.list[1].kind = Kind::Edit;
        h.list[2].kind = Kind::Edit;
        fs::rename(&a, d.join("away")).unwrap();
        fs::write(&a, "vxxx").unwrap();
        assert_eq!(press(&mut h), 1);
        let pin = h.list[1].items[0].pin.as_mut().unwrap();
        pin.file = crate::pinned::Place::reopen(&a, pin.dir).and_then(|p| p.stat()).unwrap().id;
        let copy = h.list[0].items[0].from.clone();
        assert_eq!([press(&mut h), press(&mut h)], [1, 0]);
        assert_eq!(fs::read_to_string(&a).unwrap(), "vx");
        assert!(h.list.is_empty() && !copy.exists(), "given up, its copy gone: {:?}", h.list);
    }

    /// A replace made while an older one is out of the history to be undone: the older one finds the
    /// file changed, and waits for the newer instead of being given up.
    #[test]
    fn a_replace_made_while_an_older_one_is_undone_makes_it_wait() {
        let d = tmp("out");
        let (a, b) = (d.join("a"), d.join("b"));
        let text = |p: &Path| fs::read_to_string(p).unwrap();
        for f in [&a, &b] {
            fs::write(f, "v").unwrap();
        }
        let mut h = History::default();
        replaced(&mut h, &[a.clone(), b.clone()], "v", "vx");
        replaced(&mut h, &[a.clone(), b.clone()], "v", "vx");
        let r = h.pop().unwrap();
        replaced(&mut h, std::slice::from_ref(&a), "v", "vx");
        let mut u = r.undo(|_| {});
        h.undone(&mut u);
        assert_eq!((u.done, u.refused.len(), text(&a), text(&b)), (1, 1, "vxxx".into(), "vx".into()));
        assert!(u.next.unwrap().contains("\"a\""));
        // The newest, then what is left of the one that waited, then the oldest whole.
        assert_eq!([press(&mut h), press(&mut h), press(&mut h)], [1, 1, 2]);
        assert_eq!((text(&a), text(&b), h.list.len()), ("v".into(), "v".into(), 0));
        // The same, the newer one made after the undo wrote the file.
        replaced(&mut h, std::slice::from_ref(&a), "v", "vx");
        replaced(&mut h, std::slice::from_ref(&a), "v", "vx");
        let mut u = h.pop().unwrap().undo(|_| {});
        replaced(&mut h, std::slice::from_ref(&a), "v", "vx");
        h.undone(&mut u);
        assert_eq!([press(&mut h), press(&mut h)], [1, 1]);
        assert_eq!(text(&a), "v");
    }

    /// A file that can never be undone holds back only itself: the other file of an older replace
    /// goes back.
    #[test]
    fn a_dead_file_does_not_hold_the_other_files_of_its_record() {
        let d = tmp("per-file");
        let (f1, f2) = (d.join("f1"), d.join("f2"));
        for f in [&f1, &f2] {
            fs::write(f, "1").unwrap();
        }
        let mut h = History::default();
        replaced(&mut h, &[f1.clone(), f2.clone()], "1", "2");
        replaced(&mut h, std::slice::from_ref(&f1), "2", "3");
        fs::remove_file(&f1).unwrap();
        assert_eq!([press(&mut h), press(&mut h), press(&mut h)], [0, 0, 1]);
        assert_eq!(fs::read_to_string(&f2).unwrap(), "1");
        assert_eq!(h.list.len(), 2, "both still wait for f1");
    }

    /// Permissions wait for nothing: the file changed since is refused, the other goes back.
    #[cfg(unix)]
    #[test]
    fn permissions_do_not_wait_for_a_kept_change() {
        use std::os::unix::fs::PermissionsExt;
        let d = tmp("attrs");
        let (f1, f2) = (d.join("f1"), d.join("f2"));
        let mode = |f: &Path| fs::metadata(f).unwrap().permissions().mode() & 0o777;
        for f in [&f1, &f2] {
            fs::write(f, "1").unwrap();
            fs::set_permissions(f, fs::Permissions::from_mode(0o600)).unwrap();
        }
        let spec = crate::attrs::Spec { mode: "640".into(), ..Default::default() };
        let stop = AtomicBool::new(false);
        let plan = crate::attrs::plan(&[f1.clone(), f2.clone()], &spec, &d, &stop, &Default::default()).unwrap();
        let mut h = History::default();
        h.push(crate::attrs::apply(&plan, &stop, &Default::default()).unwrap().record);
        replaced(&mut h, std::slice::from_ref(&f1), "1", "2");
        fs::hard_link(&f1, d.join("other")).unwrap();
        assert_eq!([press(&mut h), press(&mut h), press(&mut h)], [0, 0, 1]);
        assert_eq!((mode(&f1), mode(&f2)), (0o640, 0o600));
        assert_eq!((fs::read_to_string(&f1).unwrap(), h.list.len()), ("2".into(), 1));
    }

    /// Where `a` and `A` are two files, one does not wait for the other.
    #[cfg(not(any(windows, target_os = "macos", target_os = "ios")))]
    #[test]
    fn names_that_differ_in_case_are_two_files() {
        let d = tmp("case");
        let (lower, upper) = (d.join("a.txt"), d.join("A.TXT"));
        let mut h = History::default();
        for f in [&lower, &upper] {
            fs::write(f, "1").unwrap();
            replaced(&mut h, std::slice::from_ref(f), "1", "2");
        }
        fs::remove_file(&upper).unwrap();
        assert_eq!([press(&mut h), press(&mut h), press(&mut h)], [0, 0, 1]);
        assert_eq!(fs::read_to_string(&lower).unwrap(), "1");
    }

    /// A history of a replace, a move of the folder `from/sub` to `to/sub`, and a replace of a file
    /// in it, `to/sub/in/a`.
    fn replace_move_replace(d: &Path) -> History {
        for f in ["old", "from/sub/in/a"] {
            fs::create_dir_all(d.join(f).parent().unwrap()).unwrap();
            fs::write(d.join(f), "1").unwrap();
        }
        fs::create_dir(d.join("to")).unwrap();
        let mut h = History::default();
        replaced(&mut h, &[d.join("old")], "1", "2");
        let mut r = Record::new(Kind::Move);
        r.run(&d.join("from/sub"), &d.join("to/sub"), None).unwrap();
        h.push(r);
        replaced(&mut h, &[d.join("to/sub/in/a")], "1", "2");
        h
    }

    /// Two changes refused for long by one block (#1562, seed 25473): once the first goes back, the
    /// other is tried next, not after the first's file has stepped back through the history.
    #[test]
    fn changes_blocked_together_go_back_together() {
        let d = tmp("blocked-together");
        let (x, y) = (d.join("x"), d.join("y"));
        let text = |p: &Path| fs::read_to_string(p).unwrap();
        for f in [&x, &y] {
            fs::write(f, "1").unwrap();
        }
        let mut h = History::default();
        replaced(&mut h, &[x.clone(), y.clone()], "1", "2");
        replaced(&mut h, std::slice::from_ref(&x), "2", "3");
        replaced(&mut h, std::slice::from_ref(&y), "2", "3");
        for f in [&x, &y] {
            fs::hard_link(f, d.join(format!("other-{}", name(f)))).unwrap();
        }
        assert_eq!([press(&mut h), press(&mut h), press(&mut h), press(&mut h)], [0, 0, 0, 0], "y twice, then x twice");
        for f in [&x, &y] {
            fs::remove_file(d.join(format!("other-{}", name(f)))).unwrap();
        }
        assert_eq!((press(&mut h), text(&y)), (1, "2".into()), "y's change goes back");
        assert_eq!((press(&mut h), text(&x)), (1, "2".into()), "then x's, before y steps further back");
        assert_eq!(press(&mut h), 2);
        assert_eq!((text(&x), text(&y), h.list.len()), ("1".into(), "1".into(), 0));
    }

    /// A kept change whose file is there holds back the older move of its folder (#1547), and with
    /// it the one before: once the block goes the change goes back, then the move, then the older
    /// one. Without the wait the move would take the file away from the change for good.
    #[test]
    fn a_kept_change_holds_back_the_older_move_of_its_folder() {
        let d = tmp("held-move");
        let mut h = replace_move_replace(&d);
        let a = d.join("to/sub/in/a");
        fs::hard_link(&a, d.join("other")).unwrap();
        assert_eq!(press(&mut h), 0);
        assert!(h.held().is_some_and(|w| w.contains("sub")), "from the first refusal: {:?}", h.held());
        assert_eq!([press(&mut h), press(&mut h)], [0, 0], "only the change is tried");
        // The label reads nothing from disk (the apps ask while they draw): with the folders away
        // it says the same.
        fs::rename(d.join("to"), d.join("away")).unwrap();
        assert!(h.next().unwrap().contains("\"a\""), "{:?}", h.next());
        assert!(h.held().unwrap().contains("sub"), "{:?}", h.held());
        fs::rename(d.join("away"), d.join("to")).unwrap();
        fs::remove_file(d.join("other")).unwrap();
        assert_eq!([press(&mut h), press(&mut h), press(&mut h)], [1, 1, 1], "the change, the move, the older one");
        let text = |p: &str| fs::read_to_string(d.join(p)).unwrap();
        assert_eq!((text("old"), text("from/sub/in/a"), h.list.len()), ("1".into(), "1".into(), 0));
    }

    /// `Work` renamed to `Projects`, then a replace of `Projects/a/in/f` that a hard link blocks.
    fn rename_then_blocked_replace(d: &Path, h: &mut History) -> PathBuf {
        let mut r = Record::new(Kind::Rename);
        fs::rename(d.join("Work"), d.join("Projects")).unwrap();
        r.done(&d.join("Work"), &d.join("Projects"));
        h.push(r);
        let f = d.join("Projects/a/in/f");
        replaced(h, std::slice::from_ref(&f), "1", "2");
        fs::hard_link(&f, d.join("other")).unwrap();
        f
    }

    /// Nothing older than an operation held for a kept change is tried before it (#1547): a move
    /// out of the held folder's old place, a new folder there under another spelling, its
    /// permissions. Tried while that place is gone, each would be used up; behind it, all go back.
    #[test]
    fn nothing_older_than_a_held_rename_is_tried_before_it() {
        for older in 0..if cfg!(unix) { 3 } else { 2 } {
            let d = tmp(&format!("held-older-{older}"));
            for f in ["Work/a/in/f", "Work/y", "out/z"] {
                fs::create_dir_all(d.join(f).parent().unwrap()).unwrap();
                fs::write(d.join(f), "1").unwrap();
            }
            let mut h = History::default();
            let stop = AtomicBool::new(false);
            let mut r = Record::new(match older {
                0 => Kind::Move,
                1 => Kind::Mkdir,
                _ => Kind::Attrs,
            });
            match older {
                0 => r.run(&d.join("Work/y"), &d.join("out/y"), None).unwrap(),
                1 => r.run(&d.join("out/../Work/new"), Path::new(""), None).unwrap(),
                _ => {
                    let spec = crate::attrs::Spec { mode: "600".into(), ..Default::default() };
                    let plan = crate::attrs::plan(&[d.join("Work/y")], &spec, &d, &stop, &Default::default()).unwrap();
                    r = crate::attrs::apply(&plan, &stop, &Default::default()).unwrap().record;
                }
            }
            h.push(r);
            let f = rename_then_blocked_replace(&d, &mut h);
            assert_eq!([press(&mut h), press(&mut h), press(&mut h), press(&mut h)], [0, 0, 0, 0], "{older}: only the replace is tried");
            assert!(h.held().is_some_and(|w| w.contains("Work")), "{older}: {:?}", h.held());
            fs::remove_file(d.join("other")).unwrap();
            assert_eq!([press(&mut h), press(&mut h), press(&mut h)], [1, 1, 1], "{older}: the replace, the rename, then the older one");
            assert_eq!((fs::read_to_string(&f).is_err(), fs::read_to_string(d.join("Work/a/in/f")).unwrap(), h.list.len()), (true, "1".into(), 0), "{older}");
        }
    }

    /// A kept change whose folder is another by now (deleted and made again) can never go back
    /// there: it holds nothing, so the rename of the folder above is reached as before.
    #[test]
    fn a_kept_change_in_another_folder_of_its_name_holds_nothing() {
        let d = tmp("held-other-folder");
        fs::create_dir_all(d.join("Work/a/in")).unwrap();
        fs::write(d.join("Work/a/in/f"), "1").unwrap();
        let mut h = History::default();
        let f = rename_then_blocked_replace(&d, &mut h);
        // Moved aside, not deleted: a disk may give a freed folder's number to the next one made.
        fs::rename(f.parent().unwrap(), d.join("aside")).unwrap();
        fs::create_dir(f.parent().unwrap()).unwrap();
        fs::write(&f, "2").unwrap();
        assert_eq!([press(&mut h), press(&mut h), press(&mut h)], [0, 0, 1], "the rename on the third");
        assert_eq!(h.held(), None);
        assert_eq!(fs::read_to_string(d.join("Work/a/in/f")).unwrap(), "2");
    }

    /// A kept change that waits behind a newer one of its file holds nothing once the newer found
    /// that file gone, though it was never tried itself: else the two refuse in turn for good and
    /// the rename above is never reached (seed 409).
    #[test]
    fn a_change_waiting_behind_a_newer_of_a_gone_file_holds_nothing() {
        let d = tmp("held-gone-behind");
        fs::create_dir_all(d.join("Projects/a/in")).unwrap();
        let (f, g) = (d.join("Projects/a/in/f"), d.join("g"));
        for p in [&f, &g] {
            fs::write(p, "1").unwrap();
        }
        let mut h = History::default();
        let mut r = Record::new(Kind::Rename);
        r.done(&d.join("Work"), &d.join("Projects"));
        h.push(r);
        replaced(&mut h, &[f.clone(), g.clone()], "1", "2");
        replaced(&mut h, std::slice::from_ref(&f), "2", "3");
        fs::remove_file(&f).unwrap();
        fs::remove_file(&g).unwrap();
        for _ in 0..6 {
            press(&mut h);
        }
        assert_eq!((d.join("Work/a/in").is_dir(), h.held()), (true, None));
    }

    /// `Work` renamed to `Projects`, then a replace of `Projects/a/in/f` refused twice with the file
    /// moved aside, and the file put back.
    fn rename_then_replace_of_a_file_back(d: &Path, h: &mut History) -> PathBuf {
        fs::create_dir_all(d.join("Work/a/in")).unwrap();
        fs::write(d.join("Work/a/in/f"), "1").unwrap();
        let mut r = Record::new(Kind::Rename);
        fs::rename(d.join("Work"), d.join("Projects")).unwrap();
        r.done(&d.join("Work"), &d.join("Projects"));
        h.push(r);
        let f = d.join("Projects/a/in/f");
        replaced(h, std::slice::from_ref(&f), "1", "2");
        fs::rename(&f, d.join("aside")).unwrap();
        assert_eq!([press(h), press(h)], [0, 0]);
        fs::rename(d.join("aside"), &f).unwrap();
        f
    }

    /// The status line names what waits only for the change the next undo takes: a rename held by
    /// an older kept change is not said to wait for a newer one of another file.
    #[test]
    fn what_waits_is_named_with_the_change_it_waits_for() {
        let d = tmp("held-named");
        fs::create_dir_all(d.join("Work/a/in")).unwrap();
        fs::write(d.join("Work/a/in/f"), "1").unwrap();
        fs::write(d.join("g"), "1").unwrap();
        let mut h = History::default();
        let f = rename_then_blocked_replace(&d, &mut h);
        replaced(&mut h, &[d.join("g")], "1", "2");
        fs::hard_link(d.join("g"), d.join("other-g")).unwrap();
        // Each refused twice: the replace of g, then the one of f.
        assert_eq!([press(&mut h), press(&mut h), press(&mut h), press(&mut h)], [0, 0, 0, 0]);
        assert!(h.next().unwrap().contains("\"g\""), "{:?}", h.next());
        assert_eq!(h.held(), None);
        press(&mut h);
        assert!(h.next().unwrap().contains("\"f\""), "{:?}", h.next());
        assert!(h.held().is_some_and(|w| w.contains("Work")), "{:?}", h.held());
        assert!(f.exists());
    }

    /// A kept change found gone at its last try, its file back since: the rename of its folder
    /// waits again, found on the undo's thread at the rename's turn, which undoes nothing and says
    /// so; then the change goes back, then the rename.
    #[test]
    fn a_kept_change_whose_file_came_back_holds_the_rename_again() {
        let d = tmp("held-came-back");
        let mut h = History::default();
        rename_then_replace_of_a_file_back(&d, &mut h);
        let mut u = h.pop().unwrap().undo(|_| {});
        h.undone(&mut u);
        assert_eq!((u.done, u.refused.len()), (0, 0));
        assert!(u.next.as_ref().is_some_and(|n| n.contains("\"f\"")), "{:?}", u.next);
        assert!(u.waits.as_ref().is_some_and(|w| w.contains("Work")), "{:?}", u.waits);
        assert_eq!([press(&mut h), press(&mut h)], [1, 1], "the change, then the rename");
        assert_eq!((fs::read_to_string(d.join("Work/a/in/f")).unwrap(), h.list.len()), ("1".into(), 0));
    }

    /// The same, the file changed again after it came back: undoing that newer change finds the
    /// file there, so the older change holds the rename again at once and goes back next.
    #[test]
    fn a_kept_change_whose_file_came_back_and_changed_again_goes_back_before_the_rename() {
        let d = tmp("held-came-back-changed");
        let mut h = History::default();
        let f = rename_then_replace_of_a_file_back(&d, &mut h);
        replaced(&mut h, std::slice::from_ref(&f), "2", "3");
        assert_eq!([press(&mut h), press(&mut h), press(&mut h)], [1, 1, 1], "both changes, then the rename");
        assert_eq!((fs::read_to_string(d.join("Work/a/in/f")).unwrap(), h.list.len()), ("1".into(), 0));
    }

    /// A folder moved back while a change in it is kept, its file taken away meanwhile: refused at
    /// each try, its copy kept, the file that has its name by now left alone, older ones reached;
    /// done once its file and folder are back.
    #[test]
    fn a_kept_change_whose_folder_was_moved_back_waits_for_it_and_writes_nowhere_else() {
        let d = tmp("moved-back");
        let mut h = replace_move_replace(&d);
        let a = d.join("to/sub/in/a");
        fs::rename(&a, d.join("aside")).unwrap();
        assert_eq!([press(&mut h), press(&mut h), press(&mut h)], [0, 0, 1], "the move goes back");
        fs::rename(d.join("aside"), d.join("from/sub/in/a")).unwrap();
        // Another folder and file there now, with the very content the change wrote.
        fs::create_dir_all(a.parent().unwrap()).unwrap();
        fs::write(&a, "2").unwrap();
        assert_eq!([press(&mut h), press(&mut h), press(&mut h)], [1, 0, 0], "the older one, then only tries");
        let text = |p: &str| fs::read_to_string(d.join(p)).unwrap();
        assert_eq!((text("old"), text("to/sub/in/a"), text("from/sub/in/a")), ("1".into(), "2".into(), "2".into()));
        assert!(h.list[0].items[0].from.exists(), "its copy kept");
        fs::remove_dir_all(d.join("to/sub")).unwrap();
        fs::rename(d.join("from/sub"), d.join("to/sub")).unwrap();
        assert_eq!((press(&mut h), text("to/sub/in/a")), (1, "1".into()));
    }

    /// Random histories of find and replaces and of previews' changes over a few files, some deleted,
    /// written by someone else, replaced by another file with the same content or blocked for a while,
    /// and some changes made while an undo is out: no press writes over anything but what the newest
    /// change not undone yet wrote (a find and replace never over another file, whatever is in it),
    /// none is undone twice, and every file left alone is back, past all its changes, within a
    /// bounded number of presses.
    #[test]
    fn random_histories_give_every_file_left_alone_back() {
        for seed in 0..400u32 {
            let mut x = seed;
            let mut rnd = |n: usize| {
                x = x.wrapping_mul(1664525).wrapping_add(1013904223);
                (x >> 8) as usize % n
            };
            let d = tmp("random");
            let kinds = [&[Kind::Replace][..], &[Kind::Edit], &[Kind::Replace, Kind::Edit]][rnd(3)];
            let files: Vec<PathBuf> = (0..1 + rnd(7)).map(|i| d.join(format!("f{i}"))).collect();
            let text = |f: &PathBuf| fs::read_to_string(f).ok();
            for f in &files {
                fs::write(f, "v").unwrap();
            }
            // For each file what the changes not undone yet took and wrote, and their kind, the
            // newest last.
            let mut took: Vec<Vec<(String, String, Kind)>> = vec![vec![]; files.len()];
            let mut h = History::default();
            let n = 1 + rnd(7);
            for _ in 0..n {
                let some: Vec<usize> = (0..files.len()).filter(|&i| files[i].exists() && rnd(2) == 0).collect();
                if !some.is_empty() {
                    let was: Vec<String> = some.iter().map(|&i| text(&files[i]).unwrap()).collect();
                    let paths: Vec<PathBuf> = some.iter().map(|&i| files[i].clone()).collect();
                    replaced(&mut h, &paths, "v", "vx");
                    let kind = kinds[rnd(kinds.len())];
                    h.list.back_mut().unwrap().kind = kind;
                    for (i, was) in some.into_iter().zip(was) {
                        took[i].push((was, text(&files[i]).unwrap(), kind));
                    }
                }
                let i = rnd(files.len());
                match rnd(7) {
                    0 => drop(fs::remove_file(&files[i])),
                    1 if files[i].exists() => fs::write(&files[i], format!("mine{} v", rnd(1000))).unwrap(),
                    // Another file with the very content there now; the one it replaces stays elsewhere,
                    // so that its number is not given out again.
                    // The previews' changes above the newest find and replace go back over it by
                    // content; that one never takes another file, and so the older ones stay too.
                    2 if files[i].exists() => {
                        let away = d.join(format!("away{n}-{i}-{}", rnd(1 << 20)));
                        fs::rename(&files[i], &away).unwrap();
                        fs::write(&files[i], fs::read(&away).unwrap()).unwrap();
                        if let Some(k) = took[i].iter().rposition(|t| t.2 == Kind::Replace) {
                            took[i].drain(..=k);
                        }
                    }
                    _ => {}
                }
            }
            let blocked: Vec<usize> = (0..files.len()).filter(|&i| files[i].exists() && rnd(3) == 0).collect();
            for i in &blocked {
                fs::hard_link(&files[*i], d.join(format!("other{i}"))).unwrap();
            }
            // Presses until the block goes, two more with changes made meanwhile, then a bounded number.
            let until = rnd(6);
            let mut late = rnd(3);
            for p in 0..until + 2 + 2 * (n + late) + 4 {
                if p == until {
                    blocked.iter().for_each(|i| fs::remove_file(d.join(format!("other{i}"))).unwrap());
                }
                let Some(next) = h.next() else { continue };
                let mut before: Vec<_> = files.iter().map(text).collect();
                let r = h.pop().unwrap();
                assert_eq!(r.label(), next, "seed {seed}");
                // While it is out, sometimes another change of one of the files, before or after it.
                let i = rnd(files.len());
                let meanwhile = (late > 0 && p < until + 2 && files[i].exists() && (p >= until || !blocked.contains(&i))).then(|| rnd(3));
                let mut change = |h: &mut History, took: &mut Vec<(String, String, Kind)>| {
                    late -= 1;
                    let was = text(&files[i]).unwrap();
                    replaced(h, std::slice::from_ref(&files[i]), "v", "vx");
                    let kind = kinds[late % kinds.len()];
                    h.list.back_mut().unwrap().kind = kind;
                    took.push((was, text(&files[i]).unwrap(), kind));
                };
                if meanwhile == Some(0) {
                    change(&mut h, &mut took[i]);
                    before[i] = text(&files[i]);
                }
                let mut u = r.undo(|_| {});
                let after: Vec<_> = files.iter().map(text).collect();
                let mut undone = 0;
                for (i, (was, now)) in before.into_iter().zip(after).enumerate() {
                    if now != was {
                        let top = took[i].pop().unwrap_or_else(|| panic!("seed {seed}: f{i} undone twice"));
                        assert_eq!((now, was), (Some(top.0), Some(top.1)), "seed {seed}: f{i}");
                        undone += 1;
                    }
                }
                assert_eq!(undone, u.done, "seed {seed}");
                if meanwhile == Some(1) {
                    change(&mut h, &mut took[i]);
                }
                h.undone(&mut u);
            }
            for (i, f) in files.iter().enumerate() {
                let left = took[i].last().filter(|t| text(f).as_ref() == Some(&t.1));
                assert!(left.is_none(), "seed {seed}: f{i} is not back");
            }
        }
    }

    /// Random histories of every kind of operation on files and folders, some files deleted, written
    /// by someone else or blocked for a while. Beside them the plain way: each operation undone
    /// once, the newest first, what is refused given up. The history undoes at least as much of
    /// each operation, within a bounded number of presses, and what someone else wrote stays.
    #[test]
    fn random_histories_of_all_operations_undo_no_less_than_one_by_one() {
        // Copies and deletes go through the bin: not the one of whoever runs the tests.
        let bin = in_ci() && trash_restores();
        fn walk(d: &Path, into: &mut Vec<PathBuf>) {
            let mut all: Vec<PathBuf> = fs::read_dir(d).unwrap().map(|e| e.unwrap().path()).collect();
            all.sort();
            for p in all {
                into.push(p.clone());
                if p.is_dir() {
                    walk(&p, into);
                }
            }
        }
        let files = |d: &Path| {
            let mut all = vec![];
            walk(d, &mut all);
            all.retain(|p| p.is_file());
            all
        };
        let stop = Arc::new(AtomicBool::new(false));
        // The four found by a wider run: a move, a rename, a new folder or a delete that waited for a
        // file that could not go back (307 by the number its draws go on from now).
        // Then a blocked replace whose folder an older rename took away (5510), replaces of deleted
        // files that kept taking turns before an older one (5811), and a new folder in a folder
        // whose rename waits for such a replace (12311, 18629; #1547).
        // With the bin (CI): a delete, a move or a new folder older than a held move (12107,
        // 32566, 48251); a change that waited behind a newer one and so was never tried (36643), and so
        // held a rename for a file that newer one found gone (409). Two files blocked by the same
        // thing, which went back one after the other through the history once it had gone (25473).
        let found = [307u32.wrapping_mul(1664525).wrapping_add(1013904223), 511, 980, 1222, 5510, 5811, 12311, 18629, 12107, 32566, 48251, 36643, 409, 25473];
        // A wider run: COXSWAIN_UNDO_SEEDS=0..20000, in release.
        let wide = std::env::var("COXSWAIN_UNDO_SEEDS").ok().and_then(|s| s.split_once("..").and_then(|(a, b)| Some(a.parse::<u32>().ok()?..b.parse::<u32>().ok()?)));
        let seeds: Vec<(u32, bool)> = match wide.clone() {
            // COXSWAIN_UNDO_PERMS=0 or 1: only without or only with permissions.
            Some(r) => {
                let perms = std::env::var("COXSWAIN_UNDO_PERMS").ok();
                let only = |p: bool| perms.as_deref().is_none_or(|v| v == if p { "1" } else { "0" });
                let with = r.clone().filter(|_| cfg!(unix) && only(true)).map(|s| (s, true));
                r.filter(|_| only(false)).map(|s| (s, false)).chain(with).collect()
            }
            // With the bin and permissions: a copy written into by another program (15918).
            None => (0..40).chain(found).map(|s| (s, false)).chain((0..if cfg!(unix) { 20 } else { 0 }).chain(cfg!(unix).then_some(15918)).map(|s| (s, true))).collect(),
        };
        // A wide run says every seed that fails, and fails at the end.
        let mut failed = vec![];
        'seeds: for (seed, attrs) in seeds {
            let mine = |d: &Path| files(d).iter().filter_map(|f| fs::read_to_string(f).ok()).filter(|t| t.starts_with("mine")).map(|t| t.trim_end_matches('x').to_string()).collect::<Vec<_>>();
            let (plain, ours, links) = (tmp("random-plain"), tmp("random-all"), tmp("random-links"));
            // Until the file clock has ticked past every time in `d`, so that no undo's rewrite
            // shares a tick with what was recorded, in either run: on a coarse clock the plain run's
            // rewrite could keep a moved file's time and its move go back, where the history's, a
            // tick later, was refused (nightly 50885046133, OpenBSD). A rewrite within the same tick
            // is not tested here, on purpose; what the history run keeps again during its undos
            // (`u.again`) can only make it undo more, never less.
            let past_tick = |d: &Path| {
                let mut all = vec![d.to_path_buf()];
                walk(d, &mut all);
                let now = SystemTime::now();
                let newest = all.iter().filter_map(|p| fs::symlink_metadata(p).ok()?.modified().ok()).filter(|t| *t <= now).max();
                let (probe, limit) = (links.join("tick"), std::time::Instant::now() + crate::test_limit(std::time::Duration::from_secs(10)));
                let mut n = 0u64;
                while {
                    // Bytes each time: Windows keeps the time of a file opened and written nothing.
                    // A write or a look refused (a scanner holding the probe on Windows) is tried again.
                    n += 1;
                    fs::write(&probe, n.to_string()).is_err() || fs::metadata(&probe).ok().and_then(|m| m.modified().ok()) <= newest
                } {
                    assert!(std::time::Instant::now() < limit, "the file clock stands still");
                    std::thread::sleep(std::time::Duration::from_millis(1));
                }
                // Left behind at worst: the folder goes with `links`.
                let _ = fs::remove_file(&probe);
            };
            // The same history in a folder of its own; what someone else wrote that no copy took
            // (one undone is in the bin), the blocked files and the presses until they no longer are.
            let make = |d: &Path| {
                let mut copied = vec![];
                let mut x = seed;
                let mut rnd = |n: usize| {
                    x = x.wrapping_mul(1664525).wrapping_add(1013904223);
                    (x >> 8) as usize % n
                };
                for f in ["a", "b", "c", "sub/d", "sub/e", "sub/in/f"] {
                    fs::create_dir_all(d.join(f).parent().unwrap()).unwrap();
                    fs::write(d.join(f), "v").unwrap();
                }
                let mut h = History::default();
                for n in 0..2 + rnd(8) {
                    let mut all = vec![];
                    walk(d, &mut all);
                    let one = all[rnd(all.len())].clone();
                    let mut dirs: Vec<PathBuf> = all.iter().filter(|p| p.is_dir() && !p.starts_with(&one)).cloned().collect();
                    dirs.push(d.to_path_buf());
                    let to = dirs[rnd(dirs.len())].join(format!("n{n}"));
                    let run = |kind, src: &Path, dst: &Path| {
                        let mut r = Record::new(kind);
                        r.run(src, dst, None).unwrap();
                        r
                    };
                    match rnd(if attrs { 11 } else { 9 }) {
                        0 if bin => {
                            copied.extend(mine(d));
                            h.push(run(Kind::Copy, &one, &to));
                        }
                        1 if bin => drop(h.push(run(Kind::Trash, &one, Path::new("")))),
                        2 => drop(h.push(run(Kind::Move, &one, &to))),
                        3 => drop(h.push(run(Kind::Mkdir, &to, Path::new("")))),
                        4 => {
                            let (to, mut r) = (one.with_file_name(format!("n{n}")), Record::new(Kind::Rename));
                            fs::rename(&one, &to).unwrap();
                            r.done(&one, &to);
                            h.push(r);
                        }
                        9.. => {
                            let spec = crate::attrs::Spec { mode: ["700", "740", "755"][rnd(3)].into(), recursive: rnd(2) == 0, ..Default::default() };
                            let plan = crate::attrs::plan(std::slice::from_ref(&one), &spec, d, &stop, &Default::default()).unwrap();
                            h.push(crate::attrs::apply(&plan, &stop, &Default::default()).unwrap().record);
                        }
                        _ => {
                            let some: Vec<PathBuf> = files(d).into_iter().filter(|_| rnd(2) == 0).collect();
                            if !some.is_empty() {
                                replaced(&mut h, &some, "v", "vx");
                            }
                        }
                    }
                    // Each operation in a tick of its own: what comes after it (another program, the
                    // next operation) never shares the tick of what it recorded. Within one tick, a
                    // folder's time or a file's stamp stays the same and undo cannot see the change;
                    // whether a history fits in one tick depends on how fast the machine runs, so the
                    // two runs could differ (seed 2 on OpenBSD, #1663).
                    past_tick(d);
                    let all = files(d);
                    if all.len() < 2 {
                        break;
                    }
                    match rnd(6) {
                        0 => fs::remove_file(&all[rnd(all.len())]).unwrap(),
                        1 => {
                            let f = &all[rnd(all.len())];
                            fs::write(f, format!("mine{n} v")).unwrap();
                            // Another program writes after the operation by more than a tick of the
                            // clock file times come from (a few ms): in the same tick, a copy written
                            // into with as many bytes keeps its stamp, and its undo puts the copy in
                            // the bin, not away for good (`undo_of_a_copy_the_bin_cannot_take_keeps_it`).
                            let later = SystemTime::now() + std::time::Duration::from_secs(1);
                            fs::File::options().write(true).open(f).unwrap().set_modified(later).unwrap();
                        }
                        _ => {}
                    }
                }
                // Not with permissions: refused for the block, they are given up here as one by one,
                // where nothing is blocked.
                let blocked: Vec<PathBuf> = files(d).into_iter().filter(|_| !attrs && rnd(4) == 0).collect();
                let mut theirs = mine(d);
                theirs.retain(|t| !copied.contains(t));
                (h, theirs, blocked, rnd(6))
            };
            let mut h = make(&plain).0;
            past_tick(&plain);
            let mut one_by_one = std::collections::HashMap::new();
            while let Some(r) = h.list.pop_back() {
                let at = r.at;
                let mut u = r.undo_until(&stop, |_| {});
                one_by_one.insert(at, u.done);
                // Given up: its copies and the lock on their folder go, as `History::push` lets
                // an old one go; else a wide run runs out of open files.
                if let Some(r) = u.again.take() {
                    r.forget();
                }
                h.undone(&mut u);
            }
            let (mut h, theirs, blocked, until) = make(&ours);
            let n = h.list.len();
            for (i, f) in blocked.iter().enumerate() {
                fs::hard_link(f, links.join(i.to_string())).unwrap();
            }
            past_tick(&ours);
            let mut done = std::collections::HashMap::new();
            for p in 0..until + 2 * n + 2 {
                if p == until {
                    (0..blocked.len()).for_each(|i| fs::remove_file(links.join(i.to_string())).unwrap());
                }
                let Some(r) = h.pop() else { continue };
                let at = r.at;
                let mut u = r.undo_until(&stop, |_| {});
                *done.entry(at).or_insert(0) += u.done;
                h.undone(&mut u);
            }
            h.list.drain(..).for_each(|r| r.forget());
            let now = mine(&ours);
            let less = one_by_one.iter().find(|&(at, &plain)| done.get(at).copied().unwrap_or(0) < plain);
            let why = match less {
                Some((at, plain)) => format!("seed {seed} ({attrs}): operation {at} of {n}, {plain} one by one, here {:?}", done.get(at)),
                None if !theirs.iter().all(|t| now.contains(t)) => format!("seed {seed} ({attrs}): {theirs:?}, now {now:?}"),
                None => continue 'seeds,
            };
            assert!(wide.is_some(), "{why}");
            eprintln!("FAILED {why}");
            failed.push(why);
        }
        assert!(failed.is_empty(), "{} failed:\n{}", failed.len(), failed.join("\n"));
    }

    /// A file gone for good bars nothing older: the undos on it step back together, also one that
    /// hangs on them by another file, and in their order.
    #[test]
    fn undos_that_can_never_be_done_let_the_unrelated_older_ones_by() {
        let d = tmp("barred");
        let (m, a, b) = (d.join("m.txt"), d.join("a.txt"), d.join("b.txt"));
        let text = |p: &Path| fs::read_to_string(p).unwrap();
        for hanging in [false, true] {
            for f in [&m, &a, &b] {
                fs::write(f, "1").unwrap();
            }
            let mut h = History::default();
            replaced(&mut h, std::slice::from_ref(&m), "1", "2");
            let files = if hanging {
                // b.txt alone, then with a.txt: the first hangs on the second.
                replaced(&mut h, std::slice::from_ref(&b), "1", "2");
                fs::write(&a, "2").unwrap();
                vec![a.clone(), b.clone()]
            } else {
                replaced(&mut h, std::slice::from_ref(&a), "1", "2");
                vec![a.clone()]
            };
            replaced(&mut h, &files, "2", "3");
            let away = d.join("away");
            fs::create_dir_all(&away).unwrap();
            for f in [&a, &b] {
                fs::rename(f, away.join(f.file_name().unwrap())).unwrap();
            }
            for _ in 0..3 {
                press(&mut h);
            }
            assert_eq!(text(&m), "1", "undone by the third");
            // Back again: the two go back one after the other, none given up.
            for f in [&a, &b] {
                fs::rename(away.join(f.file_name().unwrap()), f).unwrap();
            }
            assert_eq!((press(&mut h), press(&mut h)), (files.len(), 1));
            assert_eq!(text(&files[files.len() - 1]), "1");
        }
    }

    /// Two that can never be done, on files of their own, do not take turns before an older one.
    #[test]
    fn two_undos_that_can_never_be_done_let_the_older_ones_by() {
        let d = tmp("barred-twice");
        let files = [d.join("m.txt"), d.join("a.txt"), d.join("b.txt")];
        let mut h = History::default();
        for f in &files {
            fs::write(f, "1").unwrap();
            replaced(&mut h, std::slice::from_ref(f), "1", "2");
        }
        files[1..].iter().for_each(|f| fs::remove_file(f).unwrap());
        // Each of the two is refused twice, then the older one's turn.
        let done: Vec<usize> = (0..5).map(|_| press(&mut h)).collect();
        assert_eq!(done, [0, 0, 0, 0, 1]);
        assert_eq!(fs::read_to_string(&files[0]).unwrap(), "1");
    }

    /// The same file through a link to its folder is the same file: its older undo waits.
    #[cfg(unix)]
    #[test]
    fn a_file_under_two_spellings_is_one_for_the_order_of_undos() {
        let d = tmp("spellings");
        fs::create_dir(d.join("real")).unwrap();
        crate::pinned::link_dir(&d.join("real"), &d.join("link"));
        let a = d.join("real/a.txt");
        fs::write(&a, "1").unwrap();
        let mut h = History::default();
        replaced(&mut h, &[d.join("link/a.txt")], "1", "2");
        replaced(&mut h, std::slice::from_ref(&a), "2", "3");
        fs::hard_link(&a, d.join("other")).unwrap();
        for _ in 0..3 {
            assert_eq!(press(&mut h), 0);
        }
        fs::remove_file(d.join("other")).unwrap();
        assert_eq!((press(&mut h), press(&mut h)), (1, 1));
        assert_eq!(fs::read_to_string(&a).unwrap(), "1");
    }

    /// An operation done while an undo ran is newer than what that undo kept: it is undone first.
    #[test]
    fn a_kept_undo_goes_back_under_what_was_done_meanwhile() {
        let d = tmp("meanwhile");
        let (a, b) = (d.join("a.txt"), d.join("b.txt"));
        for f in [&a, &b] {
            fs::write(f, "1").unwrap();
        }
        for tries in [1, 2] {
            let mut h = History::default();
            replaced(&mut h, std::slice::from_ref(&a), "1", "2");
            fs::hard_link(&a, d.join("other")).unwrap();
            let mut r = h.pop().unwrap();
            if tries == 2 {
                h.keep(r.undo(|_| {}).again.unwrap());
                r = h.pop().unwrap();
            }
            replaced(&mut h, std::slice::from_ref(&b), "1", "2");
            h.keep(r.undo(|_| {}).again.unwrap());
            assert!(h.next().unwrap().contains("b.txt"), "{tries}");
            fs::remove_file(d.join("other")).unwrap();
            assert_eq!((press(&mut h), press(&mut h)), (1, 1));
        }
    }

    #[test]
    fn history_keeps_the_last_ones() {
        let d = tmp("history");
        let mut h = History::default();
        assert!(
            !h.push(Record::new(Kind::Copy)),
            "nothing to undo is not kept"
        );
        for i in 0..KEEP + 3 {
            let mut r = Record::new(Kind::Mkdir);
            r.run(&d.join(i.to_string()), Path::new(""), None).unwrap();
            assert!(h.push(r));
        }
        assert_eq!(h.list.len(), KEEP);
        assert_eq!(
            h.next().unwrap(),
            format!("new folder \"{}\"", KEEP + 2)
        );
        assert_eq!(
            h.pop().unwrap().label(),
            format!("new folder \"{}\"", KEEP + 2)
        );
        assert_eq!(h.pushed, KEEP as u64 + 3);
    }

    #[test]
    fn failure_title_counts_what_went_through() {
        crate::i18n::set_language("en-GB");
        assert_eq!(failure_title(Op::Copy, "\"a\"", 1, 1), "Could not copy \"a\"");
        assert_eq!(failure_title(Op::Copy, "4 items", 4, 1), "3 of 4 copied; 1 could not be copied");
        assert_eq!(failure_title(Op::Trash, "2 items", 2, 2), "0 of 2 moved to the bin; 2 could not be moved to the bin");
        // A pack is one archive: all or nothing.
        assert_eq!(failure_title(Op::Pack { hide_names: true }, "3 items", 3, 1), "0 of 3 packed; 3 could not be packed");
    }

    // ------------------------------------------------------------ Stop

    /// A tree to work on: small files, a folder, and a file large enough to be copied in
    /// steps (`fs::STEP`), with zeros in it (a hole) and bytes around them.
    fn stop_tree(d: &Path) -> Vec<PathBuf> {
        let src = d.join("src");
        fs::create_dir_all(src.join("sub/deep")).unwrap();
        fs::write(src.join("a.txt"), "a").unwrap();
        fs::write(src.join("sub/b.txt"), "bb").unwrap();
        fs::write(src.join("sub/deep/d.txt"), "ddd").unwrap();
        let mut big = vec![7u8; 3 << 20];
        big.extend(vec![0u8; 6 << 20]);
        big.extend(vec![9u8; 3 << 20]);
        fs::write(src.join("sub/big.bin"), &big).unwrap();
        fs::write(src.join("c.txt"), "c").unwrap();
        vec![src.join("a.txt"), src.join("sub"), src.join("c.txt")]
    }

    /// Every file below `root`, by its path inside, with its bytes' hash.
    fn files(root: &Path) -> std::collections::BTreeMap<PathBuf, blake3::Hash> {
        let mut out = std::collections::BTreeMap::new();
        fn walk(root: &Path, at: &Path, out: &mut std::collections::BTreeMap<PathBuf, blake3::Hash>) {
            for e in fs::read_dir(at).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    walk(root, &p, out);
                } else {
                    out.insert(p.strip_prefix(root).unwrap().to_path_buf(), blake3::hash(&fs::read(&p).unwrap()));
                }
            }
        }
        if root.exists() {
            walk(root, root, &mut out);
        }
        out
    }

    /// Stop at the `k`th look, for every `k` until the operation ends before it: 1, 2, 3, 5, 8 …
    fn each_stop(mut f: impl FnMut(u64) -> bool) {
        let mut k = 1;
        while f(k) {
            k = k * 3 / 2 + 1;
            assert!(k < 1 << 20, "never ended");
        }
    }

    fn stopped_at(k: u64, op: Op, items: &[PathBuf], dst: &Path) -> Ran {
        crate::stop::TRIP.set(k);
        let r = super::run(op, items, dst, None, &Arc::default(), |_| {});
        crate::stop::TRIP.set(0);
        r
    }

    #[test]
    fn a_stopped_copy_leaves_no_half_file_and_keeps_what_is_done() {
        let mut cut_in_big = false;
        each_stop(|k| {
            let d = tmp(&format!("stop-copy-{k}"));
            let items = stop_tree(&d);
            let (src, to) = (d.join("src"), d.join("to"));
            fs::create_dir(&to).unwrap();
            let before = files(&src);
            let r = stopped_at(k, Op::Copy, &items, &to);
            assert!(r.failed.is_empty(), "{:?}", r.failed);
            let copied = files(&to);
            // What is there is whole: no file half copied, no folder under a passing name.
            for (p, h) in &copied {
                assert_eq!(before.get(p), Some(h), "{k}: {p:?} is not the original");
            }
            assert!(fs::read_dir(&to).unwrap().flatten().all(|e| !e.file_name().to_string_lossy().contains("coxswain-tmp")));
            // Undo has each item it left.
            assert_eq!(r.rec.items.len(), fs::read_dir(&to).unwrap().count(), "{k}");
            cut_in_big |= r.stopped.is_some() && to.join("sub").exists() && !to.join("sub/big.bin").exists();
            let go_on = r.stopped.is_some();
            if !go_on {
                assert_eq!(copied, before, "all of it when not stopped");
            }
            go_on
        });
        assert!(cut_in_big, "one stop came inside the folder, before the large file was whole");
    }

    /// A private file's copy is never readable by others: not while it is written, not when it
    /// is stopped half way, not when it is whole.
    #[cfg(unix)]
    #[test]
    fn a_private_file_copied_or_stopped_stays_private() {
        use std::os::unix::fs::PermissionsExt;
        each_stop(|k| {
            let d = tmp(&format!("stop-private-{k}"));
            let key = d.join("key.bin");
            fs::write(&key, vec![5u8; 20 << 20]).unwrap();
            fs::set_permissions(&key, fs::Permissions::from_mode(0o600)).unwrap();
            let to = d.join("to");
            fs::create_dir(&to).unwrap();
            // Looked at from inside the copy: each Stop look sees the half copy as it is.
            let copy = to.join("key.bin");
            let seen = to.clone();
            crate::stop::LOOK.set(Some(Box::new(move || {
                for e in fs::read_dir(&seen).unwrap().flatten() {
                    let mode = e.metadata().unwrap().permissions().mode();
                    assert_eq!(mode & 0o077, 0, "{:?} readable by others while it is written", e.file_name());
                }
            })));
            let r = stopped_at(k, Op::Copy, std::slice::from_ref(&key), &to);
            crate::stop::LOOK.set(None);
            if let Ok(m) = fs::metadata(&copy) {
                assert_eq!(m.permissions().mode() & 0o077, 0, "{k}: readable by others");
            }
            if r.stopped.is_some() {
                assert_eq!(fs::read_dir(&to).unwrap().count(), 0, "{k}: no half copy, under any name");
            } else {
                assert_eq!(fs::metadata(&copy).unwrap().permissions().mode() & 0o777, 0o600);
            }
            r.stopped.is_some()
        });
    }

    #[test]
    fn a_stopped_move_across_disks_has_every_file_in_one_place_and_undo_takes_back_the_rest() {
        cfs::ACROSS.set(true);
        let mut halves = 0;
        each_stop(|k| {
            let d = tmp(&format!("stop-move-{k}"));
            let items = stop_tree(&d);
            let (src, to) = (d.join("src"), d.join("to"));
            fs::create_dir(&to).unwrap();
            let before = files(&src);
            let r = stopped_at(k, Op::Move, &items, &to);
            assert!(r.failed.is_empty(), "{:?}", r.failed);
            let (left, moved) = (files(&src), files(&to));
            // Each file in one place, whole.
            for (p, h) in &before {
                match (left.get(p), moved.get(p)) {
                    (Some(a), None) | (None, Some(a)) => assert_eq!(a, h, "{k}: {p:?}"),
                    other => panic!("{k}: {p:?} is in {other:?}"),
                }
            }
            assert_eq!(left.len() + moved.len(), before.len(), "{k}: nothing more");
            halves += usize::from(!left.is_empty() && !moved.is_empty());
            let go_on = r.stopped.is_some();
            // Undo puts back exactly what went, and the folders made for it go.
            let u = r.rec.undo(|_| {});
            assert!(u.refused.is_empty(), "{k}: {:?}", u.refused);
            assert_eq!(files(&src), before, "{k}: all back");
            assert_eq!(fs::read_dir(&to).unwrap().count(), 0, "{k}: nothing left over there");
            go_on
        });
        cfs::ACROSS.set(false);
        assert!(halves > 0, "some stops came half way");
    }

    /// A move across disks of the folder `src` in `d` into `d/to`, with copy number `n` failing
    /// for each bit `n` of `full` (a full disk).
    fn move_with_full_disk(d: &Path, full: u64) -> Ran {
        fs::create_dir(d.join("to")).unwrap();
        cfs::ACROSS.set(true);
        cfs::COPIES.set(0);
        cfs::FULL.set(full);
        let r = super::run(Op::Move, &[d.join("src")], &d.join("to"), None, &Arc::default(), |_| {});
        cfs::FULL.set(0);
        r
    }

    #[test]
    fn a_move_across_disks_that_fails_puts_back_what_went() {
        // Five files: the disk is full at each of them in turn.
        for n in 1..=5 {
            let d = tmp(&format!("full-move-{n}"));
            stop_tree(&d);
            let before = files(&d.join("src"));
            let r = move_with_full_disk(&d, 1 << n);
            cfs::ACROSS.set(false);
            assert_eq!(r.failed.len(), 1, "{n}");
            assert_eq!(r.failed[0].1.kind(), io::ErrorKind::StorageFull, "{n}");
            assert_eq!(files(&d.join("src")), before, "{n}: the source is whole again");
            assert_eq!(fs::read_dir(d.join("to")).unwrap().count(), 0, "{n}: nothing left over there");
            assert!(r.rec.items.is_empty() && r.rec.made.is_empty(), "{n}: nothing to undo");
        }
    }

    #[test]
    fn a_failed_move_across_disks_that_cannot_all_go_back_says_where_and_undo_has_the_rest() {
        let d = tmp("full-move-back");
        stop_tree(&d);
        let before = files(&d.join("src"));
        // The third file fails, and so does the first one put back.
        let r = move_with_full_disk(&d, (1 << 3) | (1 << 4));
        assert_eq!(r.failed.len(), 1);
        let msg = r.failed[0].1.to_string();
        assert!(msg.contains(&d.join("src").display().to_string()), "{msg}");
        assert!(msg.contains(&d.join("to").join("src").display().to_string()), "{msg}");
        let (left, moved) = (files(&d.join("src")), files(&d.join("to/src")));
        assert!(!moved.is_empty(), "some of it stayed over there");
        for (p, h) in &before {
            match (left.get(p), moved.get(p)) {
                (Some(a), None) | (None, Some(a)) => assert_eq!(a, h, "{p:?}"),
                other => panic!("{p:?} is in {other:?}"),
            }
        }
        assert!(!r.rec.items.is_empty(), "undo has what stayed over there");
        let u = r.rec.undo(|_| {});
        cfs::ACROSS.set(false);
        assert!(u.refused.is_empty(), "{:?}", u.refused);
        assert_eq!(files(&d.join("src")), before, "all back");
        assert_eq!(fs::read_dir(d.join("to")).unwrap().count(), 0);
    }

    #[cfg(unix)]
    #[test]
    fn a_move_across_disks_of_a_tree_with_a_pipe_leaves_the_tree_whole() {
        use std::os::unix::{ffi::OsStrExt, fs::FileTypeExt};
        let d = tmp("pipe-move");
        stop_tree(&d);
        let before = files(&d.join("src"));
        let pipe = d.join("src/sub/zz.pipe");
        let c = std::ffi::CString::new(pipe.as_os_str().as_bytes()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
        let r = move_with_full_disk(&d, 0);
        cfs::ACROSS.set(false);
        assert_eq!(r.failed.len(), 1);
        assert_eq!(r.failed[0].1.kind(), io::ErrorKind::Unsupported);
        assert!(fs::symlink_metadata(&pipe).unwrap().file_type().is_fifo());
        fs::remove_file(&pipe).unwrap();
        assert_eq!(files(&d.join("src")), before);
        assert_eq!(fs::read_dir(d.join("to")).unwrap().count(), 0);
        assert!(r.rec.items.is_empty());
    }

    /// The same file under a name of its own (a hard link here, another mount point for real):
    /// a move across disks onto it is refused, never a copy onto itself that empties it.
    #[cfg(unix)]
    #[test]
    fn a_move_across_disks_onto_the_same_file_keeps_it() {
        let d = tmp("same-inode");
        fs::write(d.join("a.txt"), "keep me").unwrap();
        fs::hard_link(d.join("a.txt"), d.join("b.txt")).unwrap();
        cfs::ACROSS.set(true);
        let r = cfs::rename(&d.join("a.txt"), &d.join("b.txt"));
        cfs::ACROSS.set(false);
        assert_eq!(r.unwrap_err().kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read_to_string(d.join("a.txt")).unwrap(), "keep me");
        assert_eq!(fs::read_to_string(d.join("b.txt")).unwrap(), "keep me");
    }

    /// An extract of one large file says how far it is inside that file, for a zip, a 7z (solid)
    /// and a tar.zst: the bytes move on while it is written, and end at all of them.
    #[test]
    fn an_extract_of_one_large_file_counts_its_bytes_as_they_come() {
        let d = tmp("extract-bytes");
        let big = d.join("games.pgn");
        // Text that does not pack to nothing: more reads than one buffer.
        let text: String = (0..200_000).map(|i| format!("{} ", i * 7919 % 100_003)).collect();
        fs::write(&big, &text).unwrap();
        for name in ["one.zip", "one.7z", "one.tar.zst"] {
            let archive = d.join(name);
            crate::archive::create(&archive, std::slice::from_ref(&big)).unwrap();
            let to = d.join(format!("out-{name}"));
            fs::create_dir(&to).unwrap();
            let bytes = Arc::new(Bytes::default());
            let seen = std::rc::Rc::new(std::cell::RefCell::new(vec![]));
            let (b, s) = (bytes.clone(), seen.clone());
            crate::stop::LOOK.with(|l| *l.borrow_mut() = Some(Box::new(move || s.borrow_mut().push(b.now()))));
            let r = run_counted(Op::Extract, std::slice::from_ref(&archive), &to, None, &Arc::default(), &bytes, |_| {});
            crate::stop::LOOK.with(|l| *l.borrow_mut() = None);
            assert!(r.failed.is_empty(), "{name}: {:?}", r.failed);
            let (done, all) = bytes.now().unwrap();
            assert_eq!(done, all, "{name}: all done at the end");
            let between = seen.borrow().iter().flatten().filter(|(d, a)| *d > 0 && d < a).count();
            assert!(between >= 2, "{name}: how far moved on inside the file ({between} looks between)");
            assert!(bytes.line().is_some_and(|l| !l.starts_with("job.")));
        }
    }

    #[test]
    fn a_stopped_extract_keeps_what_came_out_whole() {
        let d = tmp("stop-extract");
        let items = stop_tree(&d);
        // Each archive holds each item under its name, as the source folder has it.
        let before = files(&d.join("src"));
        for name in ["tree.zip", "tree.tar.gz", "tree.7z"] {
            let archive = d.join(name);
            crate::archive::create(&archive, &items).unwrap();
            each_stop(|k| {
                let to = d.join(format!("out-{name}-{k}"));
                fs::create_dir(&to).unwrap();
                let r = stopped_at(k, Op::Extract, std::slice::from_ref(&archive), &to);
                assert!(r.failed.is_empty(), "{name} {k}: {:?}", r.failed);
                for (p, h) in files(&to.join("tree")) {
                    assert_eq!(before.get(&p), Some(&h), "{name} {k}: {p:?} came out half");
                }
                assert_eq!(r.rec.items.len(), usize::from(to.join("tree").exists()), "{name} {k}: undo has it");
                r.stopped.is_some()
            });
        }
    }

    /// `run`, with the folder `at` (and a file in it) made by another program at the `k`th look
    /// at Stop.
    fn another_makes(at: &Path, k: u64, run: impl FnOnce() -> Ran) -> Ran {
        let (at, n) = (at.to_path_buf(), std::cell::Cell::new(0));
        crate::stop::LOOK.set(Some(Box::new(move || {
            n.set(n.get() + 1);
            if n.get() == k && fs::create_dir(&at).is_ok() {
                fs::write(at.join("theirs.txt"), "theirs").unwrap();
            }
        })));
        let r = run();
        crate::stop::LOOK.set(None);
        r
    }

    /// Another program makes a folder at the name that was free as the extract began, and Stop is
    /// pressed: Undo has the folder the extract made, never that one (#1331).
    #[test]
    fn a_stopped_extract_never_records_a_folder_another_program_made() {
        let d = tmp("stop-extract-race");
        let items = stop_tree(&d);
        let archive = d.join("tree.zip");
        crate::archive::create(&archive, &items).unwrap();
        for k in 2..6 {
            let to = d.join(format!("out-{k}"));
            fs::create_dir(&to).unwrap();
            crate::archive::STARTS.set(Some(|at| {
                fs::create_dir(at).unwrap();
                fs::write(at.join("theirs.txt"), "theirs").unwrap();
            }));
            let r = stopped_at(k, Op::Extract, std::slice::from_ref(&archive), &to);
            crate::archive::STARTS.set(None);
            let theirs = to.join("tree");
            assert!(r.stopped.is_some());
            let has: Vec<_> = r.rec.items.iter().map(|i| i.to.clone()).collect();
            assert_eq!(has, [to.join("tree (2)")], "{k}: only the folder the extract made");
            assert_eq!(fs::read_to_string(theirs.join("theirs.txt")).unwrap(), "theirs", "{k}");
        }
    }

    /// A stopped extract whose folder cannot be given its name keeps what came out, and says so beside
    /// the Stop (#2101).
    #[test]
    fn a_stopped_extract_without_its_name_keeps_what_came_out() {
        let d = tmp("stop-extract-unnamed");
        let items = stop_tree(&d);
        let archive = d.join("tree.zip");
        crate::archive::create(&archive, &items).unwrap();
        let mut some = false;
        for k in 2..8 {
            let to = d.join(format!("out-{k}"));
            fs::create_dir(&to).unwrap();
            crate::fs::REFUSES.set(Some(|p| !p.file_name().unwrap().to_string_lossy().starts_with('.')));
            let r = stopped_at(k, Op::Extract, std::slice::from_ref(&archive), &to);
            crate::fs::REFUSES.set(None);
            let Some(kept) = fs::read_dir(&to).unwrap().flatten().map(|e| e.path()).find(|p| !files(p).is_empty()) else { continue };
            some = true;
            assert!(r.stopped.is_some(), "{k}");
            let said = r.failed[0].1.to_string();
            assert!(said.contains(&kept.display().to_string()), "{k}: {said}");
        }
        assert!(some, "stopped with something out");
    }

    /// A folder another program makes at a copy's target while it runs is not the copy's: Undo
    /// does not have it, stopped or not, from a folder and out of an archive, and a copy that
    /// fails does not remove it (#1331).
    #[test]
    fn a_copy_never_records_a_folder_another_program_made() {
        let d = tmp("copy-race");
        let items = stop_tree(&d);
        let sub = d.join("src/sub");
        let archive = d.join("tree.zip");
        crate::archive::create(&archive, &items).unwrap();
        for (i, src) in [sub, archive.join("sub")].iter().enumerate() {
            for (made, stop) in [(1, 0), (2, 0), (3, 0), (1, 3), (2, 3), (3, 4), (3, 6)] {
                let to = d.join(format!("to-{i}-{made}-{stop}"));
                fs::create_dir(&to).unwrap();
                let theirs = to.join("sub");
                let r = another_makes(&theirs, made, || stopped_at(stop, Op::Copy, std::slice::from_ref(src), &to));
                assert!(theirs.join("theirs.txt").exists(), "{i} {made} {stop}: removed");
                assert!(r.rec.items.is_empty(), "{i} {made} {stop}: undo has the other program's folder");
            }
        }
    }

    /// A folder, or a link to one, that another user put at the passing name of a copy is never
    /// written into, nor is it what lands at the target: the copy takes another name (#1331).
    #[cfg(unix)]
    #[test]
    fn a_copy_never_goes_into_what_is_planted_at_its_passing_name() {
        let d = tmp("copy-planted");
        let items = stop_tree(&d);
        let archive = d.join("tree.zip");
        crate::archive::create(&archive, &items).unwrap();
        let folder: fn(&Path) = |at| fs::create_dir(at).unwrap();
        let link: fn(&Path) = |at| {
            let theirs = at.with_file_name("theirs");
            fs::create_dir(&theirs).unwrap();
            std::os::unix::fs::symlink(theirs, at).unwrap();
        };
        let sources = [d.join("src/sub"), archive.join("sub"), archive.join("a.txt")];
        for (i, src) in sources.iter().enumerate() {
            for (kind, plant) in [("folder", folder), ("link", link)] {
                let to = d.join(format!("to-{i}-{kind}"));
                fs::create_dir(&to).unwrap();
                cfs::PASSING.set(Some(plant));
                let r = stopped_at(0, Op::Copy, std::slice::from_ref(src), &to);
                assert!(cfs::PASSING.take().is_none(), "{i} {kind}: planted");
                assert!(r.failed.is_empty(), "{i} {kind}: {:?}", r.failed);
                let name = src.file_name().unwrap();
                let made = to.join(name);
                assert!(!made.is_symlink(), "{i} {kind}: the link took its place");
                let was = d.join("src").join(name);
                if was.is_dir() {
                    assert_eq!(files(&made), files(&was), "{i} {kind}");
                } else {
                    assert_eq!(fs::read(&made).unwrap(), fs::read(&was).unwrap(), "{i} {kind}");
                }
                assert_eq!(r.rec.items.iter().map(|i| &i.to).collect::<Vec<_>>(), [&made]);
                // Theirs stays, empty, and nothing of the copy's is left beside it.
                for e in fs::read_dir(&to).unwrap().flatten().filter(|e| e.path() != made) {
                    assert_eq!(fs::read_dir(e.path()).unwrap().count(), 0, "{i} {kind}: {:?} written into", e.path());
                }
                assert_eq!(fs::read_dir(&to).unwrap().count(), if kind == "link" { 3 } else { 2 }, "{i} {kind}");
            }
        }
    }

    #[test]
    fn a_stopped_pack_leaves_the_archive_as_it_was() {
        let d = tmp("stop-pack");
        let items = stop_tree(&d);
        let zip = d.join("old.zip");
        crate::archive::create(&zip, &items[..1]).unwrap();
        let old = fs::read(&zip).unwrap();
        let leftovers = || {
            fs::read_dir(&*d).unwrap().flatten().filter(|e| {
                let n = e.file_name().to_string_lossy().into_owned();
                n.ends_with(".coxswain-tmp") || n.ends_with(".coxswain-tar")
            }).count()
        };
        // Added to one that is there.
        let mut stops = 0;
        each_stop(|k| {
            let r = stopped_at(k, Op::Copy, &items[1..2], &zip);
            if r.stopped.is_none() {
                return false;
            }
            stops += 1;
            assert!(r.failed.is_empty(), "{:?}", r.failed);
            assert!(fs::read(&zip).unwrap() == old, "{k}: the archive is as it was");
            assert_eq!(leftovers(), 0, "{k}");
            assert!(r.rec.is_empty());
            true
        });
        assert!(stops > 2);
        // A new one: not made at all, of every kind.
        for name in ["new.zip", "new.7z", "new.tar.gz"] {
            each_stop(|k| {
                let to = d.join(name);
                let r = stopped_at(k, Op::Pack { hide_names: false }, &items, &to);
                if r.stopped.is_none() {
                    assert!(to.is_file());
                    fs::remove_file(&to).unwrap();
                    return false;
                }
                assert!(!to.exists(), "{name} {k}");
                assert_eq!(leftovers(), 0, "{name} {k}");
                assert!(r.stopped.unwrap().contains('3'));
                true
            });
        }
    }

    #[test]
    fn a_stopped_delete_stops_between_items() {
        let d = tmp("stop-delete");
        let items: Vec<PathBuf> = ["a", "b", "c"].iter().map(|n| d.join(n)).collect();
        for p in &items {
            fs::write(p, "x").unwrap();
        }
        let stop = Arc::new(AtomicBool::new(false));
        let r = super::run(Op::Forever, &items, Path::new(""), None, &stop, |i| {
            if i == 1 {
                stop.store(true, std::sync::atomic::Ordering::Relaxed);
            }
        });
        // The one it was on is done; the next is not started.
        assert!(!items[0].exists() && !items[1].exists() && items[2].exists());
        assert_eq!(r.stopped, Some(stopped_line(Op::Forever, 2, 3)));
        // To the bin, where the trash gives back (on Windows in CI only: the developer's own bin is left alone).
        if (cfg!(windows) && !in_ci()) || !trash_restores() || !cfs::trash_takes(&items[2..]) {
            return;
        }
        let d = on_bin_disk().join(format!("target-stop-trash-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        let items: Vec<PathBuf> = ["a", "b", "c"].iter().map(|n| d.join(n)).collect();
        for p in &items {
            fs::write(p, "x").unwrap();
        }
        let stop = Arc::new(AtomicBool::new(false));
        let r = super::run(Op::Trash, &items, Path::new(""), None, &stop, |i| {
            if i == 1 {
                stop.store(true, std::sync::atomic::Ordering::Relaxed);
            }
        });
        assert!(!items[1].exists() && items[2].exists());
        assert_eq!(r.stopped, Some(stopped_line(Op::Trash, 2, 3)));
        assert_eq!(r.rec.undo(|_| {}).done, 2, "undo brings back the two");
        assert!(items.iter().all(|p| p.exists()));
        fs::remove_dir_all(&d).unwrap();
    }

    /// A batch rename of `n` files undone, every old name taken by another of the batch (a ring:
    /// each goes back to the name the next one leaves), and one more whose old name nobody
    /// leaves.
    fn ring(n: usize) -> Vec<Item> {
        let p = |i: usize| PathBuf::from(format!("/r/{i:08}"));
        let item = |from, to| Item { from, to, stamp: None, was: None, pin: None, took: None, there: true };
        (0..n).map(|i| item(p(i), p((i + 1) % n))).chain(Some(item(PathBuf::from("/r/kept"), PathBuf::from("/r/new")))).collect()
    }

    #[test]
    fn undoing_a_batch_rename_costs_work_linear_in_its_files() {
        let check = |items: &[Item]| {
            let mut refused = vec![];
            let ok = still_free(items.iter().collect(), |_| false, &mut refused);
            assert_eq!(ok.len(), items.len() - 1);
            assert_eq!(refused.len(), 1);
            assert!(refused[0].starts_with("/r/kept"), "{refused:?}");
        };
        let (small, large) = (ring(6_000), ring(48_000));
        // 8 times the files: about 8 times the work, never 64.
        crate::assert_costs_at_most(32, || check(&small), || check(&large));
    }

    #[test]
    fn a_cascade_of_taken_names_asks_each_file_once() {
        // a0 → a1 … each going back to the name the one before leaves, and a0 taken since: each
        // drops the next, round after round, as before, but each file is asked about once.
        let chain = |n: usize| -> Vec<Item> {
            let p = |i: usize| PathBuf::from(format!("/c/{i:08}"));
            (0..n).map(|i| Item { from: p(i), to: p(i + 1), stamp: None, was: None, pin: None, took: None, there: true }).collect()
        };
        let check = |items: &[Item]| {
            let (mut asked, mut refused) = (0, vec![]);
            let ok = still_free(
                items.iter().collect(),
                |_| {
                    asked += 1;
                    false
                },
                &mut refused,
            );
            assert!(ok.is_empty());
            assert_eq!(asked, items.len());
            // Named in the order they dropped: the first, then the one waiting for its name …
            assert!(refused.iter().zip(items).all(|(r, i)| r.starts_with(&*i.from.to_string_lossy())));
        };
        let (small, large) = (chain(2_000), chain(16_000));
        crate::assert_costs_at_most(32, || check(&small), || check(&large));
        // One that is free holds the rest of the chain behind it.
        let items = chain(5);
        let mut refused = vec![];
        let ok = still_free(items.iter().collect(), |i| i.from == Path::new("/c/00000002"), &mut refused);
        assert_eq!(ok.len(), 3);
        assert_eq!(refused.len(), 2);
    }

    #[test]
    fn a_one_pass_copy_finds_each_file_it_wrote_in_one_look_up() {
        let pairs = |n: usize| -> Vec<(PathBuf, PathBuf)> {
            (0..n).map(|i| (PathBuf::from(format!("/d/{i:08}")), PathBuf::from(format!("/d/{i:08} (2)")))).collect()
        };
        let check = |wrote: &[(PathBuf, PathBuf)]| {
            let by = written(wrote);
            assert!(wrote.iter().all(|(asked, took)| by.get(asked.as_path()) == Some(&took)));
        };
        let (small, large) = (pairs(5_000), pairs(40_000));
        crate::assert_costs_at_most(32, || check(&small), || check(&large));
        // A name written twice: the first counts, as before.
        let twice = vec![(PathBuf::from("/d/a"), PathBuf::from("/d/a")), (PathBuf::from("/d/a"), PathBuf::from("/d/a (2)"))];
        assert_eq!(written(&twice).get(Path::new("/d/a")), Some(&&PathBuf::from("/d/a")));
    }

    /// The names inside `archive`, sorted.
    fn inside(archive: &Path) -> Vec<String> {
        let mut names: Vec<String> = crate::archive::list(archive, usize::MAX).unwrap().0.into_iter().map(|e| e.name.trim_end_matches('/').to_string()).collect();
        names.sort();
        names
    }

    /// Archives written anew while `f` runs, on this thread.
    fn rewrites(f: impl FnOnce() -> Ran) -> (Ran, usize) {
        crate::archive::REWRITES.set(0);
        let r = f();
        (r, crate::archive::REWRITES.get())
    }

    /// Marked files deleted from, copied into, moved into and moved out of one archive: it is
    /// written once for them all, not once each (#1821), in every kind that can be written.
    #[test]
    fn many_items_of_one_archive_write_it_once() {
        let d = tmp("one-rewrite");
        let src = d.join("src");
        fs::create_dir(&src).unwrap();
        let names: Vec<String> = (0..6).map(|i| format!("f{i}.txt")).collect();
        let items: Vec<PathBuf> = names.iter().map(|n| src.join(n)).collect();
        for (n, p) in names.iter().zip(&items) {
            fs::write(p, n).unwrap();
        }
        for kind in ["zip", "7z", "tar", "tar.gz", "tar.bz2", "tar.xz", "tar.zst"] {
            let a = d.join(format!("a.{kind}"));
            crate::archive::create(&a, &items).unwrap();
            // The bin takes none of them (on a Mac none is handed to Finder); for good, one rewrite.
            let gone: Vec<PathBuf> = names[..5].iter().map(|n| a.join(n)).collect();
            let (r, n) = rewrites(|| super::run(Op::Trash, &gone, Path::new(""), None, &Arc::default(), |_| {}));
            assert_eq!((r.failed.len(), n), (5, 0), "{kind}: {:?}", r.failed);
            assert!(r.failed.iter().all(|(_, e)| e.kind() == io::ErrorKind::Unsupported), "{kind}: {:?}", r.failed);
            let (r, n) = rewrites(|| super::run(Op::Forever, &gone, Path::new(""), None, &Arc::default(), |_| {}));
            assert!(r.failed.is_empty() && r.stopped.is_none(), "{kind}: {:?}", r.failed);
            assert_eq!(n, 1, "{kind}: delete");
            assert_eq!(inside(&a), ["f5.txt"], "{kind}");
            // Copied in, one of them refused alone (its name is there): one rewrite for the rest.
            let (r, n) = rewrites(|| super::run(Op::Copy, &items, &a, None, &Arc::default(), |_| {}));
            assert_eq!(n, 1, "{kind}: copy in");
            assert_eq!(r.failed.iter().map(|(p, e)| (p.clone(), e.kind())).collect::<Vec<_>>(), [(items[5].clone(), io::ErrorKind::AlreadyExists)], "{kind}");
            assert_eq!(inside(&a), names, "{kind}");
            // Moved out to the disk: each comes out, then one rewrite takes them all out.
            let out = d.join(format!("out-{kind}"));
            fs::create_dir(&out).unwrap();
            let moving: Vec<PathBuf> = names.iter().map(|n| a.join(n)).collect();
            let (r, n) = rewrites(|| super::run(Op::Move, &moving, &out, None, &Arc::default(), |_| {}));
            assert!(r.failed.is_empty(), "{kind}: {:?}", r.failed);
            assert_eq!(n, 1, "{kind}: move out");
            assert!(inside(&a).is_empty(), "{kind}");
            for name in &names {
                assert_eq!(fs::read_to_string(out.join(name)).unwrap(), *name, "{kind}");
            }
            // Moved in from the disk: one rewrite, and the files leave the disk.
            let back: Vec<PathBuf> = names.iter().map(|n| out.join(n)).collect();
            let (r, n) = rewrites(|| super::run(Op::Move, &back, &a, None, &Arc::default(), |_| {}));
            assert!(r.failed.is_empty(), "{kind}: {:?}", r.failed);
            assert_eq!(n, 1, "{kind}: move in");
            assert_eq!(inside(&a), names, "{kind}");
            assert!(back.iter().all(|p| !p.exists()), "{kind}: moved, not copied");
            // Moved into another archive: one rewrite of each.
            let b = d.join(format!("b.{kind}"));
            crate::archive::create(&b, &items[..1]).unwrap();
            let moving: Vec<PathBuf> = names[1..].iter().map(|n| a.join(n)).collect();
            let (r, n) = rewrites(|| super::run(Op::Move, &moving, &b, None, &Arc::default(), |_| {}));
            assert!(r.failed.is_empty(), "{kind}: {:?}", r.failed);
            assert_eq!(n, 2, "{kind}: one archive to another");
            assert_eq!(inside(&a), ["f0.txt"], "{kind}");
            assert_eq!(inside(&b), names, "{kind}");
        }
    }

    /// Several files copied out of one folder of an archive, of any kind but a disk image: one
    /// pass through it, not one from its start (or a walk of a zip's directory) each (#1821).
    #[test]
    fn many_files_copied_out_of_an_archive_take_one_pass() {
        let d = tmp("one-pass");
        let src = d.join("src");
        fs::create_dir(&src).unwrap();
        let names: Vec<String> = (0..8).map(|i| format!("f{i}.txt")).collect();
        let items: Vec<PathBuf> = names.iter().map(|n| src.join(n)).collect();
        for (n, p) in names.iter().zip(&items) {
            fs::write(p, n).unwrap();
        }
        for (kind, sub) in [("zip", false), ("7z", false), ("tar", false), ("tar.gz", false), ("tar.bz2", false), ("tar.xz", false), ("tar.zst", false), ("zip", true), ("tar.gz", true)] {
            let a = d.join(format!("a-{sub}.{kind}"));
            // At the top, or in a folder of the archive.
            if sub { crate::archive::create(&a, std::slice::from_ref(&src)).unwrap() } else { crate::archive::create(&a, &items).unwrap() }
            let at = if sub { a.join("src") } else { a.clone() };
            let out = d.join(format!("out-{kind}-{sub}"));
            fs::create_dir(&out).unwrap();
            let picked: Vec<PathBuf> = names[1..7].iter().map(|n| at.join(n)).collect();
            crate::archive::PASSES.set(0);
            let r = super::run(Op::Copy, &picked, &out, None, &Arc::default(), |_| {});
            assert!(r.failed.is_empty(), "{kind}: {:?}", r.failed);
            assert_eq!(crate::archive::PASSES.get(), 1, "{kind} {sub}: passes through the archive");
            let mut got: Vec<String> = fs::read_dir(&out).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
            got.sort();
            assert_eq!(got, names[1..7], "{kind}");
            assert_eq!(r.rec.items.len(), 6, "{kind}: undo has each");
        }
    }

    /// A move out of an archive that cannot be written (a mailbox) into another is refused for
    /// each item before anything is copied: the other archive is not written (#1821 review).
    #[test]
    fn a_move_out_of_a_read_only_archive_into_another_writes_neither() {
        let d = tmp("move-read-only");
        let mbox = d.join("mail.mbox");
        fs::write(&mbox, "From a@example.org Mon Jan  1 00:00:00 2024\nSubject: one\n\nfirst\n\nFrom b@example.org Tue Jan  2 00:00:00 2024\nSubject: two\n\nsecond\n").unwrap();
        let messages: Vec<PathBuf> = inside(&mbox).into_iter().map(|n| mbox.join(n)).collect();
        assert_eq!(messages.len(), 2);
        fs::write(d.join("x.txt"), "x").unwrap();
        let zip = d.join("b.zip");
        crate::archive::create(&zip, &[d.join("x.txt")]).unwrap();
        let was = fs::read(&zip).unwrap();
        let (r, n) = rewrites(|| super::run(Op::Move, &messages, &zip, None, &Arc::default(), |_| {}));
        assert_eq!(n, 0, "nothing written");
        assert_eq!(r.failed.len(), 2, "{:?}", r.failed);
        assert_eq!(fs::read(&zip).unwrap(), was);
        assert_eq!(inside(&mbox).len(), 2);
    }

    /// One source that cannot be read fails alone: the others still go into the archive, and
    /// the job says which one failed and why (#1821 review).
    #[cfg(unix)]
    #[test]
    fn one_unreadable_source_fails_alone_in_a_copy_into_an_archive() {
        use std::os::unix::fs::PermissionsExt;
        let d = tmp("copy-in-unreadable");
        let items: Vec<PathBuf> = ["a.txt", "b.txt", "c.txt"].iter().map(|n| d.join(n)).collect();
        for p in &items {
            fs::write(p, "x").unwrap();
        }
        fs::set_permissions(&items[1], fs::Permissions::from_mode(0o000)).unwrap();
        // As root every file can be read: nothing to prove.
        if fs::read(&items[1]).is_ok() {
            return;
        }
        for kind in ["zip", "tar.gz", "7z"] {
            fs::write(d.join("seed.txt"), "s").unwrap();
            let a = d.join(format!("a.{kind}"));
            crate::archive::create(&a, &[d.join("seed.txt")]).unwrap();
            let r = super::run(Op::Copy, &items, &a, None, &Arc::default(), |_| {});
            assert_eq!(r.failed.iter().map(|(p, _)| p.clone()).collect::<Vec<_>>(), [items[1].clone()], "{kind}");
            assert_eq!(inside(&a), ["a.txt", "c.txt", "seed.txt"], "{kind}");
        }
        fs::set_permissions(&items[1], fs::Permissions::from_mode(0o644)).unwrap();
    }

    /// Several files out of a zip, one locked and no password given: the others still come out,
    /// the locked one alone fails (#1821 review).
    #[test]
    fn a_locked_file_among_many_copied_out_fails_alone() {
        use std::io::Write as _;
        let d = tmp("copy-out-locked");
        let zip = d.join("mixed.zip");
        let mut z = zip::ZipWriter::new(fs::File::create(&zip).unwrap());
        for name in ["a.txt", "b.txt", "c.txt", "d.txt"] {
            let o = zip::write::SimpleFileOptions::default();
            let o = if name == "b.txt" { o.with_aes_encryption(zip::AesMode::Aes256, "hunter2") } else { o };
            z.start_file(name, o).unwrap();
            z.write_all(name.as_bytes()).unwrap();
        }
        z.finish().unwrap();
        let out = d.join("out");
        fs::create_dir(&out).unwrap();
        let items: Vec<PathBuf> = ["a.txt", "b.txt", "c.txt", "d.txt"].iter().map(|n| zip.join(n)).collect();
        let r = super::run(Op::Copy, &items, &out, None, &Arc::default(), |_| {});
        assert_eq!(r.failed.iter().map(|(p, _)| p.clone()).collect::<Vec<_>>(), [items[1].clone()]);
        assert!(r.stopped.is_none());
        for n in ["a.txt", "c.txt", "d.txt"] {
            assert_eq!(fs::read_to_string(out.join(n)).unwrap(), n);
        }
        assert!(!out.join("b.txt").exists());
        // Stopped among those done one at a time: the progress names each by its place among all,
        // and the line counts what the one pass brought out too.
        let out = d.join("stopped");
        fs::create_dir(&out).unwrap();
        let (stop, mut starts) = (Arc::new(AtomicBool::new(false)), vec![]);
        let r = super::run(Op::Copy, &items, &out, None, &stop, |i| {
            starts.push(i);
            stop.store(i == 2, std::sync::atomic::Ordering::Relaxed);
        });
        assert_eq!(starts, [0, 1, 2]);
        assert_eq!(r.failed.len(), 1);
        let done = fs::read_dir(&out).unwrap().count();
        assert!(done > 0);
        assert_eq!(r.stopped, Some(super::stopped_line(Op::Copy, done, 4)));
    }

    /// Stop at any look during a delete of many items from one archive: the archive is as it was
    /// or without them all, never half written, and the job says which (#1821 review).
    #[test]
    fn a_stopped_delete_from_one_archive_leaves_it_whole() {
        let d = tmp("stop-batch-delete");
        let names: Vec<String> = (0..6).map(|i| format!("f{i}.txt")).collect();
        let items: Vec<PathBuf> = names.iter().map(|n| d.join(n)).collect();
        for (n, p) in names.iter().zip(&items) {
            fs::write(p, n.repeat(20_000)).unwrap();
        }
        for kind in ["zip", "tar.xz"] {
            let a = d.join(format!("a.{kind}"));
            each_stop(|k| {
                let _ = fs::remove_file(&a);
                crate::archive::create(&a, &items).unwrap();
                let gone: Vec<PathBuf> = names[..5].iter().map(|n| a.join(n)).collect();
                let r = stopped_at(k, Op::Forever, &gone, Path::new(""));
                assert!(r.failed.is_empty(), "{kind} {k}: {:?}", r.failed);
                let left = inside(&a);
                if r.stopped.is_some() {
                    assert_eq!(left, names, "{kind} {k}: stopped, as it was");
                } else {
                    assert_eq!(left, ["f5.txt"], "{kind} {k}: done");
                }
                r.stopped.is_some()
            });
        }
    }

    /// A folder that changes while it is moved into an archive (a file added after it was
    /// packed) stays on the disk, said so; the rest of the move is done (#1821 review).
    #[test]
    fn a_folder_changed_while_it_is_moved_in_stays() {
        let d = tmp("move-in-changed");
        let dir = d.join("dir");
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("a.txt"), "a").unwrap();
        fs::write(d.join("b.txt"), "b").unwrap();
        fs::write(d.join("seed.txt"), "s").unwrap();
        let zip = d.join("a.zip");
        crate::archive::create(&zip, &[d.join("seed.txt")]).unwrap();
        let late = dir.join("late.txt");
        let at = late.clone();
        crate::archive::BEFORE_PUTTING.set(Some(Box::new(move || fs::write(&at, "late").unwrap())));
        let r = super::run(Op::Move, &[dir.clone(), d.join("b.txt")], &zip, None, &Arc::default(), |_| {});
        crate::archive::BEFORE_PUTTING.set(None);
        assert_eq!(r.failed.iter().map(|(p, _)| p.clone()).collect::<Vec<_>>(), std::slice::from_ref(&dir));
        assert_eq!(fs::read_to_string(&late).unwrap(), "late", "the file added meanwhile is kept");
        assert!(!d.join("b.txt").exists());
        assert_eq!(inside(&zip), ["b.txt", "dir", "dir/a.txt", "seed.txt"]);
        // A move of it alone: the same.
        let one = d.join("one");
        fs::create_dir(&one).unwrap();
        fs::write(one.join("a.txt"), "a").unwrap();
        let at = one.join("late.txt");
        crate::archive::BEFORE_PUTTING.set(Some(Box::new(move || fs::write(&at, "late").unwrap())));
        let r = super::run(Op::Move, std::slice::from_ref(&one), &zip, None, &Arc::default(), |_| {});
        crate::archive::BEFORE_PUTTING.set(None);
        assert_eq!(r.failed.len(), 1);
        assert_eq!(fs::read_to_string(one.join("late.txt")).unwrap(), "late");
    }

    /// Files copied out of a solid 7z whose stream breaks: the pass fails once for them, and
    /// no file is then unpacked again from the start, to break again (#1821 review).
    #[test]
    fn a_broken_stream_fails_its_files_once() {
        let d = tmp("broken-stream");
        let src = d.join("src");
        fs::create_dir(&src).unwrap();
        let items: Vec<PathBuf> = (0..6).map(|i| src.join(format!("f{i}.bin"))).collect();
        for (i, p) in items.iter().enumerate() {
            // Bytes that do not pack: the break lands among the files, not after them.
            let bytes: Vec<u8> = (0..200_000u32).map(|j| (j.wrapping_mul(2_654_435_761).wrapping_add(i as u32 * 7919) >> 13) as u8).collect();
            fs::write(p, bytes).unwrap();
        }
        // Its list is at its end, read whole: only the packed stream breaks.
        let a = d.join("a.7z");
        crate::archive::create(&a, &items).unwrap();
        let mut raw = fs::read(&a).unwrap();
        let mid = raw.len() / 3;
        raw[mid..mid + 64].iter_mut().for_each(|b| *b ^= 0x5a);
        fs::write(&a, raw).unwrap();
        let out = d.join("out");
        fs::create_dir(&out).unwrap();
        let picked: Vec<PathBuf> = (0..6).map(|i| a.join(format!("f{i}.bin"))).collect();
        crate::archive::PASSES.set(0);
        let r = super::run(Op::Copy, &picked, &out, None, &Arc::default(), |_| {});
        assert_eq!(crate::archive::PASSES.get(), 1, "one pass, no retries");
        assert!(!r.failed.is_empty() && r.failed.len() + r.rec.items.len() == 6, "{:?}", r.failed);
    }
}
