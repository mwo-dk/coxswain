//! Duplicate files and folders.
//!
//! Only files that can match are ever read:
//! 1. Walk the roots in parallel and group files by size; a unique size has no duplicate.
//! 2. Hash the first and last 16 KB of each remaining file with BLAKE3; most false candidates split
//!    here.
//! 3. Hash the rest of the survivors in full (BLAKE3 uses SIMD: AVX2/AVX-512 on x86, NEON on ARM).
//!
//! Hardlinks to one file are not duplicates (they share the space) and are counted once.
//! Full hashes are kept in the search store by path, size and modification time, so a second
//! scan of an old disk only reads what changed; the helper hashes the home folder's files ahead. Folders whose whole contents match (names and bytes) are
//! reported as one folder group instead of one group per file inside.
//!
//! The copies marked in the result go to the bin through `bin`, which trusts nothing of the
//! scan: each is read in full and compared with a copy that stays, right before it goes.

use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{self, Read, Seek};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use crate::pinned::{self, Kind, Said, Stat, Walk};
use crate::store::Store;
use crate::t;
use crate::undo::{self, Bytes, Op, Ran};

#[derive(Clone, Debug, Deserialize)]
#[serde(default)]
pub struct Options {
    pub roots: Vec<PathBuf>,
    /// Smaller files are ignored (empty files are never duplicates worth reporting).
    pub min_size: u64,
    pub hidden: bool,
    /// Also report whole folders with identical contents.
    pub folders: bool,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            roots: vec![],
            min_size: 1,
            hidden: false,
            folders: true,
        }
    }
}

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct DupFile {
    pub path: PathBuf,
    /// Seconds since the Unix epoch.
    pub modified: u64,
}

#[derive(Clone, Debug, Serialize)]
pub struct Group {
    /// BLAKE3 of the contents, hex.
    pub hash: String,
    pub size: u64,
    /// Bytes that deleting all but one copy would free.
    pub wasted: u64,
    pub files: Vec<DupFile>,
}

#[derive(Clone, Debug, Serialize)]
pub struct FolderGroup {
    pub size: u64,
    pub files: u64,
    pub wasted: u64,
    pub paths: Vec<PathBuf>,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct Report {
    pub groups: Vec<Group>,
    pub folders: Vec<FolderGroup>,
    pub scanned_files: u64,
    pub scanned_bytes: u64,
    pub hashed_bytes: u64,
    pub wasted: u64,
}

/// What the scan is doing, for a progress bar. Updated from worker threads.
#[derive(Default)]
pub struct Progress {
    /// 0 walking, 1 hashing the first and last 16 KB, 2 hashing in full, 3 done.
    pub phase: AtomicU64,
    pub files: AtomicU64,
    pub done: AtomicU64,
    pub total: AtomicU64,
    pub bytes: AtomicU64,
    pub cancel: AtomicBool,
}

const HEAD: usize = 16 * 1024;

struct Found {
    path: PathBuf,
    size: u64,
    modified: u64,
    /// (device, inode) on Unix; hardlinks share it.
    id: Option<(u64, u64)>,
}

#[cfg(unix)]
fn file_id(m: &fs::Metadata) -> Option<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    Some((m.dev(), m.ino()))
}

#[cfg(not(unix))]
fn file_id(_: &fs::Metadata) -> Option<(u64, u64)> {
    None
}

fn walk(dir: &Path, opts: &Options, p: &Progress, out: &mut Vec<Found>) {
    let Ok(rd) = crate::fs::read_dir(dir) else {
        return;
    };
    let mut subdirs = vec![];
    for de in rd.flatten() {
        if p.cancel.load(Ordering::Relaxed) {
            return;
        }
        let name = de.file_name();
        if !opts.hidden && name.to_string_lossy().starts_with('.') {
            continue;
        }
        let Ok(ft) = de.file_type() else { continue };
        if ft.is_symlink() {
            continue; // never follow links: they would count files twice
        }
        if ft.is_dir() {
            if !crate::fs::protected(&de.path()) {
                subdirs.push(de.path());
            }
        } else if ft.is_file() {
            let Ok(m) = de.metadata() else { continue };
            // Only in the cloud: hashing it would download it.
            if crate::cloud::keep_out_meta(&m, &de.path()) {
                continue;
            }
            p.files.fetch_add(1, Ordering::Relaxed);
            out.push(Found {
                size: m.len(),
                modified: crate::fs::secs(m.modified()).unwrap_or(0),
                id: file_id(&m),
                path: de.path(),
            });
        }
    }
    let nested: Vec<Vec<Found>> = subdirs
        .par_iter()
        .map(|d| {
            let mut v = vec![];
            walk(d, opts, p, &mut v);
            v
        })
        .collect();
    out.extend(nested.into_iter().flatten());
}

/// BLAKE3 of the file, or of its first `limit` bytes. `read` counts the bytes as they go. A file
/// only in the cloud is not read, unless the settings read those: it would be downloaded.
pub(crate) fn hash_file(
    path: &Path,
    limit: Option<usize>,
    cancel: &AtomicBool,
    read: Option<&AtomicU64>,
) -> io::Result<blake3::Hash> {
    if crate::cloud::keep_out(path) {
        return Err(crate::cloud::not_here(path));
    }
    crate::gentle::low_backlog(|| hash_open(fs::File::open(path)?, limit, cancel, read))
}

fn hash_open(mut f: fs::File, limit: Option<usize>, cancel: &AtomicBool, read: Option<&AtomicU64>) -> io::Result<blake3::Hash> {
    let mut h = blake3::Hasher::new();
    let mut buf = vec![0u8; 1 << 20];
    let mut left = limit.unwrap_or(usize::MAX);
    while left > 0 {
        crate::gentle::give_way(cancel);
        if cancel.load(Ordering::Relaxed) {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
        }
        let want = buf.len().min(left);
        let n = f.read(&mut buf[..want])?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
        if let Some(read) = read {
            read.fetch_add(n as u64, Ordering::Relaxed);
        }
        left -= n;
    }
    Ok(h.finalize())
}

/// BLAKE3 of the first and of the last `HEAD` bytes of a file of `size`, more than `HEAD`.
fn hash_ends(path: &Path, size: u64, cancel: &AtomicBool, read: &AtomicU64) -> io::Result<[blake3::Hash; 2]> {
    let head = hash_file(path, Some(HEAD), cancel, Some(read))?;
    let mut f = fs::File::open(path)?;
    f.seek(io::SeekFrom::Start(size - HEAD as u64))?;
    let mut tail = vec![];
    f.take(HEAD as u64).read_to_end(&mut tail)?;
    read.fetch_add(tail.len() as u64, Ordering::Relaxed);
    Ok([head, blake3::hash(&tail)])
}

/// Whether a hash read now may be kept for a file of this date (whole seconds). One written
/// again within the same second keeps that date: its hash is kept only once that second is
/// over, so a later change always shows in the date (two seconds, for disks that keep two).
pub(crate) fn settled(modified: u64) -> bool {
    modified.saturating_add(1) < crate::fs::now()
}

/// Split `groups` by `key`, keeping only subgroups with two or more files.
fn split<K: std::hash::Hash + Eq + Send>(
    groups: Vec<Vec<Found>>,
    key: impl Fn(&Found) -> Option<K> + Sync,
) -> Vec<Vec<Found>> {
    // Parallel inside a group too: split parts or camera files of one size are one group.
    groups
        .into_par_iter()
        .flat_map_iter(|g| {
            let keyed: Vec<(Option<K>, Found)> = g.into_par_iter().map(|f| (key(&f), f)).collect();
            let mut by: HashMap<K, Vec<Found>> = HashMap::new();
            for (k, f) in keyed {
                if let Some(k) = k {
                    by.entry(k).or_default().push(f);
                }
            }
            by.into_values().filter(|v| v.len() > 1)
        })
        .collect()
}

pub fn scan(opts: &Options, p: &Progress) -> Report {
    scan_with(Store::path().and_then(|path| Store::open(&path).ok()), opts, p)
}

fn scan_with(store: Option<Store>, opts: &Options, p: &Progress) -> Report {
    // A root inside another (or the same, by another path) is walked once: a file listed twice
    // would be its own duplicate, and deleting "the other copy" would delete the only one.
    // Compared as the system resolves them (links, case on Windows), kept as given.
    let real: Vec<PathBuf> = opts
        .roots
        .iter()
        .map(|r| fs::canonicalize(r).unwrap_or_else(|_| r.clone()))
        .collect();
    let roots = opts
        .roots
        .iter()
        .enumerate()
        .filter(|&(i, _)| {
            !real
                .iter()
                .enumerate()
                .any(|(j, q)| j != i && real[i].starts_with(q) && (real[i] != *q || j < i))
        })
        .map(|(_, r)| r.clone())
        .collect();
    let opts = &Options {
        roots,
        ..opts.clone()
    };
    let mut all = vec![];
    for root in &opts.roots {
        walk(root, opts, p, &mut all);
    }
    let scanned_files = all.len() as u64;
    let scanned_bytes = all.iter().map(|f| f.size).sum();

    // Hardlinks: keep one path per (device, inode).
    let mut seen = HashSet::new();
    all.retain(|f| f.id.is_none_or(|id| seen.insert(id)));

    let mut by_size: HashMap<u64, Vec<Found>> = HashMap::new();
    for f in all.into_iter().filter(|f| f.size >= opts.min_size.max(1)) {
        by_size.entry(f.size).or_default().push(f);
    }
    let candidates: Vec<Vec<Found>> = by_size.into_values().filter(|v| v.len() > 1).collect();

    // The store's key is path, size and date in whole seconds: a file rewritten at its size with
    // its date kept still matches. So a stored hash never stands alone: a file that fits in
    // `HEAD` is always read in full, a larger one has both its ends read and compared first.
    // A change in the middle only, size and date kept, is not seen here: `bin` reads both copies
    // in full before one goes.
    let stored = |f: &Found| {
        (f.size > HEAD as u64)
            .then(|| store.as_ref()?.hash(&f.path, f.size, f.modified))
            .flatten()
    };

    // Hashes of the ends (none for files that fit in the head: their full hash comes next).
    p.phase.store(1, Ordering::Relaxed);
    p.total.store(
        candidates.iter().map(|g| g.len() as u64).sum(),
        Ordering::Relaxed,
    );
    p.done.store(0, Ordering::Relaxed);
    let candidates = split(candidates, |f| {
        p.done.fetch_add(1, Ordering::Relaxed);
        if f.size <= HEAD as u64 {
            Some([blake3::hash(&[]); 2].map(|h| *h.as_bytes()))
        } else {
            hash_ends(&f.path, f.size, &p.cancel, &p.bytes)
                .ok()
                .map(|h| h.map(|h| *h.as_bytes()))
        }
    });

    // Full hashes, from the store where the file has not changed.
    p.phase.store(2, Ordering::Relaxed);
    p.total.store(
        candidates.iter().map(|g| g.len() as u64).sum(),
        Ordering::Relaxed,
    );
    p.done.store(0, Ordering::Relaxed);
    let (new, hashes) = (
        std::sync::Mutex::new(vec![]),
        std::sync::Mutex::new(HashMap::new()),
    );
    let full = split(candidates, |f| {
        p.done.fetch_add(1, Ordering::Relaxed);
        let h = match stored(f) {
            Some(h) => h,
            None => {
                let keep = settled(f.modified);
                let h = hash_file(&f.path, None, &p.cancel, Some(&p.bytes))
                    .ok()?
                    .to_hex()
                    .to_string();
                if keep {
                    new.lock()
                        .ok()?
                        .push((f.path.clone(), f.size, f.modified, h.clone()));
                }
                h
            }
        };
        hashes.lock().ok()?.insert(f.path.clone(), h.clone());
        Some(h)
    });
    // Whatever was hashed is kept, also when the scan was cancelled.
    if let Some(store) = &store {
        let _ = store.put_hashes(&new.into_inner().unwrap_or_default());
    }
    let hashes = hashes.into_inner().unwrap_or_default();

    // Each duplicate's hash and size, for the folders.
    let mut hash_of: HashMap<PathBuf, (String, u64)> = HashMap::new();
    let mut groups: Vec<Group> = full
        .into_iter()
        .map(|g| {
            let hash = hashes[&g[0].path].clone();
            for f in &g {
                hash_of.insert(f.path.clone(), (hash.clone(), f.size));
            }
            let size = g[0].size;
            let mut files: Vec<DupFile> = g
                .into_iter()
                .map(|f| DupFile {
                    path: f.path,
                    modified: f.modified,
                })
                .collect();
            files.sort_by(|a, b| a.path.cmp(&b.path));
            Group {
                wasted: size * (files.len() as u64 - 1),
                hash,
                size,
                files,
            }
        })
        .collect();

    let folders = if opts.folders {
        folder_groups(opts, &hash_of)
    } else {
        vec![]
    };
    // Files inside duplicate folders are already covered by the folder group.
    let covered: HashSet<&Path> = folders.iter().flat_map(|g| g.paths.iter().map(PathBuf::as_path)).collect();
    groups.retain(|g| !g.files.iter().all(|f| f.path.ancestors().any(|a| covered.contains(a))));
    groups.sort_by(|a, b| {
        b.wasted
            .cmp(&a.wasted)
            .then_with(|| a.files[0].path.cmp(&b.files[0].path))
    });

    p.phase.store(3, Ordering::Relaxed);
    let wasted = groups.iter().map(|g| g.wasted).sum::<u64>()
        + folders.iter().map(|g| g.wasted).sum::<u64>();
    Report {
        groups,
        folders,
        scanned_files,
        scanned_bytes,
        hashed_bytes: p.bytes.load(Ordering::Relaxed),
        wasted,
    }
}

/// Folders with identical contents: the same files by content, whatever the files and
/// subfolders are called and however they are arranged. A folder containing any file without a
/// duplicate (never hashed) has no twin, so only folders made entirely of duplicated files can
/// match. Only the topmost matching folders are reported.
fn folder_groups(opts: &Options, hash_of: &HashMap<PathBuf, (String, u64)>) -> Vec<FolderGroup> {
    // Every file's (hash, size) below `dir`, or None when one of them has no duplicate. The
    // sorted list is the folder's signature; `out` gets (signature, size, files) per folder.
    fn contents(
        dir: &Path,
        opts: &Options,
        hash_of: &HashMap<PathBuf, (String, u64)>,
        out: &mut HashMap<PathBuf, (blake3::Hash, u64, u64)>,
    ) -> Option<Vec<(String, u64)>> {
        let mut all = vec![];
        let mut complete = true;
        for de in fs::read_dir(dir).ok()?.flatten() {
            if !opts.hidden && de.file_name().to_string_lossy().starts_with('.') {
                // Not compared, so the folder is not known to be identical (a `.git` or `.env`).
                complete = false;
                continue;
            }
            let Ok(ft) = de.file_type() else { return None };
            if ft.is_symlink() {
                complete = false;
                continue;
            }
            let p = de.path();
            // Not walked for its files either (other apps' data on a Mac).
            if ft.is_dir() && crate::fs::protected(&p) {
                complete = false;
                continue;
            }
            if ft.is_dir() {
                // Keep descending even when this folder cannot match: a subfolder still might.
                match contents(&p, opts, hash_of, out) {
                    Some(v) => all.extend(v),
                    None => complete = false,
                }
            } else {
                match hash_of.get(&p) {
                    Some(hs) => all.push(hs.clone()),
                    None => complete = false,
                }
            }
        }
        if !complete || all.is_empty() {
            return None;
        }
        all.sort();
        let mut h = blake3::Hasher::new();
        for (hash, _) in &all {
            h.update(hash.as_bytes());
        }
        out.insert(
            dir.to_path_buf(),
            (
                h.finalize(),
                all.iter().map(|x| x.1).sum(),
                all.len() as u64,
            ),
        );
        Some(all)
    }
    let mut sigs = HashMap::new();
    for root in &opts.roots {
        contents(root, opts, hash_of, &mut sigs);
    }
    let mut by: HashMap<blake3::Hash, Vec<(PathBuf, u64, u64)>> = HashMap::new();
    for (dir, (h, size, files)) in sigs {
        by.entry(h).or_default().push((dir, size, files));
    }
    let mut groups: Vec<FolderGroup> = by
        .into_values()
        .map(|mut v| {
            // A folder holding nothing but one subfolder has that subfolder's contents: keep
            // the outer one.
            let all: HashSet<PathBuf> = v.iter().map(|x| x.0.clone()).collect();
            v.retain(|x| !x.0.ancestors().skip(1).any(|q| all.contains(q)));
            v
        })
        .filter(|v| v.len() > 1)
        .map(|mut v| {
            v.sort();
            let (size, files) = (v[0].1, v[0].2);
            FolderGroup {
                size,
                files,
                wasted: size * (v.len() as u64 - 1),
                paths: v.into_iter().map(|x| x.0).collect(),
            }
        })
        .collect();
    // Keep only the topmost: drop a group whose folders all sit inside another group's folders.
    let all_paths: HashSet<PathBuf> = groups.iter().flat_map(|g| g.paths.clone()).collect();
    groups.retain(|g| !g.paths.iter().all(|p| p.ancestors().skip(1).any(|q| all_paths.contains(q))));
    groups.sort_by_key(|g| std::cmp::Reverse(g.wasted));
    groups
}

// ------------------------------------------------------------ marked copies, to the bin

/// Move the `marked` copies of `groups` (each the paths of one group, folders or files) to the
/// bin, each only once its whole contents were read and match a copy of its group that stays:
/// one neither marked nor inside a marked folder. No stored hash counts. A folder is walked
/// again, and one with a file more, less or changed, a link, or anything that cannot be read is
/// no match. Item by item, and right before each move both copies are looked at once more. What
/// does not match is left alone and is in `Ran::failed` with why. Given group by group, a copy
/// that stays is read once for all of its group. Returns also what is gone from its place.
///
/// Each move is made only while another file or folder with the same contents is there, so
/// whatever the groups and marks say, one copy always stays.
pub fn bin(
    groups: &[Vec<PathBuf>],
    marked: &[PathBuf],
    stop: &Arc<AtomicBool>,
    bytes: &Arc<Bytes>,
    at: impl FnMut(usize),
) -> (Ran, Vec<PathBuf>) {
    let marks: HashSet<&Path> = marked.iter().map(PathBuf::as_path).collect();
    let group_of: HashMap<&Path, usize> = groups.iter().enumerate().flat_map(|(i, g)| g.iter().map(move |p| (p.as_path(), i))).collect();
    let mut gone: HashSet<PathBuf> = HashSet::new();
    // The copies that stay of the group at hand, read as they are needed.
    let mut stays: (Option<usize>, Vec<(&Path, Option<Contents>)>) = (None, vec![]);
    let ran = undo::run_each(Op::Trash, marked, stop, bytes, at, |rec, p| {
        // It went with its folder.
        if p.ancestors().skip(1).any(|a| gone.contains(a)) {
            return Ok(());
        }
        let g = group_of.get(p).copied();
        if g.is_none() || stays.0 != g {
            let left = g.map_or(&[][..], |g| &groups[g]).iter().filter(|c| !c.ancestors().any(|a| marks.contains(a)));
            stays = (g, left.map(|c| (c.as_path(), None)).collect());
        }
        let mut why = io::Error::other(t!("dupes.keep_one"));
        if stays.1.is_empty() {
            return Err(why);
        }
        let mut copy = Contents::of(p)?;
        for (kept, was) in &mut stays.1 {
            match matches(&mut copy, kept, was) {
                Ok(()) => {
                    let seen = was.as_ref().map_or(&[][..], |w| &w.seen);
                    let kept_same = || (look(kept)? == seen).then_some(()).ok_or_else(pinned::changed);
                    rec.trash(p, &|| {
                        #[cfg(test)]
                        pinned::meanwhile("ready");
                        kept_same().map_err(|e| not_sure(kept, e))?;
                        if look(p)? == copy.seen { Ok(()) } else { Err(pinned::changed()) }
                    })?;
                    #[cfg(test)]
                    pinned::meanwhile("moved");
                    gone.insert(p.to_path_buf());
                    // The same file by another path (two mounts of one disk) went along with it,
                    // whatever number it had there: back again. Not left half done for a Stop.
                    let Err(e) = crate::stop::during(&Arc::default(), kept_same) else { return Ok(()) };
                    let e = not_sure(kept, e);
                    if rec.take_back() {
                        gone.remove(p);
                        return Err(e);
                    }
                    return Err(io::Error::other(t!("dupes.in_bin", "why" => e)));
                }
                Err(e) if crate::stop::is(&e) => return Err(e),
                Err(e) => why = e,
            }
        }
        Err(why)
    });
    (ran, gone.into_iter().collect())
}

/// `e` met at `kept`, the copy that stays.
fn not_sure(kept: &Path, e: io::Error) -> io::Error {
    if crate::stop::is(&e) { e } else { io::Error::other(t!("dupes.kept_unsure", "path" => kept.display(), "why" => e)) }
}

/// Whether `copy` has the contents of `kept`, whose own are in `was` when they were read before.
fn matches(copy: &mut Contents, kept: &Path, was: &mut Option<Contents>) -> io::Result<()> {
    let unsure = |e| not_sure(kept, e);
    let now = look(kept).map_err(unsure)?;
    if was.as_ref().is_none_or(|w| w.seen != now) {
        *was = Some(Contents::new(now).map_err(unsure)?);
    }
    let kept = was.as_mut().expect("just set");
    let differs = || io::Error::other(t!("dupes.differs"));
    let shape = |c: &Contents| {
        let mut sizes: Vec<u64> = c.files().map(|(_, s)| s.size).collect();
        sizes.sort_unstable();
        (c.seen[0].1.kind == Kind::Dir, sizes)
    };
    let (a, b) = (shape(copy), shape(kept));
    if a.1.is_empty() || a != b {
        return Err(differs());
    }
    // Hard links, or one file reached by two paths, are one copy.
    let ids: HashSet<(u64, u128)> = kept.files().map(|(_, s)| (s.id.dev, s.id.ino)).collect();
    if copy.files().any(|(_, s)| ids.contains(&(s.id.dev, s.id.ino))) {
        return Err(io::Error::other(t!("dupes.same_file")));
    }
    crate::stop::expect([&*copy, &*kept].iter().filter(|c| c.sums.is_none()).flat_map(|c| c.files()).map(|(_, s)| s.size).sum());
    let same = kept.sums().map_err(unsure)? == copy.sums()?;
    crate::stop::expect(0);
    if same { Ok(()) } else { Err(differs()) }
}

// For tests: the bytes `sum` read.
#[cfg(test)]
thread_local! {
    static READ: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// An entry and what it was when looked at (when it was last read left out).
type Seen = (PathBuf, Stat);

/// A copy as it was looked at: the file itself, or the folder and all in it, and once read the
/// hashes of its files, sorted: names and places do not count, as in the scan.
struct Contents {
    seen: Vec<Seen>,
    sums: Option<Vec<[u8; 32]>>,
}

impl Contents {
    fn of(path: &Path) -> io::Result<Contents> {
        Contents::new(look(path)?)
    }

    fn new(seen: Vec<Seen>) -> io::Result<Contents> {
        let c = Contents { seen, sums: None };
        // Before a byte is read: reading it would download it.
        if let Some((p, _)) = c.files().find(|(p, _)| crate::cloud::keep_out(p)) {
            return Err(crate::cloud::not_here(p));
        }
        Ok(c)
    }

    fn files(&self) -> impl Iterator<Item = &Seen> {
        self.seen.iter().filter(|(_, s)| s.kind != Kind::Dir)
    }

    fn sums(&mut self) -> io::Result<&[[u8; 32]]> {
        if self.sums.is_none() {
            let root = &self.seen[0].0;
            let mut sums = self.files().map(|(p, s)| sum(p, s).map_err(|e| named(root, p, e))).collect::<io::Result<Vec<_>>>()?;
            sums.sort_unstable();
            self.sums = Some(sums);
        }
        Ok(self.sums.as_deref().unwrap_or_default())
    }
}

/// `e`, naming `p` when it is not the copy `root` itself.
fn named(root: &Path, p: &Path, e: io::Error) -> io::Error {
    if p == root || crate::stop::is(&e) { e } else { io::Error::other(format!("{}: {e}", p.display())) }
}

/// The file `path`, read whole through a handle checked to be the one `s` saw.
fn sum(path: &Path, s: &Stat) -> io::Result<[u8; 32]> {
    let f = if s.kind == Kind::File {
        pinned::place(path)?.open(s.id)?.0
    } else {
        // A cloud app's file that is on this disk (`look`).
        let f = fs::File::open(path)?;
        if pinned::stat_of(&f)?.id != s.id {
            return Err(pinned::changed());
        }
        f
    };
    let mut h = blake3::Hasher::new();
    h.update_reader(crate::stop::Reader(f))?;
    #[cfg(test)]
    READ.set(READ.get() + h.count());
    Ok(*h.finalize().as_bytes())
}

/// `path` and, for a folder, all in it, as it is now. An error when anything in it is not a plain
/// file or folder or cannot be looked at: it is not known what would go with it.
fn look(path: &Path) -> io::Result<Vec<Seen>> {
    let (mut seen, mut said, mut odd) = (vec![], Said::default(), None);
    pinned::walk(&[path.to_path_buf()], &Walk { recursive: true, ..Walk::default() }, &crate::stop::flag(), &mut said, |n| {
        let why = match n.stat.kind {
            // Other apps' data on a Mac, and `.zfs`: the scan does not go in either.
            Kind::Dir if crate::fs::protected(&n.path) => t!("pinned.no_open"),
            Kind::File | Kind::Dir => String::new(),
            // On Windows a cloud app's file is a reparse point too, though no link.
            Kind::Link if cfg!(windows) && fs::symlink_metadata(&n.path).is_ok_and(|m| m.is_file()) => String::new(),
            Kind::Link => t!("pinned.link"),
            Kind::Other => t!("pinned.special"),
        };
        if !why.is_empty() {
            odd = Some((n.path.clone(), why));
            return false;
        }
        seen.push((n.path.clone(), Stat { accessed: (0, 0), ..n.stat }));
        true
    });
    crate::stop::check()?;
    match odd.or_else(|| said.lines.into_iter().next()) {
        Some((p, why)) => Err(named(path, &p, io::Error::other(why))),
        None => Ok(seen),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dupes_files_folders_and_hardlinks() {
        let d = std::env::temp_dir().join(format!("coxswain-test-dupes-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        for sub in ["a/pics", "backup/pics", "other"] {
            fs::create_dir_all(d.join(sub)).unwrap();
        }
        let big: Vec<u8> = (0..100_000u32).map(|i| (i % 251) as u8).collect();
        let mut big2 = big.clone();
        *big2.last_mut().unwrap() ^= 1; // same size and head, different tail
        fs::write(d.join("a/pics/one.jpg"), &big).unwrap();
        fs::write(d.join("a/pics/two.jpg"), b"small but duplicated").unwrap();
        fs::write(d.join("backup/pics/renamed.jpg"), &big).unwrap(); // names do not matter
        fs::write(d.join("backup/pics/two.jpg"), b"small but duplicated").unwrap();
        fs::write(d.join("other/near.jpg"), &big2).unwrap();
        fs::write(d.join("other/copy.txt"), b"small but duplicated").unwrap();
        fs::write(d.join("other/unique.txt"), b"only me").unwrap();
        // Without this, `a` and `backup` would be identical folders themselves.
        fs::write(d.join("a/notes.txt"), b"a has more than pics").unwrap();
        #[cfg(unix)]
        fs::hard_link(d.join("other/unique.txt"), d.join("other/link.txt")).unwrap();

        let r = scan(
            &Options {
                roots: vec![d.clone()],
                ..Default::default()
            },
            &Progress::default(),
        );
        // a/pics and backup/pics are identical folders: one folder group.
        assert_eq!(r.folders.len(), 1);
        // `backup` holds only `pics`, so it is the copy reported (its contents are the same).
        assert_eq!(
            r.folders[0].paths,
            [d.join("a/pics"), d.join("backup")],
            "same contents, different names"
        );
        assert_eq!(r.folders[0].files, 2);
        // The small file also exists outside those folders, so its group stays; the 100 KB
        // file with a different last byte is not a duplicate; the hardlink is not either.
        assert_eq!(r.groups.len(), 1, "{:?}", r.groups);
        assert_eq!(r.groups[0].files.len(), 3);
        assert_eq!(r.groups[0].size, 20);
        assert_eq!(r.wasted, 2 * 20 + 100_020);

        // Without folder grouping every duplicated file shows as a file group.
        let r = scan(
            &Options {
                roots: vec![d.clone()],
                folders: false,
                ..Default::default()
            },
            &Progress::default(),
        );
        assert_eq!(r.groups.len(), 2);
        assert_eq!(r.groups[0].size, 100_000, "sorted by wasted space");

        // A copy only in the cloud is never read: not hashed, not a duplicate.
        crate::cloud::pretend(&d.join("other/copy.txt"), true);
        let r = scan(
            &Options {
                roots: vec![d.clone()],
                folders: false,
                ..Default::default()
            },
            &Progress::default(),
        );
        assert_eq!(
            r.groups
                .iter()
                .find(|g| g.size == 20)
                .map(|g| g.files.len()),
            Some(2)
        );
        assert!(
            hash_file(
                &d.join("other/copy.txt"),
                None,
                &AtomicBool::new(false),
                None
            )
            .is_err()
        );
        crate::cloud::pretend(&d.join("other/copy.txt"), false);
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn dupes_overlapping_roots_list_a_file_once() {
        let d = crate::fs::Scratch::named("dupes-overlap");
        fs::create_dir_all(d.join("a/b")).unwrap();
        fs::write(d.join("a/b/only.txt"), b"one file, given twice").unwrap();
        for roots in [
            vec![d.join("a"), d.join("a/b")],
            vec![d.join("a/b"), d.join("a")],
            vec![d.join("a"), d.join("a")],
            vec![d.join("a"), d.join("a/b/../b")],
        ] {
            let r = scan(
                &Options {
                    roots: roots.clone(),
                    ..Default::default()
                },
                &Progress::default(),
            );
            assert!(r.groups.is_empty() && r.folders.is_empty(), "{roots:?}: {r:?}");
        }
    }

    #[test]
    fn dupes_folders_differing_in_hidden_files_are_not_identical() {
        let d =
            std::env::temp_dir().join(format!("coxswain-test-dupes-hidden-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        for sub in ["x", "y/.git"] {
            fs::create_dir_all(d.join(sub)).unwrap();
        }
        fs::write(d.join("x/f.txt"), b"same").unwrap();
        fs::write(d.join("y/f.txt"), b"same").unwrap();
        fs::write(d.join("y/.git/HEAD"), b"ref: refs/heads/master").unwrap();
        let r = scan(
            &Options {
                roots: vec![d.clone()],
                ..Default::default()
            },
            &Progress::default(),
        );
        assert!(r.folders.is_empty(), "{:?}", r.folders);
        assert_eq!(r.groups.len(), 1, "the files are still duplicates");
        fs::remove_dir_all(d).unwrap();
    }

    /// A file rewritten at its size with its date kept still has its old hash in the store.
    #[test]
    fn a_stale_stored_hash_alone_makes_no_duplicate() {
        let d = crate::fs::Scratch::named("dupes-stale");
        let dir = d.join("files");
        fs::create_dir(&dir).unwrap();
        let mut big = vec![7u8; 3 * HEAD];
        let stale = blake3::hash(&big).to_hex().to_string();
        fs::write(dir.join("big-a"), &big).unwrap();
        // Changed at its very end only, as a tagger that keeps the date would.
        *big.last_mut().unwrap() = 8;
        fs::write(dir.join("big-b"), &big).unwrap();
        fs::write(dir.join("small-a"), "old!").unwrap();
        fs::write(dir.join("small-b"), "new!").unwrap();
        let store = Store::open(&d.join("search.db")).unwrap();
        let row = |name: &str, hash: &str| {
            let path = dir.join(name);
            let m = fs::metadata(&path).unwrap();
            (path, m.len(), crate::fs::secs(m.modified()).unwrap(), hash.to_string())
        };
        let new = blake3::hash(b"new!").to_hex().to_string();
        // Only one of the small pair is stored.
        store.put_hashes(&[row("big-a", &stale), row("big-b", &stale), row("small-a", &new)]).unwrap();
        let opts = Options { roots: vec![dir], ..Default::default() };
        let report = scan_with(Some(store), &opts, &Progress::default());
        assert!(report.groups.is_empty(), "{:?}", report.groups);
    }

    /// One big group is split by the key, each file's key made once.
    #[test]
    fn split_makes_each_key_once_inside_one_group() {
        let f = |n: u32| Found { path: PathBuf::from(format!("/x/{n}")), size: 1, modified: 0, id: None };
        let calls = std::sync::atomic::AtomicUsize::new(0);
        let out = split(vec![(0..100).map(f).collect()], |f| {
            calls.fetch_add(1, Ordering::Relaxed);
            let n: u32 = f.path.file_name().unwrap().to_str().unwrap().parse().unwrap();
            (n < 98).then_some(n % 2)
        });
        assert_eq!(calls.load(Ordering::Relaxed), 100);
        let mut sizes: Vec<usize> = out.iter().map(Vec::len).collect();
        sizes.sort();
        assert_eq!(sizes, [49, 49]);
    }

    #[test]
    fn dupes_hash_kept_only_once_its_second_is_over() {
        let now = crate::fs::now();
        assert!(!settled(now));
        assert!(!settled(now + 5), "a date in the future");
        assert!(settled(now - 2));
    }

    /// A run of `bin` on copies in a folder of its own.
    struct Run {
        d: crate::fs::Scratch,
        stop: Arc<AtomicBool>,
    }

    impl Run {
        fn new(name: &str) -> Run {
            Run { d: crate::fs::Scratch::named(name), stop: Arc::default() }
        }

        fn write(&self, rel: &str, bytes: &[u8]) -> PathBuf {
            let p = self.d.join(rel);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(&p, bytes).unwrap();
            p
        }

        fn bin(&self, groups: &[Vec<PathBuf>], marked: &[PathBuf], at: impl FnMut(usize)) -> (Ran, Vec<PathBuf>, u64) {
            READ.set(0);
            let (ran, mut gone) = bin(groups, marked, &self.stop, &Arc::default(), at);
            gone.sort();
            (ran, gone, READ.get())
        }
    }

    fn why(ran: &Ran) -> Vec<String> {
        ran.failed.iter().map(|(_, e)| e.to_string()).collect()
    }

    /// Whether this machine's bin may be used by a test: the test home's own on the
    /// freedesktop.org systems, the machine's Recycle Bin only in CI, Finder never.
    fn may_bin(p: &Path) -> bool {
        !cfg!(any(target_os = "macos", target_os = "ios"))
            && (!cfg!(windows) || std::env::var_os("CI").is_some())
            && crate::fs::trash_takes(&[p.to_path_buf()])
    }

    /// `bytes` with the one in its middle changed, size and date kept.
    fn change_middle(p: &Path) {
        let date = fs::metadata(p).unwrap().modified().unwrap();
        let mut b = fs::read(p).unwrap();
        let mid = b.len() / 2;
        b[mid] ^= 1;
        fs::write(p, b).unwrap();
        fs::File::options().write(true).open(p).unwrap().set_modified(date).unwrap();
    }

    #[test]
    fn bin_reads_the_kept_copy_once_and_undo_brings_all_back() {
        let r = Run::new("dupes-bin-once");
        let big = vec![7u8; 5 * HEAD];
        let g: Vec<PathBuf> = ["keep", "b", "c", "d"].iter().map(|n| r.write(n, &big)).collect();
        if !may_bin(&g[0]) {
            return;
        }
        let (ran, gone, read) = r.bin(&[g.clone()], &g[1..], |_| {});
        assert!(ran.failed.is_empty() && ran.stopped.is_none(), "{:?}", ran.failed);
        assert_eq!(gone, g[1..]);
        assert!(g[0].exists() && g[1..].iter().all(|p| !p.exists()));
        assert_eq!(read, 4 * big.len() as u64, "each copy read once");
        assert_eq!(ran.rec.undo(|_| {}).done, 3);
        assert!(g.iter().all(|p| fs::read(p).unwrap() == big));
    }

    #[test]
    fn bin_leaves_a_copy_changed_in_the_middle_with_size_and_date_kept() {
        let r = Run::new("dupes-bin-middle");
        let big = vec![7u8; 5 * HEAD];
        let g: Vec<PathBuf> = ["keep", "b"].iter().map(|n| r.write(n, &big)).collect();
        change_middle(&g[1]);
        let (ran, gone, _) = r.bin(&[g.clone()], &g[1..], |_| {});
        assert_eq!(why(&ran), [t!("dupes.differs")]);
        assert!(gone.is_empty() && g[1].exists() && ran.rec.is_empty());
        // The kept one changed instead: the same.
        fs::write(&g[1], &big).unwrap();
        change_middle(&g[0]);
        let (ran, gone, _) = r.bin(&[g.clone()], &g[1..], |_| {});
        assert_eq!(why(&ran), [t!("dupes.differs")]);
        assert!(gone.is_empty() && g[1].exists());
    }

    #[test]
    fn bin_needs_a_kept_copy_that_is_there_and_another_file() {
        let r = Run::new("dupes-bin-kept");
        let g: Vec<PathBuf> = ["keep", "b", "c"].iter().map(|n| r.write(n, b"the same")).collect();
        // Every copy marked, by itself or with its folder; a path of no group.
        let inside = vec![r.write("dir/x", b"the same"), g[1].clone()];
        for (groups, marked) in [
            (vec![g.clone()], g.clone()),
            (vec![inside.clone()], vec![r.d.join("dir"), inside[1].clone()]),
            (vec![], vec![g[0].clone()]),
        ] {
            let (ran, gone, _) = r.bin(&groups, &marked, |_| {});
            assert!(why(&ran).iter().all(|w| *w == t!("dupes.keep_one")), "{:?}", ran.failed);
            assert!(gone.is_empty() && marked.iter().all(|p| p.exists()) && ran.failed.len() == marked.len());
        }
        // Vanished.
        fs::remove_file(&g[0]).unwrap();
        let (ran, gone, _) = r.bin(&[g[..2].to_vec()], &g[1..2], |_| {});
        assert!(gone.is_empty() && g[1].exists() && why(&ran)[0].contains(&g[0].display().to_string()), "{:?}", ran.failed);
        // A hard link, and the same file through a link to its folder.
        #[cfg(unix)]
        {
            fs::hard_link(&g[1], &g[0]).unwrap();
            fs::create_dir(r.d.join("real")).unwrap();
            let one = r.write("real/one", b"the same");
            std::os::unix::fs::symlink(r.d.join("real"), r.d.join("alias")).unwrap();
            for pair in [vec![g[0].clone(), g[1].clone()], vec![r.d.join("alias/one"), one]] {
                let (ran, gone, _) = r.bin(&[pair.clone()], &pair[1..], |_| {});
                assert_eq!(why(&ran), [t!("dupes.same_file")]);
                assert!(gone.is_empty() && pair[1].exists());
            }
        }
    }

    /// The next kept copy is asked when the first does not match any more.
    #[test]
    fn bin_takes_another_kept_copy_when_the_first_changed() {
        let r = Run::new("dupes-bin-next");
        let g: Vec<PathBuf> = ["a", "b", "c"].iter().map(|n| r.write(n, b"the same")).collect();
        if !may_bin(&g[0]) {
            return;
        }
        fs::write(&g[0], b"another!").unwrap();
        let (ran, gone, _) = r.bin(&[g.clone()], &g[2..], |_| {});
        assert!(ran.failed.is_empty() && gone == g[2..], "{:?}", ran.failed);
    }

    /// What another program does after the comparison and before the move (`ready`), and between
    /// that last look and the end of the move (`moved`).
    #[test]
    fn bin_leaves_what_was_swapped_after_the_check() {
        let r = Run::new("dupes-bin-swap");
        let g: Vec<PathBuf> = ["keep", "b"].iter().map(|n| r.write(n, b"the same")).collect();
        if !may_bin(&g[0]) {
            return;
        }
        // Another file under the marked name.
        let (new, b) = (r.write("new", b"precious"), g[1].clone());
        pinned::MEANWHILE.set(Some(("ready", Box::new(move || fs::rename(&new, &b).unwrap()))));
        let (ran, gone, _) = r.bin(&[g.clone()], &g[1..], |_| {});
        assert_eq!(why(&ran), [pinned::changed().to_string()]);
        assert!(gone.is_empty());
        assert_eq!(fs::read(&g[1]).unwrap(), b"precious");
        // The kept one gone.
        for step in ["ready", "moved"] {
            r.write("keep", b"the same");
            r.write("b", b"the same");
            let keep = g[0].clone();
            pinned::MEANWHILE.set(Some((step, Box::new(move || fs::remove_file(&keep).unwrap()))));
            let (ran, gone, _) = r.bin(&[g.clone()], &g[1..], |_| {});
            assert!(ran.failed.len() == 1 && gone.is_empty() && ran.rec.is_empty(), "{step}: {:?}", ran.failed);
            assert_eq!(fs::read(&g[1]).unwrap(), b"the same", "{step}: there, or back");
        }
    }

    /// A home folder whose name is not UTF-8: a copy whose kept one vanished during the move is
    /// still found in the bin and comes back (#2026).
    #[cfg(all(unix, not(any(target_os = "macos", target_os = "ios", target_os = "android", target_os = "illumos", target_os = "solaris"))))]
    #[test]
    fn bin_takes_back_out_of_a_home_that_is_not_utf8() {
        use std::os::unix::ffi::OsStrExt;
        let r = Run::new("dupes-bin-latin1");
        let home = r.d.join(std::ffi::OsStr::from_bytes(b"h\xf8me"));
        let g: Vec<PathBuf> = ["keep", "b"].iter().map(|n| r.write(n, b"the same")).collect();
        crate::dirs::DATA.set(Some(home.clone()));
        let keep = g[0].clone();
        pinned::MEANWHILE.set(Some(("moved", Box::new(move || fs::remove_file(&keep).unwrap()))));
        let (ran, gone, _) = r.bin(&[g.clone()], &g[1..], |_| {});
        crate::dirs::DATA.set(None);
        assert!(ran.failed.len() == 1 && gone.is_empty() && ran.rec.is_empty(), "{:?}", ran.failed);
        assert_eq!(fs::read(&g[1]).unwrap(), b"the same", "back");
        for sub in ["files", "info"] {
            assert_eq!(fs::read_dir(home.join("Trash").join(sub)).unwrap().count(), 0, "{sub}");
        }
    }

    #[test]
    fn bin_walks_marked_and_kept_folders_again() {
        let r = Run::new("dupes-bin-folder");
        for d in ["keep", "copy"] {
            r.write(&format!("{d}/one"), &vec![1; 3 * HEAD]);
        }
        r.write("keep/sub/two", b"two");
        r.write("copy/renamed", b"two");
        let g = vec![r.d.join("keep"), r.d.join("copy")];
        let refused = |what: &str| {
            let (ran, gone, _) = r.bin(&[g.clone()], &g[1..], |_| {});
            assert!(ran.failed.len() == 1 && gone.is_empty() && g[1].join("one").exists(), "{what}: {:?}", ran.failed);
        };
        for (d, rel) in [("copy", "new"), ("copy", ".hidden"), ("copy", "sub/empty"), ("keep", "new")] {
            let p = r.write(&format!("{d}/{rel}"), if rel.contains("empty") { b"" } else { b"since the scan" });
            refused(rel);
            fs::remove_file(p).unwrap();
        }
        change_middle(&g[1].join("one"));
        refused("changed in the middle");
        change_middle(&g[1].join("one"));
        fs::rename(g[0].join("sub/two"), r.d.join("aside")).unwrap();
        refused("missing in the kept one");
        fs::rename(r.d.join("aside"), g[0].join("sub/two")).unwrap();
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("one", g[1].join("link")).unwrap();
            refused("a link");
            fs::remove_file(g[1].join("link")).unwrap();
            // SAFETY: getuid cannot fail. Root reads everything.
            if unsafe { libc::getuid() } != 0 {
                use std::os::unix::fs::PermissionsExt;
                let sub = g[1].join("closed");
                fs::create_dir(&sub).unwrap();
                fs::set_permissions(&sub, fs::Permissions::from_mode(0o0)).unwrap();
                refused("a folder that cannot be read");
                fs::set_permissions(&sub, fs::Permissions::from_mode(0o700)).unwrap();
            }
            // A file in both by a hard link is one copy.
            fs::remove_file(g[1].join("one")).unwrap();
            fs::hard_link(g[0].join("one"), g[1].join("one")).unwrap();
            refused("a hard link");
            fs::remove_file(g[1].join("one")).unwrap();
            fs::copy(g[0].join("one"), g[1].join("one")).unwrap();
        }
        if !may_bin(&g[0]) {
            return;
        }
        // As it was: it goes, and what is marked inside it with it.
        let marked = [g[1].clone(), g[1].join("one")];
        let files = vec![g[0].join("one"), g[1].join("one")];
        let (ran, gone, _) = r.bin(&[g.clone(), files], &marked, |_| {});
        assert!(ran.failed.is_empty() && gone == g[1..] && !g[1].exists(), "{:?}", ran.failed);
        assert_eq!(ran.rec.undo(|_| {}).done, 1);
        assert_eq!(fs::read(g[1].join("renamed")).unwrap(), b"two");
    }

    #[test]
    fn bin_stopped_half_way_keeps_the_rest() {
        let r = Run::new("dupes-bin-stop");
        let g: Vec<PathBuf> = ["keep", "b", "c", "d"].iter().map(|n| r.write(n, b"the same")).collect();
        if !may_bin(&g[0]) {
            return;
        }
        // Pressed as the second is taken up: it is not read, let alone moved.
        let stop = r.stop.clone();
        let (ran, gone, _) = r.bin(&[g.clone()], &g[1..], |i| {
            if i == 1 {
                stop.store(true, Ordering::Relaxed);
            }
        });
        assert_eq!(ran.stopped, Some(undo::stopped_line(Op::Trash, 1, 3)));
        assert!(ran.failed.is_empty() && gone == g[1..2] && g[2].exists() && g[3].exists(), "{:?}", ran.failed);
        assert_eq!(ran.rec.undo(|_| {}).done, 1);
    }

    /// A copy only in the cloud is never read to compare it.
    #[test]
    fn bin_leaves_a_copy_only_in_the_cloud() {
        let r = Run::new("dupes-bin-cloud");
        let g: Vec<PathBuf> = ["keep", "b"].iter().map(|n| r.write(n, b"the same")).collect();
        crate::cloud::pretend(&g[0], true);
        let (ran, gone, read) = r.bin(&[g.clone()], &g[1..], |_| {});
        crate::cloud::pretend(&g[0], false);
        assert!(ran.failed.len() == 1 && gone.is_empty() && read == 0, "{:?}", ran.failed);
    }
}
