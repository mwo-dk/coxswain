//! Folder sizes in the background, for both apps. The helper's store knows the home folder's
//! sizes, so those come at once. Other folders are measured: two threads so measuring never
//! takes the machine, a stop flag for when the folder is left, and a short memory so going back
//! to a folder shows its sizes at once.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crate::helper::Client;

use rayon::prelude::*;

/// How long a measured size is believed.
// ponytail: outside the store's folders, a change deep inside a folder goes unnoticed for this
// long; the store itself follows the file watcher.
const FRESH: Duration = Duration::from_secs(300);

/// Bytes and number of files.
pub type Size = (u64, u64);

pub struct Sizer {
    pool: rayon::ThreadPool,
    known: Mutex<HashMap<PathBuf, (Size, Instant)>>,
    /// The helper, whose store knows sizes.
    index: Option<Arc<Client>>,
    /// Paths the app changed, and when (seconds since the Unix epoch): the store's sizes of
    /// the folders they are in are old until its next walk.
    changed: Mutex<Vec<(PathBuf, u64)>>,
}

impl Default for Sizer {
    fn default() -> Self {
        Sizer::new(None)
    }
}

impl Sizer {
    pub fn new(index: Option<Arc<Client>>) -> Sizer {
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(2)
            .thread_name(|i| format!("coxswain-sizes-{i}"))
            .build()
            .expect("a thread pool");
        Sizer {
            pool,
            known: Mutex::default(),
            index,
            changed: Mutex::default(),
        }
    }

    /// The size measured a short while ago, if any.
    pub fn known(&self, path: &Path) -> Option<Size> {
        let (size, at) = *self.known.lock().ok()?.get(path)?;
        (at.elapsed() < FRESH).then_some(size)
    }

    /// The size of `path` when it is cheap: measured a short while ago, or in the store.
    /// Never a walk; the store's answer is a round trip to the helper, so not on a UI thread.
    pub fn known_only(&self, path: &Path) -> Option<Size> {
        if let Some(size) = self.known(path) {
            return Some(size);
        }
        if not_on_disk(path) {
            return None;
        }
        self.stored(path)
    }

    /// The size of `path`, remembered or measured now. `None` when `stop` was set meanwhile,
    /// for folders that are not on a disk (`/proc`), and for a folder that is another disk than
    /// the one it is in (a mount point: `/mnt/nas`, a USB disk) or a cloud mount whose files
    /// the settings do not read: a listing never walks a whole other disk or a cloud drive.
    pub fn measure(&self, path: &Path, stop: &AtomicBool) -> Option<Size> {
        if let Some(size) = self.known_only(path) {
            return Some(size);
        }
        if not_on_disk(path) || mount_point(path) || crate::cloud::unread_mount(path) || crate::cloud::keep_out(path) {
            return None;
        }
        let size = self.pool.install(|| walk(path, stop))?;
        self.known
            .lock()
            .ok()?
            .insert(path.to_path_buf(), (size, Instant::now()));
        Some(size)
    }

    /// Something at `changed` was added, removed or written: forget every folder it is in.
    pub fn forget(&self, changed: &Path) {
        if let Ok(mut known) = self.known.lock() {
            known.retain(|folder, _| !changed.starts_with(folder));
        }
        if let Ok(mut all) = self.changed.lock() {
            let now = crate::fs::now();
            // The last ten minutes are enough: the store walks every ten.
            all.retain(|(_, at)| at + 900 > now);
            all.push((changed.to_path_buf(), now));
        }
    }

    /// The store's size of the folder, unless the app changed something in it since.
    fn stored(&self, dir: &Path) -> Option<Size> {
        if !fs::symlink_metadata(dir).ok()?.is_dir() {
            return None;
        }
        let (size, walked) = self.index.as_ref()?.size(dir)?;
        let changed = self
            .changed
            .lock()
            .ok()?
            .iter()
            .any(|(p, at)| p.starts_with(dir) && *at >= walked);
        (!changed).then_some(size)
    }
}

/// Kernel and device trees: endless, or sizes that mean nothing.
// ponytail: network mounts are measured like any folder, slowly; skip by file system type
// if that bites.
pub(crate) fn not_on_disk(path: &Path) -> bool {
    cfg!(unix)
        && ["/proc", "/sys", "/dev", "/run"]
            .iter()
            .any(|p| path.starts_with(p))
}

/// Whether the folder `path` is the top of another disk than the folder it is in.
pub(crate) fn mount_point(path: &Path) -> bool {
    #[cfg(unix)]
    {
        let dev = |p: &Path| fs::symlink_metadata(p).ok().filter(fs::Metadata::is_dir).and_then(|m| dev_of(&m));
        path.parent().is_some_and(|up| dev(path).is_some_and(|d| dev(up).is_some_and(|u| u != d)))
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        false
    }
}

/// The shared threads with room for deep folders: the name index's scan and the size walks
/// take a frame of their thread's stack per folder level, and rayon's 2 MiB overflowed at
/// about 1,900 nested folders. Called first thing by each app; later calls do nothing.
pub fn deep_stacks() {
    let _ = rayon::ThreadPoolBuilder::new().stack_size(64 << 20).build_global();
}

/// The size a listing and Properties show. Symlinks are counted, not followed; unreadable
/// parts, and other apps' data on a Mac below `path` (`crate::fs::protected`), are skipped. The
/// walk stays on the disk `path` is on: a folder below it on another disk (a USB disk under
/// `/media`, a NAS under `/mnt`, `/proc`) counts 0, and so does a cloud mount whose files the
/// settings do not read, as listing it is the network's work. A file with several names (hard
/// links) counts its bytes once.
pub(crate) fn walk(path: &Path, stop: &AtomicBool) -> Option<Size> {
    walk_as(path, stop, true)
}

/// Every byte below `path`, every name counted and every disk below it walked: what a copy or
/// an archive of it writes (`fs::dir_size`, for the room it needs).
pub(crate) fn walk_all(path: &Path, stop: &AtomicBool) -> Option<Size> {
    walk_as(path, stop, false)
}

fn walk_as(path: &Path, stop: &AtomicBool, one_disk: bool) -> Option<Size> {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return Some((0, 0));
    };
    if !meta.is_dir() {
        return Some((meta.len(), 1));
    }
    let w = Walk { stop, dev: dev_of(&meta).filter(|_| one_disk), seen: Seen::default(), one_disk };
    w.dir(path, 0)
}

/// Folders this deep and below are walked by one thread, in a loop: the parallel walk takes a
/// frame of its thread's stack per level, and thousands of nested folders would overflow it.
pub(crate) const DEEP: usize = 32;

/// One size walk: its stop, the disk it stays on and the files it has counted that have
/// several names.
struct Walk<'a> {
    stop: &'a AtomicBool,
    dev: Option<u64>,
    seen: Seen,
    /// On one disk, unread cloud mounts left out, hard links once (`walk`); else `walk_all`.
    one_disk: bool,
}

impl Walk<'_> {
    fn dir(&self, path: &Path, depth: usize) -> Option<Size> {
        if self.stop.load(Ordering::Relaxed) {
            return None;
        }
        if depth >= DEEP {
            return self.flat(path);
        }
        items(path)
            .par_iter()
            .map(|it| match self.folder(path, it) {
                Some(Some(p)) => self.dir(&p, depth + 1),
                Some(None) => Some((0, 0)),
                None => Some((self.bytes(it), 1)),
            })
            .try_reduce(|| (0, 0), |a, b| Some((a.0 + b.0, a.1 + b.1)))
    }

    /// `None` for what is no folder; a folder to walk into, or `Some(None)` for one that is
    /// skipped: on another disk, other apps' data on a Mac, a cloud mount not read.
    fn folder(&self, parent: &Path, it: &Item) -> Option<Option<PathBuf>> {
        if !it.dir {
            return None;
        }
        let p = parent.join(&it.name);
        let skipped = (it.known && self.dev.is_some_and(|d| it.dev != Some(d))) || crate::fs::protected(&p) || (self.one_disk && crate::cloud::unread_mount(&p));
        Some((!skipped).then_some(p))
    }

    fn bytes(&self, it: &Item) -> u64 {
        if self.one_disk { self.seen.bytes(it, it.len) } else { it.len }
    }

    /// The folder `path` and everything below it, with a list of folders still to read rather
    /// than a frame per level.
    fn flat(&self, path: &Path) -> Option<Size> {
        let (mut total, mut todo) = ((0, 0), vec![path.to_path_buf()]);
        while let Some(dir) = todo.pop() {
            if self.stop.load(Ordering::Relaxed) {
                return None;
            }
            #[cfg(test)]
            LISTED.set(LISTED.get() + 1);
            for it in items(&dir) {
                match self.folder(&dir, &it) {
                    Some(Some(p)) => todo.push(p),
                    Some(None) => {}
                    None => total = (total.0 + self.bytes(&it), total.1 + 1),
                }
            }
        }
        Some(total)
    }
}

/// The device a walk stays on; `None` where folders on other disks are never walked into
/// anyway (Windows: a drive mounted in a folder is a reparse point, not followed).
pub(crate) fn dev_of(meta: &fs::Metadata) -> Option<u64> {
    #[cfg(unix)]
    return Some(std::os::unix::fs::MetadataExt::dev(meta));
    #[cfg(not(unix))]
    {
        let _ = meta;
        None
    }
}

/// One entry of a folder, as the size walks and Space see it.
#[derive(Debug, Default)]
pub(crate) struct Item {
    pub name: std::ffi::OsString,
    /// A folder to walk into: never a link, junction or mount point.
    pub dir: bool,
    /// Its device, where devices are compared (`dev_of`).
    pub dev: Option<u64>,
    /// Its length in bytes; 0 when it could not be looked at.
    pub len: u64,
    /// The bytes the disk holds of it: less than its length for a sparse or compressed file.
    pub held: u64,
    /// Its disk and file number, when it may have more than one name (hard links).
    pub id: Option<(u64, u128)>,
    /// Only in the cloud, from what the listing says (Windows, macOS; Linux decides per mount).
    #[cfg_attr(target_os = "linux", allow(dead_code))]
    pub online: bool,
    /// It could be looked at.
    pub known: bool,
}

/// The bytes the disk holds of a file `len` long in `blocks` of 512 bytes: never more than its
/// length (a small file fills a whole block), and its length where the disk counts no blocks
/// for it: data kept in the file's own record (ext4, NTFS), or a disk that counts none at all
/// (some FUSE, 9p and virtiofs disks), which a file with nothing written cannot be told from.
pub(crate) fn held(len: u64, blocks: u64) -> u64 {
    match blocks.saturating_mul(512) {
        0 => len,
        b => len.min(b),
    }
}

#[cfg(test)]
thread_local! {
    /// The folders a one-thread walk (`Walk::flat`) listed on this thread.
    static LISTED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// What is in `dir`; nothing when it cannot be read.
#[cfg(unix)]
pub(crate) fn items(dir: &Path) -> Vec<Item> {
    use std::os::unix::fs::MetadataExt;
    let Ok(rd) = crate::fs::read_dir(dir) else { return vec![] };
    rd.flatten()
        .map(|de| match de.metadata() {
            Ok(m) => Item {
                dir: m.is_dir(),
                dev: Some(m.dev()),
                len: m.len(),
                held: held(m.len(), m.blocks()),
                id: (m.nlink() > 1 && !m.is_dir()).then(|| (m.dev(), u128::from(m.ino()))),
                online: cfg!(target_os = "macos") && !m.is_dir() && crate::cloud::online_meta(&m, &de.path()),
                known: true,
                name: de.file_name(),
            },
            Err(_) => Item { dir: de.file_type().is_ok_and(|t| t.is_dir()), name: de.file_name(), ..Item::default() },
        })
        .collect()
}

/// What is in `dir`; nothing when it cannot be read.
#[cfg(not(any(unix, windows)))]
pub(crate) fn items(dir: &Path) -> Vec<Item> {
    let Ok(rd) = crate::fs::read_dir(dir) else { return vec![] };
    rd.flatten()
        .map(|de| {
            let m = de.metadata().ok();
            let len = m.as_ref().map_or(0, fs::Metadata::len);
            Item { dir: de.file_type().is_ok_and(|t| t.is_dir()), len, held: len, known: m.is_some(), name: de.file_name(), ..Item::default() }
        })
        .collect()
}

/// What is in `dir`, from the folder's own listing with each file's number
/// (`FileIdBothDirectoryInfo`): nothing is opened but the folder, so a file only in the cloud is
/// never downloaded. Nothing when it cannot be read.
#[cfg(windows)]
pub(crate) fn items(dir: &Path) -> Vec<Item> {
    windows::items(dir).unwrap_or_default()
}

#[cfg(windows)]
mod windows {
    use super::Item;
    use std::os::windows::ffi::OsStringExt;
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;
    use std::path::Path;
    use windows_sys::Win32::Storage::FileSystem::{FILE_ID_BOTH_DIR_INFO, FileIdBothDirectoryInfo, FileIdBothDirectoryRestartInfo, GetFileInformationByHandleEx, GetVolumeInformationByHandleW};

    const LIST_DIRECTORY: u32 = 0x0001;
    const READ_ATTRIBUTES: u32 = 0x0080;
    const BACKUP_SEMANTICS: u32 = 0x0200_0000;
    const DIRECTORY: u32 = 0x10;
    const REPARSE_POINT: u32 = 0x400;
    const SUPPORTS_HARD_LINKS: u32 = 0x0040_0000;

    pub(super) fn items(dir: &Path) -> std::io::Result<Vec<Item>> {
        let f = std::fs::OpenOptions::new().access_mode(LIST_DIRECTORY | READ_ATTRIBUTES).share_mode(7).custom_flags(BACKUP_SEMANTICS).open(dir)?;
        let h = f.as_raw_handle() as _;
        // The volume's number, and whether its files can have several names: only there are
        // file numbers compared (FAT's are not file numbers).
        // NTFS only: its file numbers fit the listing's 64 bits; ReFS's are 128 bits wide, and
        // cut to 64 two files could share one.
        let (mut serial, mut flags, mut fs) = (0u32, 0u32, [0u16; 16]);
        // SAFETY: an open handle; the out values and the name buffer, of the length given,
        // outlive the call.
        let known = unsafe { GetVolumeInformationByHandleW(h, std::ptr::null_mut(), 0, &mut serial, std::ptr::null_mut(), &mut flags, fs.as_mut_ptr(), fs.len() as u32) } != 0;
        let ntfs = fs.iter().take_while(|&&c| c != 0).copied().eq("NTFS".encode_utf16());
        let links = known && ntfs && flags & SUPPORTS_HARD_LINKS != 0;
        let mut out = vec![];
        // 64 KiB, aligned for the records the call writes.
        let mut buf = vec![0u64; 8 * 1024];
        let mut class = FileIdBothDirectoryRestartInfo;
        loop {
            // SAFETY: an open folder, a buffer of the length given.
            if unsafe { GetFileInformationByHandleEx(h, class, buf.as_mut_ptr().cast(), (buf.len() * 8) as u32) } == 0 {
                let e = std::io::Error::last_os_error();
                // ERROR_NO_MORE_FILES: the end; anything else ends the listing where it is.
                if e.raw_os_error() == Some(18) {
                    break;
                }
                return if out.is_empty() { Err(e) } else { Ok(out) };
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
                let (next, len, attributes, size, allocated, tag, id) = unsafe {
                    (
                        std::ptr::addr_of!((*e).NextEntryOffset).read_unaligned(),
                        std::ptr::addr_of!((*e).FileNameLength).read_unaligned(),
                        std::ptr::addr_of!((*e).FileAttributes).read_unaligned(),
                        std::ptr::addr_of!((*e).EndOfFile).read_unaligned(),
                        std::ptr::addr_of!((*e).AllocationSize).read_unaligned(),
                        std::ptr::addr_of!((*e).EaSize).read_unaligned(),
                        std::ptr::addr_of!((*e).FileId).read_unaligned(),
                    )
                };
                let name_at = at + std::mem::offset_of!(FILE_ID_BOTH_DIR_INFO, FileName);
                if name_at + len as usize > buf.len() * 8 {
                    return Err(std::io::Error::from(std::io::ErrorKind::InvalidData));
                }
                // SAFETY: the name's bytes, inside the buffer (checked above), copied out.
                let name: Vec<u16> = unsafe { std::slice::from_raw_parts(base.add(name_at), len as usize) }.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
                if name != [b'.' as u16] && name != [b'.' as u16, b'.' as u16] {
                    // A link, junction or drive mounted here (a reparse point that stands for
                    // another name, its tag in EaSize) is not walked into, as std's file type says.
                    // One whose tag is not given (0, from some filter drivers) is taken for a link.
                    let surrogate = attributes & REPARSE_POINT != 0 && (tag & 0x2000_0000 != 0 || tag == 0);
                    let dir = attributes & DIRECTORY != 0 && !surrogate;
                    let len = size.max(0) as u64;
                    out.push(Item {
                        name: std::ffi::OsString::from_wide(&name),
                        dir,
                        dev: None,
                        len,
                        held: super::held(len, allocated.max(0) as u64 / 512),
                        id: (links && !dir && id != 0).then_some((u64::from(serial), id as u64 as u128)),
                        online: !dir && crate::cloud::online_attributes(attributes),
                        known: true,
                    });
                }
                if next == 0 {
                    break;
                }
                at += next as usize;
            }
        }
        Ok(out)
    }
}

/// The files with several names a walk has counted, by disk and file number: the next name of
/// one counts no bytes. Split in parts so the walk's threads seldom wait for each other (on
/// Windows every file is in it, as its listing does not say how many names a file has).
#[derive(Default)]
pub(crate) struct Seen([Mutex<std::collections::HashSet<(u64, u128)>>; 16]);

impl Seen {
    /// Whether `id` is counted here for the first time.
    pub(crate) fn first(&self, id: (u64, u128)) -> bool {
        let part = (id.1 as usize ^ id.0 as usize) % self.0.len();
        self.0[part].lock().unwrap_or_else(|e| e.into_inner()).insert(id)
    }

    /// `bytes` for `it`, or 0 when it is another name of a file counted already.
    pub(crate) fn bytes(&self, it: &Item, bytes: u64) -> u64 {
        if it.id.is_some_and(|id| !self.first(id)) { 0 } else { bytes }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_are_measured_remembered_forgotten_and_stopped() {
        let d = std::env::temp_dir().join(format!("coxswain-sizes-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(d.join("a/b")).unwrap();
        fs::write(d.join("a/one"), [0u8; 100]).unwrap();
        fs::write(d.join("a/b/two"), [0u8; 50]).unwrap();
        let (sizer, go, stop) = (
            Sizer::default(),
            AtomicBool::new(false),
            AtomicBool::new(true),
        );

        assert_eq!(
            sizer.measure(&d.join("a"), &stop),
            None,
            "stopped before it began"
        );
        assert_eq!(sizer.known(&d.join("a")), None);
        assert_eq!(sizer.measure(&d.join("a"), &go), Some((150, 2)));
        assert_eq!(
            crate::fs::dir_size(&d.join("a")),
            (150, 2),
            "the one-off measure"
        );

        fs::write(d.join("a/b/three"), [0u8; 7]).unwrap();
        assert_eq!(
            sizer.measure(&d.join("a"), &stop),
            Some((150, 2)),
            "remembered, even when stopped"
        );
        sizer.forget(&d.join("a/b/three"));
        assert_eq!(sizer.measure(&d.join("a"), &go), Some((157, 3)));

        assert_eq!(
            sizer
                .measure(Path::new("/proc"), &go)
                .filter(|_| cfg!(unix)),
            None
        );
        fs::remove_dir_all(d).unwrap();
    }

    /// A file with two names counts its bytes once, in the walk and in Space; a folder on
    /// another disk counts nothing and is not walked; a mount point is not measured.
    #[test]
    fn hard_links_count_once_and_other_disks_not_at_all() {
        let d = std::env::temp_dir().join(format!("coxswain-sizes-links-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(d.join("a/b")).unwrap();
        fs::write(d.join("a/one"), [0u8; 100]).unwrap();
        fs::hard_link(d.join("a/one"), d.join("a/b/again")).unwrap();
        fs::write(d.join("a/b/two"), [0u8; 50]).unwrap();
        let go = AtomicBool::new(false);
        assert_eq!(walk(&d.join("a"), &go), Some((150, 3)), "three names, 150 bytes");
        let tree = crate::space::Tree::scan(&d.join("a"), &crate::space::Progress::default()).unwrap();
        assert_eq!((tree.node(0).size, tree.node(0).files), (150, 3));

        // A walk that stays on another disk than this folder's: its folders are on another
        // one, so only the files at the top count.
        let other = || Walk { stop: &go, dev: Some(u64::MAX), seen: Seen::default(), one_disk: true };
        assert_eq!(other().dir(&d.join("a"), 0), Some((100, 1)), "b is not walked");
        LISTED.set(0);
        assert_eq!(other().flat(&d.join("a")), Some((100, 1)));
        assert_eq!(LISTED.get(), 1, "only a listed, b never entered");
        // What a copy writes: every name.
        assert_eq!(walk_all(&d.join("a"), &go), Some((250, 3)));

        assert!(!mount_point(&d.join("a")));
        #[cfg(target_os = "linux")]
        {
            assert!(mount_point(Path::new("/proc")) || !Path::new("/proc/self").exists());
            assert_eq!(Sizer::default().measure(Path::new("/proc"), &go), None);
        }
        fs::remove_dir_all(d).unwrap();
    }

    /// Space counts what the disk holds: a sparse file of 1 GiB with nothing written holds
    /// next to nothing. Folder sizes count lengths, as the listing's file sizes do.
    #[cfg(unix)]
    #[test]
    fn space_counts_a_sparse_file_by_what_the_disk_holds() {
        let d = std::env::temp_dir().join(format!("coxswain-sizes-sparse-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        // 1 GiB long, one byte written in its middle.
        let img = fs::File::create(d.join("disk.img")).unwrap();
        img.set_len(1 << 30).unwrap();
        std::os::unix::fs::FileExt::write_at(&img, &[1], 1 << 29).unwrap();
        img.sync_all().unwrap();
        fs::write(d.join("small"), [1u8; 10]).unwrap();
        let tree = crate::space::Tree::scan(&d, &crate::space::Progress::default()).unwrap();
        // A `/tmp` in memory counts the holes as held on illumos (and likely NetBSD): then so do we.
        let blocks = std::os::unix::fs::MetadataExt::blocks(&img.metadata().unwrap());
        let most = if (1..1 << 11).contains(&blocks) { 1 << 20 } else { (1 << 30) + 11 };
        assert!(tree.node(0).size < most, "{} with {blocks} blocks", tree.node(0).size);
        assert!(tree.node(0).size >= 10, "a small file counts its length, not a whole block");
        assert_eq!(walk(&d, &AtomicBool::new(false)), Some(((1 << 30) + 10, 2)));
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn held_is_never_more_than_the_length() {
        assert_eq!(held(10, 8), 10, "a small file in a 4 KiB block");
        assert_eq!(held(1 << 30, 8), 4096, "sparse");
        assert_eq!(held(300, 0), 300, "kept in the file's own record");
        assert_eq!(held(1 << 30, 0), 1 << 30, "a disk that counts no blocks");
    }

    /// Cheap or nothing: a size measured a short while ago, else `None`, never a walk. The
    /// store's answer is tested with a helper in `helper::tests`.
    #[test]
    fn known_only_never_walks() {
        let d = std::env::temp_dir().join(format!("coxswain-known-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(d.join("a")).unwrap();
        fs::write(d.join("a/one"), [0u8; 10]).unwrap();
        let sizer = Sizer::default();
        assert_eq!(sizer.known_only(&d.join("a")), None, "neither: not walked");
        assert_eq!(sizer.known(&d.join("a")), None, "and nothing remembered");
        sizer.measure(&d.join("a"), &AtomicBool::new(false));
        assert_eq!(sizer.known_only(&d.join("a")), Some((10, 1)), "remembered");
        sizer.forget(&d.join("a/one"));
        assert_eq!(
            sizer.known_only(&d.join("a")),
            None,
            "forgotten, not walked again"
        );
        fs::remove_dir_all(d).unwrap();
    }
}
