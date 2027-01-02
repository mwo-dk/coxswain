//! Directory listing, sorting and file operations.

use serde::{Deserialize, Serialize};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use crate::pinned::dir::Dir;

#[derive(Clone, Debug, Default, Serialize)]
pub struct Entry {
    pub name: String,
    /// Left out when empty: the desktop app's listing sends a path only where the page cannot
    /// join it from the folder and the name.
    #[serde(skip_serializing_if = "crate::fs::no_path")]
    pub path: PathBuf,
    pub is_dir: bool,
    // Left out when false: most entries are none of these, and a big folder's JSON is smaller.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub is_symlink: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub is_exec: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub hidden: bool,
    pub size: u64,
    /// Seconds since the Unix epoch.
    pub modified: u64,
    /// Seconds since the Unix epoch; 0 where the file system does not record it.
    pub created: u64,
    /// Only in the cloud (OneDrive, Dropbox, iCloud …): reading it would download it.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub online: bool,
    /// A ZFS snapshot in a list of snapshots: the data it refers to (its size is its own space).
    #[serde(skip_serializing_if = "is_zero")]
    pub referenced: u64,
    /// In the bin: the folder it was deleted from (`bin`).
    #[serde(skip_serializing_if = "crate::fs::no_path")]
    pub origin: PathBuf,
}

/// The file name `n` as text that is never another file's name: one that is no text (`a\xffb`)
/// reads as `a\u{FFFD}b`, which another file may have, so it gets a NUL at its end, as no file has.
pub fn marked_name(n: &std::ffi::OsStr) -> String {
    n.to_str().map_or_else(|| format!("{}\0", n.to_string_lossy()), str::to_string)
}

/// `path` opened for reading only when it is a regular file: a FIFO or a device would block
/// a sniff of its first bytes (opened without waiting, then checked on the open file, so it
/// cannot be swapped for one in between).
pub fn open_regular(path: &Path) -> io::Result<fs::File> {
    let mut o = fs::OpenOptions::new();
    o.read(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::custom_flags(&mut o, libc::O_NONBLOCK);
    let f = o.open(path)?;
    if !f.metadata()?.is_file() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "not a regular file"));
    }
    Ok(f)
}

/// The text of the small file at `path` (a state file a repository or a working copy keeps),
/// read through `open_regular`: a FIFO or a device is an error at once, never a wait, and a
/// file longer than `cap` bytes is an error (`InvalidData`) after `cap` and one more are read,
/// never read to its end. Text that is not UTF-8 is an error too, as with `read_to_string`.
pub(crate) fn read_small(path: &Path, cap: u64) -> io::Result<String> {
    String::from_utf8(read_small_bytes(path, cap)?).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

/// `read_small`'s bytes, whatever their encoding.
pub(crate) fn read_small_bytes(path: &Path, cap: u64) -> io::Result<Vec<u8>> {
    read_capped(open_regular(path)?, cap)
}

/// All of `from` when it holds at most `cap` bytes; else an error (`InvalidData`) after `cap`
/// and one more are read, never read to its end. Every capped read of a whole file goes
/// through here, opened as its caller needs (`read_small_bytes`: through `open_regular`).
pub(crate) fn read_capped(from: impl io::Read, cap: u64) -> io::Result<Vec<u8>> {
    let mut buf = Vec::new();
    io::Read::read_to_end(&mut io::Read::take(from, cap.saturating_add(1)), &mut buf)?;
    if buf.len() as u64 > cap {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "file too large"));
    }
    Ok(buf)
}

/// `read_small_bytes` as text, whatever its encoding: what is not UTF-8 shows as U+FFFD, and
/// the rest of the file stays. For names that are shown (a branch, an ignore pattern), never
/// for a path that is opened again (`os_of_bytes`).
pub(crate) fn read_small_lossy(path: &Path, cap: u64) -> io::Result<String> {
    Ok(String::from_utf8_lossy(&read_small_bytes(path, cap)?).into_owned())
}

/// A name or path read from a file, as a name for the disk: its bytes as they are on Unix,
/// where a name is any bytes; decoded elsewhere (U+FFFD for what is not UTF-8).
pub(crate) fn os_of_bytes(bytes: &[u8]) -> std::ffi::OsString {
    #[cfg(unix)]
    return <std::ffi::OsStr as std::os::unix::ffi::OsStrExt>::from_bytes(bytes).to_os_string();
    #[cfg(not(unix))]
    String::from_utf8_lossy(bytes).into_owned().into()
}

/// A test's FIFO at `p`: opened for reading, it waits for a writer for ever.
#[cfg(all(test, unix))]
pub(crate) fn fifo(p: &Path) {
    let c = std::ffi::CString::new(std::os::unix::ffi::OsStrExt::as_bytes(p.as_os_str())).unwrap();
    // SAFETY: a valid C string.
    assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0, "{}", p.display());
}

/// `f`'s result, run on a thread of its own: a test's proof that `f` returns, never waiting on
/// a FIFO. The limit only guards against the hang a failure would be.
#[cfg(all(test, unix))]
pub(crate) fn returns<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || tx.send(f()));
    rx.recv_timeout(crate::test_limit(std::time::Duration::from_secs(10))).expect("it waited on a FIFO")
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

fn no_path(p: &Path) -> bool {
    p.as_os_str().is_empty()
}

/// At every start: the cache folder (name index, search store, previews, archive copies) and
/// the state folder (notes, tags, favourites) made readable by the user alone, with what is in
/// them, so installs from before this keep nothing open to other users either.
pub fn lock_down() {
    let state = crate::state::AppState::path().and_then(|p| p.parent().map(Path::to_path_buf));
    for dir in [crate::helper::folder(), state].into_iter().flatten() {
        let _ = lock_down_in(&dir);
    }
}

/// `lock_down` for one folder: it and the folders in it 0700, the files in it 0600.
fn lock_down_in(dir: &Path) -> io::Result<()> {
    if !dir.is_dir() {
        return Ok(());
    }
    private(dir, None)?;
    for e in fs::read_dir(dir)?.flatten() {
        let Ok(t) = e.file_type() else { continue };
        if t.is_dir() {
            private(&e.path(), None)?;
        } else if t.is_file() {
            private(dir, Some(&e.path()))?;
        }
    }
    Ok(())
}

/// Make `dir` (created if missing) readable by the user alone, and `file` in it too: what
/// Coxswain keeps about your files (names, notes, tags, text) is yours.
pub fn private(dir: &Path, file: Option<&Path>) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
        if let Some(f) = file.filter(|f| f.exists()) {
            fs::set_permissions(f, fs::Permissions::from_mode(0o600))?;
        }
    }
    #[cfg(not(unix))]
    let _ = file;
    Ok(())
}

/// `t` in seconds since 1970; `None` before then, or when the system keeps no such time.
pub fn secs(t: io::Result<std::time::SystemTime>) -> Option<u64> {
    Some(t.ok()?.duration_since(UNIX_EPOCH).ok()?.as_secs())
}

/// The moment `secs` seconds after 1970, as far as the year 9999. An archive, an index or a
/// commit may say any number, and past that adding it to 1970 or showing it as a date panics.
pub fn epoch(secs: u64) -> std::time::SystemTime {
    std::time::UNIX_EPOCH + std::time::Duration::from_secs(secs.min(253_402_300_799))
}

/// Now, in seconds since 1970.
pub fn now() -> u64 {
    secs(Ok(std::time::SystemTime::now())).unwrap_or(0)
}

/// A name beside `path` to write its new content under before it takes `path`'s: this write's
/// own, so two programs saving at once (the terminal and the desktop app, an app and the
/// helper) never write into one file. Noted: a crash before the rename leaves it for the next
/// start to remove.
pub(crate) fn passing(path: &Path) -> PathBuf {
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    crate::spill::staging_in(path.parent().unwrap_or(Path::new(".")));
    path.with_file_name(format!(
        ".{}.coxswain-{}-{n}.tmp",
        path.file_name().unwrap_or_default().to_string_lossy(),
        crate::spill::run()
    ))
}

/// `bytes` as the new content of `path`, through a file beside it, so a failed write never
/// leaves a half-written `path` (and the file beside it is removed); with `own`, readable by the
/// user alone, as `private` makes it. Without, `path` keeps its permission bits, and a new one is
/// readable by the user alone too: the config may hold a mirror's login (#1814). On Windows a new
/// file has its folder's access list, which in the user's profile is theirs alone.
pub fn replace(path: &Path, bytes: &[u8], own: bool) -> io::Result<()> {
    let dir = path.parent().unwrap_or(Path::new("."));
    let tmp = passing(path);
    let old = fs::metadata(path).ok();
    let was = old.as_ref().map(look);
    let done = (|| {
        if own {
            private(dir, None)?;
        } else {
            fs::create_dir_all(dir)?;
        }
        // On the disk before it takes the name: a crash never leaves an empty file there. For
        // this user alone from the start, never readable by others for a moment.
        let mut new = fs::OpenOptions::new();
        new.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut new, 0o600);
        let mut f = new.open(&tmp)?;
        let kept = !own && old.is_some();
        if kept {
            #[cfg(unix)]
            without_inherited(&f);
            #[cfg(windows)]
            crate::pinned::close_for(path, &tmp);
        }
        io::Write::write_all(&mut f, bytes)?;
        f.sync_all()?;
        drop(f);
        if own {
            private(dir, Some(&tmp))?;
        }
        if kept { over_as_it_was(&tmp, path, || over(&tmp, path, was)) } else { over(&tmp, path, was) }
    })();
    if done.is_err() {
        remove_passing(&tmp);
    }
    done
}

impl Entry {
    pub fn is_parent(&self) -> bool {
        self.name == ".."
    }

    /// Its path in a listing of `dir`: a listing of millions (`list_lean`) keeps none where it
    /// is `dir` joined with the name.
    pub fn path_in(&self, dir: &Path) -> std::borrow::Cow<'_, Path> {
        if self.path.as_os_str().is_empty() {
            dir.join(&self.name).into()
        } else {
            self.path.as_path().into()
        }
    }

    pub fn ext(&self) -> &str {
        match self.name.rfind('.') {
            Some(i) if i > 0 && !self.is_dir => &self.name[i + 1..],
            _ => "",
        }
    }

    /// `lmeta`: the entry's own metadata, from the folder's listing (on Windows that opens
    /// nothing, so a file only in the cloud is not downloaded by looking at it).
    fn from_path(
        path: PathBuf,
        name: String,
        lmeta: io::Result<fs::Metadata>,
    ) -> io::Result<Entry> {
        let lmeta = lmeta?;
        let is_symlink = lmeta.file_type().is_symlink();
        // Follow links for type and size; a dangling link stays a plain entry, and never a
        // program: its own mode (0777) says nothing about what it would run.
        let (meta, dangling) = match is_symlink.then(|| fs::metadata(&path)) {
            Some(Ok(m)) => (m, false),
            Some(Err(_)) => (lmeta, true),
            None => (lmeta, false),
        };
        Ok(Entry {
            hidden: name.starts_with('.') || is_hidden_attr(&meta),
            is_exec: !dangling && !meta.is_dir() && is_exec(&meta, &name),
            is_dir: meta.is_dir(),
            is_symlink,
            size: if meta.is_dir() { 0 } else { meta.len() },
            modified: secs(meta.modified()).unwrap_or(0),
            created: secs(meta.created()).unwrap_or(0),
            online: !meta.is_dir() && crate::cloud::online_meta(&meta, &path),
            referenced: 0,
            origin: PathBuf::new(),
            name,
            path,
        })
    }
}

#[cfg(unix)]
fn is_exec(meta: &fs::Metadata, _name: &str) -> bool {
    use std::os::unix::fs::PermissionsExt;
    meta.permissions().mode() & 0o111 != 0
}

#[cfg(windows)]
fn is_exec(_meta: &fs::Metadata, name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    [".exe", ".bat", ".cmd", ".ps1", ".com"]
        .iter()
        .any(|e| n.ends_with(e))
}

#[cfg(windows)]
fn is_hidden_attr(meta: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    meta.file_attributes() & 0x2 != 0
}

#[cfg(not(windows))]
fn is_hidden_attr(_meta: &fs::Metadata) -> bool {
    false
}

/// List a directory, or a folder inside an archive (`…/tools.zip/bin`). The first entry is
/// `..` unless `dir` is a root.
pub fn list(dir: &Path, show_hidden: bool) -> io::Result<Vec<Entry>> {
    list_with_archive(dir, show_hidden).map(|(entries, _)| entries)
}

/// The archive a folder is inside, and whether anything in the folder is locked.
pub type InArchive = (PathBuf, bool);

/// `list`, and when `dir` is inside an archive, which and whether anything there is locked.
pub fn list_with_archive(
    dir: &Path,
    show_hidden: bool,
) -> io::Result<(Vec<Entry>, Option<InArchive>)> {
    list_inner(dir, show_hidden, false)
}

/// `list`, but an entry of a folder on disk that cannot be looked at (no search permission on
/// the folder, a disk that dropped out after its names were read) fails the whole listing
/// instead of being left out: for Compare folders, where a folder read in part is not the same.
pub fn list_strict(dir: &Path, show_hidden: bool) -> io::Result<Vec<Entry>> {
    list_full(dir, show_hidden, false, true).map(|(entries, _)| entries)
}

/// `list_with_archive` as a panel holds it: an entry's path is left out (empty) where it is
/// `dir` joined with its name, as it is for nearly all, so a folder of millions holds each name
/// once and not its whole path too. `Entry::path_in` gives it back.
pub fn list_lean(dir: &Path, show_hidden: bool) -> io::Result<(Vec<Entry>, Option<InArchive>)> {
    list_inner(dir, show_hidden, true)
}

/// The paths of `entries` (a listing of `dir`) that are `dir` joined with the name, left out.
fn lean(dir: &Path, entries: &mut [Entry]) {
    for e in entries {
        if !e.path.as_os_str().is_empty() && e.path.parent() == Some(dir) && e.path.file_name().is_some_and(|n| n == e.name.as_str()) {
            e.path = PathBuf::new();
        }
    }
}

fn list_inner(dir: &Path, show_hidden: bool, lean_paths: bool) -> io::Result<(Vec<Entry>, Option<InArchive>)> {
    let (mut all, inside) = list_full(dir, show_hidden, lean_paths, false)?;
    if lean_paths {
        lean(dir, &mut all);
    }
    Ok((all, inside))
}

/// `lean_paths`: the two that can be millions (a folder on disk, one in an archive) leave the
/// paths out as they are made, so they are never all held at once. `strict`: an entry that
/// cannot be looked at fails the listing rather than being skipped.
fn list_full(dir: &Path, show_hidden: bool, lean_paths: bool, strict: bool) -> io::Result<(Vec<Entry>, Option<InArchive>)> {
    if !dir.is_dir()
        && let Some(at) = crate::history::split(dir)
    {
        let mut all = crate::history::list(dir, &at)?;
        all.retain(|e| show_hidden || !e.hidden || e.is_parent());
        return Ok((all, None));
    }
    // A dataset's snapshots, and the files of a package: lists that lead to folders and files
    // on disk.
    if let Some(of) = crate::zfs::split(dir) {
        return Ok((crate::zfs::list(&of)?, None));
    }
    // Cloud object stores (`storage`): their buckets and objects, asked of the store.
    if crate::storage::inside(dir) {
        let mut all = crate::storage::list(dir)?;
        all.retain(|e| show_hidden || !e.hidden || e.is_parent());
        return Ok((all, None));
    }
    // The system's bin: its items where they are inside it.
    if crate::bin::is_bin(dir) {
        return Ok((crate::bin::entries(show_hidden)?, None));
    }
    if let Some(file) = crate::bsd::split(dir) {
        let mut all = crate::bsd::list(&file)?;
        all.retain(|e| show_hidden || !e.hidden || e.is_parent());
        return Ok((all, None));
    }
    if !dir.is_dir()
        && let Some((archive, inner)) = crate::archive::split(dir)
    {
        let (mut all, locked) = crate::archive::listing_at(&archive, &inner, lean_paths.then_some(dir))?;
        all.retain(|e| show_hidden || !e.hidden || e.is_parent());
        return Ok((all, Some((archive, locked))));
    }
    let mut out = Vec::new();
    // At the top of a snapshot, `..` leads back to the list of snapshots.
    let up = crate::zfs::in_snapshot(dir)
        .filter(|s| s.rel.as_os_str().is_empty())
        .map(|s| crate::zfs::path(&s.mountpoint));
    // In a folder that is in the bin, `..` leads back to the bin.
    let up = up.or_else(|| crate::bin::up_from(dir));
    if let Some(parent) = up.or_else(|| dir.parent().map(Path::to_path_buf)) {
        out.push(Entry {
            name: "..".into(),
            path: parent,
            is_dir: true,
            ..Entry::default()
        });
    }
    for de in fs::read_dir(dir)? {
        let de = de?;
        let name = de.file_name().to_string_lossy().into_owned();
        // Entries can vanish between readdir and stat; skip them.
        // A name that is not UTF-8 is shown changed: its own path is kept, joined it would be another.
        let lossless = lean_paths && de.file_name().to_str().is_some();
        let e = Entry::from_path(de.path(), name, de.metadata());
        if strict && let Err(err) = e {
            return Err(err);
        }
        if let Ok(mut e) = e
            && (show_hidden || !e.hidden)
        {
            if lossless {
                e.path = PathBuf::new();
            }
            out.push(e);
        }
    }
    Ok((out, None))
}

/// What a folder holds, for the preview of a folder: its folders, its files, their bytes and
/// the newest date (seconds since the Unix epoch), without `..`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct Summary {
    pub folders: usize,
    pub files: usize,
    pub bytes: u64,
    pub newest: u64,
}

/// `dir`'s `Summary`, from the same listing the panel has (an archive's, a history's too).
pub fn summary(dir: &Path, show_hidden: bool) -> io::Result<Summary> {
    // A folder in a cloud store is not listed for its preview: each would be a request.
    if crate::storage::inside(dir) {
        return Err(io::Error::new(io::ErrorKind::Unsupported, crate::t!("storage.no_summary")));
    }
    let mut s = Summary::default();
    for e in list_with_archive(dir, show_hidden)?.0 {
        if e.is_parent() {
            continue;
        }
        if e.is_dir {
            s.folders += 1;
        } else {
            s.files += 1;
            s.bytes += e.size;
        }
        s.newest = s.newest.max(e.modified);
    }
    Ok(s)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SortKey {
    #[default]
    Name,
    Ext,
    Time,
    Size,
    /// By the last commit (`history::sort_by_last`); by name until git has said.
    Commit,
}

/// Quick search: the first entry whose name starts with `query`, in any case. NFC on both
/// sides: macOS keeps names decomposed (Hangul syllables, が as か + ゙), typing composes.
/// An ASCII name is compared byte by byte; only the others are normalised, so a typo in a folder
/// of millions makes no string a name.
pub fn quick_match(entries: &[Entry], query: &str) -> Option<usize> {
    use unicode_normalization::UnicodeNormalization;
    let nfc = |s: &str| {
        #[cfg(test)]
        NORMALISED.with(|n| n.set(n.get() + 1));
        s.nfc().collect::<String>().to_lowercase()
    };
    let q = nfc(query);
    entries.iter().position(|e| {
        if e.name.is_ascii() {
            // NFC and lower case keep an ASCII name ASCII, so a query that is not cannot match.
            q.is_ascii() && e.name.len() >= q.len() && e.name.as_bytes()[..q.len()].eq_ignore_ascii_case(q.as_bytes())
        } else {
            nfc(&e.name).starts_with(&q)
        }
    })
}

#[cfg(test)]
thread_local! {
    /// Names normalised by `quick_match` on this thread, for the tests.
    static NORMALISED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// `..` first, then directories, then files; each group ordered by `key`.
/// `sort` for the listing of `dir`. A history's list of commits keeps git's order, newest first
/// with every commit below those made on top of it, as its graph is drawn: its names start with
/// commit ids, which would put it in a random order. The branches and the worktrees keep git's
/// order too: local branches before remote ones. A dataset's snapshots go by date, newest first.
/// By size a folder goes by its measured size (`measured`; inside an archive its listed one), and comes after the others, by name, while that is not known.
pub fn sort_in(
    dir: &Path,
    entries: &mut [Entry],
    key: SortKey,
    reverse: bool,
    measured: &std::collections::HashMap<PathBuf, u64>,
) {
    let name = |p: &Path| p.file_name().and_then(|n| n.to_str()).unwrap_or_default().to_owned();
    let commits = name(dir) == crate::history::MARKER
        || [crate::history::ALL, crate::history::UPSTREAM].contains(&name(dir).as_str()) && dir.parent().is_some_and(|p| name(p) == crate::history::MARKER);
    if commits
        || crate::history::split(dir)
            .is_some_and(|at| at.commit.is_none() && at.view != crate::history::View::History)
    {
        entries.sort_by_key(|e| !e.is_parent());
    } else if dir.file_name().is_some_and(|n| n == crate::zfs::MARKER) {
        entries.sort_by(|a, b| {
            let ord = b.modified.cmp(&a.modified);
            (!a.is_parent())
                .cmp(&!b.is_parent())
                .then(if reverse { ord.reverse() } else { ord })
        });
    } else {
        let listed = crate::archive::split(dir).is_some();
        sort_sized(entries, key, reverse, |e| {
            if !e.is_dir || listed {
                Some(e.size)
            } else {
                measured.get(&*e.path_in(dir)).copied()
            }
        });
    }
}

/// `sort` with no folder measured: by size, folders in name order. Names in the language's
/// alphabet (`collate`), numbers by their value: "file2" < "file10".
pub fn sort(entries: &mut [Entry], key: SortKey, reverse: bool) {
    sort_sized(entries, key, reverse, |e| (!e.is_dir).then_some(e.size));
}

/// `size` is what a sort by size goes by; `None` (a folder not measured) after the rest.
fn sort_sized(
    entries: &mut [Entry],
    key: SortKey,
    reverse: bool,
    size: impl Fn(&Entry) -> Option<u64>,
) {
    // Each entry's size found once, not twice a comparison (a folder's is a path and a lookup).
    let sizes: Vec<Option<u64>> = if key == SortKey::Size { entries.iter().map(size).collect() } else { vec![] };
    sort_keyed(entries, key == SortKey::Ext, &sizes, |a, ka, b, kb| {
        let group = |e: &Entry| (!e.is_parent(), !e.is_dir);
        group(a).cmp(&group(b)).then_with(|| {
            let name = || ka.name.cmp(kb.name).then_with(|| a.name.cmp(&b.name));
            let sizes = (key == SortKey::Size).then_some((ka.size, kb.size));
            if let Some((x, y)) = sizes
                && (x.is_none() || y.is_none())
            {
                // Not measured yet, or folder sizes off: last, by name, whichever way round.
                return x.is_none().cmp(&y.is_none()).then_with(name);
            }
            let ord = match key {
                SortKey::Name | SortKey::Commit => name(),
                SortKey::Ext => ka.ext.cmp(kb.ext).then_with(|| a.ext().cmp(b.ext())).then_with(name),
                SortKey::Time => b.modified.cmp(&a.modified).then_with(name),
                SortKey::Size => {
                    let (x, y) = sizes.unwrap_or_default();
                    y.cmp(&x).then_with(name)
                }
            };
            if reverse { ord.reverse() } else { ord }
        })
    });
}

/// A listing's collation keys (`collate::sort_key_into`), one after another in blocks of
/// `KEY_BLOCK` entries: a folder of millions takes the keys' own bytes and 4 an entry while it
/// is sorted, not two allocations of an entry's (with its name again) as each key on its own did.
pub(crate) struct Keys {
    blocks: Vec<(Vec<u8>, Vec<u32>)>,
}

const KEY_BLOCK: usize = 4096;

impl Keys {
    /// The keys of `of(e)` for each of `entries`, on every core.
    fn of<'a>(entries: &'a [Entry], of: impl Fn(&'a Entry) -> &'a str + Sync) -> Keys {
        use rayon::prelude::*;
        let blocks = entries
            .par_chunks(KEY_BLOCK)
            .map(|block| {
                let (mut bytes, mut ends) = (Vec::new(), Vec::with_capacity(block.len()));
                for e in block {
                    crate::collate::sort_key_into(of(e), &mut bytes);
                    // A block of 4096 names of at most a few KB of key each: far below 4 GB.
                    ends.push(bytes.len() as u32);
                }
                bytes.shrink_to_fit();
                (bytes, ends)
            })
            .collect();
        Keys { blocks }
    }

    fn get(&self, i: usize) -> &[u8] {
        let (bytes, ends) = &self.blocks[i / KEY_BLOCK];
        let j = i % KEY_BLOCK;
        let start = if j == 0 { 0 } else { ends[j - 1] as usize };
        &bytes[start..ends[j] as usize]
    }

    /// The memory they take.
    #[cfg(test)]
    fn bytes(&self) -> usize {
        self.blocks.capacity() * std::mem::size_of::<(Vec<u8>, Vec<u32>)>()
            + self.blocks.iter().map(|(b, e)| b.capacity() + e.capacity() * 4).sum::<usize>()
    }
}

/// An entry's collation keys while it is sorted: its name's, and its extension's when asked
/// (empty when not). Alike keys are told apart by the names themselves. `size`: what a sort by
/// size goes by, when sizes were given.
pub(crate) struct Key<'a> {
    pub name: &'a [u8],
    pub ext: &'a [u8],
    pub size: Option<u64>,
}

/// `entries` sorted by `cmp`, which gets each entry with its `Key`, made once per entry (on
/// every core): a sort of 200,000 names compares them some four million times. `sizes`, one
/// an entry or none, go into the keys.
pub(crate) fn sort_keyed(
    entries: &mut [Entry],
    ext: bool,
    sizes: &[Option<u64>],
    cmp: impl Fn(&Entry, Key, &Entry, Key) -> std::cmp::Ordering,
) {
    debug_assert!(sizes.is_empty() || sizes.len() == entries.len(), "a size an entry, or none");
    let names = Keys::of(entries, |e| e.name.as_str());
    let exts = Keys::of(if ext { entries } else { &[] }, Entry::ext);
    let key = |i: usize| Key { name: names.get(i), ext: if ext { exts.get(i) } else { &[] }, size: sizes.get(i).copied().flatten() };
    let mut order: Vec<usize> = (0..entries.len()).collect();
    order.sort_by(|&i, &j| cmp(&entries[i], key(i), &entries[j], key(j)));
    drop((names, exts));
    // Where each entry goes, then each swapped there in place: no second list of a folder of
    // millions.
    let mut to = vec![0; order.len()];
    for (slot, i) in order.into_iter().enumerate() {
        to[i] = slot;
    }
    for i in 0..entries.len() {
        while to[i] != i {
            let j = to[i];
            entries.swap(i, j);
            to.swap(i, j);
        }
    }
}

/// Where `src` lands when copied or moved to `dst`: inside it if `dst` is a directory (and not
/// `src` itself, spelt in another case).
pub fn target(src: &Path, dst: &Path) -> PathBuf {
    match (dst.is_dir() && !same_file(src, dst), src.file_name()) {
        (true, Some(name)) => dst.join(name),
        _ => dst.to_path_buf(),
    }
}

/// Whether `a` and `b` are one file: the same path in another case on a file system that
/// does not mind the case, say.
pub(crate) fn same_file(a: &Path, b: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        match (fs::symlink_metadata(a), fs::symlink_metadata(b)) {
            (Ok(x), Ok(y)) => x.dev() == y.dev() && x.ino() == y.ino(),
            _ => false,
        }
    }
    #[cfg(not(unix))]
    {
        // Canonical paths carry the case the disk has.
        matches!((fs::canonicalize(a), fs::canonicalize(b)), (Ok(x), Ok(y)) if x == y)
    }
}

/// Copy a file, symlink or directory tree. Returns the created path.
pub fn copy(src: &Path, dst: &Path) -> io::Result<PathBuf> {
    copy_locked(src, dst, None)
}

/// The archive and the folder inside it that `dst` names, when it is inside one.
pub(crate) fn into_archive(dst: &Path) -> Option<(PathBuf, String)> {
    if dst.is_dir() {
        None
    } else {
        crate::archive::split(dst)
    }
}

/// `src` inside an archive, when it is.
pub(crate) fn out_of_archive(src: &Path) -> Option<(PathBuf, String)> {
    if src.exists() {
        None
    } else {
        crate::archive::split(src)
    }
}

/// A folder of its own in the cache's `scratch/` (`<run>-<n>`), removed when dropped; what a
/// run that ended without dropping it left goes at the next start (`spill::sweep_ended`), and
/// Disk use shows it. On disk, not in a temp folder that may be memory.
pub(crate) struct Scratch(PathBuf);

impl Scratch {
    pub(crate) fn new() -> io::Result<Scratch> {
        static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let base = crate::helper::folder()
            .ok_or_else(|| io::Error::other(crate::t!("err.no_cache_folder")))?
            .join("scratch");
        private_dir(&base)?;
        let dir = base.join(format!(
            "{}-{}",
            crate::spill::run(),
            N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        // Made here, never one that is there.
        fs::create_dir(&dir)?;
        private_dir(&dir)?;
        Ok(Scratch(dir))
    }

    /// A test's folder, named after the test, removed with it.
    #[cfg(test)]
    pub(crate) fn named(name: &str) -> Scratch {
        let dir = std::env::temp_dir().join(format!("coxswain-test-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Scratch(dir)
    }
}

/// A test's folder `into`, and the one it is in, that hands down an entry against `nobody`'s reading
/// and one against deleting; `None` on a disk without NFSv4 ACLs. In the home folder: `/tmp` is in
/// memory on illumos, without ACLs.
#[cfg(all(test, any(target_os = "freebsd", target_os = "netbsd", target_os = "illumos", target_os = "solaris")))]
pub(crate) fn hands_down(name: &str) -> Option<(Scratch, PathBuf)> {
    let d = Scratch(std::env::home_dir()?.join(format!("coxswain-test-{name}-{}", std::process::id())));
    let into = d.join("into");
    fs::create_dir_all(&into).unwrap();
    for entry in ["user:nobody:read_data:fd:deny", "everyone@:delete:fd:deny"] {
        if !gives(&into, entry) {
            eprintln!("no NFSv4 ACLs here (the tool or the disk): skipped");
            return None;
        }
    }
    Some((d, into))
}

/// The NFSv4 ACL entry `entry` put first on the folder `dir`; false where it takes none.
#[cfg(all(test, any(target_os = "freebsd", target_os = "netbsd", target_os = "illumos", target_os = "solaris")))]
pub(crate) fn gives(dir: &Path, entry: &str) -> bool {
    let ran = |c: &mut std::process::Command| c.arg(dir).stderr(std::process::Stdio::null()).status().is_ok_and(|s| s.success());
    ran(std::process::Command::new("chmod").arg(format!("A+{entry}"))) || ran(std::process::Command::new("setfacl").args(["-a", "0", entry]))
}

/// Each file and folder in `dir`, by its path there, that has no entries from the folder above;
/// then all ACLs are taken off, so the test's folder can be removed.
#[cfg(all(test, any(target_os = "freebsd", target_os = "netbsd", target_os = "illumos", target_os = "solaris")))]
pub(crate) fn lost_entries(dir: &Path) -> (usize, Vec<String>) {
    fn walk(dir: &Path, top: &Path, all: &mut usize, lost: &mut Vec<String>) {
        let mut kids: Vec<_> = fs::read_dir(dir).unwrap().map(|e| e.unwrap().path()).collect();
        kids.sort();
        for p in kids {
            *all += 1;
            let f = fs::File::open(&p).unwrap();
            if !handed_down(&f) {
                lost.push(p.strip_prefix(top).unwrap().to_string_lossy().into_owned());
            }
            if p.is_dir() {
                walk(&p, top, all, lost);
            }
            HeldAcl::clear(&f).unwrap();
        }
    }
    let (mut all, mut lost) = (0, vec![]);
    walk(dir, dir, &mut all, &mut lost);
    HeldAcl::clear(&fs::File::open(dir).unwrap()).unwrap();
    (all, lost)
}

impl std::ops::Deref for Scratch {
    type Target = Path;
    fn deref(&self) -> &Path {
        &self.0
    }
}

/// A folder made for this user alone: the temp folder is everyone's.
pub(crate) fn private_dir(dir: &Path) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    #[cfg(unix)]
    fs::set_permissions(dir, std::os::unix::fs::PermissionsExt::from_mode(0o700))?;
    Ok(())
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// A file lock, let go by an unlock before its handle closes: a program another thread starts
/// meanwhile holds a copy of every handle until it runs (a fork, then exec), and the lock
/// belongs to all the copies, so closing ours alone left it locked until then: the bin busy
/// for the next restore (#797), a helper or a run seen alive that is not (#802).
#[derive(Debug)]
pub struct Held(pub(crate) fs::File);

impl Held {
    /// `f` locked, if no one else holds it.
    pub(crate) fn try_lock(f: fs::File) -> Result<Held, fs::TryLockError> {
        f.try_lock().map(|()| Held(f))
    }

    /// `f` locked shared, if no one holds it alone: probes of each other never clash.
    pub(crate) fn try_lock_shared(f: fs::File) -> Result<Held, fs::TryLockError> {
        f.try_lock_shared().map(|()| Held(f))
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

/// Runs `f` while another thread starts programs one after the other, each holding a copy of
/// every handle until it runs: what a lock let go meanwhile must not stay held by.
#[cfg(all(test, unix))]
pub(crate) fn while_programs_start<T>(f: impl FnOnce() -> T) -> T {
    use std::sync::atomic::{AtomicBool, Ordering};
    let stop = std::sync::Arc::new(AtomicBool::new(false));
    let s = stop.clone();
    let (started, first) = std::sync::mpsc::channel();
    let t = std::thread::spawn(move || {
        while !s.load(Ordering::Relaxed) {
            let _ = std::process::Command::new("true").status();
            let _ = started.send(());
        }
    });
    // Programs start already when `f` begins.
    let begun = first.recv_timeout(crate::test_limit(std::time::Duration::from_secs(10)));
    drop(first);
    if begun.is_err() {
        stop.store(true, Ordering::Relaxed);
        panic!("no program started");
    }
    let out = f();
    stop.store(true, Ordering::Relaxed);
    t.join().unwrap();
    out
}

/// A history is read-only: nothing goes into it, nothing is made or taken out there. So are a
/// ZFS snapshot, the lists of snapshots and of a package's files, and a disk image.
pub(crate) fn writable(path: &Path) -> io::Result<()> {
    let denied = |key: &str| {
        Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            crate::t!(key),
        ))
    };
    if crate::zfs::is_read_only(path) {
        return denied("zfs.read_only");
    }
    if crate::bin::inside(path) {
        return denied("bin.read_only");
    }
    if crate::storage::inside(path) {
        return denied("storage.read_only");
    }
    if path.ancestors().any(|a| crate::bsd::split(a).is_some()) {
        return denied("pkg.read_only");
    }
    // Not on the disk, as what is in an archive. A link is, and is not followed: it may lead to a
    // share that does not answer.
    let off_disk = fs::symlink_metadata(path).is_err();
    // Inside a disk image nothing is made, changed or taken out (the image itself is a file).
    if off_disk
        && crate::archive::split(path)
            .is_some_and(|(image, inner)| !inner.is_empty() && crate::archive::read_only(&image))
    {
        return denied("disk_image.read_only");
    }
    // Inside an archive inside an archive, which is looked into from a copy in the cache.
    if off_disk
        && crate::archive::split(path)
            .is_some_and(|(a, inner)| crate::archive::nested(&a, &inner, false))
    {
        return denied("archive.nested_read_only");
    }
    match crate::history::split(path) {
        Some(_) if off_disk => denied("history.read_only"),
        _ => Ok(()),
    }
}

/// `copy`, with the password of the archive `src` is inside, when it is locked. Into an
/// archive it is added; from one archive to another it goes through a folder of its own. Out
/// of a history it is the file or folder as it was at that commit.
pub fn copy_locked(src: &Path, dst: &Path, password: Option<&str>) -> io::Result<PathBuf> {
    copy_locked_noting(src, dst, password, &mut None)
}

/// `copy_locked`; `made`: what it made on the disk, also when it failed or was stopped, for
/// undo. Nothing for what went into an archive or was merged into a folder that was there.
pub(crate) fn copy_locked_noting(src: &Path, dst: &Path, password: Option<&str>, made: &mut Option<PathBuf>) -> io::Result<PathBuf> {
    copy_out_or_in(src, dst, password, false, made)
}

/// `copy_locked_noting`; `whole`: out of an archive everything comes, or nothing (for a move).
fn copy_out_or_in(
    src: &Path,
    dst: &Path,
    password: Option<&str>,
    whole: bool,
    made: &mut Option<PathBuf>,
) -> io::Result<PathBuf> {
    writable(dst)?;
    // Out of a cloud store: fetched, nothing there changes (a move is refused by `writable`).
    if crate::storage::inside(src) {
        return crate::storage::copy_out(src, dst).inspect(|to| *made = Some(to.clone()));
    }
    if !src.exists()
        && let Some(at) = crate::history::split(src)
    {
        return crate::history::copy_out(&at, dst).inspect(|to| *made = Some(to.clone()));
    }
    if let Some((archive, inner)) = into_archive(dst) {
        let (to, entry, _scratch) = into_archive_entry(src, dst, &archive, &inner, password, whole, None)?;
        crate::archive::add(&archive, &[entry], password)?;
        return Ok(to);
    }
    if let Some((archive, inner)) = out_of_archive(src) {
        return crate::archive::copy_out_noting(&archive, &inner, dst, password, whole, made);
    }
    let to = target(src, dst);
    if src.is_dir() && inside(&to, src) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            crate::t!("err.copy_into_itself"),
        ));
    }
    copy_tree(src, &to, made)?;
    Ok(to)
}

/// What `src` copied into `archive` (`dst`, at `inner` in it) becomes: where it shows, its name
/// in the archive and the file on the disk that goes in. One out of another archive is copied
/// out into a scratch folder first, there while the `Scratch` given back lives.
fn into_archive_entry(
    src: &Path,
    dst: &Path,
    archive: &Path,
    inner: &str,
    password: Option<&str>,
    whole: bool,
    ready: Option<PathBuf>,
) -> io::Result<(PathBuf, (String, PathBuf), Option<Scratch>)> {
    if crate::archive::read_only(archive) {
        return Err(crate::disk_image::read_only());
    }
    // The archive itself, or a folder that holds it: packed into itself, and a move would
    // then delete it with everything in it.
    let real = fs::canonicalize(archive).unwrap_or_else(|_| archive.to_path_buf());
    if real.ancestors().any(|a| same_file(a, src)) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            if whole { crate::t!("err.move_into_itself") } else { crate::t!("err.copy_into_itself") },
        ));
    }
    let name = src
        .file_name()
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                crate::t!("err.nothing_to_copy"),
            )
        })?
        .to_string_lossy();
    // Into a folder of the archive under its own name, or under the name `dst` gives.
    let (to, inner) = if crate::archive::is_folder(archive, inner)? {
        (
            dst.join(&*name),
            if inner.is_empty() {
                name.into_owned()
            } else {
                format!("{inner}/{name}")
            },
        )
    } else {
        (dst.to_path_buf(), inner.to_string())
    };
    if let Some(from) = ready {
        return Ok((to, (inner, from), None));
    }
    match out_of_archive(src) {
        Some((a, i)) => {
            let scratch = Scratch::new()?;
            let from = crate::archive::copy_out(&a, &i, &scratch.0, password, whole)?;
            Ok((to, (inner, from), Some(scratch)))
        }
        None => Ok((to, (inner, src.to_path_buf()), None)),
    }
}

/// Each of `srcs` copied into the archive `dst` is inside, all in one writing of it (#1821):
/// for each, where it shows, or why it alone was refused (a name the archive has, one in the
/// way of an earlier source's); `Err` when the archive as a whole could not be written, which
/// none went into.
pub(crate) fn copy_into_archive_each(
    srcs: &[PathBuf],
    dst: &Path,
    password: Option<&str>,
    whole: bool,
) -> io::Result<Vec<io::Result<PathBuf>>> {
    writable(dst)?;
    let (archive, inner) = into_archive(dst).ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "not inside an archive"))?;
    // Refused at once, before anything is copied out for it.
    if crate::archive::read_only(&archive) {
        return Err(crate::disk_image::read_only());
    }
    let (mut each, mut entries, mut _scratch) = (vec![], vec![], vec![]);
    // Files of one folder of another archive: out of it in one pass, not each from its start
    // (`archive::one_pass`); what that pass did not bring out comes out on its own below.
    let (mut ready, mut pass) = (std::collections::HashMap::new(), None);
    let mut failed_pass: Option<io::Error> = None;
    if srcs.len() > 1
        && srcs.iter().all(|s| out_of_archive(s).is_some())
        && let Ok(out) = Scratch::new()
        && let Some((a, names)) = crate::archive::one_pass(srcs, &out.0)
    {
        let (wrote, r) = crate::archive::copy_out_files(&a, &names, &out.0, password);
        match r {
            Err(e) if crate::stop::is(&e) => return Err(e),
            // A stream that broke (a solid 7z, a compressed tar) breaks again for each file
            // read from its start: what did not come out fails with it, said once each.
            Err(e) if !crate::archive::entries_apart(&a) => failed_pass = Some(e),
            _ => {}
        }
        ready.extend(wrote);
        pass = Some(out.0.clone());
        _scratch.push(out);
    }
    for src in srcs {
        crate::stop::check()?;
        let got = pass.as_ref().zip(src.file_name()).and_then(|(out, name): (&PathBuf, _)| ready.get(&out.join(name)).cloned());
        if let (None, Some(e)) = (&got, &failed_pass) {
            each.push(Err(io::Error::new(e.kind(), e.to_string())));
            continue;
        }
        match into_archive_entry(src, dst, &archive, &inner, password, whole, got) {
            Ok((to, entry, scratch)) => {
                each.push(Ok(to));
                entries.push(entry);
                _scratch.extend(scratch);
            }
            Err(e) if crate::stop::is(&e) => return Err(e),
            Err(e) => each.push(Err(e)),
        }
    }
    let mut refused = crate::archive::add_each(&archive, &entries, password)?.into_iter();
    for r in each.iter_mut().filter(|r| r.is_ok()) {
        if let Some(Err(e)) = refused.next() {
            *r = Err(e);
        }
    }
    Ok(each)
}

/// `src` copied out of the archive it is in, whole, for a move (`rename_locked`): what came
/// out, on the disk before the archive is written without it.
pub(crate) fn move_out_of_archive(src: &Path, dst: &Path, password: Option<&str>) -> io::Result<PathBuf> {
    writable(src)?;
    let to = copy_out_or_in(src, dst, password, true, &mut None)?;
    sync_tree(&to);
    Ok(to)
}

/// What `src` holds, to tell whether it changed: each path in it (itself too) with its size
/// and modified time, in order.
pub(crate) fn tree_stamp(src: &Path) -> Vec<(PathBuf, u64, Option<std::time::SystemTime>)> {
    fn walk(p: &Path, out: &mut Vec<(PathBuf, u64, Option<std::time::SystemTime>)>) {
        let Ok(m) = fs::symlink_metadata(p) else { return };
        out.push((p.to_path_buf(), m.len(), m.modified().ok()));
        if m.is_dir() {
            let mut kids: Vec<PathBuf> = fs::read_dir(p).into_iter().flatten().flatten().map(|e| e.path()).collect();
            kids.sort();
            kids.iter().for_each(|k| walk(k, out));
        }
    }
    let mut out = vec![];
    walk(src, &mut out);
    out
}

/// `src` deleted from the disk once it went into an archive, unless it changed since `before`
/// (`tree_stamp`, taken before it was packed): a file added to a folder meanwhile was never
/// packed, and would be lost.
pub(crate) fn delete_moved_in(src: &Path, before: &[(PathBuf, u64, Option<std::time::SystemTime>)]) -> io::Result<()> {
    // Waited for before the look, and then deleted in one try: what a program that works in the
    // folder writes there while it is waited for was never packed either.
    writable(src)?;
    #[cfg(windows)]
    crate::os_bin::wait_free(src);
    if tree_stamp(src) != before {
        return Err(io::Error::other(crate::t!("err.changed_while_moved", "path" => src.display())));
    }
    delete_once(src)
}

/// `src`, which is on the disk, refused for a move into an archive when anything in it cannot
/// go in (`packable`).
pub(crate) fn movable_into_archive(src: &Path) -> io::Result<()> {
    writable(src)?;
    packable(src)
}

/// Whether `to` lies in `dir`, also when one of them is reached through a link (`/home` is a
/// link to `/usr/home` on FreeBSD). The last parts are not followed: `to` need not exist yet.
fn inside(to: &Path, dir: &Path) -> bool {
    let real = |p: &Path| match (p.parent().map(fs::canonicalize), p.file_name()) {
        (Some(Ok(parent)), Some(name)) => parent.join(name),
        _ => p.to_path_buf(),
    };
    real(to).starts_with(real(dir))
}

/// `src` to `to`. A folder that is not there yet is made under a passing name beside it and
/// gets its name when complete, so a copy that fails half way leaves nothing and can be tried
/// again; one that is there is merged into, file by file. Stopped (`stop`), the folder gets its
/// name with what was copied so far: the file it was on is removed, the rest stays. `made`: `to`
/// when this made it, not merged into it. Each folder made is this user's alone until all is
/// in, then has its original's mode and date (`settle`, #1789).
fn copy_tree(src: &Path, to: &Path, made: &mut Option<PathBuf>) -> io::Result<()> {
    let meta = fs::symlink_metadata(src)?;
    let folder = meta.is_dir();
    let mut dirs = vec![];
    if !folder || fs::symlink_metadata(to).is_ok() {
        let r = copy_entry(src, to, &mut dirs);
        // Also when it failed half way: what was made stays, and keeps its own mode. These
        // folders are in a place others may write: each is set only through a handle that is
        // still the folder made (`settle`).
        settle(&dirs, true);
        r?;
        // A file or a link is only ever made new.
        *made = (!folder).then(|| to.to_path_buf());
        return Ok(());
    }
    let passing = passing_dir(to, false)?;
    let tmp = passing.path.clone();
    dirs.push(MadeDir::new(&tmp, meta));
    let filled = (|| {
        for de in fs::read_dir(src)? {
            let de = de?;
            copy_entry(&de.path(), &tmp.join(de.file_name()), &mut dirs)?;
        }
        Ok(())
    })();
    // What is in it is settled while still under the passing name, inside which no one else can
    // change anything; then it is named, and only then given its own mode and date, so a passing
    // folder is shut for as long as it has that name (`Passing::remove`). A crash between the two
    // leaves the finished copy its owner's alone, which needs no repair. Stopped, it is named with
    // what was copied so far.
    #[cfg(unix)]
    let handed = || passing.file().is_some_and(|f| f.is_ok_and(|f| handed_down(&f)));
    #[cfg(unix)]
    let had = handed();
    let named = (filled.is_ok() || crate::stop::asked()).then(|| {
        settle(&dirs[1..], true);
        put(&tmp, to)
    });
    if matches!(named, Some(Ok(()))) {
        passing.opened();
        // Through the handle held since it was made: FAT numbers it anew with its name. One that
        // did not get its ACL back (`put_within`) stays its owner's alone.
        #[cfg(unix)]
        if let Some(Ok(f)) = passing.file().filter(|_| !had || handed()) {
            let _ = f.metadata().and_then(|m| dirs[0].give(&f, &m, Some(COPIED), Cut::Nothing));
        }
        *made = Some(to.to_path_buf());
    } else {
        // This user's alone again, so all of it can go; not the passing folder itself, which still is,
        // and whose ACL says whether others were let in (ZFS drops it with a change of mode).
        settle(&dirs[1..], false);
        if let Err(left) = passing.remove() {
            return filled.and(named.unwrap_or(Ok(()))).map_err(|e| left_behind(e, &tmp, &left));
        }
    }
    filled.and(named.unwrap_or(Ok(())))
}

/// `e`, why a copy failed, and the unfinished copy `at` that could not be taken away, and why not.
pub(crate) fn left_behind(e: io::Error, at: &Path, why: &io::Error) -> io::Error {
    if fs::symlink_metadata(at).is_err() {
        return e;
    }
    io::Error::new(e.kind(), format!("{e}\n{}: {why}", at.display()))
}

/// A new, empty folder under a passing name beside `to`, for what is written before it gets its
/// name: made here, never one that is there (nor a link to one), since the destination may be
/// shared. On macOS it is shut to those the folder it is in lets in (`Passing::shut`), and what is
/// made in it gets the entries it would have got in the finished folder, or with `within`, for
/// what is taken out of it (`Passing::put_out`), those it would have got beside it.
pub(crate) fn passing_dir(to: &Path, within: bool) -> io::Result<Passing> {
    static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    // Noted first: a crash before the rename leaves it for the next start to remove.
    crate::spill::staging_in(to.parent().unwrap_or(Path::new(".")));
    #[cfg(unix)]
    let above = Above::of(to.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new(".")));
    let mut tries = 0;
    loop {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.subsec_nanos());
        let tmp = to.with_file_name(format!(
            ".{}.coxswain-tmp-{}-{}-{nanos:x}",
            short(to),
            crate::spill::run(),
            N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        #[cfg(test)]
        if let Some(plant) = PASSING.take() {
            plant(&tmp);
        }
        match own_dir().create(&tmp) {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists && tries < 8 => tries += 1,
            r => {
                r?;
                #[cfg(test)]
                if let Some(meanwhile) = PASSING_MADE.take() {
                    meanwhile(&tmp);
                }
                return Passing::shut(
                    tmp,
                    within,
                    #[cfg(unix)]
                    &above,
                );
            }
        }
    }
}

/// An error that names the folder in which what came out was kept (`Passing::keep`).
#[derive(Debug)]
struct Kept(String);

impl std::fmt::Display for Kept {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Kept {}

/// A folder under a passing name (`passing_dir`). What is in it is only ever taken away, by this
/// run or by the start after a crash, while no one else can have put anything there: it is the
/// folder made, still this user's alone (`only_mine`). Only on a disk that cannot tell whose a
/// folder is (`Made::Untold`) is it taken away by its name.
pub(crate) struct Passing {
    pub(crate) path: PathBuf,
    #[cfg(unix)]
    held: Made,
    /// Made as this user's alone. One that an ACL let others into never counts as that later, also
    /// when it lost the ACL since (a change of mode on ZFS, one that could not be given back).
    #[cfg(unix)]
    alone: bool,
    /// The entries it got from the folder it is in, set aside while it is filled.
    #[cfg(target_vendor = "apple")]
    acl: Option<MacAcl>,
}

/// The folder made, held open, by what its disk can tell; the folder it was made in says which,
/// asked before it was made (`Above`), so no other folder put at its name can.
#[cfg(unix)]
enum Made {
    /// The disk tells whose a folder is (`vouches`): found this user's, and empty.
    Told(Dir),
    /// It cannot tell (a share, FAT): the folder that was at the name, when it could be opened.
    Untold(Option<Dir>),
}

/// The folder a passing one is made in, as it was before.
#[cfg(unix)]
struct Above {
    dev: Option<u64>,
    /// Its disk tells whose a folder is, or it cannot be asked: not knowing is never taken for
    /// "cannot tell".
    tells: bool,
}

#[cfg(unix)]
impl Above {
    fn of(dir: &Path) -> Above {
        use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
        // One that may be written but not read can still be asked on Linux.
        #[cfg(any(target_os = "linux", target_os = "android"))]
        let flags = libc::O_DIRECTORY | libc::O_PATH;
        #[cfg(not(any(target_os = "linux", target_os = "android")))]
        let flags = libc::O_DIRECTORY;
        match fs::OpenOptions::new().read(true).custom_flags(flags).open(dir) {
            Ok(f) => Above { dev: f.metadata().ok().map(|m| m.dev()), tells: vouches(&f) },
            Err(_) => Above { dev: fs::metadata(dir).ok().map(|m| m.dev()), tells: true },
        }
    }
}

impl Passing {
    /// The folder just made at `path`, found again through a handle as this user's and empty, shut
    /// where it needs it, and noted for the start after a crash (`spill::made`) once it is this
    /// user's alone. Another folder there, or one with something in it, is an error, and left as it is.
    fn shut(path: PathBuf, within: bool, #[cfg(unix)] above: &Above) -> io::Result<Passing> {
        #[cfg(not(target_vendor = "apple"))]
        let _ = within;
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            let made = fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_DIRECTORY).open(&path);
            let found = match made {
                // A link, or no folder, put at the name: an error on any disk.
                Err(e) if !fs::symlink_metadata(&path).is_ok_and(|m| m.is_dir()) => Err(e),
                // A share may refuse to have it read.
                made if !above.tells => Ok(Passing {
                    path: path.clone(),
                    held: Made::Untold(made.ok().map(Dir::of)),
                    alone: false,
                    #[cfg(target_vendor = "apple")]
                    acl: None,
                }),
                made => made.map(Dir::of).and_then(|dir| {
                    let s = dir.stat()?;
                    let f = dir.file()?;
                    // A folder is made on the disk of the one it is in (a Btrfs subvolume or a ZFS
                    // dataset is one of its own, and the folder in it has its number).
                    // SAFETY: geteuid cannot fail.
                    let ours = Some(s.id.dev) == above.dev && s.uid == unsafe { libc::geteuid() } && vouches(&f);
                    if !ours || !dir.names()?.is_empty() {
                        return Err(crate::pinned::changed());
                    }
                    #[cfg(target_vendor = "apple")]
                    let acl = hand_down_only(&dir, &path, within)?;
                    #[cfg(target_vendor = "apple")]
                    let s = dir.stat()?;
                    let alone = lets_none_in(&s, &f);
                    if alone {
                        crate::spill::made(&path, &s.id);
                    }
                    Ok(Passing {
                        path: path.clone(),
                        held: Made::Told(dir),
                        alone,
                        #[cfg(target_vendor = "apple")]
                        acl,
                    })
                }),
            };
            found.map_err(|e| left_behind(e, &path, &crate::pinned::changed()))
        }
        // On Windows it is only noted, when it can be told to be this user's alone; else the start
        // after a crash leaves it and names it.
        #[cfg(windows)]
        {
            let id = Dir::own(&path).and_then(|d| Ok((d.names()?.is_empty() && d.only_mine()).then_some(d.stat()?.id)));
            if let Ok(Some(id)) = id {
                crate::spill::made(&path, &id);
            }
            Ok(Passing { path })
        }
    }

    /// The folder made, by the handle held on it.
    #[cfg(unix)]
    fn file(&self) -> Option<io::Result<fs::File>> {
        match &self.held {
            Made::Told(dir) => Some(dir.file()),
            Made::Untold(dir) => dir.as_ref().map(Dir::file),
        }
    }

    /// It has its own name now: on macOS it gets the entries it was made with.
    fn opened(&self) {
        #[cfg(target_vendor = "apple")]
        if let (Made::Told(dir), Some(acl)) = (&self.held, &self.acl) {
            // One the disk refuses leaves it without them, its mode alone.
            let _ = dir.file().and_then(|f| acl.give(&f));
        }
    }

    /// `tmp`, whole in this folder, under its name `to` (`put`). A folder keeps its date, which UFS
    /// changes with the folder it is in.
    pub(crate) fn put_out(&self, tries: u32, tmp: &Path, to: &Path) -> io::Result<()> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            let f = fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(tmp).ok();
            let dated = f.as_ref().and_then(|f| f.metadata().ok()).filter(fs::Metadata::is_dir).and_then(|m| m.modified().ok());
            put_within(tries, tmp, to)?;
            if let (Some(f), Some(when)) = (f, dated) {
                let _ = f.set_modified(when);
            }
            Ok(())
        }
        #[cfg(not(unix))]
        put_within(tries, tmp, to)
    }

    /// `put_out`; a folder that gets its name neither so (a program holds a file in it on Windows, a
    /// mount that renames no folders) is made there, and what is in it moved one by one. The start
    /// after a crash on the way leaves what is still here: it is noted as kept before the first
    /// move, and nothing is moved when that cannot be noted.
    pub(crate) fn name(&self, tries: u32, tmp: &Path, to: &Path) -> io::Result<()> {
        match self.put_out(tries, tmp, to) {
            Err(e) if e.kind() != io::ErrorKind::AlreadyExists && fs::symlink_metadata(tmp).is_ok_and(|m| m.is_dir()) => {
                crate::spill::keep(&self.path).map_err(|_| e)?;
                self.move_into(tmp, to, &std::cell::Cell::new(SHORT))
            }
            r => r,
        }
    }

    /// What is in the folder `from` into the new folder `to`, each renamed: it arrives or stays. All
    /// are tried, waited for (`tries`) until one fails; the first error. With its mode and date,
    /// and gone again when nothing arrived.
    fn move_into(&self, from: &Path, to: &Path, tries: &std::cell::Cell<u32>) -> io::Result<()> {
        let meta = fs::symlink_metadata(from)?;
        let inside = fs::read_dir(from)?.collect::<io::Result<Vec<_>>>()?;
        own_dir().create(to).map_err(|e| if e.kind() == io::ErrorKind::AlreadyExists { exists(to) } else { e })?;
        // A read-only one would keep them.
        #[cfg(unix)]
        let _ = set_mode_at(from, std::os::unix::fs::PermissionsExt::from_mode(0o700));
        let mut all = Ok(());
        for de in inside {
            let (at, onto) = (de.path(), to.join(de.file_name()));
            let r = if de.file_type().is_ok_and(|t| t.is_dir()) {
                self.put_out(0, &at, &onto).or_else(|_| self.move_into(&at, &onto, tries))
            } else {
                self.put_out(tries.get(), &at, &onto).inspect_err(|_| tries.set(0))
            };
            // Never taken for `to` itself being there.
            all = all.and(r.map_err(|e| io::Error::other(e.to_string())));
        }
        if all.is_ok() {
            let _ = fs::remove_dir(from);
        } else {
            #[cfg(unix)]
            let _ = set_mode_at(from, meta.permissions());
            if fs::remove_dir(to).is_ok() {
                return all;
            }
        }
        if let (Ok(f), Ok(when)) = (fs::File::open(to), meta.modified()) {
            let _ = f.set_modified(when);
        }
        #[cfg(unix)]
        let _ = set_mode_at(to, meta.permissions());
        all
    }

    /// `tmp` in this folder is done, with `r`: under its name `to`, and this one goes. Whole and not
    /// to be named, it is kept (`keep`); not when `to` was taken meanwhile: its source is still there.
    pub(crate) fn finish(self, tmp: &Path, to: &Path, r: io::Result<()>) -> io::Result<()> {
        match r.is_ok().then(|| self.name(SHORT, tmp, to)) {
            Some(Err(e)) if e.kind() == io::ErrorKind::AlreadyExists => self.end(Err(e)),
            Some(Err(e)) => Err(self.keep(e)),
            _ => self.end(r),
        }
    }

    /// What came out could not be given its name, as `e` says: it is never thrown away for that. It
    /// stays in this folder, which the next start leaves too, and the error and a notice say where.
    pub(crate) fn keep(self, e: io::Error) -> io::Error {
        let _ = crate::spill::keep(&self.path);
        crate::spill::whole_here(&self.path);
        io::Error::new(e.kind(), Kept(format!("{e}\n{}", crate::t!("err.kept_unnamed", "path" => self.path.display()))))
    }

    /// `e`, from what was made in this folder, with the path it would have had beside it.
    fn told(&self, e: io::Error) -> io::Error {
        let passing = format!("{}{}", self.path.file_name().unwrap_or_default().to_string_lossy(), std::path::MAIN_SEPARATOR);
        let said = e.to_string();
        if said.contains(&passing) { io::Error::new(e.kind(), said.replace(&passing, "")) } else { e }
    }

    /// What was made in it is through, with `r`: it goes. One that cannot is said with why `r`
    /// failed, or in a notice when it did not.
    pub(crate) fn end(self, r: io::Result<()>) -> io::Result<()> {
        // What came out is in a folder of its own in this one (a disk image's), which keeps both.
        if r.as_ref().is_err_and(|e| e.get_ref().is_some_and(|k| k.is::<Kept>())) {
            let _ = crate::spill::keep(&self.path);
            return r;
        }
        let r = r.map_err(|e| self.told(e));
        match (self.remove(), r) {
            (Err(left), Err(e)) => Err(left_behind(e, &self.path, &left)),
            (Err(_), Ok(())) => {
                crate::spill::left_here(&self.path);
                Ok(())
            }
            (Ok(()), r) => r,
        }
    }

    /// Taken away, with what is left in it. Another folder at its name, and one that others may
    /// have put something in, is left, which is an error. On a disk that cannot tell (`vouches`),
    /// and on Windows, it goes by its name.
    pub(crate) fn remove(&self) -> io::Result<()> {
        // Empty, as when what it held has its name: nothing to look at.
        if fs::remove_dir(&self.path).is_ok() {
            return Ok(());
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            // The very folder made is still at its name; a disk that numbers none (0) cannot say.
            let still = |dir: &Dir| {
                let (here, held) = (fs::symlink_metadata(&self.path)?, dir.stat()?.id);
                if held.ino == 0 || (here.dev(), u128::from(here.ino())) == (held.dev, held.ino) { Ok(held.dev) } else { Err(crate::pinned::changed()) }
            };
            match &self.held {
                Made::Told(dir) => {
                    let dev = still(dir)?;
                    if self.alone && only_mine(dir) {
                        take_out(dir, dev)?;
                    } else if !dir.names()?.is_empty() {
                        return Err(io::Error::other(crate::t!("err.not_only_ours")));
                    } else {
                        // An entry that denies deleting it goes.
                        #[cfg(any(target_os = "freebsd", target_os = "netbsd", target_os = "illumos", target_os = "solaris"))]
                        let _ = dir.file().and_then(|f| HeldAcl::clear(&f));
                    }
                    fs::remove_dir(&self.path)
                }
                Made::Untold(dir) => {
                    dir.as_ref().map(still).transpose()?;
                    fs::remove_dir_all(&self.path)
                }
            }
        }
        #[cfg(not(unix))]
        fs::remove_dir_all(&self.path)
    }
}

/// The folder `was`, noted at `path` by a run that ended (`spill::made`), taken away with what is
/// in it: only while it is that very folder and still this user's alone.
pub(crate) fn remove_noted(path: &Path, was: &crate::pinned::Id) -> io::Result<()> {
    #[cfg(unix)]
    let dir = Dir::of(std::os::unix::fs::OpenOptionsExt::custom_flags(fs::OpenOptions::new().read(true), libc::O_NOFOLLOW | libc::O_DIRECTORY).open(path)?);
    #[cfg(windows)]
    let (dir, only_mine) = (Dir::own(path)?, Dir::only_mine);
    let now = dir.stat()?.id;
    if !now.same_after_restart(was) || !only_mine(&dir) {
        return Err(crate::pinned::changed());
    }
    take_out(&dir, now.dev)?;
    drop(dir);
    fs::remove_dir(path)
}

/// Whether the disk the open `f` is on tells whose a file is and holds others to its mode: not one
/// that maps owners (`owners_mapped`), nor on macOS one with *Ignore ownership on this volume*,
/// which shows each user everything as their own.
#[cfg(unix)]
fn vouches(f: &fs::File) -> bool {
    #[cfg(target_vendor = "apple")]
    {
        // SAFETY: an open descriptor and a structure the call fills.
        let mut st: libc::statfs = unsafe { std::mem::zeroed() };
        let told = unsafe { libc::fstatfs(std::os::fd::AsRawFd::as_raw_fd(f), &mut st) } == 0;
        if told && st.f_flags & libc::MNT_IGNORE_OWNERSHIP as u32 != 0 {
            return false;
        }
    }
    !owners_mapped(f)
}

/// A folder on a disk that may number its files anew, for a test.
#[cfg(test)]
pub(crate) static NUMBERS_ANEW: std::sync::Mutex<Option<PathBuf>> = std::sync::Mutex::new(None);

/// Whether the disk `dir` is on may give the same folder another number when it is mounted again
/// (FAT, a share): one that cannot tell owners. Not known, and Windows, whose disks keep them: no.
pub(crate) fn numbers_anew(dir: &Path) -> bool {
    #[cfg(test)]
    if NUMBERS_ANEW.lock().unwrap().as_deref() == Some(dir) {
        return true;
    }
    #[cfg(unix)]
    return fs::File::open(dir).is_ok_and(|f| owners_mapped(&f));
    #[cfg(not(unix))]
    {
        let _ = dir;
        false
    }
}

/// Whether no one but this user (and root) can have put anything in the open folder `dir`: it is
/// this user's, its mode lets no one else in, nor does an ACL, and its disk says so itself (`vouches`).
/// On UFS any ACL counts as letting someone in, one it inherited among them.
#[cfg(unix)]
fn only_mine(dir: &Dir) -> bool {
    let (Ok(s), Ok(f)) = (dir.stat(), dir.file()) else { return false };
    // SAFETY: geteuid cannot fail.
    s.uid == unsafe { libc::geteuid() } && lets_none_in(&s, &f) && vouches(&f)
}

/// `only_mine`, for the folder `f` of facts `s` that is this user's, on a disk that says so.
#[cfg(unix)]
fn lets_none_in(s: &crate::pinned::Stat, f: &fs::File) -> bool {
    // On ZFS the ACL says it all: its mode may show that others can look in, as the folder above
    // handed down, which puts nothing in.
    #[cfg(any(target_os = "freebsd", target_os = "netbsd", target_os = "illumos", target_os = "solaris"))]
    if has_acl(f) && HeldAcl::read(f).is_ok_and(|a| a.lets_none_in()) {
        return true;
    }
    if s.mode & 0o077 != 0 {
        return false;
    }
    // The mask of a POSIX ACL is the mode's group bits, so on Linux none lets anyone in.
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        let _ = f;
        true
    }
    #[cfg(target_vendor = "apple")]
    return MacAcl::of(f).is_ok_and(|a| a.is_none_or(|a| !a.lets_in()));
    #[cfg(not(any(target_os = "linux", target_os = "android", target_vendor = "apple")))]
    !has_acl(f)
}

/// All in the folder `dir`, which is this user's alone (`only_mine`), removed, through handles all
/// the way. What is on another disk than `dev` (one mounted there) stops it.
fn take_out(dir: &Dir, dev: u64) -> io::Result<()> {
    use crate::pinned::{Kind, changed};
    // A folder that has its original's mode already may be read-only; an entry may forbid it too.
    #[cfg(unix)]
    {
        let f = dir.file()?;
        let _ = f.set_permissions(std::os::unix::fs::PermissionsExt::from_mode(0o700));
        #[cfg(target_vendor = "apple")]
        let _ = MacAcl::clear(&f);
        #[cfg(any(target_os = "freebsd", target_os = "netbsd", target_os = "illumos", target_os = "solaris"))]
        let _ = HeldAcl::clear(&f);
    }
    for name in dir.names()? {
        let s = dir.stat_at(&name)?;
        if s.id.dev != dev {
            return Err(changed());
        }
        if s.kind == Kind::Dir {
            take_out(&dir.sub(&name, s.id, true)?, dev)?;
        }
        let gone = dir.remove(&name, &s);
        // A file's own `deny delete`: off with it, unless the file has another name too.
        #[cfg(any(target_vendor = "apple", target_os = "freebsd", target_os = "netbsd", target_os = "illumos", target_os = "solaris"))]
        let gone = gone.or_else(|e| {
            if s.kind != Kind::File || s.nlink != 1 {
                return Err(e);
            }
            #[cfg(target_vendor = "apple")]
            MacAcl::clear(&dir.open_file(&name, s.id)?.0)?;
            #[cfg(not(target_vendor = "apple"))]
            HeldAcl::clear(&dir.open_file(&name, s.id)?.0)?;
            dir.remove(&name, &s)
        });
        gone?;
    }
    Ok(())
}

/// The new, empty folder `dir` at `path` shut to those an entry it got from the folder it is in
/// lets in, whom its mode (`0700`) does not keep out: one could move a folder of this user's into
/// it, to be taken away with it. Its entries only hand down from now on, so what is made in it has
/// them all the same (`within`: those of the folder it is in, as if made there). What it had, to
/// give back. An error when something came into it meanwhile. Where the disk takes no such change it stays as it was
/// (`only_mine` says so).
#[cfg(target_vendor = "apple")]
fn hand_down_only(dir: &Dir, path: &Path, within: bool) -> io::Result<Option<MacAcl>> {
    let f = dir.file()?;
    let parent = path.parent().filter(|_| within).map(|p| if p.as_os_str().is_empty() { Path::new(".") } else { p });
    let above = parent.and_then(|p| MacAcl::of(&fs::File::open(p).ok()?).ok().flatten());
    let (acl, own) = (MacAcl::of(&f)?, MacAcl::of(&f)?);
    let Some(gives) = above.or(own) else { return Ok(None) };
    if gives.only_hand_down().and_then(|()| gives.give(&f)).is_err() {
        return Ok(None);
    }
    // Again, now that no one can add any more.
    if dir.names()?.is_empty() { Ok(acl) } else { Err(crate::pinned::changed()) }
}

/// A maker of folders for this user alone (`0700` on unix): what a copy fills is never open
/// to others before it has its own mode.
fn own_dir() -> fs::DirBuilder {
    #[allow(unused_mut)]
    let mut b = fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
    b
}

/// A folder a copy or a move made: where, its original's metadata, and (unix) which folder it is
/// on its disk, so a link or another folder put at its name meanwhile is never set instead.
#[cfg_attr(not(unix), allow(dead_code))]
struct MadeDir {
    path: PathBuf,
    meta: fs::Metadata,
    /// Device, inode and owner, from a handle opened right after it was made.
    #[cfg(unix)]
    id: Option<(u64, u64, u32)>,
}

/// Whether the disk `f` is on shows owners as a server maps them (NFS, SMB, FUSE such as
/// sshfs, 9p, AFS) or as it was mounted (FAT, exFAT, NTFS, a VirtualBox share with `uid=`): a
/// folder this user made may show another owner there.
#[cfg(unix)]
fn owners_mapped(f: &fs::File) -> bool {
    use std::os::fd::AsRawFd;
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        // SAFETY: an open descriptor and a structure the call fills.
        let mut st: libc::statfs = unsafe { std::mem::zeroed() };
        if unsafe { libc::fstatfs(f.as_raw_fd(), &mut st) } != 0 {
            return false;
        }
        // NFS, SMB, CIFS, SMB2, FUSE, 9p, AFS, Coda, Ceph; FAT, exFAT, NTFS (ntfs3 and the old
        // driver), the shared folders of VirtualBox, Parallels and VMware, old Android's sdcardfs.
        #[allow(clippy::unnecessary_cast)]
        let kind = st.f_type as u32;
        matches!(
            kind,
            0x6969 | 0x517B | 0xFF53_4D42 | 0xFE53_4D42 | 0x6573_5546 | 0x0102_1997 | 0x5346_414F | 0x7375_7245 | 0x00C3_6400 | 0x4D44 | 0x2011_BAB0 | 0x7366_746E | 0x5346_544E | 0x786F_4256 | 0x7C7C_6673 | 0xBACB_ACBC | 0x5DCA_2DF5
        )
    }
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    {
        #[cfg(any(target_os = "freebsd", target_os = "dragonfly", target_os = "openbsd", target_vendor = "apple"))]
        let name = {
            // SAFETY: an open descriptor and a structure the call fills.
            let mut st: libc::statfs = unsafe { std::mem::zeroed() };
            if unsafe { libc::fstatfs(f.as_raw_fd(), &mut st) } != 0 {
                return false;
            }
            // SAFETY: the system ends the name with a NUL within the array.
            unsafe { std::ffi::CStr::from_ptr(st.f_fstypename.as_ptr()) }.to_string_lossy().into_owned()
        };
        #[cfg(target_os = "netbsd")]
        let name = {
            // SAFETY: an open descriptor and a structure the call fills.
            let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
            if unsafe { libc::fstatvfs(f.as_raw_fd(), &mut st) } != 0 {
                return false;
            }
            // SAFETY: as above.
            unsafe { std::ffi::CStr::from_ptr(st.f_fstypename.as_ptr()) }.to_string_lossy().into_owned()
        };
        #[cfg(any(target_os = "illumos", target_os = "solaris"))]
        let name = {
            // SAFETY: an open descriptor and a structure the call fills.
            let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
            if unsafe { libc::fstatvfs(f.as_raw_fd(), &mut st) } != 0 {
                return false;
            }
            // SAFETY: as above.
            unsafe { std::ffi::CStr::from_ptr(st.f_basetype.as_ptr()) }.to_string_lossy().into_owned()
        };
        #[cfg(not(any(target_os = "freebsd", target_os = "dragonfly", target_os = "openbsd", target_vendor = "apple", target_os = "netbsd", target_os = "illumos", target_os = "solaris")))]
        let name = {
            let _ = f;
            String::new()
        };
        let n = name.as_str();
        // NetBSD's FUSE disks are `puffs|<name>`; an old macOS FUSE is `osxfusefs`.
        ["nfs", "smb", "fuse", "puffs", "perfuse", "osxfuse", "macfuse", "msdos", "exfat", "ntfs", "vbox"].iter().any(|p| n.starts_with(p))
            || ["cifs", "afpfs", "webdav", "9p", "p9fs", "afs", "pcfs"].contains(&n)
    }
}

impl MadeDir {
    fn new(path: &Path, meta: fs::Metadata) -> Self {
        #[cfg(unix)]
        let id = {
            use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
            // Opened right after it was made, without following a link, and only this user's:
            // a link or another user's folder put at the name in that moment is never noted as
            // it (run as root, it would be set). On a disk whose server maps owners (sshfs, NFS
            // squashing) a folder of ours may show another owner: that owner is noted, and asked
            // again when it is set.
            // SAFETY: geteuid cannot fail.
            let me = unsafe { libc::geteuid() };
            fs::OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NOFOLLOW | libc::O_DIRECTORY)
                .open(path)
                .ok()
                .and_then(|f| Some((f.metadata().ok()?, f)))
                .filter(|(m, f)| m.uid() == me || owners_mapped(f))
                .map(|(m, _)| (m.dev(), m.ino(), m.uid()))
        };
        MadeDir {
            path: path.to_path_buf(),
            meta,
            #[cfg(unix)]
            id,
        }
    }

    /// Its original's date and the bits of its mode in `mask`, or with `mask` `None` this
    /// user's alone (`0700`) again; set through a handle opened without following a link and
    /// found to be the folder made, never by its name. A set-group bit the folder took from the
    /// one it was made in is kept when `mask` leaves the original's out: files made in it later
    /// still get the team's group. A date the disk refuses (some network and FUSE disks) leaves
    /// the mode to be set still.
    #[cfg(unix)]
    fn set(&self, mask: Option<u32>) -> io::Result<()> {
        let (f, m) = self.open()?;
        self.give(&f, &m, mask, Cut::Nothing)
    }

    /// A move's folder once all in it is over: what a rename keeps of its original, held open as
    /// `from` since before its files went (`keep_on`: owner, group, extended attributes), then its whole mode and its date (`set`), all through one handle
    /// found to be the folder made. Its owner is given after the check, so root moving another
    /// user's folder still sets it (#1897), and before its mode, which a change of owner would
    /// take set-user and set-group bits from.
    /// What the disk refuses of these leaves the folder closed or undated, which is no error; one
    /// only when an ACL set in part could not be taken off again (`carry_acl`): the folder is then
    /// closed. What `carry_acl` gives, with the folder's handle.
    #[cfg(unix)]
    fn keep_and_set(&self, src: &Path, from: Option<&fs::File>, opened: bool) -> io::Result<Option<(fs::File, HeldAcl)>> {
        let Ok((f, m)) = self.open() else { return Ok(None) };
        let cut = keep_on(&self.meta, from, Onto::Handle(&f));
        let (Ok(()), Some(from)) = (self.give(&f, &m, Some(0o7777), cut), from) else { return Ok(None) };
        // Through this handle: by now the folder may have another owner than the one noted.
        let had = carry_acl(src, from, &f, cut).inspect_err(|_| drop(self.give(&f, &m, None, Cut::Nothing)))?;
        if opened && cut == Cut::Carry {
            owner_bits(&f, &self.meta);
        }
        Ok(had.map(|had| (f, had)))
    }

    /// The folder made, opened without following a link, and its metadata: only while it is
    /// that folder still (device, inode, and the owner noted).
    #[cfg(unix)]
    fn open(&self) -> io::Result<(fs::File, fs::Metadata)> {
        use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
        let f = fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_DIRECTORY).open(&self.path)?;
        let m = f.metadata()?;
        if self.id != Some((m.dev(), m.ino(), m.uid())) {
            return Err(io::Error::new(io::ErrorKind::AlreadyExists, "not the folder made"));
        }
        Ok((f, m))
    }

    /// `set` on the open folder `f`, `m` its metadata when it was found to be the folder made,
    /// less what `cut` takes.
    #[cfg(unix)]
    fn give(&self, f: &fs::File, m: &fs::Metadata, mask: Option<u32>, cut: Cut) -> io::Result<()> {
        use std::os::unix::fs::PermissionsExt;
        let inherited = m.permissions().mode() & 0o2000;
        let mode = match mask {
            Some(mask) => {
                if let Ok(t) = self.meta.modified() {
                    let _ = f.set_modified(t);
                }
                let mode = self.meta.permissions().mode() & mask | inherited & !mask;
                cut_mode(mode, cut)
            }
            None => 0o700 | inherited,
        };
        // A set-group bit the system will not let this user set (FreeBSD, outside the folder's
        // group) is left off rather than the whole mode.
        let set = |mode| if mask == Some(COPIED) { set_mode(f, mode) } else { f.set_permissions(fs::Permissions::from_mode(mode)) };
        set(mode).or_else(|e| if mode & 0o2000 != 0 { set(mode & !0o2000) } else { Err(e) })
    }
}

/// What a copied folder gets of its original's mode: permission bits and the sticky one (a shared
/// folder whose files only their owners may remove stays so), not set-user or set-group ones.
#[cfg(unix)]
const COPIED: u32 = 0o1777;

/// The folders a copy made given their originals' dates and permission bits (the sticky one too), the innermost
/// first, once all is in (#1789): a read-only one would have kept its files out, and each file
/// made in one changed its date; with `own` false, this user's alone again, the outermost first
/// (a failed copy's, so it can be removed). On Windows nothing is set: a folder's ACLs are left as the system
/// made them.
fn settle(dirs: &[MadeDir], own: bool) {
    // Given back, the outermost first: a folder its original kept from its owner can then be
    // opened again.
    #[cfg(unix)]
    if own {
        dirs.iter().rev().for_each(|d| drop(d.set(Some(COPIED))));
    } else {
        dirs.iter().for_each(|d| drop(d.set(None)));
    }
    #[cfg(not(unix))]
    let _ = (dirs, own);
}

/// `src` to `to`. A folder made here is noted in `dirs` for `settle`; one that is there is
/// merged into and keeps its own mode.
fn copy_entry(src: &Path, to: &Path, dirs: &mut Vec<MadeDir>) -> io::Result<()> {
    crate::stop::check()?;
    let meta = fs::symlink_metadata(src)?;
    let ft = meta.file_type();
    if ft.is_symlink() {
        // A junction is made again as one: a symbolic link would need Developer Mode or admin.
        #[cfg(windows)]
        // Only on a local drive: a server would read a junction's `C:` as its own. Where it is
        // refused (FAT, exFAT), a symbolic link is tried below.
        if local_drive(to)
            && let Some(data) = junction_data(src)?
            && make_junction(&data, to).is_ok()
        {
            return Ok(());
        }
        let link = fs::read_link(src)?;
        #[cfg(unix)]
        return std::os::unix::fs::symlink(link, to);
        // The link's own type: a folder link or junction whose folder is gone is one still.
        #[cfg(windows)]
        return if std::os::windows::fs::FileTypeExt::is_symlink_dir(&ft) {
            std::os::windows::fs::symlink_dir(link, to)
        } else {
            std::os::windows::fs::symlink_file(link, to)
        };
    }
    if ft.is_dir() {
        match own_dir().create(to) {
            Ok(()) => dirs.push(MadeDir::new(to, meta)),
            // Merged into (as `create_dir_all` takes it: a mount point may say so otherwise).
            Err(_) if to.is_dir() => {}
            Err(e) => return Err(e),
        }
        for de in fs::read_dir(src)? {
            let de = de?;
            copy_entry(&de.path(), &to.join(de.file_name()), dirs)?;
        }
        Ok(())
    } else if !ft.is_file() {
        // A pipe would wait for a writer for ever; a device would be read without end.
        Err(special(src))
    } else if fs::symlink_metadata(to).is_ok() {
        // Never overwrite: copying a file onto itself would truncate it.
        // ponytail: no overwrite prompt yet; delete the target first.
        Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            crate::t!("err.exists", "path" => to.display()),
        ))
    } else {
        copy_file(src, to, false).map(drop)
    }
}

/// The reparse data of `p` when it is a junction (or a folder's mount point), as the disk keeps
/// it; `None` for another kind of link.
#[cfg(windows)]
fn junction_data(p: &Path) -> io::Result<Option<Vec<u8>>> {
    use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
    use windows_sys::Win32::Storage::FileSystem::{FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES};
    use windows_sys::Win32::System::IO::DeviceIoControl;
    const FSCTL_GET_REPARSE_POINT: u32 = 0x0009_00A8;
    const IO_REPARSE_TAG_MOUNT_POINT: u32 = 0xA000_0003;
    let f = fs::OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS)
        .open(p)?;
    // MAXIMUM_REPARSE_DATA_BUFFER_SIZE.
    let mut buf = vec![0u8; 16 * 1024];
    let mut n = 0u32;
    // SAFETY: an open handle; the buffer is writable for the length given, and outlives the call.
    let ok = unsafe {
        DeviceIoControl(f.as_raw_handle(), FSCTL_GET_REPARSE_POINT, std::ptr::null(), 0, buf.as_mut_ptr().cast(), buf.len() as u32, &mut n, std::ptr::null_mut())
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    buf.truncate(n as usize);
    let u16_at = |i: usize| buf.get(i..i + 2).map_or(0, |b| u16::from_le_bytes([b[0], b[1]]) as usize);
    let tag = buf.get(..4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
    // The substitute name, after the 16 bytes of headers: a volume's mount point
    // (`\??\Volume{…}`) belongs to the mount manager and is not made again this way.
    let (at, len) = (16 + u16_at(8), u16_at(10));
    let volume: Vec<u16> = r"\??\Volume{".encode_utf16().collect();
    let name: Vec<u16> = buf.get(at..at + len).unwrap_or_default().chunks_exact(2).map(|b| u16::from_le_bytes([b[0], b[1]])).collect();
    Ok((tag == Some(IO_REPARSE_TAG_MOUNT_POINT) && !name.starts_with(&volume)).then_some(buf))
}

/// Whether `to` is on a drive of this machine (a letter that is no network drive).
#[cfg(windows)]
fn local_drive(to: &Path) -> bool {
    use std::os::windows::ffi::OsStrExt;
    use std::path::{Component, Prefix};
    use windows_sys::Win32::Storage::FileSystem::GetDriveTypeW;
    const DRIVE_REMOTE: u32 = 4;
    let Ok(abs) = std::path::absolute(to) else { return false };
    let Some(Component::Prefix(p)) = abs.components().next() else { return false };
    let (Prefix::Disk(l) | Prefix::VerbatimDisk(l)) = p.kind() else { return false };
    let root: Vec<u16> = std::ffi::OsStr::new(&format!("{}:\\", l as char)).encode_wide().chain([0]).collect();
    // SAFETY: a NUL-ended string that outlives the call.
    unsafe { GetDriveTypeW(root.as_ptr()) != DRIVE_REMOTE }
}

/// A junction at `to`, which is not there, with the reparse data `data` from `junction_data`:
/// an empty folder that gets it, which needs no right of its own. Nothing stays when it fails.
#[cfg(windows)]
fn make_junction(data: &[u8], to: &Path) -> io::Result<()> {
    use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
    use windows_sys::Win32::Storage::FileSystem::{FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT};
    use windows_sys::Win32::System::IO::DeviceIoControl;
    const FSCTL_SET_REPARSE_POINT: u32 = 0x0009_00A4;
    fs::create_dir(to)?;
    let set = (|| {
        let f = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS)
            .open(to)?;
        let mut n = 0u32;
        // SAFETY: an open handle; `data` is readable for the length given, and outlives the call.
        let ok = unsafe {
            DeviceIoControl(f.as_raw_handle(), FSCTL_SET_REPARSE_POINT, data.as_ptr().cast(), data.len() as u32, std::ptr::null_mut(), 0, &mut n, std::ptr::null_mut())
        };
        if ok == 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
    })();
    if set.is_err() {
        let _ = fs::remove_dir(to);
    }
    set
}

/// Files up to this size are copied by the system in one go, in well under a second; larger
/// ones in steps, with Stop looked at between them.
const STEP: u64 = 8 << 20;

#[cfg(test)]
thread_local! {
    /// A test's full disk: copy number `n` (counted by `COPIES`, from 1) fails when bit `n` is set.
    pub(crate) static FULL: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    pub(crate) static COPIES: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
    /// A test's other program: `put`'s passing name cannot be removed, and a file comes at the
    /// target right before the rename.
    static CAME: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// A test's other program: called with the name a rename is about to give, after every look
    /// at it.
    pub(crate) static MEANWHILE: std::cell::Cell<Option<fn(&Path)>> = const { std::cell::Cell::new(None) };
    /// A test's other program, which lets go: called at the first wait for it (`again_while`).
    pub(crate) static ON_HELD: std::cell::Cell<Option<Box<dyn FnOnce()>>> = const { std::cell::Cell::new(None) };
    /// A test's other user, called once with the first passing name a folder's copy picked,
    /// before it is made.
    pub(crate) static PASSING: std::cell::Cell<Option<fn(&Path)>> = const { std::cell::Cell::new(None) };
    /// A test's disk that refuses an ACL set aside when it is given back (`put_within`).
    #[cfg(any(target_os = "freebsd", target_os = "netbsd", target_os = "illumos", target_os = "solaris"))]
    static NOT_BACK: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// A test's disk whose ACLs cannot be read (`set_mode`).
    #[cfg(any(target_os = "freebsd", target_os = "netbsd", target_os = "illumos", target_os = "solaris"))]
    static NOT_READ: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// What another program does right after a copy made its passing folder there. Once.
    /// A test's disk that renames none of those this says yes to.
    pub(crate) static REFUSES: std::cell::Cell<Option<fn(&Path) -> bool>> = const { std::cell::Cell::new(None) };
    pub(crate) static PASSING_MADE: std::cell::Cell<Option<fn(&Path)>> = const { std::cell::Cell::new(None) };
    /// A test's other user, called once with the passing name of a small file's copy, before
    /// it is made.
    static PASSING_FILE: std::cell::Cell<Option<fn(&Path)>> = const { std::cell::Cell::new(None) };
}

/// The file `src` to `to`, which is not there. `moving`: for a move, which deletes the original
/// next: written through to the disk before it returns, and given what a rename keeps (`keep`)
/// through its own handle before it is named (#1883). Written under a passing name beside `to`
/// and renamed when whole: a copy that fails half way (a full disk) or is stopped leaves nothing,
/// so trying again is not refused as "exists", and a `to` that is there (`src` itself, seen
/// through another mount) is never opened, so never emptied. Dated and given its mode through
/// its own handle before it is named; once named, what stands at `to` must still be that copy
/// (`Id`), else it is refused and the name taken back (#1848). The copy's `Id`, for a move's
/// steps after it, with the owner the disk shows once it was given one.
fn copy_file(src: &Path, to: &Path, moving: bool) -> io::Result<Id> {
    #[cfg(test)]
    {
        let n = COPIES.get() + 1;
        COPIES.set(n);
        if n < 64 && FULL.get() & (1 << n) != 0 {
            return Err(io::ErrorKind::StorageFull.into());
        }
    }
    let meta = fs::metadata(src)?;
    if fs::symlink_metadata(to).is_ok() {
        return Err(exists(to));
    }
    // Windows' own copy is written to the disk later, by its cache: a move takes the steps below,
    // which are.
    if meta.len() <= STEP && !(moving && cfg!(windows)) {
        let tmp = beside(to);
        #[cfg(test)]
        if let Some(plant) = PASSING_FILE.take() {
            plant(&tmp);
        }
        // Something already at the passing name is not ours: refused, and left where it is.
        let mut late = Late::default();
        let r = match copy_whole(src, &tmp, &meta, moving, &mut late) {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => return Err(exists(&tmp)),
            made => made.and_then(|id| put(&tmp, to).map(|()| id)),
        };
        if r.is_err() {
            remove_passing(&tmp);
        }
        let id = still_ours(to, r?)?;
        late.give(src, to, &id, &meta, moving);
        Ok(id)
    } else {
        let mut late = Late::default();
        let id = still_ours(to, copy_in_steps(src, to, &meta, moving, &mut late)?)?;
        late.give(src, to, &id, &meta, moving);
        Ok(id)
    }
}

/// A copy as its own handle saw it once whole: which file it is on its disk (device and inode
/// on unix, volume serial and file index on Windows), its length, date, owner (unix) and number
/// of names. Always read: a copy whose own cannot be read is refused, never left unchecked.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Id {
    file: (u64, u64),
    len: u64,
    modified: Option<std::time::SystemTime>,
    owner: u32,
    names: u64,
}

/// The `Id` of the open file `f`.
fn id_of(f: &fs::File) -> io::Result<Id> {
    let m = f.metadata()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Ok(Id { file: (m.dev(), m.ino()), len: m.len(), modified: m.modified().ok(), owner: m.uid(), names: m.nlink() })
    }
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Storage::FileSystem::{GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION};
        // SAFETY: an open handle and a structure the call fills.
        let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
        if unsafe { GetFileInformationByHandle(f.as_raw_handle(), &mut info) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let file = (u64::from(info.dwVolumeSerialNumber), u64::from(info.nFileIndexHigh) << 32 | u64::from(info.nFileIndexLow));
        Ok(Id { file, len: m.len(), modified: m.modified().ok(), owner: 0, names: u64::from(info.nNumberOfLinks) })
    }
}

/// The `Id` of what stands at `p` itself, a link not followed; `None` when it is no plain file
/// (a link, a folder).
fn id_at(p: &Path) -> io::Result<Option<Id>> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let m = fs::symlink_metadata(p)?;
        Ok(m.is_file().then(|| Id { file: (m.dev(), m.ino()), len: m.len(), modified: m.modified().ok(), owner: m.uid(), names: m.nlink() }))
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::{FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES};
        let f = fs::OpenOptions::new().access_mode(FILE_READ_ATTRIBUTES).custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS).open(p)?;
        if !f.metadata()?.is_file() {
            return Ok(None);
        }
        id_of(&f).map(Some)
    }
}

/// Whether what stands at `to` is the copy `id`: a plain file (never a link or a folder), that
/// same file, or, on a disk that numbers a file anew when it is named (FAT on the BSDs, a FUSE
/// disk without fixed numbers such as sshfs), a plain file of the copy's owner (as the disk
/// shows it) with no other name, of the copy's length and date. Another user's link, file or
/// second name of one of ours is not.
fn is_copy(id: &Id, to: &Path) -> io::Result<bool> {
    let Some(at) = id_at(to)? else { return Ok(false) };
    // Some FUSE disks give no count of names (0).
    Ok(at.file == id.file || at.len == id.len && at.modified == id.modified && at.owner == id.owner && at.names <= 1)
}

/// `id`, when what stands at `to` is that copy (`is_copy`). Otherwise another user, in a folder
/// they may write that is not sticky, renamed the finished copy away and put something (a link)
/// at its passing name before it was named: that is refused, and the name it got taken back, so
/// no step by name (a move's attributes, its checks) reaches another file (#1848).
fn still_ours(to: &Path, id: Id) -> io::Result<Id> {
    if !is_copy(&id, to)? {
        if !fs::symlink_metadata(to)?.is_dir() {
            let _ = remove_entry(to);
        }
        return Err(exists(to));
    }
    Ok(id)
}

/// A small file `src` whole to its passing name `tmp`, made anew: anything already there, a link
/// another user planted at the name included, fails the copy and is never written through
/// (#1787). For this user alone while it is written, then (`moving`) what a rename keeps, then
/// `src`'s mode, as `copy_in_steps` does.
fn copy_whole(src: &Path, tmp: &Path, meta: &fs::Metadata, moving: bool, late: &mut Late) -> io::Result<Id> {
    // Windows' own copy, which keeps a file's streams (where it came from) and attributes, told
    // to fail on anything at the name. A move does not come here.
    #[cfg(windows)]
    {
        let _ = (meta, moving, late);
        let (from, into) = (wide_path(src)?, wide_path(tmp)?);
        if unsafe { windows_sys::Win32::Storage::FileSystem::CopyFileW(from.as_ptr(), into.as_ptr(), 1) } == 0 {
            return Err(io::Error::last_os_error());
        }
        // Which file the system made, read at once (not through a link): `still_ours` checks it
        // after the name.
        {
            use std::os::windows::fs::OpenOptionsExt;
            use windows_sys::Win32::Storage::FileSystem::{FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES};
            let f = fs::OpenOptions::new().access_mode(FILE_READ_ATTRIBUTES).custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS).open(tmp)?;
            if !f.metadata()?.is_file() {
                return Err(exists(tmp));
            }
            id_of(&f)
        }
    }
    #[cfg(not(windows))]
    {
        let from = opened_as(src, meta)?;
        // Made anew by `O_EXCL`, which fails on anything at the name, a link to nowhere too. Not
        // the APFS clone: on macOS `fclonefileat` succeeds with a link planted at the name (#1787).
        let mut new = fs::OpenOptions::new();
        new.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut new, 0o600);
        let out = new.open(tmp)?;
        #[cfg(any(target_os = "freebsd", target_os = "netbsd", target_os = "illumos", target_os = "solaris"))]
        if moving {
            clear_handed_down(&out);
        }
        *late = Late::of(&from, &out, moving);
        // The data and, as the system's own copy does, extended attributes. Not
        // `COPYFILE_STAT`: it would give root's copy the original's owner and copy flags such as
        // locked; the date and mode are set below, as for a large file.
        #[cfg(target_vendor = "apple")]
        {
            use std::os::fd::AsRawFd;
            // The ACL comes last (`Late`, and for a move `acl_last`).
            let what = libc::COPYFILE_DATA | libc::COPYFILE_XATTR;
            if unsafe { libc::fcopyfile(from.as_raw_fd(), out.as_raw_fd(), std::ptr::null_mut(), what) } != 0 {
                return Err(io::Error::last_os_error());
            }
        }
        // `copy_file_range` on Linux, a clone where the disk can.
        #[cfg(not(target_vendor = "apple"))]
        io::copy(&mut &from, &mut &out)?;
        // A move's owner, group and extended attributes, while it is still this user's alone
        // and has no name but its passing one. An ACL that is no attribute once it has its name
        // (`carry_file_acl`).
        #[cfg(unix)]
        let cut = if moving { keep_on(meta, Some(&from), Onto::Handle(&out)) } else { Cut::Nothing };
        // The original's date, through the copy's own handle, never by its name; where the
        // disk refuses one (some shares), the copy stands undated, as before.
        if let Ok(t) = meta.modified() {
            let _ = out.set_modified(t);
        }
        #[cfg(unix)]
        {
            let mode = file_mode(meta, late.cut(cut));
            if moving { out.set_permissions(std::os::unix::fs::PermissionsExt::from_mode(mode))? } else { set_mode(&out, mode)? }
        }
        // Its mode on the disk too: a move deletes the original next.
        if moving {
            sync_file(&out)?;
        }
        id_of(&out)
    }
}

/// `src` opened for reading, only while it is the file `meta` describes (device and inode on
/// unix): one swapped in since it was looked at is refused, never copied as it.
fn opened_as(src: &Path, meta: &fs::Metadata) -> io::Result<fs::File> {
    let f = fs::File::open(src)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let m = f.metadata()?;
        if (m.dev(), m.ino()) != (meta.dev(), meta.ino()) {
            return Err(io::Error::other(crate::t!("err.move_check", "path" => src.display())));
        }
    }
    #[cfg(not(unix))]
    let _ = meta;
    Ok(f)
}

/// Whether the open `f` has entries the folder it is in handed down to it (ZFS). Not told elsewhere.
#[cfg(unix)]
pub(crate) fn handed_down(f: &fs::File) -> bool {
    #[cfg(any(target_os = "freebsd", target_os = "netbsd", target_os = "illumos", target_os = "solaris"))]
    return HeldAcl::read(f).is_ok_and(|a| a.handed_down(0, true).is_some());
    #[cfg(not(any(target_os = "freebsd", target_os = "netbsd", target_os = "illumos", target_os = "solaris")))]
    {
        let _ = f;
        false
    }
}

/// `f`, a move's file or folder just made and still empty, without the entries its folder handed
/// down (ZFS): one that lets someone in would do so from the first byte, whatever the mode, though
/// neither the original nor the finished move does. UFS's are held back by the mode.
#[cfg(any(target_os = "freebsd", target_os = "netbsd", target_os = "illumos", target_os = "solaris"))]
fn clear_handed_down(f: &fs::File) {
    if has_acl(f) {
        let _ = HeldAcl::clear(f);
    }
}

/// `mode` given to `f`, a copy just made. On ZFS a change of mode would drop the ACL entries it has
/// from the folder it is in (`aclmode=discard`), and let in who they keep out (#2097): they stay, and
/// the bits are set as entries after them, as the system's own new files have them. Refused, or an ACL
/// that cannot be read, the copy keeps its owner's bits alone. Its owner can read it in any case: it is opened once more to get its
/// name (`set_acl_aside`).
#[cfg(unix)]
pub(crate) fn set_mode(f: &fs::File, mode: u32) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    #[cfg(any(target_os = "freebsd", target_os = "netbsd", target_os = "illumos", target_os = "solaris"))]
    if has_acl(f) {
        let read = HeldAcl::read(f);
        #[cfg(test)]
        let read = if NOT_READ.get() { Err(io::ErrorKind::Other.into()) } else { read };
        let Ok(held) = read else { return f.set_permissions(fs::Permissions::from_mode(mode & 0o7700)) };
        if let Some(acl) = held.handed_down(mode | 0o400, f.metadata()?.is_dir()) {
            f.set_permissions(fs::Permissions::from_mode(mode & 0o7700))?;
            let _ = HeldAcl::set_text(f, &acl);
            return Ok(());
        }
    }
    f.set_permissions(fs::Permissions::from_mode(mode))
}

/// `set_mode` by name, for a file or folder just made at `p`: never through a link there on ZFS. On
/// Windows what `set_permissions` sets.
pub(crate) fn set_mode_at(p: &Path, to: fs::Permissions) -> io::Result<()> {
    #[cfg(any(target_os = "freebsd", target_os = "netbsd", target_os = "illumos", target_os = "solaris"))]
    {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        match fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(p) {
            Ok(f) => return set_mode(&f, to.mode() & 0o7777),
            Err(e) if fs::symlink_metadata(p)?.is_symlink() => return Err(e),
            Err(_) => {}
        }
    }
    fs::set_permissions(p, to)
}

/// A copy's mode: its original's permission bits, not its set-user or set-group ones, less what
/// `cut` takes.
#[cfg(unix)]
fn file_mode(meta: &fs::Metadata, cut: Cut) -> u32 {
    cut_mode(std::os::unix::fs::PermissionsExt::mode(&meta.permissions()) & 0o777, cut)
}

/// `mode` with its group's and others' bits both cut to what both got: for a copy whose group did
/// not come over (`keep_on`). Its group bits would otherwise open it to another group, and others'
/// bits above the group's to the original's group, which its mode kept out (`0705`).
#[cfg(unix)]
fn narrowed(mode: u32) -> u32 {
    let both = mode & (mode >> 3) & 0o007;
    mode & !0o077 | both << 3 | both
}

/// All of `from` into `out` (new, empty), a megabyte at a time with Stop looked at between them, a
/// run of zeros skipped, not written: a sparse file stays sparse. How many bytes it is long.
pub(crate) fn copy_with_holes(from: &mut dyn io::Read, out: &mut fs::File) -> io::Result<u64> {
    use std::io::{Seek, Write};
    let mut buf = vec![0u8; 1 << 20];
    loop {
        crate::stop::check()?;
        let n = match from.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        if buf[..n].iter().all(|&b| b == 0) {
            out.seek(io::SeekFrom::Current(n as i64))?;
        } else {
            out.write_all(&buf[..n])?;
        }
    }
    let end = out.stream_position()?;
    out.set_len(end)?;
    Ok(end)
}

/// A large file to `to`, in steps of a megabyte with Stop looked at between them, under a
/// passing name beside it (`.name.coxswain-tmp-…`) until it is whole: a copy cut short, even
/// by a crash, never stands under the real name.
// ponytail: Linux's clone (`copy_file_range`), and in a plain copy on macOS and Windows a file's extended
// attributes and streams, are given up for Stop; copyfile(3) and CopyFileExW with their
// progress callbacks would keep them.
fn copy_in_steps(src: &Path, to: &Path, meta: &fs::Metadata, moving: bool, late: &mut Late) -> io::Result<Id> {
    let tmp = beside(to);
    let mut from = opened_as(src, meta)?;
    // For this user alone while it is written: a private file's half copy is never readable
    // by others. Its own mode once it is whole, below.
    let mut new = fs::OpenOptions::new();
    new.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut new, 0o600);
    let mut out = new.open(&tmp)?;
    #[cfg(any(target_os = "freebsd", target_os = "netbsd", target_os = "illumos", target_os = "solaris"))]
    if moving {
        clear_handed_down(&out);
    }
    *late = Late::of(&from, &out, moving);
    let r = (|| {
        copy_with_holes(&mut from, &mut out)?;
        // A move's owner, group and extended attributes, as `copy_whole` gives them.
        #[cfg(unix)]
        let cut = if moving { keep_on(meta, Some(&from), Onto::Handle(&out)) } else { Cut::Nothing };
        if moving {
            sync_file(&out)?;
        }
        out.set_modified(meta.modified()?)?;
        // The original's permission bits, not its set-user or set-group ones; on Windows only
        // its read-only flag, not its other attributes (compressed, a cloud placeholder's).
        #[cfg(unix)]
        {
            let mode = file_mode(meta, late.cut(cut));
            if moving { out.set_permissions(std::os::unix::fs::PermissionsExt::from_mode(mode))? } else { set_mode(&out, mode)? }
        }
        #[cfg(not(unix))]
        {
            let mut p = out.metadata()?.permissions();
            p.set_readonly(meta.permissions().readonly());
            out.set_permissions(p)?;
        }
        let id = id_of(&out)?;
        drop(out);
        put(&tmp, to).map(|()| id)
    })();
    if r.is_err() {
        remove_passing(&tmp);
    }
    r
}

/// A passing name beside `to` for its copy while it is written: `.name.coxswain-tmp-…`.
pub(crate) fn beside(to: &Path) -> PathBuf {
    static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    crate::spill::staging_in(to.parent().unwrap_or(Path::new(".")));
    to.with_file_name(format!(
        ".{}.coxswain-tmp-{}-{}",
        short(to),
        crate::spill::run(),
        N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ))
}

/// `to`'s name, cut to 180 bytes (whole characters), so a passing name made of it stays within
/// the 255 bytes a name may have.
fn short(to: &Path) -> String {
    let name = to.file_name().unwrap_or_default().to_string_lossy();
    let mut end = name.len().min(180);
    while !name.is_char_boundary(end) {
        end -= 1;
    }
    name[..end].to_string()
}

/// The whole copy `tmp` under its name `to`; never onto one that came meanwhile: a file by a hard
/// link, which fails when anything is at `to`, then its passing name taken away; a folder, and a
/// file where no hard link is made, by a rename that replaces nothing (`rename_new`, #1332), tried
/// again on Windows for just under a second (`while_held`).
pub(crate) fn put(tmp: &Path, to: &Path) -> io::Result<()> {
    put_within(SHORT, tmp, to)
}

/// `put`, tried again `tries` times at most. On ZFS and macOS an entry that denies deleting, which
/// `tmp` has from the folder it is in, would keep its passing name from being taken away and a folder
/// from being renamed: its ACL is set aside meanwhile, and it is its owner's alone.
pub(crate) fn put_within(tries: u32, tmp: &Path, to: &Path) -> io::Result<()> {
    acl_aside(tmp, || named(tries, tmp, to))
}

/// `name`, which gives the passing `tmp` its name, done while its ACL is set aside (ZFS, macOS).
pub(crate) fn acl_aside(tmp: &Path, name: impl FnOnce() -> io::Result<()>) -> io::Result<()> {
    #[cfg(any(target_os = "freebsd", target_os = "netbsd", target_os = "illumos", target_os = "solaris"))]
    {
        let aside = set_acl_aside(tmp);
        let r = name();
        if let Some((f, acl)) = aside {
            // Also when it got no name: a folder's says whether others were let in
            // (`Passing::remove`). Refused, it stays its owner's alone.
            #[cfg(test)]
            if NOT_BACK.get() {
                return r;
            }
            let _ = acl.set(&f);
        }
        r
    }
    #[cfg(target_vendor = "apple")]
    {
        let aside = mac_acl_aside(tmp);
        let r = name();
        // Also when it got no name: it may get another.
        if let Some(aside) = aside {
            aside.back();
        }
        r
    }
    #[cfg(not(any(target_os = "freebsd", target_os = "netbsd", target_os = "illumos", target_os = "solaris", target_vendor = "apple")))]
    {
        let _ = tmp;
        name()
    }
}

/// `f`, new and still empty, without the ACL entries its folder handed down, which the file it is
/// to replace may not have.
#[cfg(unix)]
pub(crate) fn without_inherited(f: &fs::File) {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    let _ = xattr::FileExt::remove_xattr(f, "system.posix_acl_access");
    #[cfg(any(target_os = "freebsd", target_os = "netbsd", target_os = "illumos", target_os = "solaris"))]
    clear_handed_down(f);
    #[cfg(target_vendor = "apple")]
    let _ = MacAcl::clear(f);
    let _ = f;
}

/// `name`, which renames `tmp` over `to`, its older self, with what `to` had besides its bytes: its
/// owner, group and extended attributes, its permission bits (not its set-user or set-group ones)
/// and its ACL, each where this user may give it; the rights of what does not come go too
/// (`keep_on`). An ACL that is no extended attribute comes once `tmp` has the name, and until then
/// only the owner's bits: an entry may deny deleting, and both files' are set aside for the rename.
/// `tmp` was made for this user alone (`without_inherited`), and stays so when `to` cannot be
/// opened. On Windows its access rules (`pinned::close_for`).
pub(crate) fn over_as_it_was(tmp: &Path, to: &Path, name: impl FnOnce() -> io::Result<()>) -> io::Result<()> {
    #[cfg(unix)]
    let kept = {
        use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
        // A named pipe is never waited on.
        let open = |p: &Path, flags| fs::OpenOptions::new().read(true).custom_flags(libc::O_NONBLOCK | flags).open(p);
        match open(to, 0) {
            Ok(from) => {
                let (onto, meta) = (open(tmp, libc::O_NOFOLLOW)?, from.metadata()?);
                let mut cut = keep_on(&meta, Some(&from), Onto::Handle(&onto));
                // Entries from its folder that could not be taken away while it was empty (UFS):
                // the old file's ACL, which is its mode, in their place.
                if has_acl(&onto) && !has_acl(&from) {
                    cut = if cut == Cut::Nothing { Cut::Carry } else { Cut::ToOwner };
                }
                let mode = file_mode(&meta, cut);
                // Not asked of a disk that takes no change of mode when there is none.
                if onto.metadata()?.mode() & 0o7777 != mode {
                    onto.set_permissions(fs::Permissions::from_mode(mode))?;
                }
                Some((from, onto, cut))
            }
            Err(_) => None,
        }
    };
    #[cfg(windows)]
    crate::pinned::give_rules(to, tmp)?;
    acl_aside(to, || acl_aside(tmp, name))?;
    // It has the name by now: one whose ACL does not come stays its owner's alone.
    #[cfg(unix)]
    if let Some((from, onto, cut)) = kept {
        #[cfg(target_vendor = "apple")]
        if let Ok(Some(acl)) = MacAcl::of(&from) {
            use std::os::unix::fs::MetadataExt;
            let _ = from.metadata().and_then(|m| acl_last(&onto, m.mode(), m.gid(), |f| acl.set_on(f)));
        }
        // Left with neither its old rules nor its own: its owner's alone, by an ACL or by its bits
        // (ZFS may refuse a change of mode where there is one); an error when neither took.
        if carry_acl(to, &from, &onto, cut).is_err() {
            #[cfg(any(target_os = "freebsd", target_os = "netbsd", target_os = "illumos", target_os = "solaris"))]
            let closed = HeldAcl::clear(&onto).is_ok();
            #[cfg(not(any(target_os = "freebsd", target_os = "netbsd", target_os = "illumos", target_os = "solaris")))]
            let closed = false;
            let bits = from.metadata().and_then(|m| onto.set_permissions(std::os::unix::fs::PermissionsExt::from_mode(file_mode(&m, Cut::ToOwner))));
            if !closed {
                bits?;
            }
        }
    }
    Ok(())
}

/// The ACL and mode a file or folder had, and its handle.
#[cfg(target_vendor = "apple")]
struct MacAside(fs::File, MacAcl, fs::Permissions);

#[cfg(target_vendor = "apple")]
impl MacAside {
    /// Given back; refused, it stays its owner's alone.
    fn back(self) {
        if self.1.give(&self.0).is_ok() {
            let _ = self.0.set_permissions(self.2);
        }
    }
}

/// The ACL of `p`, a file or folder of this user's under a passing name, taken off when an entry
/// denies something, such as its deleting; meanwhile it is its owner's alone.
#[cfg(target_vendor = "apple")]
fn mac_acl_aside(p: &Path) -> Option<MacAside> {
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    let f = fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(p).ok()?;
    let acl = MacAcl::of(&f).ok()??;
    if !acl.denies() {
        return None;
    }
    let mode = f.metadata().ok()?.permissions();
    f.set_permissions(fs::Permissions::from_mode(mode.mode() & 0o700)).ok()?;
    let aside = MacAside(f, acl, mode);
    if MacAcl::clear(&aside.0).is_err() {
        aside.back();
        return None;
    }
    Some(aside)
}

/// The NFSv4 ACL of `p` (ZFS), a file or folder of this user's under a passing name, taken off: it
/// is its owner's alone, who may delete it also where the folder it is in denies deleting what is
/// in it. What it had, and its handle; `None` when neither it nor that folder has an ACL.
#[cfg(any(target_os = "freebsd", target_os = "netbsd", target_os = "illumos", target_os = "solaris"))]
fn set_acl_aside(p: &Path) -> Option<(fs::File, HeldAcl)> {
    use std::os::unix::fs::OpenOptionsExt;
    let f = fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(p).ok()?;
    let within = || p.parent().and_then(|d| fs::File::open(d).ok()).is_some_and(|d| has_acl(&d));
    let had = (has_acl(&f) || within()).then(|| HeldAcl::read(&f).ok())??;
    HeldAcl::clear(&f).ok()?;
    Some((f, had))
}

/// The unfinished file `tmp` under its passing name, taken away: also one that an entry it has from
/// the folder it is in keeps from being deleted (ZFS, macOS).
pub(crate) fn remove_passing(tmp: &Path) {
    let gone = fs::remove_file(tmp);
    #[cfg(any(target_os = "freebsd", target_os = "netbsd", target_os = "illumos", target_os = "solaris"))]
    if gone.is_err()
        && let Some((f, acl)) = set_acl_aside(tmp)
    {
        let _ = fs::remove_file(tmp);
        // The file may have another name: a whole copy whose passing name an older version left.
        let _ = acl.set(&f);
    }
    #[cfg(target_vendor = "apple")]
    if gone.is_err()
        && let Some(aside) = mac_acl_aside(tmp)
    {
        let _ = fs::remove_file(tmp);
        aside.back();
    }
    let _ = gone;
}

/// `put_within`, for a `tmp` whose ACL does not hold it back.
fn named(tries: u32, tmp: &Path, to: &Path) -> io::Result<()> {
    #[cfg(test)]
    meanwhile(to);
    #[cfg(test)]
    if REFUSES.get().is_some_and(|no| no(tmp)) {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    // Unix only: Windows refuses to remove a read-only passing name once linked, which would stay.
    #[cfg(unix)]
    if !fs::symlink_metadata(tmp)?.is_dir() {
        match fs::hard_link(tmp, to) {
            // A passing name that cannot go would stay as a second name: `to` is taken back,
            // while it is still that copy, and the rename below makes the one name (#1264).
            // When `to` cannot go, or is another file by now, both stay.
            Ok(()) => {
                use std::os::unix::fs::MetadataExt;
                #[cfg(test)]
                let stuck = CAME.get();
                #[cfg(not(test))]
                let stuck = false;
                if !stuck && fs::remove_file(tmp).is_ok() {
                    return Ok(());
                }
                let id = |p: &Path| fs::symlink_metadata(p).map(|m| (m.dev(), m.ino())).ok();
                if id(tmp).is_none() || id(tmp) != id(to) || fs::remove_file(to).is_err() {
                    return Ok(());
                }
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => return Err(exists(to)),
            Err(_) => {}
        }
    }
    #[cfg(test)]
    if CAME.get() {
        fs::write(to, "theirs")?;
    }
    while_held(tries, || rename_new(tmp, to))
}

/// `from` renamed to `to`, a name that is free: never over what another program made there since
/// it was looked at (#1526), which is refused as `exists`. In one call where the system and the
/// disk can; where they cannot, looked at once more right before (`pinned::dir::rename_new`). `to`
/// in another case of `from`'s own name is refused too, but on Windows.
pub(crate) fn rename_new(from: &Path, to: &Path) -> io::Result<()> {
    #[cfg(test)]
    meanwhile(to);
    #[cfg(unix)]
    let r = {
        let c = |p: &Path| std::ffi::CString::new(p.as_os_str().as_bytes());
        use std::os::unix::ffi::OsStrExt;
        crate::pinned::dir::rename_new(libc::AT_FDCWD, &c(from)?, libc::AT_FDCWD, &c(to)?)
    };
    #[cfg(windows)]
    let r = {
        let (a, b) = (wide_path(from)?, wide_path(to)?);
        // No flags: nothing is replaced, and nothing copied to another disk.
        // SAFETY: two NUL-terminated paths.
        if unsafe { windows_sys::Win32::Storage::FileSystem::MoveFileExW(a.as_ptr(), b.as_ptr(), 0) } != 0 { Ok(()) } else { Err(io::Error::last_os_error()) }
    };
    r.map_err(|e| if e.kind() == io::ErrorKind::AlreadyExists { exists(to) } else { e })
}

/// `p` for a Windows call, NUL-terminated; one near the system's 260 characters as `\\?\…`, which
/// has no such limit, as the standard library gives its own calls.
#[cfg(windows)]
fn wide_path(p: &Path) -> io::Result<Vec<u16>> {
    use std::os::windows::ffi::OsStrExt;
    let p = std::path::absolute(p)?;
    let mut w: Vec<u16> = p.as_os_str().encode_wide().collect();
    if w.contains(&0) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let is = |s: &str| w.iter().copied().take(s.len()).eq(s.encode_utf16());
    if w.len() >= 248 && !is(r"\\?\") && !is(r"\\.\") {
        // A share's `\\server\…` is `\\?\UNC\server\…`.
        let (prefix, cut) = if is(r"\\") { (r"\\?\UNC\", 2) } else { (r"\\?\", 0) };
        w.splice(..cut, prefix.encode_utf16());
    }
    w.push(0);
    Ok(w)
}

/// Where a test's other program acts (`MEANWHILE`).
#[cfg(test)]
fn meanwhile(to: &Path) {
    if let Some(f) = MEANWHILE.get() {
        f(to);
    }
}

/// Between two tries of `while_held`.
const PAUSE: std::time::Duration = std::time::Duration::from_millis(20);

/// How often `while_held` tries again, every 20 ms: for just under a second in a file operation,
/// whose Stop is answered within one.
pub(crate) const SHORT: u32 = 45;
/// For two seconds: work of its own thread, with nothing on the screen waiting.
pub(crate) const LONG: u32 = 100;

/// For a tenth of a second (a refusal of its own, such as a read-only file, too): what is saved on the terminal app's screen thread too (the state, the
/// config, the editor's file). A scanner is mostly done with a small file by then, and it is too
/// short to be felt; a save that still fails says so and the old file stays.
pub(crate) const BRIEF: u32 = 5;

/// `tmp`, the new content of `to`, renamed over it, tried again on Windows for a moment (`BRIEF`).
/// `was`: `to` as it was (`look`) before `tmp` was written, none when it was not there. What the
/// program that held it, or another save, put there since is newer: it stays, and this save is
/// refused as `SaveError::Changed`.
pub(crate) fn over(tmp: &Path, to: &Path, was: Option<Look>) -> io::Result<()> {
    let mut waited = false;
    while_held(BRIEF, || {
        if std::mem::replace(&mut waited, true) && fs::metadata(to).ok().as_ref().map(look) != was {
            return Err(io::Error::other(crate::edit::SaveError::Changed));
        }
        fs::rename(tmp, to)
    })
}

/// A file's length and time of change, by which `over` knows it changed.
pub(crate) type Look = (u64, Option<std::time::SystemTime>);

pub(crate) fn look(m: &fs::Metadata) -> Look {
    (m.len(), m.modified().ok())
}

/// `rename`, tried again on Windows, up to `tries` times (`BRIEF`, `SHORT`, `LONG`), while another program holds what it
/// moves or replaces: a folder with any open file in it cannot be renamed there, nor a file
/// replaced that is open without letting it be deleted, and a virus scanner reads what was just
/// written (#1007, #2022). A refusal of its own (a read-only folder) says so after that while. Stop
/// is not looked at in between.
pub(crate) fn while_held<T>(tries: u32, rename: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    again_while(is_held, tries, PAUSE, rename)
}

/// ERROR_SHARING_VIOLATION: a program works in the folder, or holds the file without sharing it.
pub(crate) const IN_USE: &[i32] = &[32];
/// That, or ERROR_ACCESS_DENIED: what a rename also gives for a folder with an open file in it.
const IN_USE_TO_RENAME: &[i32] = &[5, 32];

/// `f` on an item the user deletes, moves or renames, tried again on Windows for just under a
/// second (`SHORT`) while its error is one of `codes`. Once an item of an operation
/// (`waits_once`) was held all that time, each later one is tried once: hundreds that may not
/// be deleted never wait one after the other.
pub(crate) fn while_used<T>(codes: &[i32], f: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    again_in_job(|e| cfg!(windows) && e.raw_os_error().is_some_and(|c| codes.contains(&c)), PAUSE, f)
}

fn again_in_job<T>(held: impl Fn(&io::Error) -> bool, pause: std::time::Duration, f: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    let tries = if HELD_OUT.get() == Some(true) { 0 } else { SHORT };
    let r = again_while(&held, tries, pause, f);
    if HELD_OUT.get().is_some() && r.as_ref().is_err_and(held) {
        HELD_OUT.set(Some(true));
    }
    r
}

thread_local! {
    /// Whether an item of the operation under way was held for the whole wait (`while_used`);
    /// `None` outside one.
    static HELD_OUT: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// `f`, an operation on however many items, which waits out at most one that is held for good.
pub fn waits_once<R>(f: impl FnOnce() -> R) -> R {
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            HELD_OUT.set(None);
        }
    }
    if HELD_OUT.get().is_some() {
        return f();
    }
    HELD_OUT.set(Some(false));
    let _reset = Reset;
    f()
}

/// Whether another program may hold what was to be moved or replaced: ERROR_ACCESS_DENIED and
/// ERROR_SHARING_VIOLATION on Windows.
fn is_held(e: &io::Error) -> bool {
    cfg!(windows) && matches!(e.raw_os_error(), Some(5 | 32))
}

/// `tmp` renamed over the file `to`, tried again as `while_held` does for `SHORT`: not over a
/// read-only file, which nobody lets go of, and not once Stop is pressed.
pub(crate) fn replace_held(tmp: &Path, to: &Path) -> io::Result<()> {
    let may_pass = |e: &io::Error| is_held(e) && !crate::stop::asked() && !fs::metadata(to).is_ok_and(|m| m.permissions().readonly());
    again_while(may_pass, SHORT, PAUSE, || fs::rename(tmp, to)).or_else(|e| if is_held(&e) { crate::stop::check().and(Err(e)) } else { Err(e) })
}

/// `f`, tried again up to `tries` times, `pause` between them, while its error is one `held` takes.
pub(crate) fn again_while<T>(held: impl Fn(&io::Error) -> bool, tries: u32, pause: std::time::Duration, mut f: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    for _ in 0..tries {
        match f() {
            Err(e) if held(&e) => {
                #[cfg(test)]
                if let Some(f) = ON_HELD.take() {
                    f();
                }
                std::thread::sleep(pause);
            }
            r => return r,
        }
    }
    f()
}

/// `f` on the disk. A Mac's full sync, which some shares and USB disks refuse, falls back to a
/// plain one there.
pub(crate) fn sync_file(f: &fs::File) -> io::Result<()> {
    let r = f.sync_all();
    #[cfg(target_vendor = "apple")]
    if r.as_ref().is_err_and(|e| matches!(e.raw_os_error(), Some(libc::ENOTSUP | libc::ENOTTY | libc::EINVAL))) {
        return f.sync_data();
    }
    r
}

/// The folder `dir` on the disk, so a rename or a new file in it is kept. Unix only (Windows
/// keeps them with the file); a file system that cannot sync a folder is left as it is.
pub(crate) fn sync_dir(dir: &Path) {
    #[cfg(unix)]
    {
        let dir = if dir.as_os_str().is_empty() { Path::new(".") } else { dir };
        let _ = fs::File::open(dir).and_then(|d| d.sync_all());
    }
    #[cfg(not(unix))]
    let _ = dir;
}

/// `to`'s folder, and every folder in `to` when it is one, on the disk: what came out of an
/// archive stays out when the archive is written without it next.
fn sync_tree(to: &Path) {
    sync_dir(to.parent().unwrap_or(Path::new("")));
    if fs::symlink_metadata(to).is_ok_and(|m| m.is_dir()) {
        sync_dir(to);
        for de in fs::read_dir(to).into_iter().flatten().flatten() {
            if de.file_type().is_ok_and(|t| t.is_dir()) {
                sync_tree(&de.path());
            }
        }
    }
}

pub(crate) fn exists(to: &Path) -> io::Error {
    io::Error::new(io::ErrorKind::AlreadyExists, crate::t!("err.exists", "path" => to.display()))
}

/// What a move across disks did when it ended half way (stopped, or failed): the files and
/// folders that went over whole, and the folders it made for them that are not empty.
#[derive(Default, Debug)]
pub(crate) struct Moved {
    pub(crate) done: Vec<(PathBuf, PathBuf)>,
    pub(crate) made: Vec<PathBuf>,
    /// Folders of the original its owner may not write (`0555`), opened to take their files
    /// out: path, device, inode, mode, closed again by `close` where the move left them.
    opened: Vec<(PathBuf, u64, u64, u32)>,
    /// A file with more than one name, by device and inode: where its first name went, that
    /// copy's date, the file's own date and birth time (`birth`), and how many of its names are
    /// to come. Nothing is held open: names outside what is moved never come, and a move holding
    /// their files would run out of open files (#1265).
    #[cfg(unix)]
    linked: std::collections::HashMap<(u64, u64), Linked>,
}

/// What `keep` was refused by the disks of one operation (`refusals_once`): so a share with
/// thousands of small files is not asked, file by file, for what it cannot keep (#1264). By
/// device, as one move may cross mounts.
#[cfg(unix)]
#[derive(Debug, Default)]
struct Refused {
    /// Disks of originals without extended attributes (`listxattr` not supported).
    list: std::collections::HashSet<u64>,
    /// A copy's disk and what of an attribute it keeps none of: a namespace (`user`, `trusted`)
    /// or a whole name (`refusal`).
    set: std::collections::HashSet<(u64, String)>,
    /// A copy's disk and an owner and group this user may not give a copy, nor that group.
    owners: std::collections::HashSet<(u64, u32, u32)>,
}

#[cfg(unix)]
thread_local! {
    /// What the operation under way was refused (`refusals_once`); `None` outside one.
    static REFUSED: std::cell::RefCell<Option<Refused>> = const { std::cell::RefCell::new(None) };
}

#[cfg(all(unix, test))]
thread_local! {
    /// How many times `keep` asked to change an owner, for a test.
    static CHOWNS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// `f`, with what the disks refuse to keep (`keep`) asked once in it however many items it
/// moves.
pub(crate) fn refusals_once<R>(f: impl FnOnce() -> R) -> R {
    #[cfg(unix)]
    {
        struct Reset;
        impl Drop for Reset {
            fn drop(&mut self) {
                REFUSED.set(None);
            }
        }
        if REFUSED.with_borrow(Option::is_some) {
            return f();
        }
        REFUSED.set(Some(Refused::default()));
        let _reset = Reset;
        f()
    }
    #[cfg(not(unix))]
    f()
}

/// An error that says the disk does not do it at all: not supported, or no such call.
#[cfg(unix)]
fn unsupported(e: &io::Error) -> bool {
    e.kind() == io::ErrorKind::Unsupported || e.raw_os_error().is_some_and(|c| c == libc::ENOTSUP || c == libc::EOPNOTSUPP || c == libc::ENOSYS)
}

#[cfg(unix)]
#[derive(Debug)]
struct Linked {
    first: PathBuf,
    copied: Option<std::time::SystemTime>,
    dated: Option<std::time::SystemTime>,
    born: Option<std::time::SystemTime>,
    left: u64,
}

/// At most this many files with other names are remembered by one move; past them a name is
/// copied as a file of its own.
#[cfg(unix)]
const LINKED: usize = 1 << 16;

/// Move `src` to `to` on another disk, file by file: each copied, checked (written to the disk,
/// as long as the original) and only then its original deleted, so every file is in one
/// place at any time. A folder is made under its own name and its original removed once empty.
/// What a rename keeps is kept where the disk and the user's rights allow (#1138): dates (a
/// folder's too), owner and group, extended attributes (ACLs and labels among them), and two
/// names of one file stay one file.
fn move_across(src: &Path, to: &Path, log: &mut Moved) -> io::Result<()> {
    crate::stop::check()?;
    let meta = fs::symlink_metadata(src)?;
    if !meta.is_dir() {
        #[cfg(unix)]
        if linked(src, to, &meta, log)? {
            log.done.push((src.to_path_buf(), to.to_path_buf()));
            return Ok(());
        }
        move_file(src, to, &meta)?;
        // Its other names to come are linked to this copy.
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if meta.is_file() && meta.nlink() > 1 && log.linked.len() < LINKED {
                let copied = fs::symlink_metadata(to).and_then(|c| c.modified()).ok();
                let e = Linked { first: to.to_path_buf(), copied, dated: meta.modified().ok(), born: birth(&meta), left: meta.nlink() - 1 };
                log.linked.insert((meta.dev(), meta.ino()), e);
            }
        }
        log.done.push((src.to_path_buf(), to.to_path_buf()));
        return Ok(());
    }
    // A folder its owner may not write keeps its files in: opened for the move, its own mode
    // given back where the move leaves it (`close`). Not one whose ACL the change would drop or
    // rewrite: it moves only where its files may go without it.
    #[cfg(unix)]
    let opened = {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let mode = meta.permissions().mode();
        let opened = mode & 0o700 != 0o700 && !chmod_changes_acl(src) && fs::set_permissions(src, fs::Permissions::from_mode(mode | 0o700)).is_ok();
        if opened {
            log.opened.push((src.to_path_buf(), meta.dev(), meta.ino(), mode));
        }
        opened
    };
    // For this user alone until its files are in and it has its own mode, below.
    own_dir().create(to)?;
    let made = MadeDir::new(to, meta.clone());
    // The original held from before its files go: its attributes are read through this handle
    // once they are over, never from another folder put at its name meanwhile.
    #[cfg(unix)]
    let from = {
        use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
        fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_DIRECTORY | libc::O_CLOEXEC)
            .open(src)
            .ok()
            .filter(|f| f.metadata().is_ok_and(|n| (n.dev(), n.ino()) == (meta.dev(), meta.ino())))
    };
    #[cfg(target_vendor = "apple")]
    if let (Some(from), Ok((onto, _))) = (&from, made.open()) {
        clear_inherited(from, &onto);
    }
    #[cfg(any(target_os = "freebsd", target_os = "netbsd", target_os = "illumos", target_os = "solaris"))]
    if let Ok((onto, _)) = made.open() {
        clear_handed_down(&onto);
    }
    log.made.push(to.to_path_buf());
    let mark = log.done.len();
    let filled = fs::read_dir(src)
        .and_then(|inside| inside.collect::<io::Result<Vec<_>>>())
        .and_then(|inside| inside.iter().try_for_each(|de| move_across(&de.path(), &to.join(de.file_name()), log)));
    // A move that fails or is stopped half way leaves this folder, with what came over, for
    // undo: still this user's alone (`0700`), so undo can take the files back out and remove it.
    // Not its original's group and other bits: its owner, group and ACLs are carried only once
    // everything in it is over (`keep`), and without them those bits could open it wider than
    // its original.
    #[cfg(unix)]
    if filled.is_err() {
        let _ = made.set(None);
    }
    filled?;
    // Its owner, group, extended attributes, then its own permissions and date once the files
    // are in: a read-only folder would have kept them out, and each file made in it changed its
    // date. Its whole mode, as a rename keeps it; through a handle that is still the folder
    // made, not by its name (#1789, #1883).
    #[cfg(target_vendor = "apple")]
    use std::os::unix::fs::MetadataExt;
    // The folder made, held for its ACL, which comes last (`acl_last`), and that ACL.
    #[cfg(target_vendor = "apple")]
    let (onto, acl) = (made.open().ok().map(|(f, _)| f), from.as_ref().and_then(|f| MacAcl::of(f).ok().flatten()));
    // When it fails its copy may be open wider than it: the original folder stays, for the files to
    // come back to.
    #[cfg(unix)]
    let carried = made.keep_and_set(src, from.as_ref(), opened)?;
    #[cfg(not(unix))]
    let _ = (made, fs::set_permissions(to, meta.permissions()));
    let gone = while_used(IN_USE, || fs::remove_dir(src));
    // An ACL that keeps the original would keep its copy too, which undo removes.
    #[cfg(unix)]
    if let (Err(_), Some((f, had))) = (&gone, &carried) {
        let _ = had.set(f);
    }
    gone?;
    #[cfg(target_vendor = "apple")]
    if let (Some(f), Some(acl)) = (onto, acl) {
        let _ = acl_last(&f, meta.mode(), meta.gid(), |f| acl.set_on(f));
    }
    // Gone over whole: one item, the folder, instead of what is in it.
    log.done.truncate(mark);
    log.made.retain(|m| !m.starts_with(to));
    log.done.push((src.to_path_buf(), to.to_path_buf()));
    Ok(())
}

/// A second name of a file this move took already: made a link to its copy, then the name
/// removed. Its inode is not held, so it may be another file's by now (every other name
/// removed meanwhile): linked only when the copy and the file are unchanged since the copy was
/// made (as long, as dated) and the name is the same file still, by its birth time where it
/// tells (`birth`), else by its bytes. False when it is no such name, or the copy cannot be
/// linked: then it is copied as a file of its own.
#[cfg(unix)]
fn linked(src: &Path, to: &Path, meta: &fs::Metadata, log: &mut Moved) -> io::Result<bool> {
    use std::os::unix::fs::MetadataExt;
    let key = (meta.dev(), meta.ino());
    let Some(e) = log.linked.get(&key) else { return Ok(false) };
    // Never opened when it is no file: a pipe would wait for ever.
    if !meta.is_file() {
        return Ok(false);
    }
    let unchanged = e.copied.is_some()
        && e.dated.is_some()
        && meta.modified().ok() == e.dated
        && fs::symlink_metadata(&e.first).is_ok_and(|c| c.is_file() && c.len() == meta.len() && c.modified().ok() == e.copied);
    let same = unchanged
        && match (e.born, birth(meta)) {
            (Some(a), Some(b)) if a == b => true,
            _ => crate::compare::folders::same_bytes(src, &e.first, &crate::stop::flag()).unwrap_or(false),
        };
    if !same || fs::hard_link(&e.first, to).is_err() {
        return Ok(false);
    }
    if let Err(e) = remove_entry(src) {
        let _ = fs::remove_file(to);
        return Err(e);
    }
    if let Some(e) = log.linked.get_mut(&key) {
        e.left -= 1;
        if e.left == 0 {
            log.linked.remove(&key);
        }
    }
    Ok(true)
}

/// A file's birth time where it tells one file from another: Linux's, which only the kernel
/// sets and leaves out where the disk keeps none. The BSDs and macOS give a constant one on
/// disks without it (NFS, UFS1), and `utimes` sets it back to an older date (UFS2, APFS).
#[cfg(unix)]
fn birth(meta: &fs::Metadata) -> Option<std::time::SystemTime> {
    if cfg!(any(target_os = "linux", target_os = "android")) { meta.created().ok() } else { None }
}

/// What a disk's refusal of the attribute `name` stands for: `user.*` and `trusted.*` by
/// namespace; `security.*`, `system.*` and names without one (macOS `com.apple.…`) by the whole
/// name: a disk may keep `system.posix_acl_access` and refuse `system.nfs4_acl`, or keep
/// `security.capability` and refuse `security.selinux`.
#[cfg(unix)]
fn refusal(name: &std::ffi::OsStr) -> String {
    let n = name.to_string_lossy();
    let ns = n.split('.').next().unwrap_or_default();
    if matches!(ns, "user" | "trusted") { ns.to_string() } else { n.into_owned() }
}

/// Where `keep_on` gives what a rename keeps: a handle (a move's copy before it is named, its
/// folder found to be the one made, or on macOS a link opened as itself), or an `O_PATH` handle
/// on a link itself (Linux, Android, FreeBSD), which takes an owner but no attributes.
#[cfg(unix)]
#[derive(Clone, Copy)]
enum Onto<'a> {
    Handle(&'a fs::File),
    #[cfg_attr(not(any(target_os = "linux", target_os = "android", target_os = "freebsd")), allow(dead_code))]
    Link(&'a fs::File),
}

#[cfg(all(unix, test))]
thread_local! {
    /// A test's disk that takes a change of owner and shows none (CIFS without `setuids`).
    static CHOWN_SHOWS_NONE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// A test's disk that keeps part of an ACL on a folder and does not take it off again.
    static ACL_LOST: std::cell::Cell<Option<fn(&fs::Metadata) -> bool>> = const { std::cell::Cell::new(None) };
}

/// What a rename would have kept of `src` (`meta`, read before it moved), given to its copy
/// `onto`: its owner and group (only root may give a file away; a user keeps a group they are
/// in), then its extended attributes (ACLs and labels among them), each where the disk and the
/// user's rights allow. Read from `from`, the original's open handle; without one (a link, or a
/// folder no longer the one moved) none, and its mode is cut to its owner's. The owner first: a
/// change of owner takes set-user and set-group bits and a file's capabilities away, and an ACL set while the copy still had this
/// user's group would give that group the original's group's rights. A file's or folder's mode
/// is set after this by the caller, which a copy gets while it is still this user's alone
/// (`0600`, `0700`), so attributes go even onto what ends read-only. What the disks refuse is
/// not asked again in that operation (`refusals_once`).
///
/// What the caller's mode must lose (`Cut`) because what bounds it did not come over: the copy
/// shows another group than the original's (a group this user may not give, a disk that keeps
/// none), or the original has an ACL (its group bits are then the ACL's mask) that was not
/// carried (FreeBSD, NetBSD and illumos keep ACLs outside extended attributes; a disk refuses
/// it). So the copy is never wider than its original. For a link the cut is not used.
#[cfg(unix)]
fn keep_on(meta: &fs::Metadata, from: Option<&fs::File>, onto: Onto) -> Cut {
    use std::os::unix::fs::MetadataExt;
    REFUSED.with_borrow_mut(|kept| {
        let mut once = Refused::default();
        let refused = kept.as_mut().unwrap_or(&mut once);
        let Ok(copy) = (match onto {
            Onto::Handle(f) | Onto::Link(f) => f.metadata(),
        }) else {
            return Cut::ToOwner;
        };
        let chown = |uid: Option<u32>, gid: Option<u32>| {
            #[cfg(test)]
            if CHOWN_SHOWS_NONE.get() {
                return Ok(());
            }
            match onto {
                Onto::Handle(f) => std::os::unix::fs::fchown(f, uid, gid),
                Onto::Link(f) => link_chown(f, uid, gid),
            }
        };
        let pair = (copy.dev(), meta.uid(), meta.gid());
        if (copy.uid() != meta.uid() || copy.gid() != meta.gid()) && !refused.owners.contains(&pair) {
            #[cfg(test)]
            CHOWNS.set(CHOWNS.get() + 1);
            let tried = chown(Some(meta.uid()), Some(meta.gid())).or_else(|_| chown(None, Some(meta.gid())));
            // Only "not allowed" stands for the files to come.
            if tried.is_err_and(|e| e.kind() == io::ErrorKind::PermissionDenied) {
                refused.owners.insert(pair);
            }
        }
        let Onto::Handle(f) = onto else { return Cut::Nothing };
        let Some(from) = from else { return Cut::ToOwner };
        let grouped = f.metadata().is_ok_and(|now| now.gid() == meta.gid());
        // An ACL set on a copy of another group would give that group the original's group's
        // rights at once: only once the group came over.
        let acl_came = !refused.list.contains(&meta.dev()) && give_attributes(refused, meta, &copy, from, f, grouped);
        let has_acl = has_acl(from);
        if has_acl && !acl_came {
            // Tried once more by `carry_acl`, once the copy has its mode; only once the group came
            // over, as above.
            if grouped { Cut::Carry } else { Cut::ToOwner }
        } else if !grouped {
            Cut::Group
        } else {
            Cut::Nothing
        }
    })
}

/// What a copy's mode loses because what bounds it did not come over (`keep_on`).
#[cfg(unix)]
#[derive(Clone, Copy, PartialEq, Debug)]
enum Cut {
    Nothing,
    /// Its group did not: group and others get only what both got (`narrowed`).
    Group,
    /// Its original's ACL did not, which may have kept a group or a user out by a deny entry
    /// the bits cannot show: its owner's bits alone.
    ToOwner,
    /// Its original's ACL can only be set after the mode (one that is no extended attribute, on
    /// FreeBSD, NetBSD and illumos; an NFSv4 one on Linux): its owner's bits alone, then the ACL
    /// set through the handles (`carry_acl`), which gives it its original's bits; one that does
    /// not come leaves the owner's.
    Carry,
}

/// `mode` (permission bits, perhaps sticky and set-id ones) less what `cut` takes.
#[cfg(unix)]
fn cut_mode(mode: u32, cut: Cut) -> u32 {
    match cut {
        Cut::Nothing => mode,
        Cut::Group => narrowed(mode),
        Cut::ToOwner | Cut::Carry => mode & !0o077,
    }
}

/// The ACL of the original open as `from` set on its copy `onto` when `cut` says so (`Cut::Carry`),
/// after the copy got its mode: on ZFS a change of mode after it would drop its entries
/// (`aclmode=discard`), an NFSv4 server may rewrite them, and setting it gives the copy the bits
/// the ACL grants. Read again after it is set: a server may take it and keep another. When it
/// does not come, the copy gets the ACL and the mode (its owner's bits alone) it had before, read
/// again too; an error only when it does not show those, as it may then be open wider than its
/// original `src`, which the caller must not remove. The ACL the copy had, for a caller that cannot
/// remove the original: an entry that denies deleting would keep the copy as well.
#[cfg(unix)]
fn carry_acl(src: &Path, from: &fs::File, onto: &fs::File, cut: Cut) -> io::Result<Option<HeldAcl>> {
    let lost = || io::Error::other(crate::t!("err.move_acl", "path" => src.display()));
    #[cfg(test)]
    if ACL_LOST.get().is_some_and(|of| onto.metadata().is_ok_and(|m| of(&m))) {
        return Err(lost());
    }
    if cut != Cut::Carry {
        return Ok(None);
    }
    // Nothing is set where either cannot be read: a disk without such ACLs.
    let (Ok(new), Ok(had)) = (HeldAcl::read(from), HeldAcl::read(onto)) else { return Ok(None) };
    if swap_acl(onto, &new, &had, || HeldAcl::read(onto), |a| a.set(onto)) { Ok(Some(had)) } else { Err(lost()) }
}

/// `carry_acl` for the file `src` (`meta`) moved to `to` (`id`), once it has its name: on ZFS an
/// entry that denies deleting, set earlier, kept the passing name from being taken away, a second
/// name of the copy. Only when its group came over (`keep_on`); a copy its owner may not open stays
/// its owner's alone. Written through to the disk, as the original goes next.
#[cfg(unix)]
fn carry_file_acl(src: &Path, to: &Path, id: &Id, meta: &fs::Metadata) -> io::Result<Option<(fs::File, HeldAcl)>> {
    use std::os::unix::fs::MetadataExt;
    let (Ok(from), Ok(onto)) = (opened_as(src, meta), the_copy(to, id)) else { return Ok(None) };
    if !has_acl(&from) || onto.metadata()?.gid() != meta.gid() {
        return Ok(None);
    }
    let Some(had) = carry_acl(src, &from, &onto, Cut::Carry)? else { return Ok(None) };
    let _ = sync_file(&onto);
    Ok(Some((onto, had)))
}

/// The owner's bits of `onto` as its original's, `meta`, were before the move: an ACL read from a
/// folder opened for the move (`555`, with only a default ACL, on UFS) brings the owner the right to write.
/// Only for a folder that was opened, so never one with an ACL on ZFS or an NFSv4 server
/// (`chmod_changes_acl`): there a change of mode may drop the ACL, and the owner's bits may differ from
/// the original's by right (an entry that names the copy's owner counts into them).
#[cfg(unix)]
fn owner_bits(onto: &fs::File, meta: &fs::Metadata) {
    use std::os::unix::fs::PermissionsExt;
    let own = meta.permissions().mode() & 0o700;
    if let Ok(now) = onto.metadata().map(|m| m.permissions().mode() & 0o7777)
        && now & 0o700 != own
    {
        let _ = onto.set_permissions(fs::Permissions::from_mode(now & !0o700 | own));
    }
}

/// The ACL `new` set on `onto` with `set` and read again with `get`; when it is not there whole,
/// the one it `had` and its mode set again. False when it then shows neither: closed to its
/// owner as far as its mode does.
#[cfg(unix)]
fn swap_acl<A: PartialEq>(onto: &fs::File, new: &A, had: &A, get: impl Fn() -> io::Result<A>, set: impl Fn(&A) -> io::Result<()>) -> bool {
    use std::os::unix::fs::PermissionsExt;
    let mode = || onto.metadata().map(|m| m.permissions().mode() & 0o7777);
    // Nothing set yet: the copy stays as it is.
    let Ok(was) = mode() else { return true };
    let shows = |a: &A| get().is_ok_and(|now| now == *a);
    if set(new).is_ok() && shows(new) {
        return true;
    }
    let _ = set(had);
    if mode().ok() != Some(was) {
        let _ = onto.set_permissions(fs::Permissions::from_mode(was));
    }
    if shows(had) && mode().ok() == Some(was) {
        return true;
    }
    let _ = onto.set_permissions(fs::Permissions::from_mode(was & 0o7700));
    false
}

/// An ACL read from an open file or folder, to set on another; two are the same when their
/// entries are.
#[cfg(any(target_os = "freebsd", target_os = "netbsd"))]
struct HeldAcl(Vec<(libc::c_int, *mut libc::c_void, Vec<u8>)>);

#[cfg(any(target_os = "freebsd", target_os = "netbsd"))]
unsafe extern "C" {
    fn acl_get_fd_np(fd: libc::c_int, kind: libc::c_int) -> *mut libc::c_void;
    fn acl_set_fd_np(fd: libc::c_int, acl: *mut libc::c_void, kind: libc::c_int) -> libc::c_int;
    fn acl_to_text_np(acl: *mut libc::c_void, len: *mut libc::ssize_t, flags: libc::c_int) -> *mut libc::c_char;
    fn acl_free(obj: *mut libc::c_void) -> libc::c_int;
    fn acl_delete_fd_np(fd: libc::c_int, kind: libc::c_int) -> libc::c_int;
    fn acl_from_text(text: *const libc::c_char) -> *mut libc::c_void;
}

#[cfg(any(target_os = "freebsd", target_os = "netbsd"))]
impl HeldAcl {
    const DEFAULT: libc::c_int = 3;
    const NFS4: libc::c_int = 4;

    /// An NFSv4 one (ZFS), else a POSIX.1e one (UFS) after, for a folder, its default one (what
    /// is made in it gets).
    fn read(f: &fs::File) -> io::Result<Self> {
        const ACCESS: libc::c_int = 2;
        let mut held = HeldAcl(Vec::new());
        if held.add(f, Self::NFS4).is_err() {
            if f.metadata()?.is_dir() {
                held.add(f, Self::DEFAULT)?;
            }
            held.add(f, ACCESS)?;
        }
        Ok(held)
    }

    fn add(&mut self, f: &fs::File, kind: libc::c_int) -> io::Result<()> {
        use std::os::fd::AsRawFd;
        const ACL_TEXT_NUMERIC_IDS: libc::c_int = 0x02;
        // SAFETY: an open handle and an ACL type; the ACL got is freed on drop, its text here.
        unsafe {
            let acl = acl_get_fd_np(f.as_raw_fd(), kind);
            if acl.is_null() {
                return Err(io::Error::last_os_error());
            }
            self.0.push((kind, acl, Vec::new()));
            let text = acl_to_text_np(acl, std::ptr::null_mut(), ACL_TEXT_NUMERIC_IDS);
            if text.is_null() {
                let e = io::Error::last_os_error();
                self.0.pop();
                acl_free(acl);
                return Err(e);
            }
            self.0.last_mut().expect("pushed").2 = std::ffi::CStr::from_ptr(text).to_bytes().to_vec();
            acl_free(text.cast());
        }
        Ok(())
    }

    /// The NFSv4 ACL of `f` replaced by its owner's rights alone; an error where there are none (UFS).
    fn clear(f: &fs::File) -> io::Result<()> {
        Self::set_text(f, OWNER_ALONE)
    }

    /// The NFSv4 ACL written in `text` given to `f`.
    fn set_text(f: &fs::File, text: &std::ffi::CStr) -> io::Result<()> {
        // SAFETY: a NUL-ended text; the ACL it gives is freed on drop.
        let acl = unsafe { acl_from_text(text.as_ptr()) };
        if acl.is_null() { Err(io::Error::last_os_error()) } else { HeldAcl(vec![(Self::NFS4, acl, Vec::new())]).set(f) }
    }

    /// `nfs4_handed_down`, of an NFSv4 ACL.
    fn handed_down(&self, mode: u32, dir: bool) -> Option<std::ffi::CString> {
        let [(Self::NFS4, _, text)] = &self.0[..] else { return None };
        nfs4_handed_down(&String::from_utf8_lossy(text), mode, dir)
    }

    /// `nfs4_lets_none_in`, of an NFSv4 ACL.
    fn lets_none_in(&self) -> bool {
        matches!(&self.0[..], [(Self::NFS4, _, text)] if nfs4_lets_none_in(&String::from_utf8_lossy(text)))
    }

    /// Whether a folder's default ACL has entries.
    fn has_default(&self) -> bool {
        self.0.iter().any(|(kind, _, text)| *kind == Self::DEFAULT && !text.is_empty())
    }

    fn set(&self, f: &fs::File) -> io::Result<()> {
        use std::os::fd::AsRawFd;
        for (kind, acl, text) in &self.0 {
            // No default ACL is an empty one, which the system refuses to set (`EINVAL`): any
            // there is taken off. Whether that held is seen when it is read again.
            if *kind == Self::DEFAULT && text.is_empty() {
                // SAFETY: an open handle and an ACL type.
                unsafe { acl_delete_fd_np(f.as_raw_fd(), *kind) };
                continue;
            }
            // SAFETY: an open handle, an ACL held by `self` and its type.
            if unsafe { acl_set_fd_np(f.as_raw_fd(), *acl, *kind) } != 0 {
                return Err(io::Error::last_os_error());
            }
        }
        Ok(())
    }
}

#[cfg(any(target_os = "freebsd", target_os = "netbsd"))]
impl PartialEq for HeldAcl {
    fn eq(&self, other: &Self) -> bool {
        self.0.iter().map(|a| (a.0, &a.2)).eq(other.0.iter().map(|a| (a.0, &a.2)))
    }
}

#[cfg(any(target_os = "freebsd", target_os = "netbsd"))]
impl Drop for HeldAcl {
    fn drop(&mut self) {
        for (_, acl, _) in &self.0 {
            // SAFETY: got in `add`, freed once.
            unsafe { acl_free(*acl) };
        }
    }
}

/// An ACL read from an open file or folder, to set on another: an NFSv4 one (ZFS) or a
/// POSIX-draft one (UFS, default entries in it). The system turns one into the other on a disk
/// of the other kind, which then reads differently, so it counts as one that did not come.
#[cfg(any(target_os = "illumos", target_os = "solaris"))]
struct HeldAcl(*mut libc::c_void, Vec<u8>);

#[cfg(any(target_os = "illumos", target_os = "solaris"))]
#[link(name = "sec")]
unsafe extern "C" {
    fn facl_get(fd: libc::c_int, flag: libc::c_int, aclp: *mut *mut libc::c_void) -> libc::c_int;
    fn facl_set(fd: libc::c_int, acl: *mut libc::c_void) -> libc::c_int;
    fn acl_totext(acl: *mut libc::c_void, flags: libc::c_int) -> *mut libc::c_char;
    fn acl_fromtext(text: *const libc::c_char, aclp: *mut *mut libc::c_void) -> libc::c_int;
    fn acl_free(acl: *mut libc::c_void);
}

#[cfg(any(target_os = "illumos", target_os = "solaris"))]
impl HeldAcl {
    fn read(f: &fs::File) -> io::Result<Self> {
        use std::os::fd::AsRawFd;
        /// Rights and flags as letters, as `ls -V` shows them, and ids as numbers, not looked up.
        const SHORT: libc::c_int = 0x2 | 0x4;
        let mut acl = std::ptr::null_mut();
        // SAFETY: an open handle and a place for the ACL got, freed on drop; its text freed here.
        unsafe {
            if facl_get(f.as_raw_fd(), 0, &mut acl) != 0 || acl.is_null() {
                return Err(io::Error::last_os_error());
            }
            let mut held = HeldAcl(acl, Vec::new());
            let text = acl_totext(acl, SHORT);
            if text.is_null() {
                return Err(io::Error::last_os_error());
            }
            held.1 = std::ffi::CStr::from_ptr(text).to_bytes().to_vec();
            libc::free(text.cast());
            Ok(held)
        }
    }

    /// The ACL of `f` on ZFS replaced by its owner's rights alone.
    fn clear(f: &fs::File) -> io::Result<()> {
        Self::set_text(f, OWNER_ALONE)
    }

    /// `nfs4_handed_down`, of an NFSv4 ACL.
    fn handed_down(&self, mode: u32, dir: bool) -> Option<std::ffi::CString> {
        nfs4_handed_down(&String::from_utf8_lossy(&self.1), mode, dir)
    }

    /// The NFSv4 ACL written in `text` given to `f`.
    fn set_text(f: &fs::File, text: &std::ffi::CStr) -> io::Result<()> {
        let mut acl = std::ptr::null_mut();
        // SAFETY: a NUL-ended text and a place for the ACL it gives, freed on drop.
        if unsafe { acl_fromtext(text.as_ptr(), &mut acl) } != 0 || acl.is_null() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        HeldAcl(acl, Vec::new()).set(f)
    }

    /// `nfs4_lets_none_in`, of an NFSv4 ACL.
    fn lets_none_in(&self) -> bool {
        nfs4_lets_none_in(&String::from_utf8_lossy(&self.1))
    }

    fn set(&self, f: &fs::File) -> io::Result<()> {
        use std::os::fd::AsRawFd;
        // SAFETY: an open handle and the ACL held by `self`.
        if unsafe { facl_set(f.as_raw_fd(), self.0) } == 0 { Ok(()) } else { Err(io::Error::last_os_error()) }
    }
}

#[cfg(any(target_os = "illumos", target_os = "solaris"))]
impl PartialEq for HeldAcl {
    fn eq(&self, other: &Self) -> bool {
        self.1 == other.1
    }
}

#[cfg(any(target_os = "illumos", target_os = "solaris"))]
impl Drop for HeldAcl {
    fn drop(&mut self) {
        // SAFETY: got in `read`, freed once.
        unsafe { acl_free(self.0) };
    }
}

/// An NFSv4 ACL of its owner's rights alone, as text.
#[cfg(any(target_os = "freebsd", target_os = "netbsd", target_os = "illumos", target_os = "solaris"))]
const OWNER_ALONE: &std::ffi::CStr = c"owner@:rwxpdDaARWcCos:-------:allow";

/// Whether the NFSv4 ACL of a folder, as text in short form (an entry a line or parted by commas,
/// each `who:rights:flags:allow`), lets no one but its owner put anything in it: no other entry
/// allows adding files or folders, or changing its ACL or owner, but one only handed down (`i`).
/// False for one that is no such ACL (UFS).
#[cfg(any(test, target_os = "freebsd", target_os = "netbsd", target_os = "illumos", target_os = "solaris"))]
fn nfs4_lets_none_in(text: &str) -> bool {
    let mut entries = text.split(['\n', ',']).map(str::trim).filter(|e| !e.is_empty() && !e.starts_with('#')).peekable();
    entries.peek().is_some()
        && entries.all(|e| {
            let mut from_end = e.rsplitn(4, ':');
            let (Some(kind), Some(flags), Some(rights), Some(who)) = (from_end.next(), from_end.next(), from_end.next(), from_end.next()) else { return false };
            match kind {
                "deny" => true,
                "allow" => who == "owner@" || flags.contains('i') || !rights.contains(['w', 'p', 'C', 'o']),
                _ => false,
            }
        })
}

/// The entries of the NFSv4 ACL `text` that came from the folder above (`I`), then `mode`'s
/// permission bits as entries, in the form ZFS gives them itself; `None` when none came from there.
#[cfg(any(test, target_os = "freebsd", target_os = "netbsd", target_os = "illumos", target_os = "solaris"))]
fn nfs4_handed_down(text: &str, mode: u32, dir: bool) -> Option<std::ffi::CString> {
    let from_above = |e: &&str| e.rsplit(':').nth(1).is_some_and(|flags| flags.contains('I'));
    let from_above: Vec<String> = text.split(['\n', ',']).map(str::trim).filter(from_above).map(str::to_string).collect();
    if from_above.is_empty() {
        return None;
    }
    let rights = |bits: u32, rest: &str| {
        let on = |bit, c| if bits & bit != 0 { c } else { '-' };
        let child = if dir { on(2, 'D') } else { '-' };
        format!("{}{}{}{}-{child}{rest}", on(4, 'r'), on(2, 'w'), on(1, 'x'), on(2, 'p'))
    };
    let (owner, group, others) = (mode >> 6 & 7, mode >> 3 & 7, mode & 7);
    // What a later entry would let in, and the bits do not, is denied before all; the owner, whom
    // the group's refusal may hit too, is let in before that.
    let first = [("owner@", owner & others & !group, "allow"), ("owner@", (group | others) & !owner, "deny"), ("group@", others & !group, "deny")];
    let mut entries: Vec<String> = first.iter().filter(|(_, bits, _)| *bits != 0).map(|(who, bits, kind)| format!("{who}:{}:-------:{kind}", rights(*bits, "--------"))).collect();
    entries.extend(from_above);
    for (who, bits, rest) in [("owner@", owner, "aARWcCos"), ("group@", group, "a-R-c--s"), ("everyone@", others, "a-R-c--s")] {
        entries.push(format!("{who}:{}:-------:allow", rights(bits, rest)));
    }
    std::ffi::CString::new(entries.join(if cfg!(any(target_os = "illumos", target_os = "solaris")) { "," } else { "\n" })).ok()
}

/// An NFSv4 client's ACL (`system.nfs4_acl`) read from an open file or folder, to set on another.
/// A POSIX one came before the mode (`give_attributes`) or not at all; so does every ACL on
/// systems not named here (macOS), or there are none (OpenBSD).
#[cfg(all(unix, not(any(target_os = "freebsd", target_os = "netbsd", target_os = "illumos", target_os = "solaris"))))]
#[derive(PartialEq)]
struct HeldAcl(Vec<u8>);

#[cfg(all(unix, not(any(target_os = "freebsd", target_os = "netbsd", target_os = "illumos", target_os = "solaris"))))]
impl HeldAcl {
    fn read(f: &fs::File) -> io::Result<Self> {
        use xattr::FileExt;
        if !cfg!(any(target_os = "linux", target_os = "android")) {
            return Err(io::ErrorKind::Unsupported.into());
        }
        Ok(HeldAcl(f.get_xattr("system.nfs4_acl")?.ok_or(io::ErrorKind::Unsupported)?))
    }

    fn set(&self, f: &fs::File) -> io::Result<()> {
        xattr::FileExt::set_xattr(f, "system.nfs4_acl", &self.0)
    }
}

/// Whether the original open as `from` has an ACL beyond its mode; not knowing counts as one.
/// On Linux asked of the handle itself, which needs no /proc: a POSIX ACL, else an NFSv4 mount's
/// (`nfs4_more`); some kernels answer for a POSIX ACL there that the file has none. On FreeBSD and
/// NetBSD a folder's default ACL counts too.
#[cfg(unix)]
fn has_acl(from: &fs::File) -> bool {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        use xattr::FileExt;
        match from.get_xattr("system.posix_acl_access") {
            Ok(Some(_)) => true,
            Err(e) if !unsupported(&e) => true,
            _ => nfs4_more(from.get_xattr("system.nfs4_acl"), from.metadata()),
        }
    }
    #[cfg(target_vendor = "apple")]
    {
        !matches!(MacAcl::of(from), Ok(None))
    }
    #[cfg(not(any(target_os = "linux", target_os = "android", target_vendor = "apple")))]
    {
        #[cfg(any(target_os = "freebsd", target_os = "netbsd"))]
        if from.metadata().is_ok_and(|m| m.is_dir()) && HeldAcl::read(from).is_ok_and(|a| a.has_default()) {
            return true;
        }
        acl_fd(std::os::fd::AsRawFd::as_raw_fd(from))
    }
}

/// Whether a change of its mode may drop or rewrite the ACL of the folder at `p`: one of ZFS or
/// UFS, or an NFSv4 server's. Linux's POSIX ones only take the owner's bits, which come back.
#[cfg(unix)]
fn chmod_changes_acl(p: &Path) -> bool {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    return nfs4_more(xattr::get(p, "system.nfs4_acl"), fs::symlink_metadata(p));
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    acl(p)
}

/// Whether what a file or folder answered for its NFSv4 ACL (`system.nfs4_acl`) says more than
/// its mode, `meta`'s (`nfs4_trivial`, #1923); an error of either counts as more, but that the
/// disk has no such ACLs.
#[cfg(any(target_os = "linux", target_os = "android"))]
fn nfs4_more(acl: io::Result<Option<Vec<u8>>>, meta: io::Result<fs::Metadata>) -> bool {
    match acl {
        Ok(Some(v)) => meta.map_or(true, |m| !nfs4_trivial(&v, std::os::unix::fs::MetadataExt::mode(&m))),
        Ok(None) => false,
        Err(e) => !unsupported(&e),
    }
}

/// Whether an NFSv4 ACL as Linux's client shows it (`system.nfs4_acl`: XDR, a count, then each
/// entry's type, flags, access mask and who) is the mode `mode` alone: only entries that allow,
/// for `OWNER@`, `GROUP@` and `EVERYONE@`, none for what is made in a folder, whose read, write
/// and execute are the mode's. Writing counts only with what the mode's `w` also gives: appending,
/// and in a folder deleting; an ACL without those is narrower than its mode. Rights beyond these
/// (the ACL's own) only make the copy narrower. Anything else, a deny entry or a named user among it, or bytes not read whole,
/// is more.
#[cfg(any(target_os = "linux", target_os = "android"))]
fn nfs4_trivial(v: &[u8], mode: u32) -> bool {
    fn word(v: &[u8], at: &mut usize) -> Option<u32> {
        let w = v.get(*at..at.checked_add(4)?)?;
        *at += 4;
        Some(u32::from_be_bytes(w.try_into().ok()?))
    }
    // ACE4_ACCESS_ALLOWED_ACE_TYPE; flags ACE4_IDENTIFIER_GROUP and ACE4_INHERITED_ACE; masks
    // ACE4_READ_DATA, ACE4_WRITE_DATA and ACE4_EXECUTE; with writing ACE4_APPEND_DATA and in a
    // folder ACE4_DELETE_CHILD.
    const ALLOW: u32 = 0;
    const PLAIN: u32 = 0x40 | 0x80;
    let writes = if mode & 0o170000 == 0o040000 { 0x2 | 0x4 | 0x40 } else { 0x2 | 0x4 };
    let parse = || -> Option<bool> {
        let mut at = 0;
        let mut got = [0u32; 3];
        for _ in 0..word(v, &mut at)? {
            let (kind, flags, mask, len) = (word(v, &mut at)?, word(v, &mut at)?, word(v, &mut at)?, word(v, &mut at)? as usize);
            let who = v.get(at..at.checked_add(len)?)?;
            at = at.checked_add(len.div_ceil(4) * 4)?;
            if kind != ALLOW || flags & !PLAIN != 0 || mask & 0x2 != 0 && mask & writes != writes {
                return Some(false);
            }
            let i = match who {
                b"OWNER@" => 0,
                b"GROUP@" => 1,
                b"EVERYONE@" => 2,
                _ => return Some(false),
            };
            got[i] |= u32::from(mask & 0x1 != 0) << 2 | u32::from(mask & 0x2 != 0) << 1 | u32::from(mask & 0x20 != 0);
        }
        Some(at == v.len() && got == [mode >> 6 & 7, mode >> 3 & 7, mode & 7])
    };
    parse().unwrap_or(false)
}

/// A moved file's or folder's ACL on macOS (`set` gives it to the copy open as `onto`), then the
/// rest of its original's permission bits (`mode`, less what another group than `gid` must not get), which `keep_on` cut to the owner's: only once
/// the ACL is there, as it may keep out a user the bits let in. Last of all, once the original is
/// gone: an entry such as `deny delete` would keep the copy from getting its name, and from being
/// taken away when the move fails. A copy whose ACL does not come, or
/// whose ACL then refuses the change of mode, keeps its owner's bits alone.
#[cfg(any(target_vendor = "apple", all(unix, test)))]
fn acl_last(onto: &fs::File, mode: u32, gid: u32, set: impl FnOnce(&fs::File) -> io::Result<()>) -> io::Result<()> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    set(onto)?;
    let now = onto.metadata()?;
    let bits = cut_mode(mode & 0o777, if now.gid() == gid { Cut::Nothing } else { Cut::Group });
    onto.set_permissions(fs::Permissions::from_mode(now.mode() & 0o7000 | bits))
}

/// What a file's copy gets on macOS only once it has its name: the entries it inherited from the
/// folder it was made in, and a plain copy's from its original. An entry such as `deny delete` set
/// earlier would keep the passing name from being taken away, which then stayed as a second name of
/// the copy. Until then the copy is its owner's alone. A move's from its original comes later still,
/// once that is gone (`acl_last` in `move_file`). Nothing on other systems.
#[derive(Default)]
struct Late {
    #[cfg(target_vendor = "apple")]
    inherited: Option<MacAcl>,
    #[cfg(target_vendor = "apple")]
    originals: bool,
}

#[cfg(not(target_vendor = "apple"))]
impl Late {
    fn of(_: &fs::File, _: &fs::File, _: bool) -> Self {
        Late {}
    }

    #[cfg(unix)]
    fn cut(&self, cut: Cut) -> Cut {
        cut
    }

    fn give(&self, _: &Path, _: &Path, _: &Id, _: &fs::Metadata, _: bool) {}
}

#[cfg(target_vendor = "apple")]
impl Late {
    /// For the still empty copy `onto`, whose inherited entries are taken away.
    fn of(from: &fs::File, onto: &fs::File, moving: bool) -> Self {
        let own = has_acl(from);
        let inherited = MacAcl::of(onto).ok().flatten();
        if own || inherited.is_some() {
            let _ = MacAcl::clear(onto);
        }
        // A move's original brings its own ACL whole, instead of what is inherited.
        Late { inherited: inherited.filter(|_| !(own && moving)), originals: own && !moving }
    }

    fn cut(&self, cut: Cut) -> Cut {
        if self.inherited.is_some() || self.originals { Cut::ToOwner } else { cut }
    }

    /// The ACL, then the permission bits, given to the copy `id` at `to`. One that cannot be set
    /// leaves the copy its owner's alone; a disk that keeps none does not.
    fn give(&self, src: &Path, to: &Path, id: &Id, meta: &fs::Metadata, moving: bool) {
        use std::os::{fd::AsRawFd, unix::fs::MetadataExt};
        if self.inherited.is_none() && !self.originals {
            return;
        }
        let _ = (|| {
            let onto = the_copy(to, id)?;
            // A plain copy has this user's group and all its original's bits.
            let gid = if moving { meta.gid() } else { onto.metadata()?.gid() };
            acl_last(&onto, meta.mode(), gid, |onto| {
                if let Some(acl) = &self.inherited {
                    acl.give(onto)?;
                }
                // SAFETY: an open handle and a name `fpathconf` knows; 0 says the disk keeps no ACLs.
                if self.originals && unsafe { libc::fpathconf(onto.as_raw_fd(), libc::_PC_EXTENDED_SECURITY_NP) } != 0 {
                    let from = opened_as(src, meta)?;
                    let own = MacAcl::of(&from)?.map_or_else(Vec::new, |a| a.own());
                    // The system's own way: the original's own entries, then those `onto` inherited.
                    // It says nothing of an ACL it could not set, so that is looked at after it.
                    // SAFETY: two open handles, and no state.
                    if unsafe { libc::fcopyfile(from.as_raw_fd(), onto.as_raw_fd(), std::ptr::null_mut(), libc::COPYFILE_ACL) } != 0 {
                        return Err(io::Error::last_os_error());
                    }
                    let now = MacAcl::of(onto)?.map_or_else(Vec::new, |a| a.own());
                    if now != own {
                        return Err(io::ErrorKind::Unsupported.into());
                    }
                }
                Ok(())
            })
        })();
    }
}

/// What the folder a move's copy `onto` was made in gave it (entries it inherits) taken away while
/// it is empty, when its original has an ACL, which replaces that in the end (`acl_last`) and may
/// keep out a user those entries let in.
#[cfg(target_vendor = "apple")]
fn clear_inherited(from: &fs::File, onto: &fs::File) {
    if has_acl(from) {
        let _ = MacAcl::clear(onto);
    }
}

/// The copy `id` a copy or a move made at `to`, opened: only while that very file, of the same
/// owner, stands there.
#[cfg(unix)]
fn the_copy(to: &Path, id: &Id) -> io::Result<fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    let f = fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(to)?;
    let now = id_of(&f)?;
    if (now.file, now.owner) == (id.file, id.owner) { Ok(f) } else { Err(exists(to)) }
}

/// An ACL of macOS, which is no extended attribute and leaves the permission bits as they are.
#[cfg(target_vendor = "apple")]
struct MacAcl(*mut libc::c_void);

#[cfg(target_vendor = "apple")]
unsafe extern "C" {
    fn acl_get_fd_np(fd: libc::c_int, kind: libc::c_int) -> *mut libc::c_void;
    fn acl_set_fd_np(fd: libc::c_int, acl: *mut libc::c_void, kind: libc::c_int) -> libc::c_int;
    fn acl_free(obj: *mut libc::c_void) -> libc::c_int;
    fn acl_init(count: libc::c_int) -> *mut libc::c_void;
    fn acl_get_entry(acl: *mut libc::c_void, which: libc::c_int, entry: *mut *mut libc::c_void) -> libc::c_int;
    fn acl_to_text(acl: *mut libc::c_void, len: *mut libc::ssize_t) -> *mut libc::c_char;
    fn acl_get_flagset_np(entry: *mut libc::c_void, flags: *mut *mut libc::c_void) -> libc::c_int;
    fn acl_add_flag_np(flags: *mut libc::c_void, flag: libc::c_int) -> libc::c_int;
}

#[cfg(target_vendor = "apple")]
impl MacAcl {
    /// `ACL_TYPE_EXTENDED`, the one kind macOS has.
    const KIND: libc::c_int = 0x100;

    /// The ACL of the open `f`; `None` when it has none or an empty one, or its disk keeps none.
    fn of(f: &fs::File) -> io::Result<Option<MacAcl>> {
        // SAFETY: an open handle and an ACL type.
        let acl = unsafe { acl_get_fd_np(std::os::fd::AsRawFd::as_raw_fd(f), Self::KIND) };
        if acl.is_null() {
            let e = io::Error::last_os_error();
            return if e.kind() == io::ErrorKind::NotFound || unsupported(&e) { Ok(None) } else { Err(e) };
        }
        let acl = MacAcl(acl);
        let mut entry = std::ptr::null_mut();
        // SAFETY: the ACL just got and a place for its first entry (`ACL_FIRST_ENTRY`, 0).
        let any = unsafe { acl_get_entry(acl.0, 0, &mut entry) } == 0;
        Ok(any.then_some(acl))
    }

    fn give(&self, onto: &fs::File) -> io::Result<()> {
        // SAFETY: an open handle, an ACL not freed yet, and its type.
        let r = unsafe { acl_set_fd_np(std::os::fd::AsRawFd::as_raw_fd(onto), self.0, Self::KIND) };
        if r == 0 { Ok(()) } else { Err(io::Error::last_os_error()) }
    }

    /// The open `f` left with no entries.
    fn clear(f: &fs::File) -> io::Result<()> {
        // SAFETY: room for one entry, none in it; freed by `Drop`.
        let empty = unsafe { acl_init(1) };
        if empty.is_null() {
            return Err(io::Error::last_os_error());
        }
        MacAcl(empty).give(f)
    }

    /// Set on the open `onto`, and read again: a disk that keeps none, or a server that keeps
    /// another, has refused it, and what it kept is cleared.
    fn set_on(&self, onto: &fs::File) -> io::Result<()> {
        self.give(onto)?;
        let want = self.text();
        if want.is_some() && Self::of(onto)?.and_then(|a| a.text()) == want {
            return Ok(());
        }
        let _ = Self::clear(onto);
        Err(io::ErrorKind::Unsupported.into())
    }

    /// Its entries made to count only for what is made in the folder that has them, not for itself.
    fn only_hand_down(&self) -> io::Result<()> {
        // `ACL_FIRST_ENTRY`, then `ACL_NEXT_ENTRY`; past the last one the call fails.
        let (mut which, mut entry, mut flags) = (0, std::ptr::null_mut(), std::ptr::null_mut());
        // SAFETY: an ACL not freed yet, its entry just got, and the flags inside that entry.
        unsafe {
            while acl_get_entry(self.0, which, &mut entry) == 0 {
                // `ACL_ENTRY_ONLY_INHERIT`
                if acl_get_flagset_np(entry, &mut flags) != 0 || acl_add_flag_np(flags, 1 << 8) != 0 {
                    return Err(io::Error::last_os_error());
                }
                which = -1;
            }
        }
        Ok(())
    }

    /// Whether an entry allows someone something on the folder itself.
    fn lets_in(&self) -> bool {
        self.any(|flags| !flags.contains(&"deny") && !flags.contains(&"only_inherit"))
    }

    /// Whether an entry denies something.
    fn denies(&self) -> bool {
        self.any(|flags| flags.contains(&"deny"))
    }

    /// Whether `is` takes one of its entries, by its kind and flags (`allow`, `inherited` …). One
    /// whose words cannot be had counts.
    fn any(&self, is: impl Fn(&[&str]) -> bool) -> bool {
        let Some(text) = self.text() else { return true };
        String::from_utf8_lossy(&text).lines().skip(1).any(|l| l.split(':').nth(4).is_none_or(|f| is(&f.split(',').collect::<Vec<_>>())))
    }

    /// Its own entries in words, without those it inherited (`…:deny,inherited:read`).
    fn own(&self) -> Vec<String> {
        let text = String::from_utf8_lossy(&self.text().unwrap_or_default()).into_owned();
        text.lines().skip(1).filter(|l| !l.split(':').nth(4).is_some_and(|f| f.split(',').any(|f| f == "inherited"))).map(str::to_string).collect()
    }

    /// Its entries in words, the same for the same ACL.
    fn text(&self) -> Option<Vec<u8>> {
        // SAFETY: an ACL not freed yet; the text is copied, then freed once.
        unsafe {
            let t = acl_to_text(self.0, std::ptr::null_mut());
            (!t.is_null()).then(|| {
                let v = std::ffi::CStr::from_ptr(t).to_bytes().to_vec();
                acl_free(t.cast());
                v
            })
        }
    }
}

#[cfg(target_vendor = "apple")]
impl Drop for MacAcl {
    fn drop(&mut self) {
        // SAFETY: the ACL `of` got, freed once.
        unsafe { acl_free(self.0) };
    }
}

/// `keep_on`'s extended attributes of the original (`meta`), read from its handle `from` and set
/// through the copy's handle `onto` (`copy` its metadata); what the disks refuse noted in
/// `refused`. ACLs (`system.posix_acl_*`, `system.richacl`) only when `acl` (the group came over);
/// an NFSv4 client's `system.nfs4_*` never, as the mode set next may change it (`carry_acl`).
/// Whether its POSIX ACL (`system.posix_acl_access`) was set.
#[cfg(unix)]
fn give_attributes(refused: &mut Refused, meta: &fs::Metadata, copy: &fs::Metadata, from: &fs::File, onto: &fs::File, acl: bool) -> bool {
    use std::os::unix::fs::MetadataExt;
    use xattr::FileExt;
    let names = from.list_xattr();
    let mut acl_set = false;
    match names {
        Err(e) if unsupported(&e) => {
            refused.list.insert(meta.dev());
        }
        Err(_) => {}
        Ok(names) => {
            // ACLs last: one set gives the copy its mode at once, and a read-only one would take
            // no `user.*` attribute after it.
            let is_acl = |n: &std::ffi::OsStr| n.as_encoded_bytes().starts_with(b"system.posix_acl_") || n == "system.richacl";
            let (acls, rest): (Vec<_>, Vec<_>) = names.filter(|n| !n.as_encoded_bytes().starts_with(b"system.nfs4_")).partition(|n| is_acl(n));
            for n in rest.into_iter().chain(acls.into_iter().filter(|_| acl)) {
                let space = (copy.dev(), refusal(&n));
                if refused.set.contains(&space) {
                    continue;
                }
                let Ok(Some(v)) = from.get_xattr(&n) else { continue };
                match onto.set_xattr(&n, &v) {
                    Ok(()) => acl_set |= n == "system.posix_acl_access",
                    Err(e) if unsupported(&e) => {
                        refused.set.insert(space);
                    }
                    Err(_) => {}
                }
            }
        }
    }
    acl_set
}

/// The link held by the `O_PATH` handle `f` given an owner and group, the link itself, never
/// what it leads to (`fchownat` with an empty name).
#[cfg(any(target_os = "linux", target_os = "android", target_os = "freebsd"))]
fn link_chown(f: &fs::File, uid: Option<u32>, gid: Option<u32>) -> io::Result<()> {
    use std::os::fd::AsRawFd;
    let id = |v: Option<u32>| v.unwrap_or(u32::MAX) as libc::uid_t;
    // SAFETY: an open handle, an empty NUL-ended name, and ids (-1: left as it is).
    let r = unsafe { libc::fchownat(f.as_raw_fd(), c"".as_ptr(), id(uid), id(gid) as libc::gid_t, libc::AT_EMPTY_PATH | libc::AT_SYMLINK_NOFOLLOW) };
    if r == 0 { Ok(()) } else { Err(io::Error::last_os_error()) }
}

#[cfg(all(unix, not(any(target_os = "linux", target_os = "android", target_os = "freebsd"))))]
fn link_chown(_: &fs::File, _: Option<u32>, _: Option<u32>) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}

/// What a rename keeps of a link a move made at `to` (`meta` its original's): given through a
/// handle on the link itself, opened without following it and found to be a link, never by its
/// name, which another user may have swapped meanwhile for a second name of another file. Its
/// owner and group on Linux, Android and FreeBSD (`O_PATH`) and macOS (`O_SYMLINK`); no extended
/// attributes. Elsewhere (NetBSD, OpenBSD, illumos) no handle reaches a link: it keeps the owner
/// the move gave it.
#[cfg(unix)]
fn keep_link(meta: &fs::Metadata, to: &Path) {
    #[cfg(any(target_os = "linux", target_os = "android", target_os = "freebsd", target_vendor = "apple"))]
    use std::os::unix::fs::OpenOptionsExt;
    #[cfg(any(target_os = "linux", target_os = "android", target_os = "freebsd"))]
    let (flags, link) = (libc::O_PATH | libc::O_NOFOLLOW, true);
    // Never waiting on a pipe another user put at the name.
    #[cfg(target_vendor = "apple")]
    let (flags, link) = (libc::O_SYMLINK | libc::O_NONBLOCK, false);
    #[cfg(not(any(target_os = "linux", target_os = "android", target_os = "freebsd", target_vendor = "apple")))]
    let _ = (meta, to);
    #[cfg(any(target_os = "linux", target_os = "android", target_os = "freebsd", target_vendor = "apple"))]
    if let Ok(f) = fs::OpenOptions::new().read(true).custom_flags(flags | libc::O_CLOEXEC).open(to)
        && f.metadata().is_ok_and(|m| m.file_type().is_symlink())
    {
        let _ = keep_on(meta, None, if link { Onto::Link(&f) } else { Onto::Handle(&f) });
    }
}

/// A move that ends by a panic still gives the folders it opened their own mode.
impl Drop for Moved {
    fn drop(&mut self) {
        close(self);
    }
}

/// The folders `log` opened, given their own mode again where the move left them (it failed,
/// or was stopped): still the same folder, never one made under its name since.
pub(crate) fn close(log: &mut Moved) {
    #[cfg(unix)]
    for (p, dev, ino, mode) in log.opened.drain(..).rev() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        if fs::symlink_metadata(&p).is_ok_and(|m| m.is_dir() && m.dev() == dev && m.ino() == ino) {
            let _ = fs::set_permissions(&p, fs::Permissions::from_mode(mode));
        }
    }
    #[cfg(not(unix))]
    log.opened.clear();
}

/// What `move_across` moved before it failed, back where it came from, the last first, and not
/// stopped by Stop. False when some of it could not go back: that stays in `log.done`.
fn put_back(log: &mut Moved) -> bool {
    let mut left = Vec::new();
    // Two names that went over as one file come back as one (`linked`, kept across the steps).
    #[cfg(unix)]
    let mut links = std::collections::HashMap::new();
    crate::stop::during(&Default::default(), || {
        while let Some((from, to)) = log.done.pop() {
            let mut again = Moved::default();
            #[cfg(unix)]
            std::mem::swap(&mut again.linked, &mut links);
            if move_across(&to, &from, &mut again).is_err() {
                for m in again.made.iter().rev() {
                    let _ = fs::remove_dir(m);
                }
                left.push((from, to));
            }
            close(&mut again);
            #[cfg(unix)]
            std::mem::swap(&mut again.linked, &mut links);
        }
    });
    left.reverse();
    let all = left.is_empty();
    log.done = left;
    all
}

/// One file (or link) of `move_across`. When anything fails, the original stays and the copy
/// goes.
fn move_file(src: &Path, to: &Path, before: &fs::Metadata) -> io::Result<()> {
    #[cfg(target_vendor = "apple")]
    let acl = if before.is_file() { opened_as(src, before).and_then(|f| MacAcl::of(&f)).ok().flatten() } else { None };
    let made = if before.is_file() {
        Some(copy_file(src, to, true)?)
    } else {
        copy_entry(src, to, &mut vec![])?;
        None
    };
    // A link's owner and attributes through a handle on the link itself. A file's were given
    // through its copy's handle before it was named (`copy_file`), but for an ACL set after the
    // mode (`carry_file_acl`).
    #[cfg(unix)]
    if made.is_none() {
        keep_link(before, to);
    }
    #[cfg(unix)]
    let mut carried = None;
    let checked = (|| {
        let (now, copy) = (fs::symlink_metadata(src)?, fs::symlink_metadata(to)?);
        // Changed while it was copied, or the copy is short, or no longer the copy at all
        // (another user's link put at its name, #1848): the original stays.
        if let Some(id) = made
            && !is_copy(&id, to)?
        {
            return Err(exists(to));
        }
        if before.is_file()
            && (copy.len() != before.len()
                || now.len() != before.len()
                || now.modified().ok() != before.modified().ok())
        {
            return Err(io::Error::other(
                crate::t!("err.move_check", "path" => src.display()),
            ));
        }
        #[cfg(unix)]
        if let Some(id) = &made {
            carried = carry_file_acl(src, to, id, before)?;
        }
        remove_entry(src)
    })();
    let checked = checked.map_err(|e| {
        // An ACL that keeps the original would keep its copy too.
        #[cfg(unix)]
        if let Some((f, had)) = &carried {
            let _ = had.set(f);
        }
        match remove_entry(to) {
            Ok(()) => e,
            Err(left) => left_behind(e, to, &left),
        }
    });
    #[cfg(target_vendor = "apple")]
    if let (Ok(()), Some(id), Some(acl)) = (&checked, made, acl) {
        use std::os::unix::fs::MetadataExt;
        let _ = the_copy(to, &id).and_then(|f| acl_last(&f, before.mode(), before.gid(), |f| acl.set_on(f)));
    }
    checked
}

/// Remove one entry that is no folder: a file, or a link as a link, never what it leads to. On
/// Windows a link to a folder and a junction are removed as folders, which `remove_file`
/// refuses ("Access is denied").
fn remove_entry(path: &Path) -> io::Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::fs::FileTypeExt;
        if fs::symlink_metadata(path)?.file_type().is_symlink_dir() {
            return fs::remove_dir(path);
        }
    }
    fs::remove_file(path)
}

/// The error for a pipe, a socket or a device, which are not copied or moved.
fn special(path: &Path) -> io::Error {
    io::Error::new(
        io::ErrorKind::Unsupported,
        crate::t!("err.special_file", "path" => path.display()),
    )
}

/// Refused when anything in `src` cannot go into an archive (a link, a pipe, a device): an
/// archive leaves those out, and a move would then delete what it never packed.
fn packable(src: &Path) -> io::Result<()> {
    let ft = fs::symlink_metadata(src)?.file_type();
    if ft.is_dir() {
        fs::read_dir(src)?.try_for_each(|de| packable(&de?.path()))
    } else if ft.is_file() {
        Ok(())
    } else {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            crate::t!("err.not_packable", "path" => src.display()),
        ))
    }
}

/// Move or rename. Falls back to copy + delete across filesystems.
pub fn rename(src: &Path, dst: &Path) -> io::Result<PathBuf> {
    rename_locked(src, dst, None)
}

/// `rename`, with the password of the archive `src` is inside: out of an archive it is copied
/// out, then taken out of the archive.
pub fn rename_locked(src: &Path, dst: &Path, password: Option<&str>) -> io::Result<PathBuf> {
    rename_locked_logged(src, dst, password, &mut Moved::default())
}

/// `rename_locked`; `log`: what a move across disks that ended half way left, for undo.
pub(crate) fn rename_locked_logged(
    src: &Path,
    dst: &Path,
    password: Option<&str>,
    log: &mut Moved,
) -> io::Result<PathBuf> {
    writable(src)?;
    writable(dst)?;
    // The archive's own name in another case (`Report.zip` to `report.zip`, where case does not
    // count, or only its Unicode form): a rename on disk, not a move into itself. Only that:
    // another name of the same file (a hard link, a link to it) is refused below.
    let name = |p: &Path| p.file_name().map(|n| crate::archive::fold(Path::new(n)));
    if let Some((a, inner)) = into_archive(dst)
        && inner.is_empty()
        && same_file(src, &a)
        && src.file_name() != dst.file_name()
        && src.parent() == dst.parent()
        && name(src) == name(dst)
    {
        return rename_logged(src, dst, log);
    }
    match (out_of_archive(src), into_archive(dst)) {
        // Within one archive: renamed there, the folder `dst` names, or a new name.
        (Some((a, from)), Some((b, to))) if a == b => {
            let name = src.file_name().unwrap_or_default().to_string_lossy();
            let to = if crate::archive::is_folder(&a, &to)? {
                if to.is_empty() {
                    name.to_string()
                } else {
                    format!("{to}/{name}")
                }
            } else {
                to
            };
            crate::archive::rename_in(&a, &from, &to, password)?;
            Ok(a.join(to))
        }
        (Some((a, from)), _) => {
            // Taken out of the archive only when all of it came out.
            let to = copy_out_or_in(src, dst, password, true, &mut None)?;
            sync_tree(&to);
            // Once out whole it is taken out of the archive, Stop or not: never in two places.
            crate::stop::during(&Default::default(), || {
                crate::archive::remove(&a, &[from], password)
            })?;
            Ok(to)
        }
        (None, Some(_)) => {
            packable(src)?;
            let before = tree_stamp(src);
            let to = copy_out_or_in(src, dst, password, true, &mut None)?;
            delete_moved_in(src, &before)?;
            Ok(to)
        }
        (None, None) => rename_logged(src, dst, log),
    }
}

#[cfg(test)]
thread_local! {
    /// A test's move goes as across disks.
    pub(crate) static ACROSS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// A test's item off the home bin's disk, whatever its device.
    #[cfg(all(unix, not(any(target_os = "macos", target_os = "ios", target_os = "android", target_os = "illumos", target_os = "solaris"))))]
    pub(crate) static OFF_HOME: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// A move on disk: a rename, or across disks file by file; `log`: what a move across disks that
/// ended half way left, for undo.
fn rename_logged(src: &Path, dst: &Path, log: &mut Moved) -> io::Result<PathBuf> {
    let to = target(src, dst);
    if src.is_dir() && inside(&to, src) && !same_file(src, &to) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            crate::t!("err.move_into_itself"),
        ));
    }
    // `to` may be `src` itself in another case (`Notes` to `notes` where case does not count).
    // A link counts as there, even one to nothing: rename would replace it.
    if fs::symlink_metadata(&to).is_ok() && !same_file(src, &to) {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            crate::t!("err.exists", "path" => to.display()),
        ));
    }
    // On unix the file itself goes by a plain rename, as `rename_new` refuses it: to a new case of
    // its name, or onto another name of it (a hard link: nothing happens). Windows takes a new
    // case from `rename_new` too, and there `same_file` follows links: a link moved onto the file
    // it leads to would replace that.
    // A folder a program works in does not move on Windows, Coxswain's own git as little as another.
    let go = || while_used(IN_USE_TO_RENAME, || if cfg!(unix) && same_file(src, &to) { fs::rename(src, &to) } else { rename_new(src, &to) });
    #[cfg(test)]
    let moved = if ACROSS.get() { Err(io::ErrorKind::CrossesDevices.into()) } else { go() };
    #[cfg(not(test))]
    let moved = go();
    match moved {
        // Another disk: file by file. Other failures are failures.
        Err(e) if e.kind() == io::ErrorKind::CrossesDevices => {
            // `src` itself, seen through another mount (a bind mount, a toolbox's /run/host):
            // copied onto itself it would be lost.
            if same_file(src, &to) {
                return Err(exists(&to));
            }
            if let Err(e) = move_across(src, &to, log) {
                // Failed, not stopped (a full disk, a pipe, a file that changed): what went over
                // comes back, so `src` is whole again. Stopped, it stays there, for undo.
                let back = if crate::stop::is(&e) { true } else { put_back(log) };
                close(log);
                // The folders made that nothing went into (now) go again, the innermost first.
                for m in log.made.iter().rev() {
                    let _ = fs::remove_dir(m);
                }
                log.made.retain(|m| m.exists());
                if !back {
                    return Err(io::Error::new(
                        e.kind(),
                        crate::t!("err.move_split", "error" => e, "from" => src.display(), "to" => to.display()),
                    ));
                }
                return Err(e);
            }
        }
        r => r?,
    }
    Ok(to)
}

/// `src` into a bin at `to`, which is not there: a rename, else (another disk) file by file as
/// `move_across` does, all or nothing: failed or stopped, what went over comes back. Links go
/// as links, a pipe, a socket or a device is refused, and Stop is looked at between files.
#[cfg(unix)]
/// `left`: set when some of it stayed at `to` (it could not all come back).
pub(crate) fn bin_move(src: &Path, to: &Path, left: &mut bool) -> io::Result<()> {
    #[cfg(test)]
    let moved = if ACROSS.get() { Err(io::ErrorKind::CrossesDevices.into()) } else { rename_new(src, to) };
    #[cfg(not(test))]
    let moved = rename_new(src, to);
    match moved {
        Err(e) if e.kind() == io::ErrorKind::CrossesDevices => {}
        r => return r,
    }
    let mut log = Moved::default();
    let Err(e) = move_across(src, to, &mut log) else { return Ok(()) };
    let back = put_back(&mut log);
    close(&mut log);
    for m in log.made.iter().rev() {
        let _ = fs::remove_dir(m);
    }
    if !back {
        *left = true;
        // Not a kind a caller would try another bin for: part of it is in this one.
        return Err(io::Error::new(
            io::ErrorKind::Other,
            crate::t!("err.move_split", "error" => e, "from" => src.display(), "to" => to.display()),
        ));
    }
    Err(e)
}

/// Delete a file, symlink (not its target) or directory tree; inside an archive, take it out of
/// the archive.
pub fn delete(path: &Path) -> io::Result<()> {
    delete_locked(path, None)
}

/// `delete`, with the password of the locked 7z `path` is inside.
pub fn delete_locked(path: &Path, password: Option<&str>) -> io::Result<()> {
    writable(path)?;
    if !path.exists()
        && let Some((archive, inner)) = crate::archive::split(path)
    {
        return crate::archive::remove(&archive, &[inner], password);
    }
    // A folder a program works in cannot go on Windows: one the panel showed has Coxswain's own
    // git in it until its status is read.
    while_used(IN_USE, || delete_once(path))
}

fn delete_once(path: &Path) -> io::Result<()> {
    if fs::symlink_metadata(path)?.is_dir() { fs::remove_dir_all(path) } else { remove_entry(path) }
}

/// Move to the desktop's trash (Recycle Bin on Windows). Inside an archive there is no trash: it
/// is refused, never taken out, which is for good (`delete`) and only done when the user was told.
pub fn trash(path: &Path) -> io::Result<()> {
    trash_named(path).map(drop)
}

/// `trash`; in Coxswain's own put (Termux, illumos, the home bin on the BSDs and Linux),
/// the name it has there, or its info file (for undo to put it back): a path, as the home folder
/// may be no valid UTF-8 (#2026).
pub(crate) fn trash_named(path: &Path) -> io::Result<Option<PathBuf>> {
    trash_when(path, &|| Ok(()))
}

/// `trash_named`; `ready` is asked right before the move (once the bin's lock is held), and its
/// error leaves `path` where it is.
pub(crate) fn trash_when(path: &Path, ready: &dyn Fn() -> io::Result<()>) -> io::Result<Option<PathBuf>> {
    // Before anything asks its disk, which would hang.
    answering(path)?;
    writable(path)?;
    // Whatever was planned: an archive on a disk that was silent when the question was asked may
    // answer by now, and the question said the bin.
    if fs::symlink_metadata(path).is_err() && crate::archive::split(path).is_some() {
        return Err(io::Error::new(io::ErrorKind::Unsupported, crate::t!("undo.no_trash")));
    }
    // A Flatpak's XDG_DATA_HOME is its own folder, so a put of our own would fill a trash the
    // desktop never shows: the host's gio puts it in the desktop's.
    if crate::tools::flatpak().is_some() {
        ready()?;
        let out = crate::tools::user_command("gio")
            .arg("trash")
            .arg(path)
            .stdin(std::process::Stdio::null())
            .output()?;
        return if out.status.success() {
            Ok(None)
        } else {
            Err(io::Error::other(
                String::from_utf8_lossy(&out.stderr).trim().to_string(),
            ))
        };
    }
    // What cannot be moved from another disk (a pipe, a socket, a device): refused at once
    // (#978). Not asked on Windows, for each of many items: the Recycle Bin's put refuses by
    // itself what it cannot take, deleting nothing.
    if !cfg!(windows) && !trash_takes(std::slice::from_ref(&path.to_path_buf())) {
        return Err(io::Error::new(io::ErrorKind::Unsupported, crate::t!("undo.no_trash")));
    }
    // Coxswain's own put, never the old trash crate's: its copy from another disk follows a link to
    // a folder, cannot be stopped, and leaves what it could not finish unlisted in the bin
    // (#997). Into the disk's own bin, else the home bin (from another disk file by file). The
    // name given is its info file, for undo.
    #[cfg(all(unix, not(any(target_os = "macos", target_os = "ios", target_os = "android", target_os = "illumos", target_os = "solaris"))))]
    {
        let home = crate::xdg_trash::dir().ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no home folder"))?;
        // The home bin's own disk is asked below, whatever bin the file goes to.
        home_answers()?;
        // Its folder resolved: one that is a link to another disk puts into that disk's bin, and
        // the info file names the place relative to that disk's top.
        let real = real_place(path);
        let path = real.as_deref().unwrap_or(path);
        // A disk's bin is checked, and its `files` and `info` made, by `disk_bin`.
        let bin = put_bin(path).unwrap_or(home.clone());
        // Made before the lock, which is taken only in a bin that is there.
        if home_in_sight(&home).is_ok() {
            let _ = crate::xdg_trash::make(&home);
        }
        // No other Coxswain empties the bins while this put may be moving file by file. Only
        // these two: a bin `disk_bin` did not pass may be another user's, who could hold its lock.
        let mut bins = vec![home.clone(), bin.clone()];
        bins.sort();
        bins.dedup();
        let _held = crate::bin::fd::wait(&bins.into_iter().map(crate::bin::fd::Bin::at).collect::<Vec<_>>())?;
        // Looked at again under the lock, right before the move: still that bin, still sound.
        let bin = if bin != home && put_bin(path).as_ref() != Some(&bin) { home.clone() } else { bin };
        // Its disk silent since, `put_bin` gives no bin, which reads as the home bin: a copy from a
        // share that does not answer (#2026).
        answering(path)?;
        home_answers()?;
        let put = |bin: &Path| {
            if bin == home {
                home_in_sight(&home)?;
            }
            crate::xdg_trash::put_in_bin_when(bin, path, ready).map(|n| Some(bin.join("info").join(format!("{n}.trashinfo"))))
        };
        return match put(&bin) {
            // A disk's bin that does not let this user write: the home bin, as the spec says.
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied && bin != home => put(&home),
            r => r,
        };
    }
    #[cfg(any(target_os = "illumos", target_os = "solaris"))]
    home_answers()?;
    // No other Coxswain empties the bin while this put runs.
    #[cfg(any(target_os = "android", target_os = "illumos", target_os = "solaris"))]
    let _held = crate::bin::fd::wait(&crate::bin::fd::bins_for(path))?;
    #[cfg(any(target_os = "android", target_os = "illumos", target_os = "solaris"))]
    answering(path)?;
    #[cfg(any(target_os = "illumos", target_os = "solaris"))]
    home_answers()?;
    #[cfg(windows)]
    crate::os_bin::wait_free(path);
    #[cfg(any(windows, target_os = "macos", target_os = "ios"))]
    return ready().and_then(|_| crate::os_bin::put(path)).map(|_| None);
    #[cfg(any(target_os = "android", target_os = "illumos", target_os = "solaris"))]
    {
        crate::xdg_trash::dir().map_or(Ok(()), |home| home_in_sight(&home))?;
        crate::xdg_trash::put(path, ready).map(|n| Some(n.into()))
    }
}

/// `trash` of many, each with its own result: on a Mac one call to Finder for them all.
#[cfg(target_os = "macos")]
pub(crate) fn trash_many(paths: &[PathBuf]) -> Vec<io::Result<()>> {
    crate::os_bin::put_many(paths, crate::os_bin::put_list, trash)
}

/// Whether `trash` can take every one of `paths`. Coxswain's own trash (Termux, illumos) takes
/// nothing from another filesystem, such as the phone's storage or another ZFS dataset. A
/// freedesktop.org bin that moves `path` into the home bin from another disk (`trash_renames`
/// false) takes no pipe, socket or device, nor a folder that holds one: only files, folders and
/// links can be moved across (#978, #997). On Windows, a drive or share with no Recycle Bin (a
/// network share, a USB stick) takes nothing (#1591).
pub fn trash_takes(paths: &[PathBuf]) -> bool {
    paths.iter().all(|p| bin_takes(p, true))
}

/// `trash_takes` for one path. Not `deep`: a folder is not looked into (for the delete question,
/// asked at once; the put looks again, deep).
fn bin_takes(path: &Path, deep: bool) -> bool {
    // On a disk that does not answer: not asked, and never offered to be deleted for good
    // instead; the put refuses it and says why.
    if silent_disk(path).is_some() {
        return true;
    }
    // Nor with the home bin on such a disk, which every put asks.
    #[cfg(all(unix, not(any(target_os = "macos", target_os = "ios", target_os = "android"))))]
    if home_answers().is_err() {
        return true;
    }
    #[cfg(any(target_os = "android", target_os = "illumos", target_os = "solaris"))]
    return {
        let _ = deep;
        crate::xdg_trash::takes(path)
    };
    #[cfg(all(unix, not(any(target_os = "macos", target_os = "ios", target_os = "android", target_os = "illumos", target_os = "solaris"))))]
    return crate::tools::flatpak().is_some()
        || if deep {
            trash_renames(path) || copies(path)
        } else {
            // A file, a folder or a link is taken without asking where its bin is (which may
            // make one).
            fs::symlink_metadata(path).is_ok_and(|m| m.is_file() || m.is_dir() || m.is_symlink()) || trash_renames(path)
        };
    #[cfg(windows)]
    return {
        let _ = deep;
        crate::os_bin::has_bin(path).is_ok()
    };
    #[cfg(not(any(windows, all(unix, not(any(target_os = "macos", target_os = "ios"))))))]
    {
        let _ = (path, deep);
        true
    }
}

/// Whether a move across disks takes `path` as it is: a file, a link (as a link), or a folder
/// of those and folders.
#[cfg(all(unix, not(any(target_os = "macos", target_os = "ios", target_os = "android", target_os = "illumos", target_os = "solaris"))))]
fn copies(path: &Path) -> bool {
    match fs::symlink_metadata(path).map(|m| m.file_type()) {
        Ok(t) if t.is_file() || t.is_symlink() => true,
        Ok(t) if t.is_dir() => fs::read_dir(path).is_ok_and(|rd| rd.flatten().all(|e| copies(&e.path()))),
        _ => false,
    }
}

/// Whether `trash` moves `path` there by a rename, never by copying it over and deleting it
/// (which reads every file in it, and hangs on a pipe). A freedesktop.org bin falls back to
/// copying when `path` is on another disk than the home bin and the top of its disk has no bin
/// for this user (`.Trash/<uid>`, or a `.Trash-<uid>` it may make).
pub(crate) fn trash_renames(path: &Path) -> bool {
    #[cfg(all(unix, not(any(target_os = "macos", target_os = "ios", target_os = "android", target_os = "illumos", target_os = "solaris"))))]
    {
        // ponytail: a bind mount of the home bin's disk reads as that disk, though a rename
        // across it fails; Coxswain's own put then moves it file by file, refusing a pipe there
        // after all (#997).
        put_bin(path).is_some()
    }
    #[cfg(not(all(unix, not(any(target_os = "macos", target_os = "ios", target_os = "android", target_os = "illumos", target_os = "solaris")))))]
    {
        let _ = path;
        true
    }
}

/// The bin a freedesktop.org put of `path` reaches by a rename: the home bin (on its disk) or
/// its own disk's bin; `None` when neither (it is not there, or its disk has no bin for this
/// user), so it goes to the home bin from another disk. `None` too on a disk found silent, which
/// `trash_when` refuses (`answering`).
#[cfg(all(unix, not(any(target_os = "macos", target_os = "ios", target_os = "android", target_os = "illumos", target_os = "solaris"))))]
fn put_bin(path: &Path) -> Option<PathBuf> {
    put_bin_by(path, crate::bin::fd::far_looks())
}

/// Names a put gives in the home bin `home`, to tell the disks it is on (`silent_on`): the bin, or a
/// folder of it, may be a link, which is followed only for what is in it.
#[cfg(all(unix, not(any(target_os = "macos", target_os = "ios", target_os = "android"))))]
fn in_home_bin(home: &Path) -> [PathBuf; 2] {
    ["files/x", "info/x"].map(|x| home.join(x))
}

/// The home bin's disk was not found silent (`answering`); told without asking it.
#[cfg(all(unix, not(any(target_os = "macos", target_os = "ios", target_os = "android"))))]
fn home_answers() -> io::Result<()> {
    crate::xdg_trash::dir().map_or(Ok(()), |home| in_home_bin(&home).iter().try_for_each(|p| answering(p)))
}

/// The top of the far disk found silent (`silent_disk`) that the home bin is on.
pub(crate) fn silent_home() -> Option<PathBuf> {
    #[cfg(all(unix, not(any(target_os = "macos", target_os = "ios", target_os = "android"))))]
    return in_home_bin(&crate::xdg_trash::dir()?).iter().find_map(|p| silent_disk(p));
    #[cfg(not(all(unix, not(any(target_os = "macos", target_os = "ios", target_os = "android")))))]
    None
}

/// The one of these disks' `tops` that the home bin is on, told without asking it.
pub(crate) fn home_on(tops: &[&PathBuf]) -> Option<PathBuf> {
    #[cfg(all(unix, not(any(target_os = "macos", target_os = "ios", target_os = "android"))))]
    return in_home_bin(&crate::xdg_trash::dir()?).iter().find_map(|p| on_one_of(p, tops));
    #[cfg(not(all(unix, not(any(target_os = "macos", target_os = "ios", target_os = "android")))))]
    {
        let _ = tops;
        None
    }
}

/// Refused, naming the link, when the home bin leads where no list and no undo looks
/// (`fd::leads_away`), before anything is made or moved there.
#[cfg(all(unix, not(any(target_os = "macos", target_os = "ios"))))]
fn home_in_sight(home: &Path) -> io::Result<()> {
    crate::bin::fd::leads_away(home).map_or(Ok(()), |why| Err(io::Error::new(io::ErrorKind::InvalidInput, why)))
}

/// `put_bin`, a far disk silent as `far` finds it.
#[cfg(all(unix, not(any(target_os = "macos", target_os = "ios", target_os = "android", target_os = "illumos", target_os = "solaris"))))]
fn put_bin_by(path: &Path, far: &crate::bin::fd::Far) -> Option<PathBuf> {
    use std::os::unix::fs::MetadataExt;
    // Among the tops the bins are listed at (`bin::fd::bin_tops`), and not a far disk a listing
    // finds silent (`bin::fd::Far`), so nothing goes into a bin no list shows.
    let table = crate::bin::fd::bin_tops(crate::machine::mount_table());
    // Nor when the home bin's disk is silent, which is asked next.
    let home = crate::xdg_trash::dir()?;
    if silent_on(path, &table, far).is_some() || in_home_bin(&home).iter().any(|p| silent_on(p, &table, far).is_some()) {
        return None;
    }
    let path = real_place(path)?;
    let dev = fs::symlink_metadata(&path).ok()?.dev();
    // On the home bin's disk (its nearest folder that exists).
    #[cfg(test)]
    let dev_home = !OFF_HOME.get();
    #[cfg(not(test))]
    let dev_home = true;
    if dev_home && home.ancestors().find_map(|a| fs::metadata(a).ok()).is_some_and(|m| m.dev() == dev) {
        return Some(home);
    }
    let tops: Vec<PathBuf> = table.into_iter().map(|t| t.0).collect();
    let top = disk_top(&path, dev, &tops, |p| fs::metadata(p).ok().map(|m| m.dev()))?;
    // SAFETY: getuid cannot fail.
    disk_bin(&top, unsafe { libc::getuid() }, dev)
}

/// `path` on a far disk that a listing of the bins found silent: refused, naming that disk. A
/// put would wait for its server, whatever bin it goes to.
pub(crate) fn answering(path: &Path) -> io::Result<()> {
    match silent_disk(path) {
        Some(top) => Err(io::Error::new(io::ErrorKind::TimedOut, crate::t!("bin.disk_silent", "path" => top.display()))),
        None => Ok(()),
    }
}

/// The top of the far disk (NFS, SMB, FUSE) `path` is on, when a listing of the bins found it
/// silent and it has not answered since (`bin::fd::Far::silent`). That disk is not asked. `path`
/// itself is not followed when it is a link: for what is in a folder, give a name in it.
pub fn silent_disk(path: &Path) -> Option<PathBuf> {
    #[cfg(all(unix, not(any(target_os = "macos", target_os = "ios", target_os = "android"))))]
    return silent_on(path, &crate::bin::fd::bin_tops(crate::machine::mount_table()), crate::bin::fd::far_looks());
    #[cfg(not(all(unix, not(any(target_os = "macos", target_os = "ios", target_os = "android")))))]
    {
        let _ = path;
        None
    }
}

/// `silent_disk` among the mounts `table`, a far disk silent as `far` finds it.
#[cfg(all(unix, not(any(target_os = "macos", target_os = "ios", target_os = "android"))))]
fn silent_on(path: &Path, table: &[(PathBuf, String, String)], far: &crate::bin::fd::Far) -> Option<PathBuf> {
    // Each top's mount in sight (the last there), as the listing looks at it (`split_far`).
    let silent: Vec<&PathBuf> = (table.iter().enumerate())
        .filter(|(i, t)| far.silent(&(t.0.clone(), t.2.clone())) && !table[i + 1..].iter().any(|l| l.0 == t.0))
        .map(|(_, t)| &t.0)
        .collect();
    on_one_of(path, &silent)
}

/// The one of the disks' tops `silent` that `path` is on. The links on the way are followed one at a
/// time from `/`, each only once the part before it is known to be on no silent disk: resolving
/// `path` whole would ask the disk a link leads to.
#[cfg(all(unix, any(test, not(any(target_os = "macos", target_os = "ios")))))]
pub(crate) fn on_one_of(path: &Path, silent: &[&PathBuf]) -> Option<PathBuf> {
    use std::path::Component;
    if silent.is_empty() {
        return None;
    }
    let parts = |p: &Path| p.components().rev().map(|c| c.as_os_str().to_owned()).collect::<Vec<_>>();
    let mut left = parts(&std::path::absolute(path).ok()?);
    let (mut at, mut links) = (PathBuf::from("/"), 0);
    while let Some(part) = left.pop() {
        match Path::new(&part).components().next() {
            Some(Component::ParentDir) => {
                at.pop();
                continue;
            }
            Some(Component::Normal(_)) => {}
            Some(Component::RootDir) => {
                at = PathBuf::from("/");
                continue;
            }
            _ => continue,
        }
        at.push(&part);
        if let Some(top) = silent.iter().find(|t| at.starts_with(t)) {
            return Some(top.to_path_buf());
        }
        // `path` itself is not followed: a link goes in the bin as a link.
        if !left.is_empty()
            && let Ok(to) = fs::read_link(&at)
        {
            links += 1;
            // A ring of links, which the system refuses too.
            if links > 40 {
                return None;
            }
            at.pop();
            left.extend(parts(&to));
        }
    }
    None
}

/// A folder on the way from a disk's top to an item that its disk's bin refuses as open to
/// other users (`fd::way_back`): who owns it, whether this user can close it (their own,
/// passing once other users' and the group's write is taken away), and what it was when looked
/// at: its disk's top, device and inode, so the fix changes that folder or none.
#[derive(Clone, Debug, PartialEq)]
pub struct OpenFolder {
    pub folder: PathBuf,
    pub owner: u32,
    pub gid: u32,
    pub closable: bool,
    top: PathBuf,
    dev: u64,
    ino: u64,
}

/// The folders on the way to each of `paths` (those still there) that keep it out of its disk's
/// bin as open to other users (777, or writable by a group shared with others, or an ACL that
/// lets others write), each once, by the rule of the put's own walk (`fs::passable`); and the
/// paths they keep out. One look per folder however many files are in it, the mount table read
/// once. Nothing where the put goes to the home bin, where it is refused for another reason
/// first (a pipe), in the Flatpak (the host's `gio trash` puts there), and off the BSDs and Linux.
pub fn open_on_way(paths: &[PathBuf]) -> (Vec<OpenFolder>, Vec<PathBuf>) {
    let (mut out, mut kept): (Vec<OpenFolder>, Vec<PathBuf>) = (vec![], vec![]);
    #[cfg(all(unix, not(any(target_os = "macos", target_os = "ios", target_os = "android", target_os = "illumos", target_os = "solaris"))))]
    crate::machine::mounts_once(|| {
        use std::os::unix::fs::MetadataExt;
        if crate::tools::flatpak().is_some() {
            return;
        }
        // SAFETY: getuid cannot fail.
        let uid = unsafe { libc::getuid() };
        let home = crate::xdg_trash::dir();
        // Each folder holding items: whether its way has an open folder.
        let mut seen: std::collections::HashMap<(PathBuf, u64), bool> = std::collections::HashMap::new();
        for p in paths {
            // On a silent disk: refused for that, and not asked.
            if silent_disk(p).is_some() {
                continue;
            }
            let Some(path) = real_place(p).filter(|p| fs::symlink_metadata(p).is_ok() && bin_takes(p, false)) else { continue };
            // By its folder and its own device: a mount point among the files has a bin of its own.
            let Some(dir) = path.parent().map(Path::to_path_buf).zip(fs::symlink_metadata(&path).ok().map(|m| m.dev())) else { continue };
            if let Some(&open) = seen.get(&dir) {
                if open {
                    kept.push(p.clone());
                }
                continue;
            }
            let found = (|| {
                let bin = put_bin(&path)?;
                let top = crate::bin::fd::Bin::at(bin.clone()).top.filter(|_| Some(&bin) != home.as_ref())?;
                let rest = dir.0.strip_prefix(&top).ok()?;
                let mut found = vec![];
                // A folder that cannot be reached (off Linux one this user may not read) refuses
                // the put whatever is closed, so nothing is offered.
                let mut way = Way::top(&top).ok()?;
                let mut parts = rest.components();
                loop {
                    if let Some(closable) = closable(way.meta.uid(), way.meta.gid(), way.mode, uid, way.parent, way.entered, || acl_fd(way.fd())) {
                        if closable {
                            way.mode &= !0o022;
                        }
                        found.push(OpenFolder { folder: way.folder.clone(), owner: way.meta.uid(), gid: way.meta.gid(), closable, top: top.clone(), dev: way.meta.dev(), ino: way.meta.ino() });
                    }
                    let Some(part) = parts.next() else { break };
                    way = way.into_folder(part.as_os_str()).ok()?;
                }
                Some(found)
            })()
            .unwrap_or_default();
            seen.insert(dir, !found.is_empty());
            if !found.is_empty() {
                kept.push(p.clone());
            }
            for o in found {
                if !out.iter().any(|x| x.folder == o.folder) {
                    out.push(o);
                }
            }
        }
    });
    #[cfg(not(all(unix, not(any(target_os = "macos", target_os = "ios", target_os = "android", target_os = "illumos", target_os = "solaris")))))]
    let _ = (paths, &mut out, &mut kept);
    (out, kept)
}

/// A folder on the way (owner, group, mode, as `passable` takes them) that refuses the put:
/// whether this user can close it, `None` when it passes. Closed means without other users' and
/// the group's write: only a folder of the user's own, that then passes (on the BSDs an ACL
/// still counts, and is not closed so).
#[cfg(all(unix, not(any(target_os = "macos", target_os = "ios", target_os = "android", target_os = "illumos", target_os = "solaris"))))]
fn closable(owner: u32, gid: u32, mode: u32, uid: u32, parent: Option<u32>, entered: Option<u32>, acl: impl Fn() -> bool) -> Option<bool> {
    (!passable(owner, gid, mode, uid, parent, entered, &acl)).then(|| owner == uid && passable(owner, gid, mode & !0o022, uid, parent, entered, &acl))
}

/// What F8 says when folders on the way keep `paths` out of their disk's bin (`open_on_way`):
/// why, the label of the fix when every one of them is the user's to close, and the paths they
/// keep out (for the fix to move). `None` when no folder on the way is open. Never the home
/// bin instead: the owner's choice (#1264).
pub fn open_way(paths: &[PathBuf]) -> Option<(String, Option<String>, Vec<PathBuf>)> {
    let (open, kept) = open_on_way(paths);
    let (why, fix) = open_way_said(&open)?;
    Some((why, fix, kept))
}

/// `open_way` of the folders found.
fn open_way_said(open: &[OpenFolder]) -> Option<(String, Option<String>)> {
    let names = |o: &[OpenFolder]| o.iter().map(|o| o.folder.display().to_string()).collect::<Vec<_>>().join(", ");
    Some(match open.iter().find(|o| !o.closable) {
        None if open.is_empty() => return None,
        None => (crate::t!("bin.open_way_close", "folders" => names(open)), Some(crate::t!("bin.close_and_trash"))),
        #[cfg(unix)]
        Some(o) if o.owner != unsafe { libc::getuid() } => {
            let owner = owner_names(o.owner, o.gid);
            let owner = owner.split(':').next().unwrap_or_default();
            // Root is told what it can do: the fix changes no other user's folder, even for root.
            let why = if unsafe { libc::getuid() } == 0 {
                crate::t!("bin.open_way_root", "folder" => o.folder.display(), "owner" => owner)
            } else {
                crate::t!("bin.open_way_owner", "folder" => o.folder.display(), "owner" => owner)
            };
            (why, None)
        }
        Some(o) => (crate::t!("bin.open_way_acl", "folder" => o.folder.display()), None),
    })
}

/// The fix `open_way` offers: each folder on the way open to other users is closed to them
/// (`chmod go-w`), when every one is this user's to close; else nothing is changed. Each is
/// reached from its disk's top folder by folder, held open, never through a link or onto
/// another disk (another user may swap a folder they can change for a link meanwhile), and
/// changed only while it is still the folder looked at and this user's. The put that follows
/// checks the way again, by the same rule.
pub fn close_on_way(paths: &[PathBuf]) -> io::Result<()> {
    let (open, _) = open_on_way(paths);
    if let Some((why, None)) = open_way_said(&open) {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, why));
    }
    #[cfg(all(unix, not(any(target_os = "macos", target_os = "ios", target_os = "android", target_os = "illumos", target_os = "solaris"))))]
    close_all(&open)?;
    #[cfg(not(all(unix, not(any(target_os = "macos", target_os = "ios", target_os = "android", target_os = "illumos", target_os = "solaris")))))]
    let _ = open;
    Ok(())
}

/// Each of `open` closed (`close_held`), or none: when one cannot be, those closed before it get
/// their modes back, and one that cannot get it back is named in the error.
#[cfg(all(unix, not(any(target_os = "macos", target_os = "ios", target_os = "android", target_os = "illumos", target_os = "solaris"))))]
fn close_all(open: &[OpenFolder]) -> io::Result<()> {
    let mut closed: Vec<(&OpenFolder, fs::File, fs::Permissions)> = vec![];
    for o in open {
        match close_held(o) {
            Ok((held, was)) => closed.push((o, held, was)),
            Err(mut e) => {
                for (o, held, was) in closed.iter().rev() {
                    if let Err(left) = set_held(held, was.clone()) {
                        e = io::Error::new(e.kind(), format!("{e}; {}: {left}", o.folder.display()));
                    }
                }
                return Err(e);
            }
        }
    }
    Ok(())
}

/// `o`'s folder reached from its top through held folders (`O_NOFOLLOW`, same device), then
/// `go-w` on it while it is the folder looked at (device, inode) and this user's. The folder,
/// held, and its mode before.
#[cfg(all(unix, not(any(target_os = "macos", target_os = "ios", target_os = "android", target_os = "illumos", target_os = "solaris"))))]
fn close_held(o: &OpenFolder) -> io::Result<(fs::File, fs::Permissions)> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let refused = || io::Error::new(io::ErrorKind::PermissionDenied, crate::t!("bin.put_open_folder", "folder" => o.folder.display()));
    let rest = o.folder.strip_prefix(&o.top).map_err(|_| refused())?;
    // The folder that failed, named.
    let named = |at: &Path, e: io::Error| io::Error::new(e.kind(), format!("{}: {e}", at.display()));
    let not_there = |n: NoWay| match n.why {
        Why::OtherDisk => refused(),
        _ => named(&n.folder, n.error),
    };
    let mut way = Way::top(&o.top).map_err(not_there)?;
    for part in rest.components() {
        way = way.into_folder(part.as_os_str()).map_err(not_there)?;
    }
    // SAFETY: getuid cannot fail.
    if (way.meta.dev(), way.meta.ino()) != (o.dev, o.ino) || way.meta.uid() != unsafe { libc::getuid() } {
        return Err(refused());
    }
    let mode = way.meta.mode() & 0o7777;
    set_held(&way.held, fs::Permissions::from_mode(mode & !0o022)).map_err(|e| named(&way.folder, e))?;
    Ok((way.held, fs::Permissions::from_mode(mode)))
}

/// The mode of the folder `held` set, through its handle.
#[cfg(all(unix, not(any(target_os = "macos", target_os = "ios", target_os = "android", target_os = "illumos", target_os = "solaris"))))]
fn set_held(held: &fs::File, to: fs::Permissions) -> io::Result<()> {
    // `fchmod` takes no `O_PATH` handle: the folder held, through its handle's name in a real
    // /proc, which leads to it and nowhere else. Without one (or refused there), a folder this
    // user may read is opened from its handle and changed through that, as before.
    #[cfg(target_os = "linux")]
    let held = &{
        use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
        use std::os::unix::fs::MetadataExt;
        if crate::attrs::real_proc() && fs::set_permissions(format!("/proc/self/fd/{}", held.as_raw_fd()), to.clone()).is_ok() {
            return Ok(());
        }
        // SAFETY: a held folder and a valid C string.
        let fd = unsafe { libc::openat(held.as_raw_fd(), c".".as_ptr(), libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_RDONLY) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: a descriptor just opened, owned here alone.
        let read = fs::File::from(unsafe { OwnedFd::from_raw_fd(fd) });
        let (r, m) = (read.metadata()?, held.metadata()?);
        if (r.dev(), r.ino()) != (m.dev(), m.ino()) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        read
    };
    held.set_permissions(to)
}

/// Where `path` really is: its folder with every link in it resolved, so a pane's folder that
/// is a link to another disk puts into that disk's bin, and `Path=` is written from that disk's
/// top. `path` itself is not followed: a link is put in the bin as a link. `None` when it has
/// no absolute form.
#[cfg(all(unix, not(any(target_os = "macos", target_os = "ios", target_os = "android", target_os = "illumos", target_os = "solaris"))))]
pub(crate) fn real_place(path: &Path) -> Option<PathBuf> {
    Some(resolved_in(&std::path::absolute(path).ok()?, &mut std::collections::HashMap::new()))
}

/// `path` with its folder resolved (every link in it followed), its own name kept, so a link is
/// itself; as it is when its folder cannot be resolved. Each folder resolved once in
/// `folders`, for a caller that resolves many paths. The one way a bin's place is resolved: the
/// put's (`real_place`) and undo's (`undo::comparable`).
#[cfg_attr(not(any(windows, all(unix, not(any(target_os = "macos", target_os = "ios", target_os = "android", target_os = "illumos", target_os = "solaris"))))), allow(dead_code))]
pub(crate) fn resolved_in(path: &Path, folders: &mut std::collections::HashMap<PathBuf, Option<PathBuf>>) -> PathBuf {
    let folder = path.parent().and_then(|d| folders.entry(d.to_path_buf()).or_insert_with(|| fs::canonicalize(d).ok()).clone());
    match (folder, path.file_name()) {
        (Some(d), Some(n)) => d.join(n),
        _ => path.to_path_buf(),
    }
}

/// The top of the disk `path` (on device `dev`) is on, for its bin: the nearest mount point
/// above it (`mounts`), as the bins are listed (`bin::fd::bins`), and only when that is on the
/// same device (`dev_of`). A folder on a device of its own that is no mount point (a nested
/// btrfs subvolume) has no bin of its own, which no list would show: `None`, the home bin.
#[cfg(all(unix, not(any(target_os = "macos", target_os = "ios", target_os = "android", target_os = "illumos", target_os = "solaris"))))]
fn disk_top(path: &Path, dev: u64, mounts: &[PathBuf], dev_of: impl Fn(&Path) -> Option<u64>) -> Option<PathBuf> {
    let parent = path.parent()?;
    let top = mounts.iter().filter(|m| parent.starts_with(m)).max_by_key(|m| m.as_os_str().len())?;
    (dev_of(top) == Some(dev)).then(|| top.clone())
}


/// Whether the disk whose top folder is `top` (device `dev`) has a bin for `uid`, as the trash
/// spec has it: `.Trash/<uid>` in a shared `.Trash` with the sticky bit, else `.Trash-<uid>`,
/// made here when missing (as the bin would make it). That bin.
#[cfg(all(unix, not(any(target_os = "macos", target_os = "ios", target_os = "android", target_os = "illumos", target_os = "solaris"))))]
fn disk_bin(top: &Path, uid: u32, dev: u64) -> Option<PathBuf> {
    [top.join(".Trash").join(uid.to_string()), top.join(format!(".Trash-{uid}"))]
        .into_iter()
        .find(|b| trusted_disk_bin(top, b, uid, dev, true))
}

/// Whether `bin` (`<top>/.Trash/<uid>` or `<top>/.Trash-<uid>`) is a bin of `uid` that no
/// other user can have made or can lead elsewhere, on the disk whose top folder is `top`
/// (device `dev`): the spec's checks. With `make`, a missing bin, `files` or `info` is made
/// (for a put); without, nothing is made or changed (the bin's list, restore and Empty), and a
/// missing `files` is an empty bin.
#[cfg(unix)]
pub(crate) fn trusted_disk_bin(top: &Path, bin: &Path, uid: u32, dev: u64, make: bool) -> bool {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    // The spec's checks, so another user of the disk cannot lead the files elsewhere: `.Trash` a
    // folder of its own (no link) with the sticky bit, each bin and its `files` and `info` a
    // folder of its own, of this user, that no one else may write.
    // A top others may write without the sticky bit: anyone could swap the bin for a link
    // between the look and the put.
    // shortcut: path lookups checked twice (here and again under the lock), not openat on held
    // folders; a top that lets that race be won is refused instead.
    // The top a folder of its own (no link), of this user or root: another owner could move
    // the bin away even on a sticky top.
    let Ok(tm) = fs::symlink_metadata(top) else { return false };
    if !tm.is_dir() || tm.dev() != dev || !only_ours(tm.uid(), tm.gid(), tm.mode(), uid, || acl(top)) {
        return false;
    }
    let shared = top.join(".Trash");
    if bin == shared.join(uid.to_string()) {
        // The sticky bit does not stop `.Trash`'s owner from moving our folder: only root's or
        // the top's owner's is trusted.
        fs::symlink_metadata(&shared).is_ok_and(|m| m.is_dir() && m.dev() == dev && m.permissions().mode() & 0o1000 != 0 && trusted_owner(m.uid(), tm.uid()) && !(acl_counts(m.mode()) && acl(&shared))) && own_bin(bin, uid, dev, make)
    } else {
        bin == top.join(format!(".Trash-{uid}")) && own_bin(bin, uid, dev, make)
    }
}

/// Whether a folder of owner `owner`, group `gid` and mode `mode` on the way to a disk's bin, or
/// from one to a place a restore puts back, can be changed by no one but `uid` and root: it is
/// theirs, others may write it only with the sticky bit (which keeps them from moving what is
/// `uid`'s), and its group only when that group is the user's own ([`personal_gid`]).
/// `acl`: whether it carries an ACL (`fs::acl`, `fs::acl_fd`), asked only where one could let
/// another user write (`acl_counts`): such a folder is refused (#1151).
#[cfg(unix)]
pub(crate) fn only_ours(owner: u32, gid: u32, mode: u32, uid: u32, acl: impl FnOnce() -> bool) -> bool {
    (owner == uid || owner == 0)
        && (mode & 0o1000 != 0 || (mode & 0o002 == 0 && (mode & 0o020 == 0 || personal_gid() == Some(gid))))
        && !(acl_counts(mode) && acl())
}

/// Where `path` leads, links followed, when no one but `uid` and root can change that: every
/// folder on the way passes [`only_ours`] and every link is theirs. The links are followed one at
/// a time, so one another user could lead elsewhere is met before what it leads to. On Android the
/// folders above an app's own are the system's (`/data`, uid 1000), which counts as root there.
/// What only root makes is root's in a sandbox too ([`shown_owner`]).
#[cfg(unix)]
pub(crate) fn own_way(path: &Path, uid: u32) -> Option<PathBuf> {
    use std::os::unix::fs::MetadataExt;
    use std::path::Component;
    let parts = |p: &Path| p.components().rev().map(|c| c.as_os_str().to_owned()).collect::<Vec<_>>();
    let system = |owner: u32| owner == 0 || (cfg!(target_os = "android") && owner == 1000);
    let (mut left, mut at, mut links) = (parts(&std::path::absolute(path).ok()?), PathBuf::from("/"), 0);
    while let Some(part) = left.pop() {
        match Path::new(&part).components().next() {
            Some(Component::RootDir) => at = PathBuf::from("/"),
            Some(Component::ParentDir) => {
                at.pop();
            }
            Some(Component::Normal(_)) => at.push(&part),
            _ => continue,
        }
        let m = fs::symlink_metadata(&at).ok()?;
        let owner = shown_owner(&at, m.uid());
        if m.is_symlink() {
            links += 1;
            if links > 40 || !(owner == uid || system(owner)) {
                return None;
            }
            left.extend(parts(&fs::read_link(&at).ok()?));
            at.pop();
        } else if !m.is_dir() || !((cfg!(target_os = "android") && system(owner) && m.mode() & 0o002 == 0) || only_ours(owner, m.gid(), m.mode(), uid, || acl(&at))) {
            return None;
        }
    }
    Some(at)
}

/// The owner of `at`, shown as `uid`: in a sandbox with users of its own (Flatpak, a Nix build)
/// Linux shows root's folders as nobody's, and another user's too. So only the folders that are
/// root's on every system are taken for root's there.
#[cfg(unix)]
fn shown_owner(at: &Path, uid: u32) -> u32 {
    const NOBODY: u32 = 65534;
    const ROOTS: [&str; 4] = ["/", "/home", "/var", "/var/home"];
    if cfg!(target_os = "linux") && uid == NOBODY && ROOTS.iter().any(|r| at == Path::new(r)) { 0 } else { uid }
}

/// Whether a restore from a disk's bin passes a folder on its way to the place (`fd::place`):
/// a folder of the user or root by [`only_ours`]. For root also a user's folder that only its
/// owner may write (no sticky or group exception: its owner could still swap what is in it), in
/// a folder (`parent`, its mode; `None` for the disk's top) that no one else may write either,
/// and after it (`entered`) only that user's or root's. Root puts back into a user's folders,
/// and that user can steer the item only among folders already in theirs: the walk follows no
/// link and leaves no disk.
#[cfg(unix)]
pub(crate) fn passable(owner: u32, gid: u32, mode: u32, uid: u32, parent: Option<u32>, entered: Option<u32>, acl: impl FnOnce() -> bool) -> bool {
    if owner == uid || owner == 0 {
        return only_ours(owner, gid, mode, uid, acl);
    }
    uid == 0 && mode & 0o022 == 0 && parent.is_some_and(|p| p & 0o022 == 0) && entered.is_none_or(|u| u == owner) && !(acl_counts(mode) && acl())
}

/// A folder on the way from a disk's top to an item, held open: the one walk over them, which
/// the restore's and the put's check (`bin::fd::place`, `way_back`), what F8 says of open
/// folders (`open_on_way`) and its fix (`close_held`) all take. Each folder is opened in the one
/// held before it, never through a link and never onto another disk, so another user who swaps
/// one meanwhile leads the walk nowhere. What a folder's owner and mode allow is the caller's to
/// ask (`passes`).
#[cfg(unix)]
pub(crate) struct Way {
    pub(crate) held: fs::File,
    /// Its path, for the texts.
    pub(crate) folder: PathBuf,
    /// As it was when opened.
    pub(crate) meta: fs::Metadata,
    /// Its mode, for `passes` and the folder after it: `open_on_way` lowers it to what the fix
    /// will leave.
    pub(crate) mode: u32,
    /// The mode of the folder before it; `None` at the disk's top.
    pub(crate) parent: Option<u32>,
    /// The user whose folder the walk went into before it, neither this user nor root: root's
    /// walk then passes only theirs or root's (`passable`).
    pub(crate) entered: Option<u32>,
}

/// Why the walk could not go into `folder`.
#[cfg(unix)]
pub(crate) struct NoWay {
    pub(crate) why: Why,
    pub(crate) folder: PathBuf,
    pub(crate) error: io::Error,
}

#[cfg(unix)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Why {
    /// A link at its name, or a name that is none of a folder in the one held (`..`, a NUL).
    Link,
    /// Something else there that is no folder.
    File,
    /// A folder of another disk than the top's.
    OtherDisk,
    /// Any other error (none there, no permission, too many files open).
    Error,
}

#[cfg(unix)]
impl Way {
    /// The top of a disk.
    pub(crate) fn top(top: &Path) -> Result<Way, NoWay> {
        Way::open(libc::AT_FDCWD, top.as_os_str(), top.to_path_buf(), None)
    }

    /// The folder `part` in this one.
    pub(crate) fn into_folder(&self, part: &std::ffi::OsStr) -> Result<Way, NoWay> {
        Way::open(self.fd(), part, self.folder.join(part), Some(self))
    }

    pub(crate) fn fd(&self) -> libc::c_int {
        std::os::fd::AsRawFd::as_raw_fd(&self.held)
    }

    /// Whether only `uid` and root can change it (`passable`).
    pub(crate) fn passes(&self, uid: u32) -> bool {
        use std::os::unix::fs::MetadataExt;
        passable(self.meta.uid(), self.meta.gid(), self.mode, uid, self.parent, self.entered, || acl_fd(self.fd()))
    }

    fn open(at: libc::c_int, name: &std::ffi::OsStr, folder: PathBuf, before: Option<&Way>) -> Result<Way, NoWay> {
        use std::os::fd::FromRawFd;
        use std::os::unix::ffi::OsStrExt;
        use std::os::unix::fs::MetadataExt;
        let no = |why, error| Err(NoWay { why, folder: folder.clone(), error });
        let c = match std::ffi::CString::new(name.as_bytes()) {
            Ok(c) => c,
            Err(e) => return no(Why::Link, e.into()),
        };
        // One name in the folder held: `..` or `a/b` would lead out of it, or through a link.
        if before.is_some() && (matches!(name.as_bytes(), b"" | b"." | b"..") || name.as_bytes().contains(&b'/')) {
            return no(Why::Link, io::ErrorKind::InvalidInput.into());
        }
        // Searched, not read: a folder the user may pass but not list (`-wx`) is on the way as
        // with a path. Elsewhere read, which such a folder refuses.
        #[cfg(any(target_os = "linux", target_os = "android"))]
        let search = libc::O_PATH;
        #[cfg(not(any(target_os = "linux", target_os = "android")))]
        let search = libc::O_RDONLY;
        // SAFETY: a held folder (or the working folder) and a valid C string.
        let fd = unsafe { libc::openat(at, c.as_ptr(), search | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC) };
        if fd < 0 {
            let e = io::Error::last_os_error();
            // A link or no folder at the name: each system says so its own way.
            #[cfg(target_os = "netbsd")]
            let link = [libc::ELOOP, libc::ENOTDIR, libc::EMLINK, libc::EFTYPE];
            #[cfg(not(target_os = "netbsd"))]
            let link = [libc::ELOOP, libc::ENOTDIR, libc::EMLINK];
            if !e.raw_os_error().is_some_and(|c| link.contains(&c)) {
                return no(Why::Error, e);
            }
            // SAFETY: zeroed is a valid `stat`, filled by fstatat.
            let mut st: libc::stat = unsafe { std::mem::zeroed() };
            // SAFETY: a held folder (or the working folder) and a valid C string.
            let file = unsafe { libc::fstatat(at, c.as_ptr(), &mut st, libc::AT_SYMLINK_NOFOLLOW) } == 0
                && st.st_mode & libc::S_IFMT != libc::S_IFLNK;
            return no(if file { Why::File } else { Why::Link }, e);
        }
        // SAFETY: a descriptor just opened, owned here alone.
        let held = fs::File::from(unsafe { std::os::fd::OwnedFd::from_raw_fd(fd) });
        let meta = match held.metadata() {
            Ok(m) => m,
            Err(e) => return no(Why::Error, e),
        };
        if !meta.is_dir() {
            return no(Why::File, io::ErrorKind::NotADirectory.into());
        }
        if before.is_some_and(|b| b.meta.dev() != meta.dev()) {
            return no(Why::OtherDisk, io::ErrorKind::CrossesDevices.into());
        }
        // SAFETY: getuid cannot fail.
        let uid = unsafe { libc::getuid() };
        let entered = before.and_then(|b| Some(b.meta.uid()).filter(|&o| o != 0 && o != uid).or(b.entered));
        Ok(Way { held, folder, mode: meta.mode(), parent: before.map(|b| b.mode), entered, meta })
    }
}

#[cfg(all(unix, test))]
thread_local! {
    /// A test's answer for `personal_gid`: `Some(answer)`, else the system's.
    pub(crate) static PERSONAL_GID: std::cell::Cell<Option<Option<u32>>> = const { std::cell::Cell::new(None) };
}

/// The user's primary group when it is a group of their own (the user-private-group habit of
/// most Linux systems and FreeBSD's `adduser`): named as the user, with no other member, listed
/// or by its primary group. A folder that group may write (`775`) is then no one else's to
/// change. Looked up once, and only for a folder its group may write (the walk of every account
/// may take a moment on a network directory); any lookup that fails says no. Android: no (each
/// app's own group, and no account walk before API 26).
#[cfg(unix)]
fn personal_gid() -> Option<u32> {
    #[cfg(test)]
    if let Some(g) = PERSONAL_GID.get() {
        return g;
    }
    if cfg!(target_os = "android") {
        return None;
    }
    static GID: std::sync::OnceLock<Option<u32>> = std::sync::OnceLock::new();
    *GID.get_or_init(|| {
        use std::ffi::CStr;
        // SAFETY: getuid and getgid cannot fail.
        let (uid, gid) = unsafe { (libc::getuid(), libc::getgid()) };
        // A lookup into a buffer grown while the system says it is too small.
        fn look<T, R>(f: impl Fn(*mut T, *mut libc::c_char, usize, *mut *mut T) -> libc::c_int, then: impl Fn(&T) -> Option<R>) -> Option<R> {
            let mut buf = vec![0 as libc::c_char; 4096];
            loop {
                // SAFETY: zeroed is a valid passwd or group, filled by the lookup.
                let mut v: T = unsafe { std::mem::zeroed() };
                let mut out = std::ptr::null_mut();
                match f(&mut v, buf.as_mut_ptr(), buf.len(), &mut out) {
                    0 if !out.is_null() => return then(&v),
                    libc::ERANGE if buf.len() < 1 << 20 => buf.resize(buf.len() * 2, 0),
                    _ => return None,
                }
            }
        }
        // SAFETY: the buffers and the record are valid for the lengths given.
        let login = look(|p, b, n, o| unsafe { libc::getpwuid_r(uid, p, b, n, o) }, |p: &libc::passwd| {
            // SAFETY: the lookup filled pw_name with a C string in the buffer.
            Some(unsafe { CStr::from_ptr(p.pw_name) }.to_bytes().to_vec())
        })?;
        // SAFETY: as above.
        let (name, members) = look(|g, b, n, o| unsafe { libc::getgrgid_r(gid, g, b, n, o) }, |g: &libc::group| {
            // SAFETY: the lookup filled gr_name and gr_mem (null-ended) with C strings.
            unsafe { Some((CStr::from_ptr(g.gr_name).to_bytes().to_vec(), group_members(g.gr_mem))) }
        })?;
        #[cfg(target_os = "android")]
        let accounts = vec![];
        #[cfg(not(target_os = "android"))]
        let accounts = primary_groups();
        personal(uid, gid, &login, &name, &members, &accounts).then_some(gid)
    })
}

/// The names in a group's null-ended `gr_mem`. macOS's getgrgid_r lays that list into the
/// caller's byte buffer at any offset, so each pointer is read unaligned.
///
/// # Safety
/// `m` is null or a null-ended list of pointers to C strings.
#[cfg(unix)]
unsafe fn group_members(mut m: *const *mut libc::c_char) -> Vec<Vec<u8>> {
    let mut members = vec![];
    // SAFETY: as the caller says.
    unsafe {
        while !m.is_null() {
            let one = m.read_unaligned();
            if one.is_null() {
                break;
            }
            members.push(std::ffi::CStr::from_ptr(one).to_bytes().to_vec());
            m = m.add(1);
        }
    }
    members
}

/// Every account's uid and primary group, from the password database (getpwent is not
/// thread-safe: one walk at a time here).
// shortcut: a directory (LDAP) that does not list its accounts is caught only by the user's own
// missing from the walk; such a group then counts as shared.
#[cfg(all(unix, not(target_os = "android")))]
fn primary_groups() -> Vec<(u32, u32)> {
    static WALK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one = WALK.lock().unwrap_or_else(|e| e.into_inner());
    let mut all = vec![];
    // SAFETY: setpwent, getpwent and endpwent under the lock; each record read before the next.
    unsafe {
        libc::setpwent();
        loop {
            let p = libc::getpwent();
            if p.is_null() {
                break;
            }
            all.push(((*p).pw_uid, (*p).pw_gid));
        }
        libc::endpwent();
    }
    all
}

/// Whether `gid`, named `name` with the listed `members`, is the user's own: named as the user
/// (`login`, `uid`), no one else listed in it, and no other account's primary group (`accounts`:
/// every uid and its primary group, the user's own among them, else the list is not whole).
#[cfg(unix)]
fn personal(uid: u32, gid: u32, login: &[u8], name: &[u8], members: &[Vec<u8>], accounts: &[(u32, u32)]) -> bool {
    name == login
        && members.iter().all(|m| m == login)
        && accounts.iter().any(|&(u, _)| u == uid)
        && accounts.iter().all(|&(u, g)| u == uid || g != gid)
}

/// Whether a shared `.Trash` owned by `owner` may hold the user's bin on a top owned by `top`:
/// root's or the top's owner's, who could take the disk's files anyway.
#[cfg(unix)]
fn trusted_owner(owner: u32, top: u32) -> bool {
    owner == 0 || owner == top
}

/// Whether `bin` is a bin of the user `uid` on device `dev`, with `files` and `info` in it: each
/// a folder of its own (never a link), of `uid`, that no other may write, nor a group but the
/// user's own ([`personal_gid`]: a bin made under umask 002, as 2.37 made them). With `make`,
/// what is missing is made, and what others may read or the group write closed, for `uid`
/// alone; without, a missing `files` passes (an empty bin).
#[cfg(unix)]
fn own_bin(bin: &Path, uid: u32, dev: u64, make: bool) -> bool {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt};
    use std::os::unix::fs::PermissionsExt;
    let ok = |p: &Path, may_lack: bool| {
        // mkdir never follows a link put at its name: it fails, and the look below says no.
        if make {
            let _ = fs::DirBuilder::new().mode(0o700).create(p);
        }
        let m = match fs::symlink_metadata(p) {
            Ok(m) => m,
            Err(e) => return may_lack && e.kind() == io::ErrorKind::NotFound,
        };
        let sound = m.is_dir()
            && m.dev() == dev
            && m.uid() == uid
            && m.mode() & 0o002 == 0
            && (m.mode() & 0o020 == 0 || personal_gid() == Some(m.gid()))
            && !(acl_counts(m.mode()) && acl(p));
        // One made readable by others or writable by the user's own group (as Coxswain's own
        // before 2.38, under umask 022 or 002) is closed: it holds the places the files came
        // from. A disk without permissions (FAT) may refuse; its mount decides who reads.
        if make && sound && m.mode() & 0o077 != 0 {
            let _ = fs::set_permissions(p, fs::Permissions::from_mode(0o700));
        }
        sound
    };
    ok(bin, false) && ok(&bin.join("files"), !make) && ok(&bin.join("info"), false)
}

/// Whether a folder of mode `mode` could let a user its bits do not name write, through an
/// ACL: on Linux only when its group bits (then the ACL's mask) allow writing; on FreeBSD,
/// NetBSD and illumos always, as an NFSv4 ACL (ZFS) grants whatever its bits say (#1151).
#[cfg(unix)]
fn acl_counts(mode: u32) -> bool {
    if cfg!(target_os = "linux") {
        mode & 0o020 != 0
    } else {
        cfg!(any(target_os = "freebsd", target_os = "netbsd", target_os = "illumos", target_os = "solaris"))
    }
}

/// Whether the folder at `p` (not followed, but on illumos, whose callers look that it is a
/// folder first) carries an ACL beyond its mode. Fails closed: an error that does not say "no ACLs here" counts as one.
#[cfg(unix)]
pub(crate) fn acl(p: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    let Ok(c) = std::ffi::CString::new(p.as_os_str().as_bytes()) else { return true };
    acl_at(Acl::Path(&c))
}

/// `acl` of the folder held open by `fd` (on Linux an `O_PATH` handle too); on FreeBSD, NetBSD
/// and illumos of a file too.
#[cfg(unix)]
pub(crate) fn acl_fd(fd: libc::c_int) -> bool {
    acl_at(Acl::Fd(fd))
}

#[cfg(unix)]
#[cfg_attr(not(any(target_os = "linux", target_os = "freebsd", target_os = "netbsd", target_os = "illumos", target_os = "solaris")), allow(dead_code))]
enum Acl<'a> {
    Path(&'a std::ffi::CStr),
    Fd(libc::c_int),
}

#[cfg(unix)]
fn acl_at(at: Acl) -> bool {
    let last = || io::Error::last_os_error().raw_os_error();
    // A POSIX ACL is the `system.posix_acl_access` attribute: none, or a disk without them, is
    // no ACL. An `O_PATH` handle is asked through its /proc name, else (no /proc) through the
    // folder opened from it.
    // shortcut: an NFSv4 or CIFS server's own ACLs are not seen on a Linux client.
    #[cfg(target_os = "linux")]
    {
        let proc;
        let c = match at {
            Acl::Path(c) => c,
            Acl::Fd(fd) => {
                proc = std::ffi::CString::new(format!("/proc/self/fd/{fd}")).expect("no NUL");
                proc.as_c_str()
            }
        };
        let name = c"system.posix_acl_access".as_ptr();
        // SAFETY: a size query (null buffer, length 0) of a NUL-ended path and name; the /proc
        // name is followed to the folder held, a path is not followed.
        let r = unsafe {
            match at {
                Acl::Path(_) => libc::lgetxattr(c.as_ptr(), name, std::ptr::null_mut(), 0),
                Acl::Fd(_) => libc::getxattr(c.as_ptr(), name, std::ptr::null_mut(), 0),
            }
        };
        if r < 0
            && let Acl::Fd(fd) = at
            && matches!(last(), Some(libc::ENOENT) | Some(libc::ENOTDIR))
        {
            // SAFETY: a held folder; the one opened is closed below.
            let dir = unsafe { libc::openat(fd, c".".as_ptr(), libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC) };
            if dir < 0 {
                return true;
            }
            // SAFETY: an open folder, a size query of a NUL-ended name.
            let r = unsafe { libc::fgetxattr(dir, name, std::ptr::null_mut(), 0) };
            let e = last();
            // SAFETY: the descriptor opened above.
            unsafe { libc::close(dir) };
            return !(r < 0 && matches!(e, Some(libc::ENODATA) | Some(libc::ENOTSUP)));
        }
        !(r < 0 && matches!(last(), Some(libc::ENODATA) | Some(libc::ENOTSUP)))
    }
    // ACL_TYPE_NFS4 (ZFS), else ACL_TYPE_ACCESS (POSIX.1e, UFS): whichever the disk has; a
    // trivial one is the mode alone.
    #[cfg(any(target_os = "freebsd", target_os = "netbsd"))]
    {
        unsafe extern "C" {
            fn acl_get_fd_np(fd: libc::c_int, kind: libc::c_int) -> *mut libc::c_void;
            fn acl_get_link_np(path: *const libc::c_char, kind: libc::c_int) -> *mut libc::c_void;
            fn acl_is_trivial_np(acl: *const libc::c_void, trivial: *mut libc::c_int) -> libc::c_int;
            fn acl_free(obj: *mut libc::c_void) -> libc::c_int;
        }
        let mut acl = std::ptr::null_mut();
        // No ACL support only when neither kind is there for a reason of its own (a kind the
        // disk does not have says EINVAL, no ACLs at all EOPNOTSUPP): an NFSv4 mount's real
        // error on the first is never hidden by the second's EOPNOTSUPP.
        let mut unsupported = true;
        for kind in [4, 2] {
            // SAFETY: an open folder or a NUL-ended path, and an ACL type.
            acl = unsafe {
                match at {
                    Acl::Fd(fd) => acl_get_fd_np(fd, kind),
                    Acl::Path(c) => acl_get_link_np(c.as_ptr(), kind),
                }
            };
            if !acl.is_null() {
                break;
            }
            unsupported &= matches!(last(), Some(libc::EOPNOTSUPP) | Some(libc::EINVAL));
        }
        if acl.is_null() {
            // No ACL support on this file system at all is no ACL; anything else is not knowing.
            return !unsupported;
        }
        let mut trivial = 0;
        // SAFETY: the ACL got above, freed at once.
        let ok = unsafe { acl_is_trivial_np(acl, &mut trivial) } == 0;
        // SAFETY: as above.
        unsafe { acl_free(acl) };
        !ok || trivial != 1
    }
    #[cfg(any(target_os = "illumos", target_os = "solaris"))]
    {
        #[link(name = "sec")]
        unsafe extern "C" {
            fn facl_get(fd: libc::c_int, flag: libc::c_int, aclp: *mut *mut libc::c_void) -> libc::c_int;
            fn acl_get(path: *const libc::c_char, flag: libc::c_int, aclp: *mut *mut libc::c_void) -> libc::c_int;
            fn acl_free(acl: *mut libc::c_void);
        }
        /// No ACL (a null one) when the folder's is trivial: its mode bits alone.
        const ACL_NO_TRIVIAL: libc::c_int = 0x2;
        let mut acl = std::ptr::null_mut();
        // SAFETY: an open folder or a NUL-ended path, and a place for the ACL got, freed at once.
        let r = unsafe {
            match at {
                Acl::Fd(fd) => facl_get(fd, ACL_NO_TRIVIAL, &mut acl),
                Acl::Path(c) => acl_get(c.as_ptr(), ACL_NO_TRIVIAL, &mut acl),
            }
        };
        if r != 0 {
            return true;
        }
        if !acl.is_null() {
            // SAFETY: as above.
            unsafe { acl_free(acl) };
            return true;
        }
        false
    }
    // OpenBSD has no ACLs; elsewhere the bin's folders are not judged here.
    #[cfg(not(any(target_os = "linux", target_os = "freebsd", target_os = "netbsd", target_os = "illumos", target_os = "solaris")))]
    {
        let _ = (at, last);
        false
    }
}

/// What deleting does, decided the same in both apps.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize)]
pub struct DeletePlan {
    /// Deleted for good, not moved to the trash.
    pub forever: bool,
    /// Asked even when deleting is not confirmed: the trash cannot take these.
    pub must_confirm: bool,
    /// The locale key of the question (its `{what}`, and `{archive}` inside one).
    pub question: &'static str,
}

/// How `paths` are deleted: for good with `forever`; inside an archive always, as there is no
/// trash there (they are taken out, the archive written anew). Coxswain's own trash (Termux,
/// illumos) takes nothing from another filesystem: that is deleted for good, and always asked.
pub fn delete_plan(paths: &[PathBuf], forever: bool, inside_archive: bool) -> DeletePlan {
    // A bin on another disk: for good only when it takes none of them, so one pipe among many files
    // is refused by the put alone and the rest still go to the bin (#978). Coxswain's own trash
    // takes all or none.
    let own = cfg!(any(target_os = "android", target_os = "illumos", target_os = "solaris"));
    crate::machine::mounts_once(|| {
        // In an archive on a disk that does not answer: as any file there, a put that is refused
        // and says why (`trash_when`, also when the disk answers by then), never a change of the
        // archive, which would hang.
        // All of them are in the one archive: the first tells.
        let inside_archive = inside_archive && (forever || !paths.first().is_some_and(|p| silent_disk(p).is_some()));
        let takes = forever || inside_archive || if own { trash_takes(paths) } else { paths.iter().any(|p| bin_takes(p, false)) };
        plan_delete(forever, inside_archive, takes, crate::termux::active())
    })
}

fn plan_delete(forever: bool, inside: bool, takes: bool, termux: bool) -> DeletePlan {
    let no_trash = !takes;
    DeletePlan {
        forever: forever || inside || no_trash,
        must_confirm: no_trash,
        question: match () {
            _ if inside => "confirm.archive_remove",
            _ if no_trash && termux => "termux.no_trash_storage",
            _ if no_trash => "confirm.no_trash_here",
            _ if forever => "confirm.delete_forever",
            _ => "confirm.trash",
        },
    }
}

/// A free name for `name` in `dir`: `name`, else `stem (2).ext`, `stem (3).ext`, ...
pub fn free_name(dir: &Path, name: &str) -> PathBuf {
    name_candidates(name)
        .map(|n| dir.join(n))
        .find(|p| fs::symlink_metadata(p).is_err())
        .expect("some name is free")
}

/// A free `stem (n).ext` for `name` in `dir`, `n` from `*next` on (2 at first), `*next` then
/// past the one taken: a pass that frees one name many times (an archive's case variants of one
/// name) does not try (2), (3) … again each time.
pub(crate) fn free_name_from(dir: &Path, name: &str, next: &mut usize) -> PathBuf {
    let (k, p) = name_candidates(name)
        .enumerate()
        .skip((*next).max(2) - 1)
        .map(|(k, n)| (k, dir.join(n)))
        .find(|(_, p)| {
            #[cfg(test)]
            PROBED.with(|n| n.set(n.get() + 1));
            fs::symlink_metadata(p).is_err()
        })
        .expect("some name is free");
    *next = k + 2;
    p
}

#[cfg(test)]
thread_local! {
    /// The names `free_name_from` tried on this thread.
    pub(crate) static PROBED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// `name`, then `stem (2).ext`, `stem (3).ext`, ... (`numbered`).
pub(crate) fn name_candidates(name: &str) -> impl Iterator<Item = String> + '_ {
    std::iter::once(name.to_string()).chain(numbered(name.as_ref(), false).map(|n| n.to_string_lossy().into_owned()))
}

/// `stem (2).ext`, `stem (3).ext` … for `name`, split at its last dot (one that begins the name
/// is part of the stem: `.bashrc (2)`); `whole`: the whole name as the stem, as Windows' shell
/// numbers a folder. As bytes, so a name that is not UTF-8 keeps them. The one way every free
/// name is made: a copy's, a restore's, a put's, and the names the shell is expected to give.
pub(crate) fn numbered(name: &std::ffi::OsStr, whole: bool) -> impl Iterator<Item = std::ffi::OsString> + '_ {
    let p = Path::new(name);
    let (stem, ext) = match (p.file_stem(), p.extension()) {
        (Some(s), e) if !whole => (s, e),
        _ => (name, None),
    };
    (2..).map(move |n| {
        let mut s = stem.to_os_string();
        s.push(format!(" ({n})"));
        if let Some(e) = ext {
            s.push(".");
            s.push(e);
        }
        s
    })
}

pub fn mkdir(path: &Path) -> io::Result<()> {
    mkdir_locked(path, None)
}

/// `mkdir`, with the password of the locked 7z `path` is inside.
pub fn mkdir_locked(path: &Path, password: Option<&str>) -> io::Result<()> {
    writable(path)?;
    if let Some((archive, inner)) = into_archive(path) {
        return crate::archive::mkdir(&archive, &inner, password);
    }
    fs::create_dir_all(path)
}

// ---------------------------------------------------------------- macOS's protected folders

/// Other apps' data on a Mac, which no walk of Coxswain's opens or stats: each touch can raise
/// "Coxswain would like to access data from other apps", again after every update of an app
/// that is not signed with a Developer ID. That is `~/Library` but its cloud folders, the Data
/// volume's second view of the disk, the per-user temporary folders, the Trash, and the
/// libraries of Photos, Music and TV. On every system, ZFS's control folder `.zfs` too: with
/// `snapdir=visible` every snapshot of the dataset is below it, and a walk would read the whole
/// dataset once for each. A folder the user opens is listed all the same: this is for walks.
pub fn protected(path: &Path) -> bool {
    if path.file_name().is_some_and(|n| n == ".zfs") && path.join("snapshot").is_dir() {
        return true;
    }
    #[cfg(target_os = "macos")]
    {
        static HOME: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();
        if let Some(home) = HOME.get_or_init(crate::dirs::home_dir) {
            return protected_in(home, path);
        }
    }
    let _ = path;
    false
}

/// `protected` for Space, which the user asked to see whole: `~/Library` is walked (its caches,
/// Developer and Application Support count), but not the folders whose every touch asks for
/// another app's permission: Containers, Group Containers and the data vaults of Mail, Messages,
/// Safari and the like. The rest of `protected` holds (the Photos libraries, the Trash, `.zfs`).
pub fn protected_for_space(path: &Path) -> bool {
    if path.file_name().is_some_and(|n| n == ".zfs") && path.join("snapshot").is_dir() {
        return true;
    }
    #[cfg(target_os = "macos")]
    {
        static HOME: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();
        if let Some(home) = HOME.get_or_init(crate::dirs::home_dir) {
            return protected_for_space_in(home, path);
        }
    }
    let _ = path;
    false
}

/// `protected_for_space`, for the home folder `home`.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn protected_for_space_in(home: &Path, path: &Path) -> bool {
    const VAULTS: [&str; 16] = [
        "Containers",
        "Group Containers",
        "Mail",
        "Messages",
        "Safari",
        "Calendars",
        "Reminders",
        "HomeKit",
        "Suggestions",
        "Cookies",
        "IdentityServices",
        "Biome",
        "Metadata/CoreSpotlight",
        "Application Support/AddressBook",
        "Application Support/CallHistoryDB",
        "Application Support/com.apple.TCC",
    ];
    match path.strip_prefix(home.join("Library")) {
        Ok(rest) => VAULTS.iter().any(|v| rest.starts_with(v)),
        Err(_) => protected_in(home, path),
    }
}

/// `protected`, for the home folder `home`.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn protected_in(home: &Path, path: &Path) -> bool {
    // iCloud Drive and the cloud apps' folders: found by name as the cloud rules say.
    const KEEP: [&str; 2] = ["CloudStorage", "Mobile Documents"];
    const BUNDLES: [&str; 6] = [
        "photoslibrary",
        "photolibrary",
        "migratedphotolibrary",
        "aplibrary",
        "musiclibrary",
        "tvlibrary",
    ];
    if let Ok(rest) = path.strip_prefix(home.join("Library")) {
        return rest
            .components()
            .next()
            .is_some_and(|c| !KEEP.iter().any(|k| c.as_os_str() == *k));
    }
    path.starts_with("/System/Volumes")
        || path.starts_with("/private/var/folders")
        || path == home.join(".Trash")
        || path
            .extension()
            .is_some_and(|e| BUNDLES.iter().any(|b| e.eq_ignore_ascii_case(b)))
}

/// `fs::read_dir` for walks. On a Mac a folder refused once (Desktop, Documents, Downloads, a
/// removable or network volume the user did not allow) is not asked for again while this
/// process runs: one privacy prompt per folder, not one per walk.
pub fn read_dir(dir: &Path) -> io::Result<fs::ReadDir> {
    static REFUSED: std::sync::LazyLock<std::sync::Mutex<std::collections::HashSet<PathBuf>>> =
        std::sync::LazyLock::new(Default::default);
    if cfg!(target_os = "macos") {
        read_dir_once(&REFUSED, dir)
    } else {
        fs::read_dir(dir)
    }
}

fn read_dir_once(
    refused: &std::sync::Mutex<std::collections::HashSet<PathBuf>>,
    dir: &Path,
) -> io::Result<fs::ReadDir> {
    if refused
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .contains(dir)
    {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let rd = fs::read_dir(dir);
    if rd
        .as_ref()
        .is_err_and(|e| e.kind() == io::ErrorKind::PermissionDenied)
    {
        refused
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(dir.to_path_buf());
    }
    rd
}

/// The space free to this user on the disk `dir` is on, when the system says.
pub fn free_space(dir: &Path) -> Option<u64> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        let c = std::ffi::CString::new(dir.as_os_str().as_bytes()).ok()?;
        // SAFETY: statvfs fills the zeroed struct it is given.
        let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
        if unsafe { libc::statvfs(c.as_ptr(), &mut st) } != 0 {
            return None;
        }
        #[allow(clippy::unnecessary_cast)] // the types differ between systems
        Some((st.f_bavail as u64).saturating_mul(st.f_frsize as u64))
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        let wide: Vec<u16> = dir.as_os_str().encode_wide().chain([0]).collect();
        let mut free = 0u64;
        // SAFETY: the path ends with a NUL; the counts not wanted are null.
        let ok = unsafe {
            windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(
                wide.as_ptr(),
                &mut free,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        (ok != 0).then_some(free)
    }
}

/// Total bytes and file count under `path`, in parallel: what a copy or an archive of it
/// writes, every name of a file counted and disks mounted below it walked too. Symlinks are
/// counted, not followed; unreadable parts, and other apps' data on a Mac (`protected`) below
/// it, are skipped. The size a listing shows is `sizes::walk`.
pub fn dir_size(path: &Path) -> (u64, u64) {
    // Never stopped, so always measured.
    crate::sizes::walk_all(path, &std::sync::atomic::AtomicBool::new(false)).unwrap_or_default()
}

/// What Properties shows of a file or folder: the basics, and where the system has them, its
/// ZFS dataset, its package and its flags.
#[derive(Clone, Debug, Serialize)]
pub struct Props {
    pub path: PathBuf,
    /// "file", "folder" or "symlink"; the apps show it in their language.
    pub kind: &'static str,
    pub link_target: Option<PathBuf>,
    pub size: u64,
    pub files: u64,
    /// A folder that could not be listed: why, in plain words. Its size and count are then
    /// unknown, not 0.
    pub unreadable: Option<String>,
    pub created: Option<u64>,
    pub modified: Option<u64>,
    pub accessed: Option<u64>,
    pub readonly: bool,
    /// Unix permission bits, e.g. 0o644, and owner ids.
    pub mode: Option<u32>,
    pub uid: Option<u32>,
    pub gid: Option<u32>,
    /// The owner's and group's names, as `ls -l` shows them: `user:group` (an id stays where it
    /// has no name).
    pub owner: Option<String>,
    /// The ZFS dataset it is on, and how many snapshots that has.
    pub zfs: Option<crate::zfs::Facts>,
    pub snapshots: Option<usize>,
    /// The FreeBSD package it belongs to.
    pub package: Option<String>,
    pub flags: Option<crate::flags::Flags>,
    /// A disk image's facts (`disk_image::facts`), as (label, value) lines, and what can be done
    /// with it next.
    pub disk_image: Option<Vec<(String, String)>>,
    pub disk_next: Option<crate::disk_image::Next>,
    /// What an old picture, a tracker module, a mailbox, a comic or a dBase table holds
    /// (`facts::of`), as (label, value) lines.
    pub facts: Option<Vec<(String, String)>>,
}

/// Properties of `path`: a folder's size is a walk of it, and the facts run `zfs` and `pkg`,
/// so not on a thread that draws.
pub fn properties(path: &Path) -> io::Result<Props> {
    let lmeta = fs::symlink_metadata(path)?;
    let meta = fs::metadata(path).unwrap_or_else(|_| lmeta.clone());
    // As the listing measures it: on its disk, a file with several names once.
    let (size, files) = crate::sizes::walk(path, &std::sync::atomic::AtomicBool::new(false)).unwrap_or_default();
    let unreadable = meta
        .is_dir()
        .then(|| fs::read_dir(path).err())
        .flatten()
        .map(|e| plain_kind(e.kind()).unwrap_or_else(|| cause(&e.to_string())));
    #[cfg(unix)]
    let (mode, uid, gid) = {
        use std::os::unix::fs::MetadataExt;
        (
            Some(meta.mode() & 0o7777),
            Some(meta.uid()),
            Some(meta.gid()),
        )
    };
    #[cfg(not(unix))]
    let (mode, uid, gid) = (None, None, None);
    #[cfg(unix)]
    let owner = uid.zip(gid).map(|(u, g)| owner_names(u, g));
    #[cfg(not(unix))]
    let owner = None;
    let disk = (meta.is_file() && crate::disk_image::named(path))
        .then(|| crate::disk_image::facts(path))
        .flatten();
    let zfs = crate::zfs::facts(path);
    let snapshots = zfs
        .as_ref()
        .and_then(|f| crate::zfs::snapshots(&f.dataset).ok())
        .map(|v| v.len());
    Ok(Props {
        kind: if lmeta.is_symlink() {
            "symlink"
        } else if meta.is_dir() {
            "folder"
        } else {
            "file"
        },
        link_target: fs::read_link(path).ok(),
        size,
        files,
        unreadable,
        created: secs(meta.created()),
        modified: secs(meta.modified()),
        accessed: secs(meta.accessed()),
        readonly: meta.permissions().readonly(),
        mode,
        uid,
        gid,
        owner,
        zfs,
        snapshots,
        package: if lmeta.is_dir() {
            None
        } else {
            crate::bsd::package_of(path)
        },
        flags: crate::flags::read(path),
        facts: ((meta.is_file() || crate::neural::named(path)) && disk.is_none()).then(|| crate::facts::of(path)).flatten(),
        disk_image: disk.as_ref().map(crate::disk_image::lines),
        disk_next: disk.map(|_| crate::disk_image::next()),
        path: path.to_path_buf(),
    })
}

/// `user:group` for the ids, from the system's user and group databases; an id without a name
/// stays a number.
#[cfg(unix)]
fn owner_names(uid: u32, gid: u32) -> String {
    use std::ffi::CStr;
    let mut buf = vec![0 as libc::c_char; 16 * 1024];
    // The name a lookup found (`rc` 0, `found` set), or the number.
    let named = |rc: libc::c_int, found: bool, name: *const libc::c_char, id: u32| {
        if rc == 0 && found {
            // SAFETY: a found entry's name is a NUL-ended string in `buf`, read before `buf`
            // is used again.
            unsafe { CStr::from_ptr(name) }
                .to_string_lossy()
                .into_owned()
        } else {
            id.to_string()
        }
    };
    // SAFETY: getpwuid_r and getgrgid_r fill the zeroed struct they are given, pointing into
    // `buf`, and set `found` to it or to null.
    let mut pw: libc::passwd = unsafe { std::mem::zeroed() };
    let mut found = std::ptr::null_mut();
    let rc = unsafe { libc::getpwuid_r(uid, &mut pw, buf.as_mut_ptr(), buf.len(), &mut found) };
    let user = named(rc, !found.is_null(), pw.pw_name, uid);
    let mut gr: libc::group = unsafe { std::mem::zeroed() };
    let mut found = std::ptr::null_mut();
    let rc = unsafe { libc::getgrgid_r(gid, &mut gr, buf.as_mut_ptr(), buf.len(), &mut found) };
    let group = named(rc, !found.is_null(), gr.gr_name, gid);
    format!("{user}:{group}")
}

/// Open with the desktop's default application, detached.
pub fn open_default(path: &Path) -> io::Result<()> {
    #[cfg(windows)]
    {
        windows_open(path)
    }
    #[cfg(not(windows))]
    {
        let opener = crate::termux::url_opener(path).or_else(crate::termux::opener).unwrap_or_else(|| {
            (if cfg!(target_os = "macos") {
                "open"
            } else {
                "xdg-open"
            })
            .into()
        });
        let mut c = crate::tools::command(opener);
        c.arg(path);
        // An opener that finds no application says so and stops at once: that is an error, not
        // "opened".
        crate::tools::spawn_watched(c, std::time::Duration::from_secs(1)).map_err(opener_said)
    }
}

/// An opener that started and then stopped with an error says it in its own words (a shell
/// script's line number among them): `xdg-open` exit 3 and macOS `open`'s "No application knows
/// how to open" mean no application is set; anything else shows its first line. One that would
/// not start keeps its error.
#[cfg(not(windows))]
fn opener_said(e: io::Error) -> io::Error {
    let Some(x) = e.get_ref().and_then(|r| r.downcast_ref::<crate::tools::Exited>()) else {
        return e;
    };
    if x.code == Some(3) || x.text.contains("No application knows how to open") {
        io::Error::other(crate::t!("err.no_application"))
    } else {
        io::Error::other(plain_words(&x.text))
    }
}

/// The shell's own "open", called directly: no `cmd /C start`, which would expand `%NAME%` in
/// the file's name and act on `&`.
#[cfg(windows)]
fn windows_open(path: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::System::Com::{
        COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize,
    };
    use windows_sys::Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL};
    let wide = |s: &std::ffi::OsStr| s.encode_wide().chain([0]).collect::<Vec<u16>>();
    let (verb, file) = (wide("open".as_ref()), wide(path.as_os_str()));
    // SAFETY: both strings end in a NUL and outlive the call; COM is released only when this
    // call initialised it.
    let code = unsafe {
        let com = CoInitializeEx(
            std::ptr::null(),
            (COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) as u32,
        );
        let r = ShellExecuteW(
            std::ptr::null_mut(),
            verb.as_ptr(),
            file.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        );
        if com >= 0 {
            CoUninitialize();
        }
        r as isize
    };
    // Above 32 is success; 31 is "no association"; else the code is a Win32 error number.
    match code {
        33.. => Ok(()),
        31 => Err(io::Error::other(crate::t!("err.no_application"))),
        _ => Err(io::Error::from_raw_os_error(code as i32)),
    }
}

/// `bytes` with each byte `safe` finds as it is and every other as `%XX` (capitals).
pub fn percent_encode(bytes: &[u8], safe: impl Fn(u8) -> bool) -> String {
    use std::fmt::Write;
    let mut out = String::with_capacity(bytes.len());
    for &b in bytes {
        if safe(b) {
            out.push(b as char);
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

/// `%XX` undone, as in a `file://` link: a `%` without two digits of sixteen after it stays.
pub fn percent_decode(bytes: &[u8]) -> Vec<u8> {
    let digit = |at: usize| bytes.get(at).and_then(|b| (*b as char).to_digit(16));
    let (mut out, mut at) = (Vec::with_capacity(bytes.len()), 0);
    while at < bytes.len() {
        match (bytes[at], digit(at + 1), digit(at + 2)) {
            (b'%', Some(high), Some(low)) => {
                out.push((high * 16 + low) as u8);
                at += 3;
            }
            (byte, ..) => {
                out.push(byte);
                at += 1;
            }
        }
    }
    out
}

/// `p` with its links followed, as a path to show and to go to: on Windows without the `\\?\`
/// that `std::fs::canonicalize` puts in front (`C:\Users`, not `\\?\C:\Users`), where the
/// path does without it.
pub fn canonical(p: &Path) -> io::Result<PathBuf> {
    dunce::canonicalize(p)
}

/// `p` without the `\\?\` in front on Windows where the path does without it (as `canonical`
/// gives it), read from the path alone; anywhere else `p` as it is.
pub fn without_verbatim(p: &Path) -> &Path {
    dunce::simplified(p)
}

/// `s` as a path: `~` is the home folder, and a relative path starts from `base`.
pub fn resolve(base: &Path, s: &str) -> PathBuf {
    let s = s.trim();
    let p = match s.strip_prefix('~') {
        Some(rest) if rest.is_empty() || rest.starts_with(['/', '\\']) => crate::dirs::home_dir()
            .unwrap_or_default()
            .join(rest.trim_start_matches(['/', '\\'])),
        _ => PathBuf::from(s),
    };
    if p.is_absolute() { p } else { base.join(p) }
}

/// A path a file names (a BOM's source file, a provenance's subject) as an existing file or
/// folder in `dir`, or below it. Never one that climbs out: `..` is refused, a leading `/` is
/// dropped, and a part that would replace `dir` (a drive such as `C:`) makes it none.
pub fn beneath(dir: &Path, rel: &str) -> Option<PathBuf> {
    let rel = rel.trim_start_matches(['/', '\\']);
    if rel.is_empty() || rel.split(['/', '\\']).any(|s| s == "..") {
        return None;
    }
    // One part at a time, so the path has the system's separators (a file's are mostly `/`).
    let mut p = dir.to_path_buf();
    p.extend(
        rel.split(['/', '\\'])
            .filter(|s| !s.is_empty() && *s != "."),
    );
    (p.starts_with(dir) && p != dir && p.exists()).then_some(p)
}

/// Folders watched for changes (not their subfolders), for an app that reads them again when
/// something in them changes. The changes are gathered until they settle (`Settle`).
pub struct Watch {
    watcher: Option<crate::DirWatcher>,
    rx: std::sync::mpsc::Receiver<notify::Result<notify::Event>>,
    /// The folders asked for, and those of them watched (`watch_dirs`).
    asked: Vec<PathBuf>,
    watched: Vec<PathBuf>,
    settle: Settle,
}

impl Default for Watch {
    fn default() -> Self {
        let (tx, rx) = std::sync::mpsc::channel();
        Watch {
            watcher: notify::Watcher::new(tx, notify::Config::default()).ok(),
            rx,
            asked: vec![],
            watched: vec![],
            settle: Settle::default(),
        }
    }
}

impl Watch {
    /// Watch these folders and no others. A folder that cannot be watched (gone, inside an
    /// archive or a history) is left out.
    pub fn set(&mut self, dirs: Vec<PathBuf>) {
        if dirs == self.asked {
            return;
        }
        if let Some(w) = self.watcher.as_mut() {
            self.watched = watch_dirs(w, &self.watched, &dirs, &[]);
        }
        self.asked = dirs;
    }

    /// The paths changed since the last time, once they have settled; empty until then. A
    /// folder a change names itself, and one not watched yet, is watched again (`watch_dirs`).
    pub fn changed(&mut self) -> Vec<PathBuf> {
        let now = std::time::Instant::now();
        let paths: Vec<PathBuf> = self
            .rx
            .try_iter()
            .flatten()
            .filter(|e| !e.kind.is_access())
            .flat_map(|e| e.paths)
            .collect();
        self.settle.add(paths, now);
        let paths = self.settle.take(now);
        if !paths.is_empty()
            && let Some(w) = self.watcher.as_mut()
        {
            self.watched = watch_dirs(w, &self.watched, &self.asked, &paths);
        }
        paths
    }
}

/// Watch `dirs` with `w` (not their subfolders) and no others, `watched` the folders watched
/// now; gives those that are. A folder whose watch failed (not there yet, the watch limit
/// reached) is left out, so it is tried again next time. One that `changed` names itself (removed,
/// maybe made again) is watched again: its watch was of the folder that went (inotify, kqueue).
/// One not there is not asked for: FSEvents restarts its whole stream for each watch asked.
pub fn watch_dirs(w: &mut impl notify::Watcher, watched: &[PathBuf], dirs: &[PathBuf], changed: &[PathBuf]) -> Vec<PathBuf> {
    let changed: std::collections::HashSet<&PathBuf> = changed.iter().collect();
    let again = |d: &PathBuf| changed.contains(d);
    for d in watched.iter().filter(|d| !dirs.contains(d) || again(d)) {
        let _ = w.unwatch(d);
    }
    dirs.iter()
        .filter(|d| (watched.contains(d) && !again(d)) || (d.is_dir() && w.watch(d, notify::RecursiveMode::NonRecursive).is_ok()))
        .cloned()
        .collect()
}

/// The folders in `dirs` that these changed paths are, or are in. macOS names a change by its
/// real path (`/private/var` for `/var`, a link followed, the letter case on disk), so a folder
/// matches by its own path or its real one (a folder gone by its parent's real path). Other
/// systems name it by the path it is watched by.
pub fn changed_dirs<'a>(dirs: &'a [PathBuf], paths: &[PathBuf]) -> Vec<&'a PathBuf> {
    let hit = |d: &Path| paths.iter().any(|p| p == d || p.parent() == Some(d));
    dirs.iter()
        .filter(|d| {
            hit(d)
                || cfg!(target_os = "macos") && std::fs::canonicalize(d)
                    .ok()
                    .or_else(|| Some(std::fs::canonicalize(d.parent()?).ok()?.join(d.file_name()?)))
                    .is_some_and(|real| real != **d && hit(&real))
        })
        .collect()
}

/// Changes gathered until none has come for `QUIET`, or for `MOST` at most while they keep
/// coming: a build or a copy writes many files, and they are read again once.
#[derive(Default)]
pub struct Settle {
    paths: std::collections::HashSet<PathBuf>,
    first: Option<std::time::Instant>,
    last: Option<std::time::Instant>,
}

impl Settle {
    const QUIET: std::time::Duration = std::time::Duration::from_millis(250);
    const MOST: std::time::Duration = std::time::Duration::from_secs(2);

    pub fn add(&mut self, paths: Vec<PathBuf>, now: std::time::Instant) {
        if !paths.is_empty() {
            self.first.get_or_insert(now);
            self.last = Some(now);
            self.paths.extend(paths);
        }
    }

    pub fn take(&mut self, now: std::time::Instant) -> Vec<PathBuf> {
        match (self.first, self.last) {
            (Some(first), Some(last)) if now - last >= Self::QUIET || now - first >= Self::MOST => {
                (self.first, self.last) = (None, None);
                self.paths.drain().collect()
            }
            _ => vec![],
        }
    }
}

/// An error's cause in one line, as a dialog says it under a title that names what failed: the
/// first line, without the path before it and the OS error number. The raw text goes under
/// Details. (The desktop app's `errors.js` does the same.)
pub fn cause(err: &str) -> String {
    let first = err.lines().next().unwrap_or_default().trim();
    let first = first
        .rsplit_once(" (os error ")
        .filter(|(_, n)| n.ends_with(')'))
        .map_or(first, |(t, _)| t)
        .trim();
    match first
        .rsplit_once(": ")
        .map(|(_, tail)| tail.trim())
        .filter(|t| !t.is_empty())
    {
        Some(tail) => {
            let first = tail.chars().next().map_or(0, char::len_utf8);
            crate::i18n::caps(&tail[..first]) + &tail[first..]
        }
        None => first.to_string(),
    }
}

/// A system error in plain words, in the current language ("No permission", "Not found"), or
/// `None` for one that has none.
pub fn plain_kind(kind: io::ErrorKind) -> Option<String> {
    use io::ErrorKind as K;
    let key = match kind {
        K::PermissionDenied => "oserr.permission",
        K::NotFound => "oserr.not_found",
        K::AlreadyExists => "oserr.exists",
        K::StorageFull | K::QuotaExceeded => "oserr.full",
        K::ReadOnlyFilesystem => "oserr.read_only",
        K::DirectoryNotEmpty => "oserr.not_empty",
        K::NotADirectory => "oserr.not_folder",
        K::IsADirectory => "oserr.is_folder",
        K::ResourceBusy | K::ExecutableFileBusy => "oserr.busy",
        K::InvalidFilename => "oserr.bad_name",
        K::FileTooLarge => "oserr.too_large",
        K::TimedOut => "oserr.timed_out",
        K::StaleNetworkFileHandle | K::NetworkDown | K::NetworkUnreachable | K::HostUnreachable => "oserr.network",
        K::ConnectionRefused => "oserr.refused",
        K::CrossesDevices => "oserr.other_disk",
        _ => return None,
    };
    Some(crate::t!(key))
}

/// A status line's error in plain words: its first line, with what the system said
/// ("Permission denied (os error 13)") as `plain_kind` says it. A text it changed goes, whole,
/// to helper.log.
pub fn plain(raw: &str) -> String {
    let out = plain_words(raw);
    if out != raw.trim() {
        crate::helper::app_log(raw.trim());
    }
    out
}

/// `plain` without the log: for a text drawn again and again.
pub fn plain_words(raw: &str) -> String {
    plain_line(raw.lines().find(|l| !l.trim().is_empty()).unwrap_or_default().trim())
}

fn plain_line(line: &str) -> String {
    // "…: Permission denied (os error 13)": the number says what it is on every system.
    let (said, kind) = match line.rsplit_once(" (os error ").and_then(|(t, n)| Some((t, n.strip_suffix(')')?.parse::<i32>().ok()?))) {
        Some((t, n)) => (t, io::Error::from_raw_os_error(n).kind()),
        None => {
            // An error made from a kind alone says it in English: "entity not found".
            let tail = line.rsplit_once(": ").map_or(line, |(_, t)| t);
            match KINDS.iter().find(|k| io::Error::from(**k).to_string() == tail) {
                Some(k) => (line, *k),
                None => return line.to_string(),
            }
        }
    };
    let Some(words) = plain_kind(kind) else { return line.to_string() };
    match said.rsplit_once(": ") {
        Some((head, _)) => format!("{head}: {words}"),
        None => words,
    }
}

/// The kinds `plain_kind` has words for, to know them by their English text.
const KINDS: &[io::ErrorKind] = &[
    io::ErrorKind::PermissionDenied,
    io::ErrorKind::NotFound,
    io::ErrorKind::AlreadyExists,
    io::ErrorKind::StorageFull,
    io::ErrorKind::ReadOnlyFilesystem,
    io::ErrorKind::DirectoryNotEmpty,
    io::ErrorKind::NotADirectory,
    io::ErrorKind::IsADirectory,
    io::ErrorKind::ResourceBusy,
    io::ErrorKind::InvalidFilename,
    io::ErrorKind::FileTooLarge,
    io::ErrorKind::TimedOut,
];

#[cfg(test)]
mod tests {
    /// A group named as the user, with no one listed in it, is still shared when another
    /// account has it as its primary group; a password database without the user is not whole.
    #[cfg(unix)]
    #[test]
    fn personal_group_is_the_users_alone() {
        let me = b"ann".to_vec();
        assert!(super::personal(1000, 1000, &me, b"ann", &[], &[(0, 0), (1000, 1000), (1001, 1001)]));
        assert!(super::personal(1000, 1000, &me, b"ann", std::slice::from_ref(&me), &[(1000, 1000)]));
        assert!(!super::personal(1000, 1000, &me, b"ann", &[], &[(1000, 1000), (1001, 1000)]), "another's primary group");
        assert!(!super::personal(1000, 1000, &me, b"ann", &[b"bob".to_vec()], &[(1000, 1000)]), "another listed");
        assert!(!super::personal(1000, 100, &me, b"users", &[], &[(1000, 100)]), "not named as the user");
        assert!(!super::personal(1000, 1000, &me, b"ann", &[], &[(1001, 1001)]), "the walk missed the user");
        // The system's own answer, whatever it is, comes without failing.
        let _ = super::personal_gid();
    }

    /// Root passes another user's folder that only its owner may write (a CI runner's checkout,
    /// a user's home), never one with the sticky bit or its group or others writing, one in a
    /// folder others may write, the disk's top, nor a second user's below it; a user does not.
    #[cfg(unix)]
    #[test]
    fn root_passes_a_users_own_folder() {
        super::PERSONAL_GID.set(Some(Some(0)));
        let p = Some(0o40755);
        assert!(super::passable(1001, 1001, 0o40755, 0, p, None, || false));
        assert!(super::passable(1001, 1001, 0o40755, 0, p, Some(1001), || false), "the same user's again");
        assert!(!super::passable(1002, 1002, 0o40755, 0, p, Some(1001), || false), "another user's after one");
        assert!(super::passable(0, 0, 0o40755, 0, p, Some(1001), || false), "root's after one");
        assert!(!super::passable(1001, 1001, 0o41777, 0, p, None, || false), "sticky: its owner swaps in it");
        assert!(!super::passable(1001, 0, 0o40775, 0, p, None, || false), "its group may write, root's own group too");
        assert!(!super::passable(1001, 1001, 0o40777, 0, p, None, || false), "anyone may write");
        assert!(!super::passable(1001, 1001, 0o40755, 0, Some(0o41777), None, || false), "in a folder anyone may make it in");
        assert!(!super::passable(1001, 1001, 0o40755, 0, None, None, || false), "the disk's top: the bin's own rule");
        assert!(!super::passable(1001, 1001, 0o40755, 1000, p, None, || false), "a user passes only their own or root's");
        assert!(super::passable(0, 0, 0o40755, 1000, None, None, || false));
        super::PERSONAL_GID.set(None);
    }

    /// An error from inside a passing folder names the path it would have had, not the hidden one.
    #[test]
    fn an_error_from_a_passing_folder_names_the_final_path() {
        let d = super::Scratch::named("told");
        let dir = super::passing_dir(&d.join("x"), true).unwrap();
        let e = std::io::Error::other(format!("{}: why", dir.path.join("x").join("sub").display()));
        assert_eq!(dir.end(Err(e)).unwrap_err().to_string(), format!("{}: why", d.join("x").join("sub").display()));
    }

    /// A group's member list read where macOS's getgrgid_r leaves it: at an odd offset in a
    /// byte buffer (a debug build stops on a misaligned read).
    #[cfg(unix)]
    #[test]
    fn group_members_are_read_at_any_offset() {
        let (ann, bob) = (c"ann", c"bob");
        let list = [ann.as_ptr().cast_mut(), bob.as_ptr().cast_mut(), std::ptr::null_mut()];
        let size = std::mem::size_of_val(&list);
        let mut buf = vec![0u8; size + 1];
        // SAFETY: the list's bytes copied past the buffer's first byte, inside it.
        unsafe { std::ptr::copy_nonoverlapping(list.as_ptr().cast::<u8>(), buf.as_mut_ptr().add(1), size) };
        // SAFETY: a null-ended list of C strings, read unaligned.
        let got = unsafe { super::group_members(buf.as_ptr().add(1).cast()) };
        assert_eq!(got, [b"ann".to_vec(), b"bob".to_vec()]);
        // SAFETY: null is an empty list.
        assert!(unsafe { super::group_members(std::ptr::null()) }.is_empty());
    }

    /// The bytes a listing holds for its entries' names and paths, past the entries themselves.
    fn held(v: &[super::Entry]) -> usize {
        v.iter().map(|e| e.name.capacity() + e.path.capacity()).sum()
    }

    /// A panel's listing (`list_lean`) of a folder deep down, on disk and in a zip, holds each
    /// name and no path: n against 8n entries, its bytes grow with the names alone, and every
    /// entry still gives its whole path.
    #[test]
    fn sort_keys_hold_their_bytes_and_4_an_entry() {
        let entries = |k: usize| {
            (0..k).map(|i| super::Entry { name: format!("Game {i:05} – Ålborg.sgf"), ..Default::default() }).collect::<Vec<_>>()
        };
        let (small, big) = (entries(1000), entries(8000));
        let (ks, kb) = (super::Keys::of(&small, |e| e.name.as_str()), super::Keys::of(&big, |e| e.name.as_str()));
        let own = |v: &[super::Entry]| v.iter().map(|e| crate::collate::key(&e.name).len() - 1 - e.name.len()).sum::<usize>();
        // The keys' own bytes, 4 an entry, and some bytes a block: no more.
        assert!(ks.bytes() <= own(&small) + 4 * small.len() + 256, "{} against {}", ks.bytes(), own(&small));
        assert!(kb.bytes() <= 8 * ks.bytes() + 2 * 256, "8n: eight times n");
        // Each key on its own, with its name again, took more than twice that.
        let apart = |v: &[super::Entry]| v.iter().map(|e| 2 * std::mem::size_of::<Vec<u8>>() + crate::collate::key(&e.name).capacity()).sum::<usize>();
        assert!(2 * kb.bytes() < apart(&big), "{} against {}", kb.bytes(), apart(&big));
        // And they sort as those did.
        let mut a = big.clone();
        super::sort(&mut a, super::SortKey::Name, false);
        let mut b = big;
        b.sort_by_cached_key(|e| crate::collate::key(&e.name));
        assert!(a.iter().zip(&b).all(|(x, y)| x.name == y.name));
    }

    #[test]
    fn lean_listings_hold_names_not_paths() {
        use std::io::Write;
        let d = super::Scratch::named("lean");
        let deep = d.join("a-folder-with-a-long-name/another-folder-below-it/and-one-more-folder-below");
        let zip = d.join("games.zip");
        let (n, names) = (250, |k: usize| (0..k).map(|i| format!("game-{i:05}.sgf")).collect::<Vec<_>>());
        for (k, dir) in [(n, deep.join("n")), (8 * n, deep.join("8n"))] {
            std::fs::create_dir_all(&dir).unwrap();
            for f in names(k) {
                std::fs::write(dir.join(f), "").unwrap();
            }
        }
        let mut z = zip::ZipWriter::new(std::fs::File::create(&zip).unwrap());
        for (k, top) in [(n, "n"), (8 * n, "8n")] {
            for f in names(k) {
                z.start_file(format!("collections/{top}/{f}"), zip::write::SimpleFileOptions::default()).unwrap();
                z.write_all(b"(;)").unwrap();
            }
        }
        z.finish().unwrap();
        let name_bytes = |k: usize| names(k).iter().map(String::len).sum::<usize>();
        for (n_dir, n8_dir) in [(deep.join("n"), deep.join("8n")), (zip.join("collections/n"), zip.join("collections/8n"))] {
            let (small, _) = super::list_lean(&n_dir, true).unwrap();
            let (mut big, _) = super::list_lean(&n8_dir, true).unwrap();
            let (mut full, _) = super::list_with_archive(&n8_dir, true).unwrap();
            big.sort_by(|a, b| a.name.cmp(&b.name));
            full.sort_by(|a, b| a.name.cmp(&b.name));
            assert_eq!((small.len(), big.len(), full.len()), (n + 1, 8 * n + 1, 8 * n + 1));
            // `..` keeps its path; the rest hold their names, and nothing for a path.
            let up = |v: &[super::Entry]| v.iter().filter(|e| e.is_parent()).map(|e| e.name.capacity() + e.path.capacity()).sum::<usize>();
            assert_eq!(held(&small) - up(&small), name_bytes(n), "{}", n_dir.display());
            assert_eq!(held(&big) - up(&big), name_bytes(8 * n), "8n: eight times the names, no more");
            assert!(held(&full) > held(&big) + 8 * n * n8_dir.as_os_str().len(), "the full listing holds every path");
            for (l, f) in big.iter().zip(&full) {
                assert_eq!(l.path_in(&n8_dir), f.path.as_path());
            }
        }
    }

    /// A folder shows as `C:\…`, never as `\\?\C:\…`, and still names the same folder.
    #[test]
    fn canonical_paths_have_no_verbatim_prefix() {
        let d = super::Scratch::named("canonical");
        let c = super::canonical(&d).unwrap();
        assert!(!c.to_string_lossy().starts_with(r"\\?\"), "{}", c.display());
        assert_eq!(std::fs::canonicalize(&c).unwrap(), std::fs::canonicalize(&*d).unwrap());
    }

    /// A folder being copied is shut, and noted as the one made, until it has its name; only then
    /// has it its original's mode. One taken away goes whole, read-only folders in it too, but never
    /// another folder put at its name.
    #[test]
    #[cfg(unix)]
    fn a_passing_folder_is_shut_until_named_and_only_it_is_removed() {
        use std::os::unix::fs::PermissionsExt;
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o7777;
        let d = super::Scratch::named("passing-shut");
        let from = d.join("from");
        // No file in it: the hook below is for the folder's own name.
        std::fs::create_dir_all(from.join("sub")).unwrap();
        for p in ["sub", ""] {
            std::fs::set_permissions(from.join(p), std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        super::MEANWHILE.set(Some(|to| {
            let passing = std::fs::read_dir(to.parent().unwrap()).unwrap().map(|e| e.unwrap().path()).find(|p| p.to_string_lossy().contains(".coxswain-tmp-")).unwrap();
            let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o7777;
            assert_eq!((mode(&passing), mode(&passing.join("sub"))), (0o700, 0o755));
            std::fs::write(to.with_file_name("looked"), "").unwrap();
        }));
        super::copy(&from, &d.join("to")).unwrap();
        super::MEANWHILE.set(None);
        assert!(d.join("looked").exists());
        assert_eq!((mode(&d.join("to")), mode(&d.join("to/sub"))), (0o755, 0o755));

        // Something put in it before it was looked at: refused, and that stays.
        super::PASSING_MADE.set(Some(|p| std::fs::write(p.join("theirs"), "t").unwrap()));
        let e = super::copy(&from, &d.join("no")).unwrap_err().to_string();
        assert!(super::PASSING_MADE.take().is_none() && !d.join("no").exists());
        let at = std::fs::read_dir(&*d).unwrap().map(|e| e.unwrap().path()).find(|p| p.join("theirs").exists()).unwrap();
        assert!(e.contains(&*at.to_string_lossy()), "{e}");

        // A link put at its name: refused, and what it leads to stays as it is.
        std::fs::create_dir(d.join("elsewhere")).unwrap();
        super::PASSING_MADE.set(Some(|p| {
            std::fs::rename(p, p.with_file_name("moved")).unwrap();
            std::os::unix::fs::symlink(p.with_file_name("elsewhere"), p).unwrap();
        }));
        super::copy(&from, &d.join("no")).unwrap_err();
        assert!(super::PASSING_MADE.take().is_none() && !d.join("no").exists());
        assert!(std::fs::read_dir(d.join("elsewhere")).unwrap().next().is_none());

        // The disk is told by the folder it is made in, also one that cannot be read and one that
        // a relative path leaves out: neither is ever taken for a disk that cannot tell.
        let tells = |p: &Path| super::vouches(&std::fs::File::open(p).unwrap());
        let closed = d.join("closed");
        std::fs::create_dir(&closed).unwrap();
        std::fs::set_permissions(&closed, std::fs::Permissions::from_mode(0o300)).unwrap();
        for (to, tells) in [(closed.join("a"), tells(&d)), (PathBuf::from(format!("coxswain-relative-{}", std::process::id())), tells(Path::new(".")))] {
            let passing = super::passing_dir(&to, true).unwrap();
            assert_eq!(matches!(passing.held, super::Made::Told(_)), tells, "{}", to.display());
            std::fs::write(passing.path.join("x"), "x").unwrap();
            passing.remove().unwrap();
            assert!(!passing.path.exists());
        }

        // Opened to others meanwhile: nothing of it goes.
        let passing = super::passing_dir(&d.join("a"), true).unwrap();
        std::fs::write(passing.path.join("x"), "x").unwrap();
        std::fs::set_permissions(&passing.path, std::fs::Permissions::from_mode(0o770)).unwrap();
        assert_eq!(passing.remove().is_err(), tells(&d));
        assert_eq!(passing.path.join("x").exists(), tells(&d));

        for swapped in [false, true] {
            let passing = super::passing_dir(&d.join("a"), true).unwrap();
            std::fs::create_dir(passing.path.join("sub")).unwrap();
            std::fs::write(passing.path.join("sub/x"), "x").unwrap();
            std::fs::set_permissions(passing.path.join("sub"), std::fs::Permissions::from_mode(0o500)).unwrap();
            if swapped {
                std::fs::rename(&passing.path, d.join("aside")).unwrap();
                std::fs::create_dir(&passing.path).unwrap();
                std::fs::write(passing.path.join("mine"), "m").unwrap();
            }
            assert_eq!(passing.remove().is_err(), swapped);
            assert_eq!(passing.path.join("mine").exists(), swapped);
            assert_eq!(passing.path.exists(), swapped);
        }
        std::fs::set_permissions(d.join("aside/sub"), std::fs::Permissions::from_mode(0o700)).unwrap();
    }

    /// On macOS a folder may hand down an entry that lets anyone add folders. No one gets into a
    /// passing folder by it, a folder of this user's moved into one before it was shut stays, and
    /// what is copied or taken out of an archive has the entries it would have had, made there,
    /// `deny delete` among them.
    #[test]
    #[cfg(target_vendor = "apple")]
    fn a_macs_passing_folder_lets_no_one_in_and_hands_down_the_same() {
        // SAFETY: geteuid cannot fail. No ACL holds root back.
        if unsafe { libc::geteuid() } == 0 {
            return;
        }
        let d = super::Scratch::named("mac-shut");
        let chmod = |args: &[&str], p: &Path| assert!(std::process::Command::new("/bin/chmod").args(args).arg(p).status().unwrap().success());
        let seen = |p: &Path| {
            let out = std::process::Command::new("/bin/ls").arg("-lde").arg(p).output().unwrap();
            let text = String::from_utf8_lossy(&out.stdout).into_owned();
            let mode = text.chars().take(10).collect::<String>();
            (mode, text.lines().skip(1).map(|l| l.trim().to_string()).collect::<Vec<_>>())
        };
        let lets_in = |p: &Path| super::MacAcl::of(&std::fs::File::open(p).unwrap()).unwrap().is_some_and(|a| a.lets_in());
        // Every passing name below it, at any depth.
        fn left(p: &Path) -> Vec<PathBuf> {
            let mut all = vec![];
            for e in std::fs::read_dir(p).unwrap() {
                let p = e.unwrap().path();
                if p.file_name().unwrap().to_string_lossy().contains(".coxswain-tmp-") {
                    all.push(p.clone());
                }
                if p.is_dir() && !p.is_symlink() {
                    all.extend(left(&p));
                }
            }
            all
        }
        // What is there, with entries and the number of names, and why what was left cannot go.
        let told = |p: &Path| {
            let out = std::process::Command::new("/bin/ls").arg("-laeiR").arg(p).output().unwrap();
            let why: Vec<_> = left(p).iter().map(|p| (p.clone(), if p.is_dir() { std::fs::remove_dir(p) } else { std::fs::remove_file(p) })).collect();
            format!("{}\n{why:?}", String::from_utf8_lossy(&out.stdout))
        };
        let from = d.join("whole");
        std::fs::create_dir_all(from.join("sub")).unwrap();
        std::fs::write(from.join("sub/in"), "i").unwrap();
        let zip = d.join("z.zip");
        crate::archive::create(&zip, &[from.clone()]).unwrap();
        for (n, deny) in [false, true].into_iter().enumerate() {
            let giving = d.join(format!("giving{n}"));
            std::fs::create_dir(&giving).unwrap();
            for entry in [
                "everyone allow add_subdirectory,delete_child,file_inherit,directory_inherit",
                "everyone allow readattr,file_inherit",
                "everyone allow readextattr,directory_inherit,limit_inherit",
            ] {
                chmod(&["+a", entry], &giving);
            }
            if deny {
                chmod(&["+a", "everyone deny delete,file_inherit,directory_inherit"], &giving);
            }
            std::fs::create_dir_all(giving.join("made/sub")).unwrap();
            std::fs::write(giving.join("made/sub/in"), "i").unwrap();
            std::fs::write(giving.join("alone"), "i").unwrap();
            assert!(lets_in(&giving.join("made")), "without `shut` they get in");
            for within in [false, true] {
                let dir = super::passing_dir(&giving.join("x"), within).unwrap();
                assert!(!lets_in(&dir.path));
                std::fs::create_dir(dir.path.join("x")).unwrap();
                assert_eq!(seen(&dir.path.join("x")).1, seen(&giving.join(if within { "made" } else { "made/sub" })).1, "{within}");
                dir.remove().unwrap();
            }
            for (src, to, like) in [(from.clone(), "copied", "made"), (zip.join("whole"), "unpacked", "made"), (zip.join("whole/sub/in"), "file", "alone")] {
                super::copy(&src, &giving.join(to)).unwrap_or_else(|e| panic!("{to} {deny}: {e}\n{}", told(&giving)));
                assert!(left(&giving).is_empty(), "{to} {deny}: {}", told(&giving));
                for i in ["", "sub", "sub/in"].iter().take(if like == "made" { 3 } else { 1 }) {
                    let at = |n: &str| if i.is_empty() { giving.join(n) } else { giving.join(n).join(i) };
                    assert_eq!(seen(&at(to)), seen(&at(like)), "{to} {i} {deny}");
                }
            }
            if deny {
                // A file by itself in a passing folder, where only the file's own entry holds it: under
                // its name with its entries, and one that fails goes.
                let dir = super::passing_dir(&giving.join("x"), true).unwrap();
                let [one, two, probe] = ["one", "two", "probe"].map(|n| super::beside(&dir.path.join(n)));
                for p in [&one, &two, &probe] {
                    std::fs::write(p, "i").unwrap();
                }
                let held = std::fs::remove_file(&probe);
                super::put(&one, &giving.join("one")).unwrap_or_else(|e| panic!("{e}, deleting said {held:?}\n{}", told(&giving)));
                assert_eq!(seen(&giving.join("one")), seen(&giving.join("alone")));
                super::remove_passing(&two);
                super::remove_passing(&probe);
                assert!(!one.exists() && !two.exists() && !probe.exists(), "deleting said {held:?}\n{}", told(&giving));
                dir.remove().unwrap_or_else(|e| panic!("{e}\n{}", told(&giving)));
                // A whole Extract.
                let out = crate::archive::extract(&zip, &giving).unwrap_or_else(|e| panic!("{e}\n{}", told(&giving)));
                assert!(left(&giving).is_empty() && out.join("whole/sub/in").is_file(), "{}", told(&giving));
                // One whose name is taken keeps its entries and mode for the next name.
                let dir = super::passing_dir(&giving.join("x"), true).unwrap();
                let tmp = dir.path.join("x");
                std::fs::create_dir(&tmp).unwrap();
                let before = seen(&tmp);
                assert_eq!(dir.put_out(0, &tmp, &giving.join("made")).unwrap_err().kind(), std::io::ErrorKind::AlreadyExists);
                assert_eq!(seen(&tmp), before);
                dir.put_out(0, &tmp, &giving.join("x")).unwrap();
                assert_eq!(seen(&giving.join("x")), before);
                dir.remove().unwrap();
                // Lets the test's own folder go again.
                chmod(&["-R", "-N"], &giving);
                continue;
            }
            let theirs = giving.join("theirs");
            for (n, (src, to)) in [(from.clone(), "c"), (zip.join("whole"), "u")].into_iter().enumerate() {
                std::fs::create_dir(&theirs).unwrap();
                std::fs::write(theirs.join("kept"), "k").unwrap();
                super::PASSING_MADE.set(Some(|p| std::fs::rename(p.with_file_name("theirs"), p.join("theirs")).unwrap()));
                let e = super::copy(&src, &giving.join(to)).unwrap_err().to_string();
                assert!(super::PASSING_MADE.take().is_none() && !giving.join(to).exists());
                assert!(e.contains(".coxswain-tmp-"), "{e}");
                assert_eq!(left(&giving).iter().filter(|p| p.join("theirs/kept").exists()).count(), n + 1);
            }
        }
    }

    /// A passing name for a file whose name is as long as names may be stays within 255
    /// bytes, cut at a whole character.
    #[test]
    fn a_passing_name_of_a_long_name_fits() {
        let long = "é".repeat(127);
        let tmp = super::beside(&std::path::Path::new("x").join(&long));
        let name = tmp.file_name().unwrap().to_str().unwrap();
        assert!(name.len() <= 255, "{}", name.len());
        assert!(name.starts_with(&format!(".{}", "é".repeat(90))));
    }

    /// A copy's identity is read on every system (Windows: its volume and file index), and a
    /// name that holds another file is refused and taken back (#1848); a small copy and a
    /// large one each come out under their name, checked.
    #[test]
    fn a_copy_is_named_only_while_it_is_still_that_copy() {
        let d = super::Scratch::named("copy-id");
        let (a, b) = (d.join("a"), d.join("b"));
        std::fs::write(&a, "a").unwrap();
        std::fs::write(&b, "b").unwrap();
        std::fs::write(&b, "bb").unwrap();
        let id = super::id_of(&std::fs::File::open(&a).unwrap()).unwrap();
        assert_eq!(super::id_at(&a).unwrap(), Some(id));
        assert_eq!(super::still_ours(&a, id).unwrap(), id);
        assert_eq!(super::still_ours(&b, id).unwrap_err().kind(), io::ErrorKind::AlreadyExists);
        assert!(std::fs::symlink_metadata(&b).is_err(), "taken back");
        // A disk that numbers a file anew when it is named: a plain file of ours, with no other
        // name, of the copy's length and date, is the copy; with a second name it is not.
        #[cfg(unix)]
        {
            let c = d.join("c");
            std::fs::write(&c, "a").unwrap();
            if let Some(t) = id.modified {
                std::fs::File::options().write(true).open(&c).unwrap().set_modified(t).unwrap();
            }
            assert!(super::is_copy(&id, &c).unwrap());
            std::fs::hard_link(&c, d.join("c2")).unwrap();
            assert!(!super::is_copy(&id, &c).unwrap());
            std::os::unix::fs::symlink(&a, d.join("l")).unwrap();
            assert!(!super::is_copy(&id, &d.join("l")).unwrap());
            // Another owner's file of that length and date is not; a copy the disk shows under
            // another owner (sshfs) is, when the copy's own handle showed that owner too.
            std::fs::remove_file(d.join("c2")).unwrap();
            assert!(super::is_copy(&id, &c).unwrap());
            assert!(!super::is_copy(&super::Id { owner: id.owner + 1, ..id }, &c).unwrap());
        }
        assert_eq!(std::fs::read_to_string(&a).unwrap(), "a");
        for (name, len) in [("small", 5u64), ("large", super::STEP + 1)] {
            let src = d.join(format!("{name}.src"));
            std::fs::write(&src, "12345").unwrap();
            std::fs::File::options().write(true).open(&src).unwrap().set_len(len).unwrap();
            let to = d.join(name);
            let id = super::copy_file(&src, &to, false).unwrap();
            assert_eq!(super::id_at(&to).unwrap().map(|i| i.file), Some(id.file), "{name}");
            assert_eq!(std::fs::metadata(&to).unwrap().len(), len, "{name}");
        }
    }

    /// Another user, in a folder they may write that is not sticky, renames a finished copy
    /// away and puts a link to a file of ours at its passing name before it is named: the copy
    /// is refused, the name it got is taken back, and the file the link leads to keeps its date
    /// and mode, for a small and a large copy and for a move across disks (#1848).
    #[cfg(unix)]
    #[test]
    fn a_copy_swapped_for_a_link_before_its_name_reaches_nothing_else() {
        use std::os::unix::fs::PermissionsExt;
        let d = super::Scratch::named("copy-swapped");
        let victim = d.join("victim");
        std::fs::write(&victim, "mine").unwrap();
        std::fs::set_permissions(&victim, std::fs::Permissions::from_mode(0o600)).unwrap();
        let now = std::fs::metadata(&victim).unwrap().modified().unwrap();
        let old = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000);
        // Right before a name is given: the passing file beside it moved away, a link put there.
        super::MEANWHILE.set(Some(|to| {
            let dir = to.parent().unwrap();
            let prefix = format!(".{}.coxswain-tmp-", to.file_name().unwrap().to_string_lossy());
            for e in std::fs::read_dir(dir).unwrap() {
                let p = e.unwrap().path();
                if p.file_name().unwrap().to_string_lossy().starts_with(&prefix) && !p.is_symlink() {
                    std::fs::rename(&p, dir.join("stolen")).unwrap();
                    std::os::unix::fs::symlink(dir.join("victim"), &p).unwrap();
                    let _ = std::fs::remove_file(dir.join("stolen"));
                }
            }
        }));
        for (name, len) in [("small", 5u64), ("large", super::STEP + 1)] {
            let src = d.join(format!("{name}.src"));
            std::fs::write(&src, "12345").unwrap();
            std::fs::File::options().write(true).open(&src).unwrap().set_len(len).unwrap();
            std::fs::set_permissions(&src, std::fs::Permissions::from_mode(0o644)).unwrap();
            std::fs::File::open(&src).unwrap().set_modified(old).unwrap();
            let to = d.join(name);
            let r = super::copy_file(&src, &to, false);
            assert_eq!(r.unwrap_err().kind(), io::ErrorKind::AlreadyExists, "{name}");
            assert!(std::fs::symlink_metadata(&to).is_err(), "{name}: the name is taken back");
            let v = std::fs::metadata(&victim).unwrap();
            assert_eq!((v.modified().unwrap(), v.permissions().mode() & 0o777), (now, 0o600), "{name}");
            assert_eq!(std::fs::read_to_string(&victim).unwrap(), "mine");
        }
        // A move across disks: the original stays, the file the link leads to is not touched.
        let src = d.join("moved.src");
        std::fs::write(&src, "12345").unwrap();
        std::fs::set_permissions(&src, std::fs::Permissions::from_mode(0o444)).unwrap();
        let _ = xattr::set(&src, "user.coxswain", b"kept");
        super::ACROSS.set(true);
        let mut left = false;
        let r = super::bin_move(&src, &d.join("moved"), &mut left);
        super::ACROSS.set(false);
        super::MEANWHILE.set(None);
        assert!(r.is_err());
        assert_eq!(std::fs::read_to_string(&src).unwrap(), "12345");
        assert!(std::fs::symlink_metadata(d.join("moved")).is_err());
        let v = std::fs::metadata(&victim).unwrap();
        assert_eq!((v.modified().unwrap(), v.permissions().mode() & 0o777), (now, 0o600));
        assert!(xattr::get(&victim, "user.coxswain").unwrap_or(None).is_none());
    }

    /// A link another user planted at a small file's passing name is never written through: the
    /// copy fails and the link's target keeps its bytes, for a copy and for a move's copy alike
    /// (#1787). Without a plant the copy has the original's bytes and mode.
    #[cfg(unix)]
    #[test]
    fn a_small_copy_never_writes_through_a_link_at_its_passing_name() {
        use std::os::unix::fs::PermissionsExt;
        let d = super::Scratch::named("small-planted");
        let src = d.join("a.txt");
        std::fs::write(&src, "new bytes").unwrap();
        std::fs::set_permissions(&src, std::fs::Permissions::from_mode(0o640)).unwrap();
        let meta = std::fs::metadata(&src).unwrap();
        let link: fn(&Path) = |at| std::os::unix::fs::symlink(at.with_file_name("victim"), at).unwrap();
        let dangling: fn(&Path) = |at| std::os::unix::fs::symlink(at.with_file_name("nowhere"), at).unwrap();
        let file: fn(&Path) = |at| std::fs::write(at, "theirs").unwrap();
        for sync in [false, true] {
            let victim = d.join("victim");
            std::fs::write(&victim, "mine").unwrap();
            for (kind, plant) in [("link", link), ("dangling", dangling), ("file", file)] {
                let to = d.join(format!("to-{sync}-{kind}"));
                super::PASSING_FILE.set(Some(plant));
                let r = super::copy_file(&src, &to, sync);
                assert!(super::PASSING_FILE.take().is_none(), "{sync} {kind}: planted");
                assert_eq!(r.unwrap_err().kind(), io::ErrorKind::AlreadyExists, "{sync} {kind}");
                assert_eq!(std::fs::read_to_string(&victim).unwrap(), "mine", "{sync} {kind}");
                assert!(!d.join("nowhere").exists(), "{sync} {kind}: made through the link");
                assert!(!to.exists(), "{sync} {kind}");
                // What was planted is left where it is.
                let planted = std::fs::read_dir(&*d).unwrap().filter(|e| e.as_ref().unwrap().file_name().to_string_lossy().starts_with(&format!(".to-{sync}-{kind}.coxswain-tmp-"))).count();
                assert_eq!(planted, 1, "{sync} {kind}");
            }
            super::copy_whole(&src, &d.join(format!("plain-{sync}")), &meta, sync, &mut super::Late::default()).unwrap();
            let plain = d.join(format!("plain-{sync}"));
            assert_eq!(std::fs::read_to_string(&plain).unwrap(), "new bytes", "{sync}");
            assert_eq!(std::fs::metadata(&plain).unwrap().permissions().mode() & 0o777, 0o640, "{sync}");
            std::fs::remove_file(&victim).unwrap();
        }
    }

    #[cfg(unix)]
    thread_local! {
        /// A test's folder being copied into, and the folders under it seen open to others while
        /// the copy was under way.
        static INTO: std::cell::RefCell<(PathBuf, Vec<PathBuf>)> = const { std::cell::RefCell::new((PathBuf::new(), Vec::new())) };
    }

    /// Every folder under `INTO`'s (not it) that group or others can reach, open itself and all
    /// folders above it, is noted: called before each file of a copy or a move gets its name.
    #[cfg(unix)]
    fn note_open(_: &Path) {
        use std::os::unix::fs::PermissionsExt;
        fn walk(dir: &Path, reached: bool, open: &mut Vec<PathBuf>) {
            for e in std::fs::read_dir(dir).unwrap() {
                let p = e.unwrap().path();
                let m = std::fs::symlink_metadata(&p).unwrap();
                if m.is_dir() {
                    let here = reached && m.permissions().mode() & 0o077 != 0;
                    if here {
                        open.push(p.clone());
                    }
                    walk(&p, here, open);
                }
            }
        }
        INTO.with_borrow_mut(|(root, open)| walk(root, true, open));
    }

    /// A copied folder has its original's mode and date, its folders too, and none of them is
    /// open to others while the copy fills it (#1789): a private folder copied into a shared
    /// place stays private, a read-only one read-only. A folder merged into keeps its own mode.
    /// A move across disks makes its folders private until they are whole too.
    #[cfg(unix)]
    #[test]
    fn a_copied_folder_keeps_its_mode_and_date_and_is_never_open_meanwhile() {
        use std::os::unix::fs::PermissionsExt;
        let d = super::Scratch::named("copy-modes");
        let set = |p: &Path, m: u32| std::fs::set_permissions(p, std::fs::Permissions::from_mode(m)).unwrap();
        let mode = |p: &Path| std::fs::symlink_metadata(p).unwrap().permissions().mode() & 0o7777;
        struct Open(PathBuf);
        impl Drop for Open {
            fn drop(&mut self) {
                for p in ["private/ro", "shared/private/ro", "merge/private/ro", "across/ro", "moved-root/m/ro", "team/private/ro"] {
                    let _ = std::fs::set_permissions(self.0.join(p), std::fs::Permissions::from_mode(0o755));
                }
            }
        }
        let _open = Open(d.to_path_buf());
        let src = d.join("private");
        std::fs::create_dir_all(src.join("inner")).unwrap();
        std::fs::create_dir_all(src.join("ro")).unwrap();
        std::fs::create_dir_all(src.join("drop")).unwrap();
        std::fs::write(src.join("a.txt"), "a").unwrap();
        std::fs::write(src.join("inner/b.txt"), "b").unwrap();
        std::fs::write(src.join("ro/c.txt"), "c").unwrap();
        set(&src.join("a.txt"), 0o644);
        set(&src.join("inner/b.txt"), 0o600);
        set(&src.join("inner"), 0o750);
        set(&src.join("ro"), 0o555);
        // A shared drop folder keeps its sticky bit: only a file's owner may remove it there.
        set(&src.join("drop"), 0o1777);
        set(&src, 0o700);
        let old = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000);
        for p in ["ro", "inner", ""] {
            std::fs::File::open(src.join(p)).unwrap().set_modified(old).unwrap();
        }
        let check = |to: &Path| {
            assert_eq!([mode(to), mode(&to.join("inner")), mode(&to.join("ro")), mode(&to.join("drop"))], [0o700, 0o750, 0o555, 0o1777], "{}", to.display());
            assert_eq!([mode(&to.join("a.txt")), mode(&to.join("inner/b.txt"))], [0o644, 0o600]);
            for p in ["ro", "inner", ""] {
                assert_eq!(std::fs::metadata(to.join(p)).unwrap().modified().unwrap(), old, "{p} in {}", to.display());
            }
            assert_eq!(std::fs::read_to_string(to.join("ro/c.txt")).unwrap(), "c");
        };
        // Into a shared folder: made under a passing name, then named.
        let shared = d.join("shared");
        std::fs::create_dir(&shared).unwrap();
        set(&shared, 0o755);
        INTO.set((shared.clone(), vec![]));
        super::MEANWHILE.set(Some(note_open));
        let to = super::copy(&src, &shared);
        super::MEANWHILE.set(None);
        assert_eq!(INTO.take().1, Vec::<PathBuf>::new());
        check(&to.unwrap());
        // Merged into a folder that is there: it keeps its mode, what is made in it gets its own.
        let merge = d.join("merge");
        std::fs::create_dir_all(merge.join("private")).unwrap();
        set(&merge.join("private"), 0o755);
        super::copy(&src, &merge).unwrap();
        assert_eq!(mode(&merge.join("private")), 0o755);
        assert_eq!([mode(&merge.join("private/inner")), mode(&merge.join("private/ro"))], [0o750, 0o555]);
        // Into a team folder whose set-group bit its new folders take: they keep it, so files
        // made in them later get the team's group (where the system passes the bit on).
        let team = d.join("team");
        std::fs::create_dir(&team).unwrap();
        let _ = std::fs::set_permissions(&team, std::fs::Permissions::from_mode(0o2775));
        std::fs::create_dir(team.join("probe")).unwrap();
        let passed = mode(&team.join("probe")) & 0o2000;
        std::fs::remove_dir(team.join("probe")).unwrap();
        let copied = super::copy(&src, &team).unwrap();
        assert_eq!([mode(&copied), mode(&copied.join("inner")), mode(&copied.join("drop"))], [0o700 | passed, 0o750 | passed, 0o1777 | passed]);
        // A move across disks: private while it is filled, its own mode once whole.
        let across = super::copy(&src, &d.join("across")).unwrap();
        check(&across);
        INTO.set((d.join("moved-root"), vec![]));
        std::fs::create_dir(d.join("moved-root")).unwrap();
        let moved_in = d.join("moved-root/m");
        super::ACROSS.set(true);
        super::MEANWHILE.set(Some(note_open));
        let mut left = false;
        let r = super::bin_move(&across, &moved_in, &mut left);
        super::MEANWHILE.set(None);
        super::ACROSS.set(false);
        r.unwrap();
        assert_eq!(INTO.take().1, Vec::<PathBuf>::new());
        // Looked at where the move put it: moved into another folder by a rename, a folder
        // gets a new date on UFS (its `..` is written again).
        check(&moved_in);
    }

    /// A move across disks cut short leaves the folders it made, with what went over, this
    /// user's alone (`0700`): writable, so undo can empty and remove them, and never wider than
    /// their originals, whose owner, group and ACLs are carried only once all in them is over
    /// (#1789).
    #[cfg(unix)]
    #[test]
    fn a_move_cut_short_leaves_its_folders_this_user_s_alone() {
        use std::os::unix::fs::PermissionsExt;
        let d = super::Scratch::named("move-cut-modes");
        let set = |p: &Path, m: u32| std::fs::set_permissions(p, std::fs::Permissions::from_mode(m)).unwrap();
        let mode = |p: &Path| std::fs::symlink_metadata(p).unwrap().permissions().mode() & 0o7777;
        struct Open(PathBuf);
        impl Drop for Open {
            fn drop(&mut self) {
                for p in ["team/ro", "moved/ro"] {
                    let _ = std::fs::set_permissions(self.0.join(p), std::fs::Permissions::from_mode(0o755));
                }
            }
        }
        let _open = Open(d.to_path_buf());
        let (src, to) = (d.join("team"), d.join("moved"));
        std::fs::create_dir_all(src.join("ro")).unwrap();
        std::fs::write(src.join("ro/a.txt"), "a").unwrap();
        std::fs::write(src.join("ro/b.txt"), "b").unwrap();
        set(&src.join("ro"), 0o500);
        set(&src, 0o770);
        // The second copy fails (a full disk), with the first file over already.
        super::COPIES.set(0);
        super::FULL.set(1 << 2);
        let mut log = super::Moved::default();
        let r = super::move_across(&src, &to, &mut log);
        super::FULL.set(0);
        assert_eq!(r.unwrap_err().kind(), io::ErrorKind::StorageFull);
        // A set-group bit from the folder above (a team folder) is no wider; left out.
        assert_eq!([mode(&to) & !0o2000, mode(&to.join("ro")) & !0o2000], [0o700, 0o700]);
        drop(log);
        assert_eq!(mode(&src.join("ro")), 0o500);
    }

    #[cfg(unix)]
    thread_local! {
        /// What a test saw on a move's copy at its passing name right before it was named.
        static SEEN: std::cell::RefCell<Vec<Option<Vec<u8>>>> = const { std::cell::RefCell::new(Vec::new()) };
    }

    /// A move's copy has its extended attributes (and, the same step, its owner and group)
    /// through its own handle before it is named, small and large alike, so no step by name after
    /// the check can reach another file put at the name meanwhile (#1883).
    #[cfg(unix)]
    #[test]
    fn a_move_s_copy_has_its_attributes_before_it_is_named() {
        use std::os::unix::fs::PermissionsExt;
        let d = super::Scratch::named("move-attrs-first");
        for (name, len) in [("small", 5u64), ("large", super::STEP + 1)] {
            let src = d.join(format!("{name}.src"));
            std::fs::write(&src, "12345").unwrap();
            std::fs::File::options().write(true).open(&src).unwrap().set_len(len).unwrap();
            // A disk without user attributes (tmpfs before Linux 6.6) cannot show this.
            if xattr::set(&src, "user.coxswain", b"kept").is_err() {
                eprintln!("no user attributes here: skipped");
                return;
            }
            // With an ACL too where there are POSIX ACLs: set last, so a read-only copy still
            // takes the attribute.
            let _ = std::process::Command::new("setfacl").args(["-m", "g:4242:r"]).arg(&src).status();
            std::fs::set_permissions(&src, std::fs::Permissions::from_mode(0o444)).unwrap();
            super::MEANWHILE.set(Some(|to| {
                let prefix = format!(".{}.coxswain-tmp-", to.file_name().unwrap().to_string_lossy());
                for e in std::fs::read_dir(to.parent().unwrap()).unwrap() {
                    let p = e.unwrap().path();
                    if p.file_name().unwrap().to_string_lossy().starts_with(&prefix) {
                        SEEN.with_borrow_mut(|s| s.push(xattr::get(&p, "user.coxswain").unwrap()));
                    }
                }
            }));
            let to = d.join(name);
            let mut log = super::Moved::default();
            let r = super::move_across(&src, &to, &mut log);
            super::MEANWHILE.set(None);
            r.unwrap();
            assert!(SEEN.take().contains(&Some(b"kept".to_vec())), "{name}: on the copy before its name");
            assert_eq!(xattr::get(&to, "user.coxswain").unwrap().as_deref(), Some(&b"kept"[..]), "{name}");
            assert_eq!(std::fs::metadata(&to).unwrap().permissions().mode() & 0o7777, 0o444, "{name}");
            assert!(!src.exists(), "{name}");
        }
    }

    /// A folder with a POSIX ACL (`group::---`, a named group with `rwx`, mask `rwx`: it stats
    /// as `0770`) moved across disks is never wider than its source (#1897): private while it is
    /// filled, its own ACL once all in it is over; cut short, `0700` with no ACL. Where `setfacl`
    /// and the disk have POSIX ACLs.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_folder_with_an_acl_moved_across_disks_is_never_wider_than_its_source() {
        use std::os::unix::fs::PermissionsExt;
        let d = super::Scratch::named("move-acl");
        let mode = |p: &Path| std::fs::symlink_metadata(p).unwrap().permissions().mode() & 0o7777;
        let src = d.join("team");
        std::fs::create_dir(&src).unwrap();
        std::fs::write(src.join("a.txt"), "a").unwrap();
        std::fs::write(src.join("b.txt"), "b").unwrap();
        std::fs::set_permissions(&src, std::fs::Permissions::from_mode(0o750)).unwrap();
        let acl = std::process::Command::new("setfacl").args(["-m", "g::---,g:4242:rwx,m::rwx"]).arg(&src).status().is_ok_and(|s| s.success());
        let Some(acl) = acl.then(|| xattr::get(&src, "system.posix_acl_access").ok().flatten()).flatten() else {
            eprintln!("no POSIX ACLs here (setfacl or the disk): skipped");
            return;
        };
        assert_eq!(mode(&src), 0o770);
        let into = d.join("into");
        std::fs::create_dir(&into).unwrap();
        std::fs::set_permissions(&into, std::fs::Permissions::from_mode(0o755)).unwrap();
        // Cut short: the second copy fails (a full disk), with the first file over already.
        let cut = into.join("cut");
        super::COPIES.set(0);
        super::FULL.set(1 << 2);
        let mut log = super::Moved::default();
        let r = super::move_across(&src, &cut, &mut log);
        super::FULL.set(0);
        assert_eq!(r.unwrap_err().kind(), io::ErrorKind::StorageFull);
        drop(log);
        assert_eq!(mode(&cut) & !0o2000, 0o700);
        assert_eq!(xattr::get(&cut, "system.posix_acl_access").unwrap(), None);
        // What went over put back where it came from, then finished: closed to others at every file's naming.
        for e in std::fs::read_dir(&cut).unwrap() {
            let e = e.unwrap();
            std::fs::rename(e.path(), src.join(e.file_name())).unwrap();
        }
        std::fs::remove_dir(&cut).unwrap();
        let to = into.join("team");
        INTO.set((into.clone(), vec![]));
        super::MEANWHILE.set(Some(note_open));
        let mut log = super::Moved::default();
        let r = super::move_across(&src, &to, &mut log);
        super::MEANWHILE.set(None);
        r.unwrap();
        assert_eq!(INTO.take().1, Vec::<PathBuf>::new());
        assert_eq!(mode(&to), 0o770);
        assert_eq!(xattr::get(&to, "system.posix_acl_access").unwrap(), Some(acl));
    }

    /// A copy cut to its owner's bits gets the rest only once its ACL is there, and none when the
    /// ACL does not come; of another group than its original's, only what both got (#1920). The
    /// copy is opened only while it is that file. What macOS does, tried on every unix.
    #[cfg(unix)]
    #[test]
    fn a_copy_gets_its_bits_only_after_its_acl() {
        use std::os::unix::fs::PermissionsExt;
        let d = super::Scratch::named("acl-last");
        let at = |n: &str, mode: u32| {
            let p = d.join(n);
            std::fs::write(&p, n).unwrap();
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(mode)).unwrap();
            p
        };
        let mode = |f: &std::fs::File| f.metadata().unwrap().permissions().mode() & 0o7777;
        let to = at("copy", 0o600);
        let gid = std::os::unix::fs::MetadataExt::gid(&std::fs::metadata(&to).unwrap());
        let id = super::id_of(&std::fs::File::open(&to).unwrap()).unwrap();
        let f = super::the_copy(&to, &id).unwrap();
        assert!(super::acl_last(&f, 0o664, gid, |_| Err(io::ErrorKind::Unsupported.into())).is_err());
        assert_eq!(mode(&f), 0o600);
        super::acl_last(&f, 0o664, gid, |f| {
            assert_eq!(mode(f), 0o600, "opened before its ACL was there");
            Ok(())
        })
        .unwrap();
        assert_eq!(mode(&f), 0o664);
        super::acl_last(&f, 0o664, gid + 1, |_| Ok(())).unwrap();
        assert_eq!(mode(&f), 0o644, "another group than the original's");
        // A folder's sticky bit, given before, stays.
        std::fs::create_dir(d.join("folder")).unwrap();
        let dir = std::fs::File::open(d.join("folder")).unwrap();
        dir.set_permissions(std::fs::Permissions::from_mode(0o1700)).unwrap();
        super::acl_last(&dir, 0o664, gid, |_| Ok(())).unwrap();
        assert_eq!(mode(&dir), 0o1664);
        // Another file or a link at the copy's name.
        std::fs::rename(&to, d.join("away")).unwrap();
        at("copy", 0o600);
        assert!(super::the_copy(&to, &id).is_err());
        std::fs::remove_file(&to).unwrap();
        std::os::unix::fs::symlink(d.join("away"), &to).unwrap();
        assert!(super::the_copy(&to, &id).is_err());
    }

    /// On macOS a small file's, a large one's (copied in steps) and a folder's ACL come with them
    /// across disks, and so do their modes. One that may not be deleted (`deny delete`) stays
    /// where it is, with nothing left at the other place (#1920).
    #[cfg(target_os = "macos")]
    #[test]
    fn a_move_across_disks_carries_a_macs_acl() {
        use std::os::unix::fs::PermissionsExt;
        let d = super::Scratch::named("mac-acl");
        let chmod = |args: &[&str], p: &Path| assert!(std::process::Command::new("/bin/chmod").args(args).arg(p).status().unwrap().success());
        // The mode and the ACL's entries, as `ls` says them, without the first line's name and date.
        let acl = |p: &Path| {
            let out = std::process::Command::new("/bin/ls").arg("-lde").arg(p).output().unwrap();
            let said = String::from_utf8(out.stdout).unwrap();
            said.lines().skip(1).map(|l| l.trim().to_string()).collect::<Vec<_>>()
        };
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o7777;
        let into = d.join("into");
        std::fs::create_dir(&into).unwrap();
        let (small, large, folder) = (d.join("small"), d.join("large"), d.join("folder"));
        std::fs::write(&small, "s").unwrap();
        std::fs::File::create(&large).unwrap().set_len(super::STEP + 1).unwrap();
        std::fs::create_dir(&folder).unwrap();
        std::fs::write(folder.join("in"), "i").unwrap();
        for (p, bits) in [(&small, 0o644), (&large, 0o644), (&folder, 0o755)] {
            // The user's own group: what is made in the scratch folder gets the folder's.
            // SAFETY: getegid cannot fail.
            std::os::unix::fs::chown(p, None, Some(unsafe { libc::getegid() })).unwrap();
            std::fs::set_permissions(p, std::fs::Permissions::from_mode(bits)).unwrap();
            chmod(&["+a", "user:nobody deny read,execute"], p);
            let had = acl(p);
            assert_eq!(had.len(), 1, "{had:?}");
            let to = into.join(p.file_name().unwrap());
            super::move_across(p, &to, &mut super::Moved::default()).unwrap();
            assert!(!p.exists());
            assert_eq!((acl(&to), mode(&to)), (had, bits), "{}", to.display());
        }
        assert_eq!(std::fs::read_to_string(into.join("folder/in")).unwrap(), "i");
        // SAFETY: geteuid cannot fail. No ACL holds root back.
        if unsafe { libc::geteuid() } == 0 {
            return;
        }
        for (name, len) in [("kept-small", 1), ("kept-large", super::STEP + 1)] {
            let p = d.join(name);
            std::fs::File::create(&p).unwrap().set_len(len).unwrap();
            chmod(&["+a", "everyone deny delete"], &p);
            let there = std::fs::read_dir(&into).unwrap().count();
            let r = super::move_across(&p, &into.join(name), &mut super::Moved::default());
            let (still, now) = (p.exists(), std::fs::read_dir(&into).unwrap().count());
            chmod(&["-N"], &p);
            assert!(r.is_err() && still, "{r:?}");
            assert_eq!(now, there, "something was left at the other place");
        }
    }

    /// An archive changed and a file `replace` writes keep the old one's ACL and mode,
    /// with an entry that denies deleting (ZFS, macOS) among them; what their folder hands down since
    /// comes to neither (#2120).
    #[cfg(unix)]
    #[test]
    fn a_file_written_anew_keeps_its_own_acl() {
        use std::os::unix::fs::PermissionsExt;
        // SAFETY: geteuid cannot fail. No ACL holds root back.
        if unsafe { libc::geteuid() } == 0 {
            return;
        }
        // In the home folder: `/tmp` may keep no ACLs.
        let d = Scratch(std::env::home_dir().unwrap().join(format!("coxswain-test-anew-acl-{}", std::process::id())));
        std::fs::create_dir(&*d).unwrap();
        let run = |cmd: &str, args: &[&str], p: &Path| std::process::Command::new(cmd).args(args).arg(p).stderr(std::process::Stdio::null()).status().is_ok_and(|s| s.success());
        let solaris = cfg!(any(target_os = "illumos", target_os = "solaris"));
        let own = |p: &Path| {
            if cfg!(target_os = "macos") {
                run("/bin/chmod", &["+a", "user:nobody deny read"], p) && run("/bin/chmod", &["+a", "everyone deny delete"], p)
            } else if solaris {
                run("chmod", &["A+user:nobody:read_data:deny"], p) && run("chmod", &["A+everyone@:delete:deny"], p)
            } else {
                run("setfacl", &["-a", "0", "u:4242:read_data::deny,everyone@:delete::deny"], p) || run("setfacl", &["-m", "g::---,u:4242:r--,m::r--"], p)
            }
        };
        let down = |p: &Path| {
            if cfg!(target_os = "macos") {
                run("/bin/chmod", &["+a", "user:nobody allow read,file_inherit"], p) && run("/bin/chmod", &["+a", "everyone deny delete,file_inherit"], p)
            } else if solaris {
                run("chmod", &["A+user:nobody:read_data:f:allow"], p) && run("chmod", &["A+everyone@:delete:f:deny"], p)
            } else {
                run("setfacl", &["-a", "0", "u:4243:read_data:f:allow,everyone@:delete:f:deny"], p) || run("setfacl", &["-d", "-m", "u::rwx,g::r-x,o::---,u:4243:rwx"], p)
            }
        };
        // The mode and the entries in words, without the lines that name the file.
        let says = |p: &Path| {
            let out = if cfg!(target_os = "macos") {
                std::process::Command::new("/bin/ls").arg("-lde").arg(p).output()
            } else if solaris {
                std::process::Command::new("ls").arg("-dV").arg(p).output()
            } else {
                std::process::Command::new("getfacl").arg(p).output()
            };
            let text = String::from_utf8_lossy(&out.unwrap().stdout).into_owned();
            let entries: Vec<String> = text.lines().skip(usize::from(cfg!(target_os = "macos") || solaris)).filter(|l| !l.starts_with('#')).map(|l| l.trim().into()).collect();
            (std::fs::metadata(p).unwrap().permissions().mode() & 0o7777, entries)
        };
        std::fs::write(d.join("more"), "m").unwrap();
        // One with an ACL of its own and one without, which then stays without.
        let files = [d.join("own.tar"), d.join("own.toml"), d.join("bare.tar"), d.join("bare.toml")];
        for f in &files {
            if f.extension().unwrap() == "tar" { crate::archive::create(f, &[d.join("more")]).unwrap() } else { std::fs::write(f, "old").unwrap() }
            // SAFETY: getegid cannot fail.
            std::os::unix::fs::chown(f, None, Some(unsafe { libc::getegid() })).unwrap();
            std::fs::set_permissions(f, std::fs::Permissions::from_mode(0o640)).unwrap();
        }
        if !(own(&files[0]) && own(&files[1]) && down(&d)) {
            eprintln!("no ACLs here (the tool or the disk): skipped");
            return;
        }
        let before = files.each_ref().map(|f| says(f));
        // Twice: the second time over one that got its ACL back from us.
        let done: Vec<_> = (0..2)
            .flat_map(|n| files.iter().map(move |f| (n, f)))
            .map(|(n, f)| if f.extension().unwrap() == "tar" { crate::archive::add(f, &[(format!("m{n}"), d.join("more"))], None) } else { super::replace(f, b"new", false) })
            .collect();
        let after = files.each_ref().map(|f| says(f));
        let left: Vec<_> = std::fs::read_dir(&*d).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).filter(|n| n.starts_with('.')).collect();
        // Looked at only once the scratch folder can go.
        for f in &files {
            #[cfg(target_os = "macos")]
            run("/bin/chmod", &["-N"], f);
            #[cfg(any(target_os = "freebsd", target_os = "netbsd", target_os = "illumos", target_os = "solaris"))]
            let _ = super::HeldAcl::clear(&std::fs::File::open(f).unwrap());
            let _ = f;
        }
        assert!(done.iter().all(|r| r.is_ok()), "{done:?}");
        assert_eq!(after, before);
        assert_eq!(left, [""; 0], "a passing name left");
        assert_eq!(tar::Archive::new(std::fs::File::open(&files[0]).unwrap()).entries().unwrap().count(), 3);
        assert_eq!(std::fs::read(&files[1]).unwrap(), b"new");
    }

    /// A changed archive keeps its permission bits, without the set-user, set-group and sticky ones,
    /// its group where this user is in it, and its extended attributes; one reached by a link too, and
    /// the link stays. Where the group or the ACL cannot be given, its rights go too (#2120).
    #[cfg(unix)]
    #[test]
    fn a_changed_archive_keeps_its_group_and_mode_or_closes() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let d = Scratch::named("anew-group");
        std::fs::write(d.join("more"), "m").unwrap();
        let a = d.join("a.tar");
        let set = |gid: u32, mode: u32| {
            let _ = std::fs::remove_file(&a);
            crate::archive::create(&a, &[d.join("more")]).unwrap();
            std::os::unix::fs::chown(&a, None, Some(gid)).unwrap();
            // Some systems let only root set a file's sticky bit.
            if std::fs::set_permissions(&a, std::fs::Permissions::from_mode(mode)).is_err() {
                std::fs::set_permissions(&a, std::fs::Permissions::from_mode(mode & 0o777)).unwrap();
            }
        };
        let change = |at: &Path| crate::archive::add(at, &[("new".into(), d.join("more"))], None).unwrap();
        let now = || std::fs::metadata(&a).map(|m| (m.gid(), m.mode() & 0o7777)).unwrap();
        let mut groups = [0; 64];
        // SAFETY: room for 64 groups; getegid cannot fail.
        let (n, mine) = unsafe { (libc::getgroups(64, groups.as_mut_ptr().cast()), libc::getegid()) };
        let other = groups[..n.max(0) as usize].iter().copied().find(|&g| g != mine && std::os::unix::fs::chown(d.join("more"), None, Some(g)).is_ok());
        if other.is_none() {
            eprintln!("in one group only: another group's archive is not tried");
        }
        // The BSDs give what is made the folder's group.
        std::os::unix::fs::chown(&*d, None, Some(mine)).unwrap();
        for gid in [other, Some(mine)].into_iter().flatten() {
            for mode in [0o640, 0o600, 0o664, 0o444, 0o604, 0o4755, 0o2755, 0o1644] {
                set(gid, mode);
                change(&a);
                assert_eq!(now(), (gid, mode & 0o777), "{mode:o}");
            }
        }
        // By a link.
        set(other.unwrap_or(mine), 0o640);
        let link = d.join("link.tar");
        std::os::unix::fs::symlink("a.tar", &link).unwrap();
        let attribute = xattr::set(&a, "user.coxswain-test", b"kept").is_ok();
        change(&link);
        assert!(std::fs::symlink_metadata(&link).unwrap().is_symlink());
        assert_eq!(now(), (other.unwrap_or(mine), 0o640));
        if attribute {
            assert_eq!(xattr::get(&a, "user.coxswain-test").unwrap().unwrap(), b"kept");
        }
        // A group this user may not give: its rights go too.
        if let Some(other) = other {
            for (mode, left) in [(0o640, 0o600), (0o664, 0o644), (0o604, 0o600), (0o444, 0o444)] {
                set(other, mode);
                super::CHOWN_SHOWS_NONE.set(true);
                let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| change(&a)));
                super::CHOWN_SHOWS_NONE.set(false);
                r.unwrap();
                assert_ne!(now().0, other);
                assert_eq!(now().1, left, "{mode:o}");
            }
        }
        // An ACL that came in part and could not be taken off again: its owner's alone.
        set(mine, 0o644);
        super::ACL_LOST.set(Some(|m| m.is_file()));
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| change(&a)));
        super::ACL_LOST.set(None);
        r.unwrap();
        assert_eq!(now(), (mine, 0o600));
        // An ACL the disk refuses on the new file: its owner's alone.
        #[cfg(target_os = "linux")]
        {
            set(mine, 0o640);
            if std::process::Command::new("setfacl").args(["-m", "g::---,u:4242:r--,m::r--"]).arg(&a).stderr(std::process::Stdio::null()).status().is_ok_and(|s| s.success()) {
                let dev = std::fs::metadata(&a).unwrap().dev();
                super::refusals_once(|| {
                    super::REFUSED.with_borrow_mut(|r| r.as_mut().unwrap().set.insert((dev, super::refusal("system.posix_acl_access".as_ref()))));
                    change(&a);
                });
                assert_eq!(now(), (mine, 0o600));
            }
        }
    }

    /// On Windows a changed archive and a saved file keep the access rules of their own, in a
    /// folder that gives other ones (#2121).
    #[cfg(windows)]
    #[test]
    fn a_file_written_anew_keeps_its_own_access_rules() {
        let d = Scratch::named("anew-dacl");
        let icacls = |p: &Path, args: &[&str]| {
            let out = std::process::Command::new("icacls").arg(p).args(args).output().unwrap();
            assert!(out.status.success(), "{out:?}");
            String::from_utf8_lossy(&out.stdout).into_owned()
        };
        std::fs::write(d.join("more"), "m").unwrap();
        let (a, text, plain) = (d.join("a.zip"), d.join("a.txt"), d.join("plain.zip"));
        crate::archive::create(&a, &[d.join("more")]).unwrap();
        crate::archive::create(&plain, &[d.join("more")]).unwrap();
        std::fs::write(&text, "old").unwrap();
        for p in [&a, &text] {
            // Nothing from the folder; this user, and Guests (S-1-5-32-546) reading.
            icacls(p, &["/inheritance:r", "/grant:r", &format!("{}:F", std::env::var("USERNAME").unwrap()), "/grant", "*S-1-5-32-546:R"]);
        }
        // Since then the folder lets everyone (S-1-1-0) read what is made in it.
        icacls(&d, &["/grant", "*S-1-1-0:(OI)(IO)(R)"]);
        let before = [&a, &text, &plain].map(|p| icacls(p, &[]));
        for n in ["one", "two"] {
            for p in [&a, &plain] {
                crate::archive::add(p, &[(n.into(), d.join("more"))], None).unwrap();
            }
            crate::edit::save(&text, n, crate::edit::Encoding::Utf8, false, None).unwrap();
        }
        assert_eq!([&a, &text, &plain].map(|p| icacls(p, &[])), before);
        assert_eq!(std::fs::read(&text).unwrap(), b"two");
    }

    /// On macOS a plain copy (F5) of a small file, a large one (copied in steps) and a folder's
    /// files keeps their ACLs and modes, with `deny delete` among the entries too, and with one the
    /// folder it goes into gives: no passing name stays. A folder's copy that fails after such a
    /// file cannot take it away, and says where it is.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_copy_carries_a_macs_acl_and_leaves_no_passing_name() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        // SAFETY: geteuid cannot fail. No ACL holds root back.
        if unsafe { libc::geteuid() } == 0 {
            return;
        }
        let d = super::Scratch::named("mac-copy-acl");
        let chmod = |args: &[&str], p: &Path| assert!(std::process::Command::new("/bin/chmod").args(args).arg(p).status().unwrap().success());
        let acl = |p: &Path| {
            let out = std::process::Command::new("/bin/ls").arg("-lde").arg(p).output().unwrap();
            let said = String::from_utf8(out.stdout).unwrap();
            // Without their numbers, which another entry before them changes.
            said.lines().skip(1).map(|l| l.split_once(':').unwrap().1.trim().to_string()).collect::<Vec<_>>()
        };
        let names = |p: &Path| {
            let mut n: Vec<_> = std::fs::read_dir(p).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
            n.sort();
            n
        };
        let from = d.join("from");
        std::fs::create_dir(&from).unwrap();
        for (name, len) in [("large", super::STEP + 1), ("small", 1)] {
            let p = from.join(name);
            std::fs::File::create(&p).unwrap().set_len(len).unwrap();
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o644)).unwrap();
            chmod(&["+a", "everyone deny delete"], &p);
            chmod(&["+a", "user:nobody deny read,execute"], &p);
        }
        let (plain, giving, whole) = (d.join("plain"), d.join("giving"), d.join("whole"));
        std::fs::create_dir(&plain).unwrap();
        std::fs::create_dir(&giving).unwrap();
        chmod(&["+a", "user:nobody deny write,delete,file_inherit"], &giving);
        let bare = d.join("bare");
        std::fs::write(&bare, "b").unwrap();
        std::fs::set_permissions(&bare, std::fs::Permissions::from_mode(0o644)).unwrap();
        chmod(&["+a", "everyone deny delete,file_inherit"], &giving);
        // Looked at only once the scratch folder can go.
        let mut done = vec![];
        for name in ["large", "small"] {
            for into in [&plain, &giving] {
                done.push(super::copy(&from.join(name), &into.join(name)).map(drop));
            }
        }
        done.push(super::copy(&bare, &giving.join("bare")).map(drop));
        // Moved there: named the same way.
        done.push(super::move_across(&bare, &giving.join("moved"), &mut super::Moved::default()));
        done.push(super::copy(&from, &whole).map(drop));
        // One that fails (a disk that fills) after `deny delete` files are in.
        let full = d.join("full");
        std::fs::create_dir(&full).unwrap();
        super::COPIES.set(0);
        super::FULL.set(1 << 2);
        let failed = super::copy(&from, &full.join("whole"));
        super::FULL.set(0);
        let seen = (names(&plain), names(&giving), names(&whole), names(&full));
        let got: Vec<_> = [&plain, &giving, &whole]
            .iter()
            .flat_map(|i| ["large", "small"].map(|n| i.join(n)))
            .chain([giving.join("bare"), giving.join("moved")])
            .map(|p| {
                let m = std::fs::metadata(&p).ok();
                (acl(&p), m.as_ref().map_or(0, |m| m.mode() & 0o7777), m.map_or(0, |m| m.nlink()))
            })
            .collect();
        let had = acl(&from.join("small"));
        // Before any check, so the scratch folder can go.
        chmod(&["-R", "-N"], &d);
        assert!(done.iter().all(Result::is_ok), "{done:?}");
        // The unfinished copy went, its files' `deny delete` with it.
        assert!(failed.is_err() && seen.3.is_empty(), "{failed:?} {:?}", seen.3);
        let two = vec!["large".to_string(), "small".to_string()];
        assert_eq!((seen.0, seen.1, seen.2), (two.clone(), vec!["bare".into(), "large".into(), "moved".into(), "small".into()], two));
        assert_eq!(had.len(), 2, "{had:?}");
        for (i, (acl, mode, names)) in got.iter().enumerate() {
            assert_eq!((*mode, *names), (0o644, 1), "{i}: {acl:?}");
            let inherited = acl.iter().filter(|l| l.contains(" inherited ")).count();
            assert_eq!(inherited, if matches!(i, 2 | 3 | 6 | 7) { 2 } else { 0 }, "{i}: {acl:?}");
            assert!(i >= 6 || had.iter().all(|h| acl.contains(h)), "{i}: {acl:?}");
        }
    }

    /// A folder of another group (`alice:secret 0750`) moved across disks into a set-group
    /// folder of the user's own group keeps its group and mode once whole; cut short, it is this
    /// user's alone (`0700`) (#1897). As a user, with a second group of theirs; as root, any.
    #[cfg(unix)]
    #[test]
    fn a_folder_of_another_group_moved_across_disks_keeps_it_and_cut_short_is_private() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let d = super::Scratch::named("move-group");
        let mode = |p: &Path| std::fs::symlink_metadata(p).unwrap().permissions().mode() & 0o7777;
        // SAFETY: geteuid and getegid cannot fail.
        let (me, mine) = unsafe { (libc::geteuid(), libc::getegid()) };
        let mut groups = vec![0 as libc::gid_t; 64];
        // SAFETY: getgroups fills at most the room it is given.
        let n = unsafe { libc::getgroups(groups.len() as libc::c_int, groups.as_mut_ptr()) };
        groups.truncate(n.max(0) as usize);
        // Not the overflow group (65534), which a user namespace shows for groups it does not map.
        let Some(other) = (if me == 0 { Some(4242) } else { groups.into_iter().find(|&g| g != mine && g != 65534) }) else {
            eprintln!("this user has no second group: skipped");
            return;
        };
        if super::owners_mapped(&std::fs::File::open(&*d).unwrap()) {
            return;
        }
        let src = d.join("secret");
        std::fs::create_dir(&src).unwrap();
        // A group this run may not give (a user namespace that does not map it): skipped.
        if std::os::unix::fs::chown(&src, None, Some(other)).is_err() {
            eprintln!("group {other} cannot be given here: skipped");
            return;
        }
        for f in ["a.txt", "b.txt"] {
            std::fs::write(src.join(f), f).unwrap();
            std::os::unix::fs::chown(src.join(f), None, Some(other)).unwrap();
        }
        std::fs::set_permissions(&src, std::fs::Permissions::from_mode(0o750)).unwrap();
        let old = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000);
        let into = d.join("team");
        std::fs::create_dir(&into).unwrap();
        std::os::unix::fs::chown(&into, None, Some(mine)).unwrap();
        let _ = std::fs::set_permissions(&into, std::fs::Permissions::from_mode(0o2775));
        // Cut short: the second copy fails (a full disk).
        let cut = into.join("cut");
        super::COPIES.set(0);
        super::FULL.set(1 << 2);
        let mut log = super::Moved::default();
        let r = super::move_across(&src, &cut, &mut log);
        super::FULL.set(0);
        assert_eq!(r.unwrap_err().kind(), io::ErrorKind::StorageFull);
        drop(log);
        assert_eq!(mode(&cut) & !0o2000, 0o700);
        for e in std::fs::read_dir(&cut).unwrap() {
            let e = e.unwrap();
            std::fs::rename(e.path(), src.join(e.file_name())).unwrap();
        }
        std::fs::remove_dir(&cut).unwrap();
        // Whole: its group, mode and date.
        std::fs::File::open(&src).unwrap().set_modified(old).unwrap();
        let to = into.join("secret");
        let mut log = super::Moved::default();
        super::move_across(&src, &to, &mut log).unwrap();
        let m = std::fs::metadata(&to).unwrap();
        assert_eq!((m.gid(), mode(&to), m.modified().unwrap()), (other, 0o750, old));
        assert_eq!(std::fs::metadata(to.join("b.txt")).unwrap().gid(), other);
    }

    /// A move's copy whose group did not come over (a group this user may not give; here a disk
    /// that takes the change and shows none), or whose original's ACL did not (here refused by
    /// the disk), gives its group no more than others get: never wider than its original. A file
    /// and a folder alike.
    #[cfg(unix)]
    #[test]
    fn a_copy_whose_group_or_acl_did_not_come_over_is_no_wider() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        // Group and others get what both got: others above the group (`0705`) kept the group out.
        assert_eq!([0o664, 0o640, 0o750, 0o705, 0o1775].map(super::narrowed), [0o644, 0o600, 0o700, 0o700, 0o1755]);
        let d = super::Scratch::named("move-narrowed");
        let mode = |p: &Path| std::fs::symlink_metadata(p).unwrap().permissions().mode() & 0o7777;
        // SAFETY: getegid and geteuid cannot fail.
        let (mine, root) = unsafe { (libc::getegid(), libc::geteuid() == 0) };
        let mut groups = vec![0 as libc::gid_t; 64];
        // SAFETY: getgroups fills at most the room it is given.
        let n = unsafe { libc::getgroups(groups.len() as libc::c_int, groups.as_mut_ptr()) };
        groups.truncate(n.max(0) as usize);
        let other = if root { Some(4242) } else { groups.into_iter().find(|&g| g != mine && g != 65534) };
        if let Some(other) = other.filter(|_| !super::owners_mapped(&std::fs::File::open(&*d).unwrap())) {
            let (file, dir) = (d.join("team.txt"), d.join("team"));
            std::fs::write(&file, "t").unwrap();
            std::fs::create_dir(&dir).unwrap();
            if std::os::unix::fs::chown(&file, None, Some(other)).is_ok() && std::os::unix::fs::chown(&dir, None, Some(other)).is_ok() {
                std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o664)).unwrap();
                std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o770)).unwrap();
                // On Linux the file has an ACL too: never set on a copy of the wrong group, not
                // even for a moment (its `group::` entry would be that group's), and its mode
                // then its owner's alone.
                let acl = cfg!(target_os = "linux")
                    && std::process::Command::new("setfacl").args(["-m", "g::rw-,g:4242:rwx,m::rwx"]).arg(&file).status().is_ok_and(|s| s.success());
                super::MEANWHILE.set(Some(|to| {
                    for e in std::fs::read_dir(to.parent().unwrap()).unwrap() {
                        let p = e.unwrap().path();
                        if p.file_name().unwrap().to_string_lossy().contains(".coxswain-tmp-") {
                            SEEN.with_borrow_mut(|s| s.push(xattr::get(&p, "system.posix_acl_access").ok().flatten()));
                        }
                    }
                }));
                // Into a folder of the user's own group, whose group the BSDs give what is made in it.
                let into = d.join("into");
                std::fs::create_dir(&into).unwrap();
                std::os::unix::fs::chown(&into, None, Some(mine)).unwrap();
                super::CHOWN_SHOWS_NONE.set(true);
                let mut log = super::Moved::default();
                let r = super::move_across(&file, &into.join("moved.txt"), &mut log).and_then(|()| super::move_across(&dir, &into.join("moved"), &mut log));
                super::CHOWN_SHOWS_NONE.set(false);
                super::MEANWHILE.set(None);
                r.unwrap();
                assert!(SEEN.take().iter().all(Option::is_none), "no ACL at the passing name");
                assert_ne!(std::fs::metadata(into.join("moved.txt")).unwrap().gid(), other);
                assert_eq!([mode(&into.join("moved.txt")), mode(&into.join("moved")) & !0o2000], [if acl { 0o600 } else { 0o644 }, 0o700]);
                assert_eq!(xattr::get(into.join("moved.txt"), "system.posix_acl_access").ok().flatten(), None);
            }
        } else {
            eprintln!("no second group here: the group part skipped");
        }
        // An ACL the disk refuses (Linux, where `setfacl` and the disk have POSIX ACLs).
        #[cfg(target_os = "linux")]
        {
            let src = d.join("acl");
            std::fs::create_dir(&src).unwrap();
            std::fs::write(src.join("a.txt"), "a").unwrap();
            std::fs::set_permissions(&src, std::fs::Permissions::from_mode(0o750)).unwrap();
            std::fs::set_permissions(src.join("a.txt"), std::fs::Permissions::from_mode(0o640)).unwrap();
            let set = |p: &Path| std::process::Command::new("setfacl").args(["-m", "g::---,g:4242:rwx,m::rwx"]).arg(p).status().is_ok_and(|s| s.success());
            if set(&src) && set(&src.join("a.txt")) {
                assert_eq!(mode(&src), 0o770);
                let to = d.join("acl-moved");
                std::fs::create_dir(&to).unwrap();
                let dev = std::fs::metadata(&to).unwrap().dev();
                std::fs::remove_dir(&to).unwrap();
                super::refusals_once(|| {
                    super::REFUSED.with_borrow_mut(|r| r.as_mut().unwrap().set.insert((dev, super::refusal("system.posix_acl_access".as_ref()))));
                    let mut log = super::Moved::default();
                    super::move_across(&src, &to, &mut log).unwrap();
                });
                assert_eq!([mode(&to), mode(&to.join("a.txt"))], [0o700, 0o600]);
                assert_eq!(xattr::get(&to, "system.posix_acl_access").unwrap(), None);
            } else {
                eprintln!("no POSIX ACLs here: the ACL part skipped");
            }
        }
    }

    /// An NFSv4 ACL as Linux's client shows it is the mode alone only when it allows, for
    /// `OWNER@`, `GROUP@` and `EVERYONE@` alone, what the mode's bits say; a deny entry, a named
    /// user, an entry for what is made in a folder or bytes not whole are more (#1923).
    #[cfg(any(target_os = "linux", target_os = "android"))]
    #[test]
    fn an_nfs4_acl_is_the_mode_alone_only_when_it_says_no_more() {
        let ace = |kind: u32, flags: u32, mask: u32, who: &str| {
            let mut v = [kind, flags, mask, who.len() as u32].iter().flat_map(|w| w.to_be_bytes()).collect::<Vec<u8>>();
            v.extend(who.as_bytes());
            v.resize(v.len().div_ceil(4) * 4, 0);
            v
        };
        let acl = |aces: &[Vec<u8>]| {
            let mut v = (aces.len() as u32).to_be_bytes().to_vec();
            aces.iter().for_each(|a| v.extend(a));
            v
        };
        // rw for the owner (with the ACL's own rights), r for the group (as a group), r for all: 0644.
        let trivial = acl(&[ace(0, 0, 0x1 | 0x2 | 0x4 | 0x40000, "OWNER@"), ace(0, 0x40, 0x1, "GROUP@"), ace(0, 0, 0x1, "EVERYONE@")]);
        assert!(super::nfs4_trivial(&trivial, 0o100644));
        assert!(!super::nfs4_trivial(&trivial, 0o100640));
        assert!(!super::nfs4_trivial(&trivial[..trivial.len() - 1], 0o100644));
        assert!(super::nfs4_trivial(&acl(&[]), 0o100000));
        // A deny entry, a named user, an entry folders pass on.
        let deny = acl(&[ace(0, 0, 0x7, "OWNER@"), ace(1, 0, 0x2, "EVERYONE@"), ace(0, 0, 0x1, "EVERYONE@")]);
        assert!(!super::nfs4_trivial(&deny, 0o100604));
        let named = acl(&[ace(0, 0, 0x7, "OWNER@"), ace(0, 0, 0x1, "alice@example.org")]);
        assert!(!super::nfs4_trivial(&named, 0o100600));
        let passed = acl(&[ace(0, 0x1, 0x7, "OWNER@")]);
        assert!(!super::nfs4_trivial(&passed, 0o100600));
        // Writing without appending, or in a folder without deleting (a drop folder).
        assert!(!super::nfs4_trivial(&acl(&[ace(0, 0, 0x3, "OWNER@")]), 0o100600));
        let all = |mask| acl(&[ace(0, 0, 0x67, "OWNER@"), ace(0, 0x40, mask, "GROUP@")]);
        assert!(super::nfs4_trivial(&all(0x67), 0o040770));
        assert!(!super::nfs4_trivial(&all(0x27), 0o040770));
        // What a file answers: an ACL whose file cannot be looked at is more, a disk without is none.
        let meta = || std::fs::metadata("/");
        assert!(super::nfs4_more(Ok(Some(trivial.clone())), Err(std::io::ErrorKind::Other.into())));
        assert!(super::nfs4_more(Err(std::io::ErrorKind::PermissionDenied.into()), meta()));
        assert!(!super::nfs4_more(Err(std::io::Error::from_raw_os_error(libc::EOPNOTSUPP)), meta()));
        assert!(!super::nfs4_more(Ok(None), meta()));
        // A count past the bytes, or one so large it would wrap.
        assert!(!super::nfs4_trivial(&[0, 0, 0, 2], 0o100000));
        let mut wrap = acl(&[]);
        wrap[..4].copy_from_slice(&1u32.to_be_bytes());
        wrap.extend([0u8; 12]);
        wrap.extend(u32::MAX.to_be_bytes());
        assert!(!super::nfs4_trivial(&wrap, 0o100000));
    }

    /// A copy whose ACL is refused half way, or kept by the server as another than the one set, has
    /// the ACL and the mode it had again; one that then shows neither is told, and closed to its
    /// owner (#1922).
    #[cfg(unix)]
    #[test]
    fn an_acl_that_does_not_come_whole_is_taken_off_again_or_told() {
        use std::os::unix::fs::PermissionsExt;
        let d = super::Scratch::named("acl-in-part");
        let f = std::fs::File::create(d.join("f")).unwrap();
        let mode = || f.metadata().unwrap().permissions().mode() & 0o777;
        // A disk that makes of an ACL what `keeps` says (the last word: whether it says so), and
        // opens the mode with each it takes but the one the copy had.
        let run = |keeps: &dyn Fn(&'static str) -> (&'static str, bool)| {
            let now = std::cell::Cell::new("own");
            f.set_permissions(std::fs::Permissions::from_mode(0o600)).unwrap();
            let set = |a: &&'static str| {
                let (kept, ok) = keeps(a);
                now.set(kept);
                f.set_permissions(std::fs::Permissions::from_mode(if kept == "own" { 0o600 } else { 0o664 })).unwrap();
                if ok { Ok(()) } else { Err(std::io::ErrorKind::Other.into()) }
            };
            (super::swap_acl(&f, &"team", &"own", || Ok(now.get()), set), now.get(), mode())
        };
        assert_eq!(run(&|a| (a, true)), (true, "team", 0o664));
        assert_eq!(run(&|a| if a == "team" { ("half", false) } else { (a, true) }), (true, "own", 0o600));
        assert_eq!(run(&|a| if a == "team" { ("other", true) } else { (a, true) }), (true, "own", 0o600));
        assert_eq!(run(&|_| ("half", false)), (false, "half", 0o600));
        assert_eq!(run(&|_| ("half", true)), (false, "half", 0o600));
    }

    /// A folder whose copy may keep part of an ACL is not moved: the error is told, its copy is
    /// closed to its owner, the original stays, and what went over comes back (#1922).
    #[cfg(unix)]
    #[test]
    fn a_folder_whose_copys_acl_is_not_certain_stays() {
        use std::os::unix::fs::PermissionsExt;
        let d = super::Scratch::named("acl-lost");
        let (src, to) = (d.join("team"), d.join("over"));
        std::fs::create_dir(&src).unwrap();
        std::fs::write(src.join("a.txt"), "a").unwrap();
        std::fs::set_permissions(&src, std::fs::Permissions::from_mode(0o755)).unwrap();
        super::ACL_LOST.set(Some(|m| m.is_dir()));
        let mut log = super::Moved::default();
        let r = super::move_across(&src, &to, &mut log);
        super::ACL_LOST.set(None);
        assert!(r.unwrap_err().to_string().contains("ACL"));
        assert!(src.is_dir());
        assert_eq!(std::fs::metadata(&to).unwrap().permissions().mode() & 0o777, 0o700);
        assert!(super::put_back(&mut log));
        assert_eq!(std::fs::read_to_string(src.join("a.txt")).unwrap(), "a");
    }

    /// Where ACLs are no extended attributes (FreeBSD, NetBSD, illumos), a file's and a folder's
    /// ACL come with them across disks, through their handles, and so do their modes; a deny
    /// entry, so not cut to their owner's bits (#1922). Where the disk has ACLs: NFSv4 (ZFS) or
    /// POSIX.1e (UFS).
    #[cfg(any(target_os = "freebsd", target_os = "netbsd", target_os = "illumos", target_os = "solaris"))]
    #[test]
    fn a_move_across_disks_carries_acls_that_are_no_attributes() {
        use std::os::unix::fs::PermissionsExt;
        // In the home folder: `/tmp` is in memory on illumos, without ACLs.
        let d = super::Scratch(std::env::home_dir().unwrap().join(format!("coxswain-test-move-carry-acl-{}", std::process::id())));
        std::fs::create_dir(&*d).unwrap();
        let mode = |p: &Path| std::fs::symlink_metadata(p).unwrap().permissions().mode() & 0o7777;
        let solaris = cfg!(any(target_os = "illumos", target_os = "solaris"));
        // The entries, without the file's name: `getfacl -q`, or illumos' `ls -dV` past its first line.
        let text = |p: &Path| {
            let out = if solaris {
                std::process::Command::new("ls").arg("-dV").arg(p).output().unwrap()
            } else {
                std::process::Command::new("getfacl").arg("-q").arg(p).output().unwrap()
            };
            let s = String::from_utf8_lossy(&out.stdout).into_owned();
            if solaris { s.lines().skip(1).collect::<Vec<_>>().join("\n") } else { s }
        };
        // A deny entry for one user (NFSv4), or a named user given nothing (POSIX.1e).
        let deny = |p: &Path| {
            let run = |cmd: &str, args: &[&str]| std::process::Command::new(cmd).args(args).arg(p).status().is_ok_and(|s| s.success());
            if solaris { run("chmod", &["A+user:nobody:read_data/execute:deny"]) } else { run("setfacl", &["-a", "0", "u:4242:read_data::deny"]) || run("setfacl", &["-m", "u:4242:---"]) }
        };
        // SAFETY: getegid cannot fail.
        let mine = unsafe { libc::getegid() };
        let (file, dir) = (d.join("team.txt"), d.join("team"));
        std::fs::write(&file, "t").unwrap();
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(dir.join("a.txt"), "a").unwrap();
        // The user's own group throughout: the BSDs give what is made the folder's.
        for p in [&*d, &file, &dir] {
            std::os::unix::fs::chown(p, None, Some(mine)).unwrap();
        }
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        if !(deny(&file) && deny(&dir)) {
            eprintln!("no ACLs here (the tool or the disk): skipped");
            return;
        }
        assert!(super::acl(&file) && super::acl(&dir));
        let before = [(mode(&file), text(&file)), (mode(&dir), text(&dir))];
        let into = d.join("into");
        std::fs::create_dir(&into).unwrap();
        let (f2, d2) = (into.join("team.txt"), into.join("team"));
        let mut log = super::Moved::default();
        super::move_across(&file, &f2, &mut log).and_then(|()| super::move_across(&dir, &d2, &mut log)).unwrap();
        assert!(!file.exists() && !dir.exists());
        assert_eq!(std::fs::read_to_string(d2.join("a.txt")).unwrap(), "a");
        assert!(super::acl(&f2) && super::acl(&d2));
        assert_eq!([(mode(&f2), text(&f2)), (mode(&d2), text(&d2))], before);
        // A folder closed to writing keeps its ACL: not opened for the move, which root alone makes.
        std::fs::set_permissions(&d2, std::fs::Permissions::from_mode(0o555)).unwrap();
        if deny(&d2) {
            let (was, back) = ((mode(&d2), text(&d2)), d.join("back"));
            let r = super::move_across(&d2, &back, &mut super::Moved::default());
            let at = if r.is_ok() { &back } else { &d2 };
            assert_eq!((mode(at), text(at)), was);
            let _ = std::fs::set_permissions(at, std::fs::Permissions::from_mode(0o755));
        }
        // One with only a default ACL (UFS) is opened for the move, and is `555` again after it.
        let (only, there) = (d.join("only-default"), into.join("only-default"));
        std::fs::create_dir(&only).unwrap();
        std::os::unix::fs::chown(&only, None, Some(mine)).unwrap();
        std::fs::write(only.join("a.txt"), "a").unwrap();
        let given = !solaris && std::process::Command::new("setfacl").args(["-d", "-m", "u::rwx,g::r-x,o::r-x,u:4242:r-x"]).arg(&only).status().is_ok_and(|s| s.success());
        if given {
            std::fs::set_permissions(&only, std::fs::Permissions::from_mode(0o555)).unwrap();
            super::move_across(&only, &there, &mut super::Moved::default()).unwrap();
            assert_eq!(mode(&there), 0o555);
            let _ = std::fs::set_permissions(&there, std::fs::Permissions::from_mode(0o755));
        }
    }

    /// A file, small and large, and a folder whose ACL denies deleting them (ZFS) leave nothing on
    /// the other disk when a move cannot take their original away: no copy, no passing name. The
    /// ACL is not there yet while the copy has only its passing name, which shows as root too, who
    /// may delete them all the same. Where the disk has NFSv4 ACLs.
    #[cfg(any(target_os = "freebsd", target_os = "netbsd", target_os = "illumos", target_os = "solaris"))]
    #[test]
    fn a_move_of_what_its_acl_keeps_leaves_no_copy_and_no_second_name() {
        // In the home folder: `/tmp` is in memory on illumos, without ACLs.
        let d = super::Scratch(std::env::home_dir().unwrap().join(format!("coxswain-test-move-acl-keeps-{}", std::process::id())));
        std::fs::create_dir(&*d).unwrap();
        // SAFETY: getegid cannot fail.
        let mine = unsafe { libc::getegid() };
        std::os::unix::fs::chown(&*d, None, Some(mine)).unwrap();
        let into = d.join("into");
        std::fs::create_dir(&into).unwrap();
        std::fs::write(d.join("small"), "12345").unwrap();
        std::fs::File::create(d.join("large")).unwrap().set_len(super::STEP + 1).unwrap();
        std::fs::create_dir(d.join("team")).unwrap();
        std::fs::write(d.join("team/a.txt"), "a").unwrap();
        for name in ["small", "large", "team"] {
            let (src, to) = (d.join(name), into.join(name));
            let run = |cmd: &str, args: &[&str]| std::process::Command::new(cmd).args(args).arg(&src).status().is_ok_and(|s| s.success());
            if !(run("chmod", &["A+everyone@:delete:deny"]) || run("setfacl", &["-a", "0", "everyone@:delete::deny"])) {
                eprintln!("no NFSv4 ACLs here (the tool or the disk): skipped");
                return;
            }
            super::MEANWHILE.set(Some(|to| {
                for e in std::fs::read_dir(to.parent().unwrap()).unwrap() {
                    SEEN.with_borrow_mut(|s| s.push(super::acl(&e.unwrap().path()).then(Vec::new)));
                }
            }));
            let mut log = super::Moved::default();
            let r = super::move_across(&src, &to, &mut log);
            super::MEANWHILE.set(None);
            let seen = SEEN.take();
            assert!((name == "team" || !seen.is_empty()) && seen.iter().all(Option::is_none), "{name}: no ACL before the name");
            if r.is_ok() {
                assert!(super::acl(&to) && !src.exists(), "{name}");
                // Its ACL gone, so the test's folder can be removed.
                assert!(std::process::Command::new("chmod").arg("A-").arg(&to).status().is_ok_and(|s| s.success()) || std::process::Command::new("setfacl").arg("-b").arg(&to).status().is_ok_and(|s| s.success()));
                continue;
            }
            assert!(super::put_back(&mut log), "{name}");
            for m in log.made.iter().rev() {
                std::fs::remove_dir(m).unwrap();
            }
            assert!(super::acl(&src), "{name}: as it was");
            assert_eq!(std::fs::read_dir(&into).unwrap().map(|e| e.unwrap().file_name()).collect::<Vec<_>>(), Vec::<std::ffi::OsString>::new(), "{name}");
            assert!(run("chmod", &["A-"]) || run("setfacl", &["-b"]));
        }
        assert_eq!(std::fs::read_to_string(if d.join("team").exists() { d.join("team/a.txt") } else { into.join("team/a.txt") }).unwrap(), "a");
    }

    /// Into a folder that hands down an entry against deleting (ZFS, #2095): files and folders are
    /// copied and moved, and what fails or is stopped goes, each without a passing name left.
    #[cfg(any(target_os = "freebsd", target_os = "netbsd", target_os = "illumos", target_os = "solaris"))]
    #[test]
    fn a_folder_that_hands_down_no_deleting_gets_copies_and_keeps_no_passing_name() {
        use std::process::Command;
        // In the home folder: `/tmp` is in memory on illumos, without ACLs.
        let d = super::Scratch(std::env::home_dir().unwrap().join(format!("coxswain-test-hands-down-{}", std::process::id())));
        std::fs::create_dir(&*d).unwrap();
        std::fs::write(d.join("small"), "12345").unwrap();
        std::fs::File::create(d.join("large")).unwrap().set_len(super::STEP + 1).unwrap();
        std::fs::create_dir_all(d.join("team/sub")).unwrap();
        std::fs::write(d.join("team/sub/a.txt"), "a").unwrap();
        // Any ACL taken off, so the test's folder can be removed.
        let bare = |p: &std::path::Path| {
            let ran = |c: &mut Command| c.stderr(std::process::Stdio::null()).status().is_ok_and(|s| s.success());
            assert!(ran(Command::new("chmod").arg("-R").arg("A-").arg(p)) || ran(Command::new("find").arg(p).args(["-exec", "setfacl", "-b", "{}", "+"])));
        };
        let names = |p: &std::path::Path| {
            let mut n: Vec<_> = std::fs::read_dir(p).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
            n.sort();
            n
        };
        for (deny, bsd) in [("A+everyone@:delete:fd:deny", "everyone@:delete:fd:deny"), ("A+everyone@:delete/delete_child:fd:deny", "everyone@:delete/delete_child:fd:deny")] {
            let into = d.join("into");
            std::fs::create_dir(&into).unwrap();
            let given = |c: &mut Command| c.arg(&into).stderr(std::process::Stdio::null()).status().is_ok_and(|s| s.success());
            if !(given(Command::new("chmod").arg(deny)) || given(Command::new("setfacl").args(["-a", "0", bsd]))) {
                eprintln!("no NFSv4 ACLs here (the tool or the disk): skipped");
                return;
            }
            for name in ["small", "large", "team"] {
                super::copy(&d.join(name), &into).unwrap_or_else(|e| panic!("{name}: {e}"));
            }
            assert_eq!(names(&into), ["large", "small", "team"], "{deny}");
            assert_eq!(std::fs::read_to_string(into.join("team/sub/a.txt")).unwrap(), "a");
            // Failed half way: what is in the folder cannot be read.
            let bad = d.join("bad");
            std::fs::create_dir_all(bad.join("sub")).unwrap();
            std::fs::write(bad.join("sub/a"), "a").unwrap();
            std::fs::set_permissions(bad.join("sub/a"), std::os::unix::fs::PermissionsExt::from_mode(0)).unwrap();
            if std::fs::File::open(bad.join("sub/a")).is_err() {
                assert!(super::copy(&bad, &into).is_err());
                assert_eq!(names(&into), ["large", "small", "team"], "{deny}");
            }
            // illumos does not let the standard library take away a folder with an unreadable file in it.
            std::fs::set_permissions(bad.join("sub/a"), std::os::unix::fs::PermissionsExt::from_mode(0o600)).unwrap();
            std::fs::remove_dir_all(&bad).unwrap();
            // Stopped in a large file.
            let meta = std::fs::metadata(d.join("large")).unwrap();
            let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
            let r = crate::stop::during(&stop, || super::copy_in_steps(&d.join("large"), &into.join("stopped"), &meta, false, &mut super::Late::default()));
            assert!(r.is_err());
            assert_eq!(names(&into), ["large", "small", "team"], "{deny}");
            // A second name an older version left goes, and the copy keeps what the folder gave it.
            std::fs::write(into.join("whole"), "w").unwrap();
            std::fs::hard_link(into.join("whole"), into.join(".second")).unwrap();
            super::remove_passing(&into.join(".second"));
            assert_eq!(names(&into), ["large", "small", "team", "whole"], "{deny}");
            assert!(super::acl(&into.join("whole")));
            bare(&into);
            std::fs::remove_dir_all(&into).unwrap();
        }
    }

    /// A copy keeps what the folder it goes into hands down (ZFS, #2097), and has its original's bits:
    /// the very ACL the system's own `cp` gives a file there.
    #[cfg(any(target_os = "freebsd", target_os = "netbsd", target_os = "illumos", target_os = "solaris"))]
    #[test]
    fn a_copy_keeps_what_its_folder_hands_down() {
        use std::os::unix::fs::PermissionsExt;
        use std::process::Command;
        let d = super::Scratch(std::env::home_dir().unwrap().join(format!("coxswain-test-handed-down-{}", std::process::id())));
        std::fs::create_dir(&*d).unwrap();
        let (into, cps) = (d.join("into"), d.join("cp"));
        for p in [&into, &cps] {
            std::fs::create_dir(p).unwrap();
            for entry in ["user:daemon:read_data/execute:fd:allow", "group@:read_data/write_data:fd:allow", "user:nobody:read_data:fd:deny"] {
                let ran = |c: &mut Command| c.arg(p).stderr(std::process::Stdio::null()).status().is_ok_and(|s| s.success());
                if !(ran(Command::new("chmod").arg(format!("A+{entry}"))) || ran(Command::new("setfacl").args(["-a", "0", entry]))) {
                    eprintln!("no NFSv4 ACLs here (the tool or the disk): skipped");
                    return;
                }
            }
        }
        let acl = |p: &std::path::Path| {
            let held = super::HeldAcl::read(&std::fs::File::open(p).unwrap()).unwrap();
            #[cfg(any(target_os = "freebsd", target_os = "netbsd"))]
            let text = &held.0[0].2;
            #[cfg(not(any(target_os = "freebsd", target_os = "netbsd")))]
            let text = &held.1;
            String::from_utf8(text.clone()).unwrap()
        };
        for mode in [0o644, 0o600, 0o755, 0o444, 0o604, 0o455] {
            let src = d.join(format!("{mode:o}"));
            std::fs::write(&src, "a").unwrap();
            std::fs::set_permissions(&src, std::fs::Permissions::from_mode(mode)).unwrap();
            assert!(Command::new("cp").arg(&src).arg(&cps).status().unwrap().success());
            let (to, cp) = (super::copy(&src, &into).unwrap(), cps.join(src.file_name().unwrap()));
            assert_eq!(acl(&to), acl(&cp), "{mode:o}");
            assert_eq!(std::fs::metadata(&to).unwrap().permissions(), std::fs::metadata(&cp).unwrap().permissions(), "{mode:o}");
        }
        std::fs::File::create(d.join("large")).unwrap().set_len(super::STEP + 1).unwrap();
        std::fs::create_dir_all(d.join("team/sub")).unwrap();
        std::fs::write(d.join("team/sub/a"), "a").unwrap();
        std::fs::set_permissions(d.join("team"), std::fs::Permissions::from_mode(0o1750)).unwrap();
        std::fs::set_permissions(d.join("team/sub/a"), std::fs::Permissions::from_mode(0o640)).unwrap();
        super::copy(&d.join("large"), &into).unwrap();
        super::copy(&d.join("team"), &into).unwrap();
        for name in ["large", "team", "team/sub", "team/sub/a"] {
            let text = acl(&into.join(name));
            // Numbers, so `nobody` is found by what it is denied.
            assert!(text.split(['\n', ',']).any(|e| e.trim().starts_with("user:") && e.contains(":r---") && e.ends_with(":deny")), "{name}: {text}");
        }
        assert_eq!(std::fs::metadata(into.join("team")).unwrap().permissions().mode() & 0o7707, 0o1700);
        // A move takes the file as it is along.
        super::move_across(&d.join("644"), &into.join("moved"), &mut super::Moved::default()).unwrap();
        assert!(!super::acl(&into.join("moved")));
    }

    /// A copied folder whose ACL the disk does not take back once it has its name stays its owner's
    /// alone: not open to those the lost entries kept out (ZFS).
    #[cfg(any(target_os = "freebsd", target_os = "netbsd", target_os = "illumos", target_os = "solaris"))]
    #[test]
    fn a_copied_folder_that_lost_its_acl_stays_closed() {
        use std::os::unix::fs::PermissionsExt;
        use std::process::Command;
        let d = super::Scratch(std::env::home_dir().unwrap().join(format!("coxswain-test-not-back-{}", std::process::id())));
        std::fs::create_dir(&*d).unwrap();
        let (from, into) = (d.join("from"), d.join("into"));
        for p in [&from, &into] {
            std::fs::create_dir(p).unwrap();
            std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let given = |c: &mut Command| c.arg(&into).stderr(std::process::Stdio::null()).status().is_ok_and(|s| s.success());
        let entry = "user:nobody:read_data:fd:deny";
        if !(given(Command::new("chmod").arg(format!("A+{entry}"))) || given(Command::new("setfacl").args(["-a", "0", entry]))) {
            eprintln!("no NFSv4 ACLs here (the tool or the disk): skipped");
            return;
        }
        let mode = |p: &std::path::Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        let whole = super::copy(&from, &into).unwrap();
        assert!(super::acl(&whole) && mode(&whole) == 0o755);
        std::fs::remove_dir(&whole).unwrap();
        super::NOT_BACK.set(true);
        let to = super::copy(&from, &into);
        super::NOT_BACK.set(false);
        assert_eq!(mode(&to.unwrap()), 0o700);
        // One that cannot be read either, for a file: it is copied, for its owner alone.
        let file = d.join("file");
        std::fs::write(&file, "x").unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
        super::NOT_READ.set(true);
        let to = super::copy(&file, &into);
        super::NOT_READ.set(false);
        assert_eq!(mode(&to.unwrap()), 0o600);
    }

    /// What is moved into a folder that hands down a right to read (ZFS) gives no one that right
    /// while it is written, as neither its original nor the finished move does.
    #[cfg(any(target_os = "freebsd", target_os = "netbsd", target_os = "illumos", target_os = "solaris"))]
    #[test]
    fn a_move_lets_no_one_in_while_it_is_written() {
        use std::os::unix::fs::PermissionsExt;
        use std::process::Command;
        let d = super::Scratch(std::env::home_dir().unwrap().join(format!("coxswain-test-moving-in-{}", std::process::id())));
        std::fs::create_dir(&*d).unwrap();
        let into = d.join("into");
        std::fs::create_dir(&into).unwrap();
        let entry = "user:daemon:read_data/execute:fd:allow";
        let given = |c: &mut Command| c.arg(&into).stderr(std::process::Stdio::null()).status().is_ok_and(|s| s.success());
        if !(given(Command::new("chmod").arg(format!("A+{entry}"))) || given(Command::new("setfacl").args(["-a", "0", entry]))) {
            eprintln!("no NFSv4 ACLs here (the tool or the disk): skipped");
            return;
        }
        std::fs::create_dir(d.join("team")).unwrap();
        for p in ["large", "team/large"] {
            std::fs::File::create(d.join(p)).unwrap().set_len(super::STEP + 1).unwrap();
            std::fs::set_permissions(d.join(p), std::fs::Permissions::from_mode(0o600)).unwrap();
        }
        std::fs::write(d.join("small"), "s").unwrap();
        // At each look for Stop: between the steps of a large file, and before each item.
        fn all(p: &Path, found: &mut Vec<PathBuf>) {
            for e in std::fs::read_dir(p).unwrap() {
                let p = e.unwrap().path();
                if p.is_dir() {
                    all(&p, found);
                }
                found.push(p);
            }
        }
        let (at, seen) = (into.clone(), std::rc::Rc::new(std::cell::Cell::new(0)));
        let count = seen.clone();
        crate::stop::LOOK.set(Some(Box::new(move || {
            let mut found = vec![];
            all(&at, &mut found);
            for p in found {
                assert!(!super::handed_down(&std::fs::File::open(&p).unwrap()), "{}", p.display());
                count.set(count.get() + 1);
            }
        })));
        for name in ["large", "small", "team"] {
            super::move_across(&d.join(name), &into.join(name), &mut super::Moved::default()).unwrap();
        }
        crate::stop::LOOK.set(None);
        assert!(seen.get() > 10 && !super::acl(&into.join("team/large")));
    }

    /// What came from the folder above goes first, then the bits, as `cp` has them on OmniOS.
    #[test]
    fn handed_down_entries_stay_before_the_bits() {
        let text = "user:60001:r-------------:------I:deny,owner@:rw-p--aARWcCos:-------:allow,group@:------a-R-c--s:-------:allow,everyone@:------a-R-c--s:-------:allow";
        let to = |mode, dir| super::nfs4_handed_down(text, mode, dir).map(|t| t.into_string().unwrap().replace('\n', ","));
        assert_eq!(to(0o644, false).unwrap(), "user:60001:r-------------:------I:deny,owner@:rw-p--aARWcCos:-------:allow,group@:r-----a-R-c--s:-------:allow,everyone@:r-----a-R-c--s:-------:allow");
        assert_eq!(to(0o705, true).unwrap(), "owner@:r-x-----------:-------:allow,group@:r-x-----------:-------:deny,user:60001:r-------------:------I:deny,owner@:rwxp-DaARWcCos:-------:allow,group@:------a-R-c--s:-------:allow,everyone@:r-x---a-R-c--s:-------:allow");
        assert_eq!(super::nfs4_handed_down("owner@:rw-p--aARWcCos:-------:allow", 0o644, false), None);
    }

    /// What another user puts into a passing folder that the folder above lets them into (ZFS) stays
    /// when the copy fails, also once the passing folder has lost the ACL that let them.
    #[cfg(any(target_os = "freebsd", target_os = "netbsd", target_os = "illumos", target_os = "solaris"))]
    #[test]
    fn what_others_put_into_a_passing_folder_stays_when_the_copy_fails() {
        use std::process::Command;
        let d = super::Scratch(std::env::home_dir().unwrap().join(format!("coxswain-test-theirs-{}", std::process::id())));
        std::fs::create_dir(&*d).unwrap();
        let (from, into) = (d.join("from"), d.join("into"));
        for p in [&from, &into] {
            std::fs::create_dir(p).unwrap();
        }
        std::fs::write(from.join("a"), "a").unwrap();
        std::fs::write(from.join("b"), "b").unwrap();
        let given = |c: &mut Command| c.arg(&into).stderr(std::process::Stdio::null()).status().is_ok_and(|s| s.success());
        let entry = "user:daemon:read_data/write_data/append_data/execute:fd:allow";
        if !(given(Command::new("chmod").arg(format!("A+{entry}"))) || given(Command::new("setfacl").args(["-a", "0", entry]))) {
            eprintln!("no NFSv4 ACLs here (the tool or the disk): skipped");
            return;
        }
        fn theirs(to: &std::path::Path) {
            let passing = to.parent().unwrap();
            assert!(super::acl(passing));
            std::fs::create_dir(passing.join("theirs")).unwrap();
            std::fs::write(passing.join("theirs/x"), "x").unwrap();
        }
        fn and_no_acl(to: &std::path::Path) {
            theirs(to);
            std::fs::set_permissions(to.parent().unwrap(), std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
        }
        for meanwhile in [theirs as fn(&std::path::Path), and_no_acl] {
            super::MEANWHILE.set(Some(meanwhile));
            // The second of its two files finds the disk full.
            super::FULL.set(1 << 2);
            super::COPIES.set(0);
            let e = super::copy(&from, &into).unwrap_err().to_string();
            super::MEANWHILE.set(None);
            super::FULL.set(0);
            let left: Vec<_> = std::fs::read_dir(&into).unwrap().map(|e| e.unwrap().path()).collect();
            assert_eq!(left.len(), 1, "{left:?}");
            assert_eq!(std::fs::read_to_string(left[0].join("theirs/x")).unwrap(), "x");
            assert!(e.contains(&*left[0].to_string_lossy()), "{e}");
            std::fs::remove_dir_all(&left[0]).unwrap();
        }
    }

    /// Where the folder above only lets others look in (ZFS), which its passing folder's mode shows
    /// too, a copy that fails leaves nothing.
    #[cfg(any(target_os = "freebsd", target_os = "netbsd", target_os = "illumos", target_os = "solaris"))]
    #[test]
    fn a_failed_copy_goes_where_others_may_only_look_in() {
        use std::os::unix::fs::PermissionsExt;
        use std::process::Command;
        let d = super::Scratch(std::env::home_dir().unwrap().join(format!("coxswain-test-look-in-{}", std::process::id())));
        std::fs::create_dir(&*d).unwrap();
        let (from, into) = (d.join("from"), d.join("into"));
        for p in [&from, &into] {
            std::fs::create_dir(p).unwrap();
        }
        std::fs::write(from.join("a"), "a").unwrap();
        std::fs::write(from.join("b"), "b").unwrap();
        for entry in ["user:daemon:read_data/execute:fd:allow", "group@:read_data/execute:fd:allow"] {
            let given = |c: &mut Command| c.arg(&into).stderr(std::process::Stdio::null()).status().is_ok_and(|s| s.success());
            if !(given(Command::new("chmod").arg(format!("A+{entry}"))) || given(Command::new("setfacl").args(["-a", "0", entry]))) {
                eprintln!("no NFSv4 ACLs here (the tool or the disk): skipped");
                return;
            }
        }
        super::MEANWHILE.set(Some(|to| {
            let passing = to.parent().unwrap();
            assert!(super::acl(passing));
            assert_ne!(std::fs::metadata(passing).unwrap().permissions().mode() & 0o077, 0);
            std::fs::write(passing.with_file_name("looked"), "").unwrap();
        }));
        // The second of its two files finds the disk full.
        super::FULL.set(1 << 2);
        super::COPIES.set(0);
        let r = super::copy(&from, &into);
        super::MEANWHILE.set(None);
        super::FULL.set(0);
        assert!(r.is_err());
        let left: Vec<_> = std::fs::read_dir(&into).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(left, ["looked"]);
    }

    /// Whom an NFSv4 ACL lets put something in a folder, as both systems write it.
    #[test]
    fn an_nfs4_acl_tells_whether_others_are_let_in() {
        let none_in = super::nfs4_lets_none_in;
        // FreeBSD, an entry a line; illumos, parted by commas.
        assert!(none_in("         everyone@:-----d--------:fd----I:deny\n            owner@:rwxp--aARWcCos:-------:allow\n         everyone@:------a-R-c--s:-------:allow\n"));
        assert!(none_in("everyone@:-----d--------:fd----I:deny,owner@:rwxp--aARWcCos:-------:allow,user:1001:r-x-----------:fd----I:allow"));
        assert!(none_in("user:1001:rwxp----------:fdi---I:allow,owner@:rwxp--aARWcCos:-------:allow"));
        for let_in in ["user:1001:rwxp----------:fd----I:allow", "group@:---p----------:-------:allow", "everyone@:-----------C--:-------:allow", "group:7:------------o-:-------:allow", "owner@:rwx:-------:audit", "user::rwx,group::---", ""] {
            assert!(!none_in(let_in), "{let_in}");
        }
    }

    /// A folder whose ACL gave its owner back the right to write, as it was opened for the move,
    /// gets its owner's bits as they were, and keeps the rest.
    #[cfg(unix)]
    #[test]
    fn a_moved_folder_has_its_owners_bits_as_they_were() {
        use std::os::unix::fs::PermissionsExt;
        let d = super::Scratch::named("owner-bits");
        let shut = d.join("shut");
        std::fs::create_dir(&shut).unwrap();
        std::fs::set_permissions(&shut, std::fs::Permissions::from_mode(0o555)).unwrap();
        let was = std::fs::metadata(&shut).unwrap();
        std::fs::set_permissions(&shut, std::fs::Permissions::from_mode(0o1755)).unwrap();
        let f = std::fs::File::open(&shut).unwrap();
        super::owner_bits(&f, &was);
        assert_eq!(f.metadata().unwrap().permissions().mode() & 0o7777, 0o1555);
        std::fs::set_permissions(&shut, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    /// A link a move made is reached through a handle on the link itself, never what it leads
    /// to: opened as a link, and given a group (this user's own, which any user may give)
    /// through it, though it leads nowhere.
    #[cfg(any(target_os = "linux", target_os = "android", target_os = "freebsd"))]
    #[test]
    fn a_link_is_given_its_owner_through_a_handle_on_itself() {
        use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
        let d = super::Scratch::named("link-handle");
        // A link to nothing: a call that followed it would fail.
        std::os::unix::fs::symlink("nowhere", d.join("link")).unwrap();
        let f = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_PATH | libc::O_NOFOLLOW | libc::O_CLOEXEC).open(d.join("link")).unwrap();
        assert!(f.metadata().unwrap().file_type().is_symlink());
        let gid = std::fs::symlink_metadata(d.join("link")).unwrap().gid();
        super::link_chown(&f, None, Some(gid)).unwrap();
        assert!(!d.join("nowhere").exists());
    }

    /// Run as root: a move's copy is known by the owner the disk shows once it was given its
    /// original's, read from its own handle (#1897): the original's owner, or, on a disk that
    /// takes a change of owner and shows none (CIFS without `setuids`), root's; and the check
    /// after its name (`is_copy`, by its number and by its fallback) takes it in both. Skipped
    /// when not root.
    #[cfg(unix)]
    #[test]
    fn a_move_s_copy_is_known_by_the_owner_the_disk_shows() {
        use std::os::unix::fs::MetadataExt;
        let d = super::Scratch::named("move-owner-shown");
        let src = d.join("theirs");
        std::fs::write(&src, "12345").unwrap();
        // Only where owners are the disk's own, and as root.
        if super::owners_mapped(&std::fs::File::open(&*d).unwrap()) || std::os::unix::fs::chown(&src, Some(4242), Some(4242)).is_err() {
            return;
        }
        for (shows_none, owner) in [(false, 4242), (true, 0)] {
            super::CHOWN_SHOWS_NONE.set(shows_none);
            let to = d.join(format!("copy-{shows_none}"));
            let id = super::copy_file(&src, &to, true);
            super::CHOWN_SHOWS_NONE.set(false);
            let id = id.unwrap();
            assert_eq!((id.owner, std::fs::metadata(&to).unwrap().uid()), (owner, owner), "{shows_none}");
            assert!(super::is_copy(&id, &to).unwrap(), "{shows_none}");
            assert!(super::is_copy(&super::Id { file: (0, 0), ..id }, &to).unwrap(), "{shows_none}: the fallback");
        }
    }

    /// Run as root: another user's folder moved across disks ends with its original's owner,
    /// group, mode and date, its files and links their owner (#1897): the owner is given after the folder
    /// is found to be the one made, not before, which once failed that check and left it `0700`
    /// and dated by its files. Looked at where the move put it. Skipped when not root.
    #[cfg(unix)]
    #[test]
    fn root_moving_another_user_s_folder_keeps_its_owner_mode_and_date() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let d = super::Scratch::named("move-root-theirs");
        let src = d.join("theirs");
        std::fs::create_dir(&src).unwrap();
        std::fs::write(src.join("a.txt"), "a").unwrap();
        if super::owners_mapped(&std::fs::File::open(&*d).unwrap()) || std::os::unix::fs::chown(src.join("a.txt"), Some(4242), Some(4243)).is_err() {
            return;
        }
        std::os::unix::fs::symlink("a.txt", src.join("link")).unwrap();
        std::os::unix::fs::lchown(src.join("link"), Some(4242), Some(4243)).unwrap();
        std::os::unix::fs::chown(&src, Some(4242), Some(4243)).unwrap();
        std::fs::set_permissions(&src, std::fs::Permissions::from_mode(0o2750)).unwrap();
        let wanted = std::fs::metadata(&src).unwrap().permissions().mode() & 0o7777;
        let old = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000);
        std::fs::File::open(&src).unwrap().set_modified(old).unwrap();
        let to = d.join("moved");
        let mut log = super::Moved::default();
        super::move_across(&src, &to, &mut log).unwrap();
        let m = std::fs::metadata(&to).unwrap();
        assert_eq!((m.uid(), m.gid(), m.permissions().mode() & 0o7777, m.modified().unwrap()), (4242, 4243, wanted, old));
        let f = std::fs::metadata(to.join("a.txt")).unwrap();
        assert_eq!((f.uid(), f.gid()), (4242, 4243));
        // A link, given its owner through a handle on itself where one reaches it.
        if cfg!(any(target_os = "linux", target_os = "android", target_os = "freebsd", target_vendor = "apple")) {
            let l = std::fs::symlink_metadata(to.join("link")).unwrap();
            assert_eq!((l.file_type().is_symlink(), l.uid(), l.gid()), (true, 4242, 4243));
        }
    }

    /// In a sandbox root's folders are shown as nobody's: the system's own count as root's, and a
    /// folder in them, which may be another user's, does not.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_sandbox_s_nobody_is_root_only_for_the_system_s_folders() {
        use std::path::Path;
        for (at, shown, owner) in [("/", 65534, 0), ("/home", 65534, 0), ("/var/home", 65534, 0), ("/home/other", 65534, 65534), ("/tmp", 65534, 65534), ("/home", 1001, 1001)] {
            assert_eq!(super::shown_owner(Path::new(at), shown), owner, "{at}");
        }
    }

    /// Run as root: a folder of another user's at a made folder's name when it is noted is
    /// never noted as it, so never given a mode or a date (#1789). Skipped when not root, who
    /// cannot give a folder away.
    #[cfg(unix)]
    #[test]
    fn another_user_s_folder_at_a_made_folder_s_name_is_never_set() {
        use std::os::unix::fs::PermissionsExt;
        let d = super::Scratch::named("made-owner");
        let theirs = d.join("theirs");
        std::fs::create_dir(&theirs).unwrap();
        std::fs::set_permissions(&theirs, std::fs::Permissions::from_mode(0o700)).unwrap();
        // Only where owners are the disk's own, and as root.
        if super::owners_mapped(&std::fs::File::open(&*d).unwrap()) || std::os::unix::fs::chown(&theirs, Some(65534), Some(65534)).is_err() {
            return;
        }
        let src = d.join("src");
        std::fs::create_dir(&src).unwrap();
        std::fs::set_permissions(&src, std::fs::Permissions::from_mode(0o777)).unwrap();
        let made = super::MadeDir::new(&theirs, std::fs::metadata(&src).unwrap());
        assert!(made.id.is_none());
        assert!(made.set(Some(0o1777)).is_err());
        assert_eq!(std::fs::metadata(&theirs).unwrap().permissions().mode() & 0o7777, 0o700);
        // Ours: noted, and set.
        let mine = d.join("mine");
        std::fs::create_dir(&mine).unwrap();
        let made = super::MadeDir::new(&mine, std::fs::metadata(&src).unwrap());
        made.set(Some(0o1777)).unwrap();
        assert_eq!(std::fs::metadata(&mine).unwrap().permissions().mode() & 0o7777, 0o777);
    }

    /// A folder a copy made into a folder that was there, then swapped meanwhile for a link to
    /// another folder, is never given its mode or date through the link (#1789): the other
    /// folder stays as it was.
    #[cfg(unix)]
    #[test]
    fn a_link_put_at_a_copied_folder_s_name_is_never_followed() {
        use std::os::unix::fs::PermissionsExt;
        let d = super::Scratch::named("copy-swap");
        let set = |p: &Path, m: u32| std::fs::set_permissions(p, std::fs::Permissions::from_mode(m)).unwrap();
        let src = d.join("private");
        std::fs::create_dir_all(src.join("inner")).unwrap();
        std::fs::write(src.join("inner/b.txt"), "b").unwrap();
        set(&src.join("inner"), 0o777);
        let victim = d.join("victim");
        std::fs::create_dir(&victim).unwrap();
        set(&victim, 0o700);
        let old = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000);
        std::fs::File::open(src.join("inner")).unwrap().set_modified(old).unwrap();
        let merge = d.join("merge");
        std::fs::create_dir_all(merge.join("private")).unwrap();
        INTO.set((d.to_path_buf(), vec![]));
        // Before the file in `inner` gets its name: `inner` moved away, a link to `victim` put
        // in its place.
        super::MEANWHILE.set(Some(|to| {
            let inner = to.parent().unwrap();
            if inner.file_name() == Some("inner".as_ref()) && !inner.is_symlink() {
                let root = INTO.with_borrow(|(r, _)| r.clone());
                std::fs::rename(inner, root.join("moved-away")).unwrap();
                std::os::unix::fs::symlink(root.join("victim"), inner).unwrap();
            }
        }));
        let r = super::copy(&src, &merge);
        super::MEANWHILE.set(None);
        assert!(r.is_err());
        assert!(merge.join("private/inner").is_symlink());
        let v = std::fs::metadata(&victim).unwrap();
        assert_eq!(v.permissions().mode() & 0o7777, 0o700);
        assert_ne!(v.modified().unwrap(), old);
    }

    /// A disk's top folder the user cannot write (another disk mounted at a folder root
    /// owns) has no bin of the user's: what would go there goes to the home bin. A bin another
    /// user could lead elsewhere is never used (the spec's checks): a `.Trash` that is a link or
    /// not sticky, a bin or its `files` that is a link, of another user, or writable by others.
    #[cfg(all(unix, not(any(target_os = "macos", target_os = "ios", target_os = "android", target_os = "illumos", target_os = "solaris"))))]
    #[test]
    fn a_disk_bin_is_used_only_when_no_one_else_can_lead_it_elsewhere() {
        use std::os::unix::fs::{symlink, MetadataExt, PermissionsExt};
        let mode = |p: &Path, m: u32| std::fs::set_permissions(p, std::fs::Permissions::from_mode(m)).unwrap();
        let d = super::Scratch::named("disk-bin");
        // SAFETY: getuid cannot fail.
        let uid = unsafe { libc::getuid() };
        let top = d.join("top");
        std::fs::create_dir(&top).unwrap();
        let dev = std::fs::metadata(&top).unwrap().dev();
        mode(&top, 0o555);
        // Root writes anyway: nothing to tell then.
        let root = std::fs::create_dir(top.join("probe")).is_ok();
        if !root {
            assert_eq!(super::disk_bin(&top, uid, dev), None);
        }
        mode(&top, 0o755);
        let _ = std::fs::remove_dir(top.join("probe"));
        // A writable top: its .Trash-<uid> is made, for this user alone, with files and info.
        let own = top.join(format!(".Trash-{uid}"));
        assert_eq!(super::disk_bin(&top, uid, dev), Some(own.clone()));
        assert_eq!(std::fs::metadata(&own).unwrap().mode() & 0o777, 0o700);
        assert!(own.join("files").is_dir() && own.join("info").is_dir());
        // Another user's (here: us seen as someone else), or writable by others: not used.
        assert_eq!(super::disk_bin(&top, uid + 1, dev), None);
        let _ = std::fs::remove_dir_all(top.join(format!(".Trash-{}", uid + 1)));
        super::PERSONAL_GID.set(Some(None));
        for m in [0o777, 0o770] {
            mode(&own, m);
            assert_eq!(super::disk_bin(&top, uid, dev), None, "{m:o}");
        }
        super::PERSONAL_GID.set(None);
        // Readable by others (as made before): closed, and used.
        mode(&own, 0o755);
        assert_eq!(super::disk_bin(&top, uid, dev), Some(own.clone()));
        assert_eq!(std::fs::metadata(&own).unwrap().mode() & 0o777, 0o700);
        mode(&own.join("info"), 0o777);
        assert_eq!(super::disk_bin(&top, uid, dev), None, "info writable by others");
        mode(&own.join("info"), 0o700);
        // Its info a link to elsewhere: not used.
        std::fs::rename(own.join("info"), d.join("info-was")).unwrap();
        symlink(d.join("info-was"), own.join("info")).unwrap();
        assert_eq!(super::disk_bin(&top, uid, dev), None);
        std::fs::remove_file(own.join("info")).unwrap();
        std::fs::rename(d.join("info-was"), own.join("info")).unwrap();
        // A top others may write without the sticky bit: not used; with it, used.
        mode(&top, 0o777);
        assert_eq!(super::disk_bin(&top, uid, dev), None);
        mode(&top, 0o1777);
        assert_eq!(super::disk_bin(&top, uid, dev), Some(own.clone()));
        mode(&top, 0o755);
        // Its files a link to elsewhere: not used.
        std::fs::remove_dir(own.join("files")).unwrap();
        std::fs::create_dir(d.join("elsewhere")).unwrap();
        symlink(d.join("elsewhere"), own.join("files")).unwrap();
        assert_eq!(super::disk_bin(&top, uid, dev), None);
        std::fs::remove_file(own.join("files")).unwrap();
        // Or the bin itself a link.
        std::fs::remove_dir_all(&own).unwrap();
        symlink(d.join("elsewhere"), &own).unwrap();
        assert_eq!(super::disk_bin(&top, uid, dev), None);
        // A shared, sticky .Trash with the user's folder in it, on a top no one may write.
        let other = d.join("other");
        std::fs::create_dir_all(other.join(".Trash").join(uid.to_string())).unwrap();
        mode(&other.join(".Trash").join(uid.to_string()), 0o700);
        mode(&other.join(".Trash"), 0o1777);
        mode(&other, 0o555);
        assert_eq!(super::disk_bin(&other, uid, dev), Some(other.join(".Trash").join(uid.to_string())));
        // Not sticky: anyone could swap the user's folder in it; not used.
        mode(&other.join(".Trash"), 0o777);
        assert_eq!(super::disk_bin(&other, uid, dev), if root { Some(other.join(format!(".Trash-{uid}"))) } else { None });
        mode(&other, 0o755);
        // A sticky .Trash of another user than root and the top's owner: not trusted. (Owners
        // other than our own need root to make, so only the rule itself is tested here.)
        assert!(super::trusted_owner(0, 1000) && super::trusted_owner(1000, 1000));
        assert!(!super::trusted_owner(1001, 1000));
        // A link to a sticky folder: not used either.
        let _ = std::fs::remove_dir_all(other.join(format!(".Trash-{uid}")));
        let shared = d.join("shared");
        std::fs::create_dir_all(shared.join(uid.to_string())).unwrap();
        mode(&shared, 0o1777);
        std::fs::remove_dir_all(other.join(".Trash")).unwrap();
        symlink(&shared, other.join(".Trash")).unwrap();
        assert_eq!(super::disk_bin(&other, uid, dev), Some(other.join(format!(".Trash-{uid}"))));
        mode(&shared, 0o755);
    }

    /// A put's disk bin is one the bin's list shows (`bin::fd::bins`: a mount point's top),
    /// and every listed mount point's bin is the one a put on it uses. A folder on a device of
    /// its own that is no mount point (a nested btrfs subvolume) gets no bin of its
    /// own, which no list would show: the home bin, as in 2.37.1.
    #[cfg(all(unix, not(any(target_os = "macos", target_os = "ios", target_os = "android", target_os = "illumos", target_os = "solaris"))))]
    #[test]
    fn a_put_uses_only_a_disk_bin_the_list_shows() {
        let p = |s: &str| PathBuf::from(s);
        let dev_of = |q: &Path| match q.to_str()? {
            "/" | "/home" | "/home/u" => Some(1),
            "/home/u/images" => Some(2),
            "/mnt/big" => Some(3),
            _ => None,
        };
        let mounts = [p("/"), p("/home"), p("/mnt/big")];
        // The subvolume: its device is not its nearest mount point's.
        assert_eq!(super::disk_top(Path::new("/home/u/images/disk.img"), 2, &mounts, dev_of), None);
        assert_eq!(super::disk_top(Path::new("/home/u/images/a/b.txt"), 2, &mounts, dev_of), None);
        // Mounted there after all: its own bin, which the list shows.
        let more = [p("/"), p("/home"), p("/home/u/images"), p("/mnt/big")];
        assert_eq!(super::disk_top(Path::new("/home/u/images/disk.img"), 2, &more, dev_of), Some(p("/home/u/images")));
        // Every listed mount point's own files go to its bin, from deep down too.
        for m in &more {
            let dev = dev_of(m).unwrap();
            assert_eq!(super::disk_top(&m.join("f"), dev, &more, dev_of).as_ref(), Some(m), "{}", m.display());
            assert_eq!(super::disk_top(&m.join("x/y/f"), dev, &more, dev_of).as_ref(), Some(m), "{}", m.display());
        }
        // A mount point itself is on its parent's disk.
        assert_eq!(super::disk_top(Path::new("/mnt/big"), 3, &more, dev_of), None);
    }

    /// A move across disks keeps what a rename keeps (#1138): a folder's date and mode, two
    /// names of one file as one file, extended
    /// attributes (a read-only file's too); a folder its owner may not write (`0555`) is moved
    /// too, and when the move fails it comes back with its own mode.
    #[cfg(unix)]
    #[test]
    fn a_move_across_disks_keeps_what_a_rename_keeps() {
        use super::{bin_move, Scratch, ACROSS, COPIES, FULL};
        use std::io;
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        use std::time::UNIX_EPOCH;
        let d = Scratch::named("across-keeps");
        let (src, to) = (d.join("src"), d.join("to"));
        let mode = |p: &Path, m: u32| std::fs::set_permissions(p, std::fs::Permissions::from_mode(m)).unwrap();
        std::fs::create_dir_all(src.join("ro")).unwrap();
        std::fs::write(src.join("ro/f.txt"), "f").unwrap();
        std::fs::write(src.join("a.txt"), "a").unwrap();
        std::fs::write(src.join("z.txt"), "z").unwrap();
        // A disk without user attributes (tmpfs before Linux 6.6) cannot show these.
        let attr = xattr::set(src.join("a.txt"), "user.coxswain", b"kept").is_ok() && xattr::set(src.join("z.txt"), "user.coxswain", b"ro").is_ok();
        mode(&src.join("z.txt"), 0o444);
        mode(&src.join("ro"), 0o555);
        // Folders given their mode back when the test ends anyhow, so the scratch goes.
        struct Open(PathBuf);
        impl Drop for Open {
            fn drop(&mut self) {
                for p in ["src/ro", "to/ro"] {
                    let _ = std::fs::set_permissions(self.0.join(p), std::fs::Permissions::from_mode(0o755));
                }
            }
        }
        let _open = Open(d.to_path_buf());
        ACROSS.set(true);
        // The third copy fails (a full disk): all of it comes back, the folder `0555` again.
        COPIES.set(0);
        FULL.set(1 << 3);
        let mut left = false;
        let failed = bin_move(&src, &to, &mut left);
        FULL.set(0);
        assert_eq!(failed.unwrap_err().kind(), io::ErrorKind::StorageFull);
        assert!(!left && !to.exists());
        let s = |p: &str| std::fs::metadata(src.join(p)).unwrap();
        assert_eq!(std::fs::read_to_string(src.join("ro/f.txt")).unwrap(), "f");
        assert_eq!(s("ro").mode() & 0o777, 0o555);
        // Then whole, with a second name of a file, dated now (what came back changed its
        // folders' dates).
        let old = UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000);
        mode(&src.join("ro"), 0o755);
        std::fs::hard_link(src.join("a.txt"), src.join("ro/a-again.txt")).unwrap();
        mode(&src.join("ro"), 0o555);
        for p in [src.join("ro"), src.clone()] {
            std::fs::File::open(&p).unwrap().set_modified(old).unwrap();
        }
        bin_move(&src, &to, &mut left).unwrap();
        ACROSS.set(false);
        assert!(!src.exists());
        let m = |p: &str| std::fs::metadata(to.join(p)).unwrap();
        assert_eq!(m("ro").mode() & 0o777, 0o555);
        assert_eq!(m("z.txt").mode() & 0o777, 0o444);
        assert_eq!(m("ro").modified().unwrap(), old);
        assert_eq!(m("").modified().unwrap(), old);
        assert_eq!((m("a.txt").ino(), m("a.txt").nlink()), (m("ro/a-again.txt").ino(), 2));
        if attr {
            assert_eq!(xattr::get(to.join("a.txt"), "user.coxswain").unwrap().as_deref(), Some(&b"kept"[..]));
            assert_eq!(xattr::get(to.join("z.txt"), "user.coxswain").unwrap().as_deref(), Some(&b"ro"[..]));
        }
    }

    /// A move across disks holds no file open for its other names (#1265): 600 files, each with
    /// a second name outside what is moved, go over with the process allowed 256 open files
    /// (macOS's default; OpenBSD's is 512), and two names inside stay one file. Run as a child
    /// with that limit, so no other test shares it.
    #[cfg(unix)]
    #[test]
    fn a_move_across_disks_holds_no_file_open_for_names_outside() {
        use super::{bin_move, Scratch, ACROSS};
        use std::os::unix::fs::MetadataExt;
        const CHILD: &str = "COXSWAIN_TEST_FEW_FILES";
        if std::env::var_os(CHILD).is_none() {
            let program = crate::TestProgram::new();
            let out = std::process::Command::new(program.path())
                .args(["fs::tests::a_move_across_disks_holds_no_file_open_for_names_outside", "--exact", "--test-threads=1", "--nocapture"])
                .env(CHILD, "1")
                .output()
                .unwrap();
            let said = String::from_utf8_lossy(&out.stdout);
            // `1 passed`: the child ran this test, not none.
            assert!(out.status.success() && said.contains("1 passed"), "{said}{}", String::from_utf8_lossy(&out.stderr));
            return;
        }
        // SAFETY: zeroes are a valid rlimit, which getrlimit fills in; only the soft limit is lowered.
        unsafe {
            let mut r: libc::rlimit = std::mem::zeroed();
            assert_eq!(libc::getrlimit(libc::RLIMIT_NOFILE, &mut r), 0);
            r.rlim_cur = r.rlim_cur.min(256);
            assert_eq!(libc::setrlimit(libc::RLIMIT_NOFILE, &r), 0);
        }
        let d = Scratch::named("across-few-files");
        let (src, outside, to) = (d.join("src"), d.join("outside"), d.join("to"));
        std::fs::create_dir_all(src.join("sub")).unwrap();
        std::fs::create_dir(&outside).unwrap();
        for i in 0..600 {
            let f = src.join(format!("f{i}"));
            std::fs::write(&f, i.to_string()).unwrap();
            std::fs::hard_link(&f, outside.join(format!("f{i}"))).unwrap();
        }
        std::fs::write(src.join("a"), "a").unwrap();
        std::fs::hard_link(src.join("a"), src.join("sub/a")).unwrap();
        // And one with names inside and outside.
        std::fs::hard_link(src.join("f7"), src.join("sub/f7")).unwrap();
        ACROSS.set(true);
        let mut left = false;
        let r = bin_move(&src, &to, &mut left);
        ACROSS.set(false);
        r.unwrap();
        assert!(!src.exists() && !left);
        assert_eq!(std::fs::read_to_string(to.join("f599")).unwrap(), "599");
        assert_eq!(std::fs::read_to_string(outside.join("f599")).unwrap(), "599");
        let m = |p: &str| std::fs::metadata(to.join(p)).unwrap();
        assert_eq!((m("a").ino(), m("a").nlink()), (m("sub/a").ino(), 2));
        assert_eq!((m("f7").ino(), m("f7").nlink()), (m("sub/f7").ino(), 2));
    }

    /// With nothing held open, a remembered inode may be another file's by the time a name of it
    /// comes: a copy as long and as old but with other bytes is never linked to it (#1265).
    #[cfg(unix)]
    #[test]
    fn a_name_of_a_reused_inode_is_not_linked_to_another_files_copy() {
        use super::{linked, Linked, Moved, Scratch};
        use std::os::unix::fs::MetadataExt;
        let d = Scratch::named("across-reused");
        let (src, first, to) = (d.join("src"), d.join("first"), d.join("to"));
        std::fs::write(&src, "new").unwrap();
        std::fs::write(&first, "old").unwrap();
        let meta = std::fs::symlink_metadata(&src).unwrap();
        let copied = std::fs::metadata(&first).unwrap().modified().ok();
        let entry = |born| Linked { first: first.clone(), copied, dated: meta.modified().ok(), born, left: 1 };
        let mut log = Moved::default();
        let key = (meta.dev(), meta.ino());
        // Another birth time and other bytes.
        let other = Some(std::time::UNIX_EPOCH);
        log.linked.insert(key, entry(other));
        assert!(!linked(&src, &to, &meta, &mut log).unwrap());
        // No birth time: told by its bytes.
        log.linked.insert(key, entry(None));
        assert!(!linked(&src, &to, &meta, &mut log).unwrap());
        assert!(src.exists() && !to.exists());
        // The file changed since its first name was copied: not linked.
        log.linked.insert(key, Linked { dated: Some(std::time::UNIX_EPOCH), ..entry(None) });
        assert!(!linked(&src, &to, &meta, &mut log).unwrap());
        std::fs::write(&first, "new").unwrap();
        let copied = std::fs::metadata(&first).unwrap().modified().ok();
        log.linked.insert(key, Linked { copied, ..entry(None) });
        assert!(linked(&src, &to, &meta, &mut log).unwrap());
        assert!(!src.exists() && std::fs::metadata(&to).unwrap().ino() == std::fs::metadata(&first).unwrap().ino());
        assert!(log.linked.is_empty());
    }

    /// A pane's folder that is a link to another disk: the item is put in that disk's bin, by a
    /// rename, its `Path=` written from that disk's top, and undo puts it back there (2.37.1
    /// did; 2.38's first put copied it into the home bin). An item that is itself a link goes
    /// as a link.
    #[cfg(all(unix, not(any(target_os = "macos", target_os = "ios", target_os = "android", target_os = "illumos", target_os = "solaris"))))]
    #[test]
    fn a_put_through_a_linked_folder_goes_to_the_linked_disks_bin() {
        use std::os::unix::fs::symlink;
        let d = super::Scratch::named("put-link");
        let d = std::fs::canonicalize(&*d).unwrap();
        // SAFETY: getuid cannot fail.
        let uid = unsafe { libc::getuid() };
        let big = d.join("big");
        std::fs::create_dir(&big).unwrap();
        std::fs::set_permissions(&big, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        symlink(&big, d.join("link")).unwrap();
        std::fs::write(big.join("f.txt"), "f").unwrap();
        let mounts = vec![d.clone(), big.clone()];
        let dev_of = |q: &Path| std::fs::metadata(q).ok().map(|m| std::os::unix::fs::MetadataExt::dev(&m));
        let dev = dev_of(&big).unwrap();
        // Through the link, as a pane names it: the linked disk's top.
        let real = super::real_place(&d.join("link/f.txt")).unwrap();
        assert_eq!(real, big.join("f.txt"));
        assert_eq!(super::disk_top(&real, dev, &mounts, dev_of), Some(big.clone()));
        // Put there: Path= from that top, and the file renamed in.
        let bin = super::disk_bin(&big, uid, dev).unwrap();
        let name = crate::xdg_trash::put_in_bin(&bin, &real).unwrap();
        let info = std::fs::read_to_string(bin.join("info").join(format!("{name}.trashinfo"))).unwrap();
        assert!(info.contains("\nPath=f.txt\n"), "{info}");
        assert_eq!(std::fs::read_to_string(bin.join("files").join(&name)).unwrap(), "f");
        // A link as the item: not followed, put as a link.
        std::fs::write(big.join("g.txt"), "g").unwrap();
        symlink(big.join("g.txt"), big.join("l")).unwrap();
        let real = super::real_place(&d.join("link/l")).unwrap();
        assert_eq!(real, big.join("l"));
        let name = crate::xdg_trash::put_in_bin(&bin, &real).unwrap();
        assert!(std::fs::symlink_metadata(bin.join("files").join(&name)).unwrap().is_symlink());
        assert_eq!(std::fs::read_to_string(big.join("g.txt")).unwrap(), "g");
    }

    /// A folder with an ACL that lets a named user write is no one's but the user's no more: the
    /// rule for the disk's top and the folders on a restore's way refuses it, by path and by a
    /// handle held open (#1151). Where `setfacl` and the disk have ACLs: POSIX (Linux, UFS) or
    /// NFSv4 (ZFS).
    #[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "netbsd"))]
    #[test]
    fn a_folder_another_user_may_write_by_an_acl_is_not_ours() {
        use std::os::unix::ffi::OsStrExt;
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let d = super::Scratch::named("acl-named");
        let p = d.join("team");
        std::fs::create_dir(&p).unwrap();
        // Linux minds an ACL only where the group bits (its mask) let write: `775`, the user's
        // own group.
        let mode = if cfg!(target_os = "linux") { 0o775 } else { 0o755 };
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(mode)).unwrap();
        let m = std::fs::metadata(&p).unwrap();
        super::PERSONAL_GID.set(Some(Some(m.gid())));
        let held = || {
            let c = std::ffi::CString::new(p.as_os_str().as_bytes()).unwrap();
            #[cfg(target_os = "linux")]
            let search = libc::O_PATH;
            #[cfg(not(target_os = "linux"))]
            let search = libc::O_RDONLY;
            // SAFETY: a NUL-ended path; the folder, held as the restore's walk holds it, is closed below.
            let fd = unsafe { libc::open(c.as_ptr(), search | libc::O_DIRECTORY) };
            assert!(fd >= 0);
            let named = super::acl_fd(fd);
            // SAFETY: the descriptor opened above.
            unsafe { libc::close(fd) };
            named
        };
        let ours = |m: &std::fs::Metadata| super::only_ours(m.uid(), m.gid(), m.mode(), m.uid(), || super::acl(&p));
        assert!(!super::acl(&p) && !held() && ours(&m));
        let other = (m.uid() + 1).to_string();
        let setfacl = |args: &[&str]| std::process::Command::new("setfacl").args(args).arg(&p).status().is_ok_and(|s| s.success());
        let named = setfacl(&["-m", &format!("u:{other}:rwx")]) || setfacl(&["-a", "0", &format!("u:{other}:write_data::allow")]);
        if named {
            let m = std::fs::metadata(&p).unwrap();
            assert!(super::acl(&p) && held());
            assert!(!ours(&m));
            assert!(!super::passable(m.uid(), m.gid(), m.mode(), m.uid(), None, None, || super::acl(&p)));
            assert!(setfacl(&["-b"]));
        } else {
            eprintln!("no ACLs here (setfacl or the disk): only the plain folder was checked");
        }
        super::PERSONAL_GID.set(None);
    }

    /// A move across disks asks once for what the disks refuse, not for every file (#1264): an
    /// owner this user may not give a copy is not tried again.
    #[cfg(unix)]
    #[test]
    fn a_move_across_asks_once_what_is_refused() {
        use std::os::unix::fs::MetadataExt;
        // SAFETY: getuid cannot fail.
        let root = std::fs::symlink_metadata("/").unwrap();
        if unsafe { libc::getuid() } == 0 || root.uid() != 0 {
            return;
        }
        let d = super::Scratch::named("keep-refused");
        let (a, b) = (d.join("a"), d.join("b"));
        std::fs::write(&a, "x").unwrap();
        std::fs::write(&b, "x").unwrap();
        let from = std::fs::File::open("/").unwrap();
        let keep = |p: &Path| super::keep_on(&root, Some(&from), super::Onto::Handle(&std::fs::File::open(p).unwrap()));
        super::CHOWNS.set(0);
        super::refusals_once(|| {
            keep(&a);
            keep(&b);
        });
        // Unless the user is in root's group, which a user may give: then both were given it.
        if std::fs::symlink_metadata(&a).unwrap().gid() != root.gid() {
            assert_eq!(super::CHOWNS.get(), 1, "the second file is not asked");
        }
        // Outside an operation, nothing is kept from one file to the next.
        keep(&b);
        assert!(super::REFUSED.with_borrow(Option::is_none));
    }

    /// A refused attribute stands for its namespace only in `user` and `trusted`: one refused
    /// `security.*` or `system.*` name does not stop the others (#1299).
    #[cfg(unix)]
    #[test]
    fn a_refused_attribute_stands_for_its_namespace_only_where_one_refuses_all() {
        let r = |n: &str| super::refusal(std::ffi::OsStr::new(n));
        assert_eq!(r("user.a"), r("user.b"));
        assert_eq!(r("trusted.a"), r("trusted.b"));
        assert_ne!(r("security.selinux"), r("security.capability"));
        assert_ne!(r("system.nfs4_acl"), r("system.posix_acl_access"));
        assert_ne!(r("com.apple.quarantine"), r("com.apple.FinderInfo"));
    }

    /// A put never goes into the bin of a far disk a listing finds silent, which that listing
    /// leaves out. Answering, it goes into the disk's own bin (#1949).
    #[cfg(all(unix, not(any(target_os = "macos", target_os = "ios", target_os = "android", target_os = "illumos", target_os = "solaris"))))]
    #[test]
    fn a_put_keeps_out_of_a_silent_disks_bin() {
        use crate::machine::TABLE;
        use std::os::unix::fs::PermissionsExt;
        let d = super::Scratch::named("put-silent");
        let top = std::fs::canonicalize(&*d).unwrap();
        std::fs::set_permissions(&top, std::fs::Permissions::from_mode(0o755)).unwrap();
        // SAFETY: getuid cannot fail.
        let uid = unsafe { libc::getuid() };
        let item = top.join("a.txt");
        std::fs::write(&item, "a").unwrap();
        TABLE.set(Some(vec![top.clone()]));
        super::OFF_HOME.set(true);
        let answering = crate::bin::fd::Far::new(crate::test_limit(std::time::Duration::from_secs(10)), std::time::Duration::ZERO, std::sync::Arc::new(|_: &Path| (vec![], None)));
        let into = super::put_bin_by(&item, &answering);
        // A look that never answers, past its deadline at once.
        let (go, wait) = std::sync::mpsc::channel::<()>();
        let wait = std::sync::Mutex::new(wait);
        let silent = crate::bin::fd::Far::new(std::time::Duration::ZERO, std::time::Duration::ZERO, std::sync::Arc::new(move |_: &Path| {
            let _ = wait.lock().unwrap().recv();
            (vec![], None)
        }));
        let _ = silent.answers(&[(top.clone(), String::new())]);
        let kept_out = super::put_bin_by(&item, &silent);
        drop(go);
        TABLE.set(None);
        super::OFF_HOME.set(false);
        assert_eq!(into, Some(top.join(format!(".Trash-{uid}"))));
        assert_eq!(kept_out, None);
    }

    /// The silent disk a path is on is told from the mount table and the links on this machine
    /// alone: here it is a mount point that is not there, so asking it would find nothing.
    #[cfg(all(unix, not(any(target_os = "macos", target_os = "ios", target_os = "android"))))]
    #[test]
    fn a_silent_disk_is_told_without_asking_it() {
        use std::os::unix::fs::symlink;
        let d = super::Scratch::named("silent-links");
        let d = std::fs::canonicalize(&*d).unwrap();
        let gone = d.join("gone");
        std::fs::create_dir(d.join("sub")).unwrap();
        symlink(&gone, d.join("whole")).unwrap();
        symlink("../whole/deep", d.join("sub/relative")).unwrap();
        symlink("ring", d.join("ring")).unwrap();
        let row = |p: &Path, id: &str| (p.to_path_buf(), "nfs".to_string(), id.to_string());
        let far = crate::bin::fd::Far::hung(&[&gone]);
        let table = [row(Path::new("/"), "1"), row(&gone, "")];
        for on in ["gone/a.txt", "gone", "whole/a.txt", "sub/relative/a.txt", "sub/../whole/x/a.txt"] {
            assert_eq!(super::silent_on(&d.join(on), &table, far), Some(gone.clone()), "{on}");
        }
        // A home bin that is a link to it.
        assert!(super::in_home_bin(&d.join("whole")).iter().all(|p| super::silent_on(p, &table, far).is_some()));
        // A link to it as the item is a link on this disk; a name that only begins like it.
        for off in ["a.txt", "whole", "goner/a.txt", "ring/a.txt"] {
            assert_eq!(super::silent_on(&d.join(off), &table, far), None, "{off}");
        }
        // Another share mounted there since, which has not been silent.
        let table = [row(&gone, ""), row(&gone, "2")];
        assert_eq!(super::silent_on(&gone.join("a.txt"), &table, far), None);
        // This machine's disk mounted later over the share's parent: a put there is as any other.
        let (item, home) = (d.join("gone/a.txt"), d.join("data"));
        std::fs::create_dir(&gone).unwrap();
        std::fs::write(&item, "a").unwrap();
        #[cfg(not(any(target_os = "illumos", target_os = "solaris")))]
        {
            crate::dirs::DATA.set(Some(home.clone()));
            crate::bin::fd::FAR_LOOKS.set(Some(far));
            crate::machine::TABLE.set(Some(vec![gone.clone()]));
            let in_sight = super::silent_disk(&item);
            crate::machine::TABLE.set(Some(vec![gone.clone(), d.clone()]));
            let (hidden, put) = (super::silent_disk(&item), super::trash_named(&item));
            crate::machine::TABLE.set(None);
            crate::bin::fd::FAR_LOOKS.set(None);
            crate::dirs::DATA.set(None);
            assert_eq!((in_sight, hidden), (Some(gone.clone()), None));
            put.unwrap();
            assert!(home.join("Trash/files/a.txt").exists() && !item.exists());
        }
        #[cfg(any(target_os = "illumos", target_os = "solaris"))]
        let _ = (item, home);
    }

    /// F8 on a file of a disk found silent (#2026): refused at once, that file named with why,
    /// left where it is and copied nowhere; the others go to the bin, one among them or not, and
    /// Stop is heard after it. The question offers no delete for good.
    #[cfg(all(unix, not(any(target_os = "macos", target_os = "ios", target_os = "android", target_os = "illumos", target_os = "solaris"))))]
    #[test]
    fn a_put_from_a_silent_disk_is_refused_and_leaves_the_file() {
        use crate::undo::{Op, run};
        use std::sync::atomic::{AtomicBool, Ordering};
        let d = super::Scratch::named("put-silent-source");
        let d = std::fs::canonicalize(&*d).unwrap();
        let (home, share, gone) = (d.join("data"), d.join("share"), d.join("gone"));
        std::fs::create_dir(&share).unwrap();
        for f in ["one.txt", "two.txt", "share/far.txt"] {
            std::fs::write(d.join(f), f).unwrap();
        }
        crate::dirs::DATA.set(Some(home.clone()));
        crate::machine::TABLE.set(Some(vec![share.clone(), gone.clone()]));
        crate::bin::fd::FAR_LOOKS.set(Some(crate::bin::fd::Far::hung(&[&share, &gone])));
        // The last is on a disk that is not there: asked for anything, it would be not found.
        let items = [d.join("one.txt"), share.join("far.txt"), gone.join("x.txt"), d.join("two.txt")];
        let plans = [super::delete_plan(&items[1..3], false, false), super::delete_plan(&[share.join("a.zip/x")], false, true)];
        // The home bin's own disk silent: a file of a healthy disk stays too.
        crate::machine::TABLE.set(Some(vec![home.clone()]));
        crate::bin::fd::FAR_LOOKS.set(Some(crate::bin::fd::Far::hung(&[&home])));
        let no_home = super::trash_named(&items[0]);
        // The home bin a link to a silent disk.
        let linked = d.join("linked");
        std::fs::create_dir(&linked).unwrap();
        std::os::unix::fs::symlink(&gone, linked.join("Trash")).unwrap();
        crate::dirs::DATA.set(Some(linked));
        crate::machine::TABLE.set(Some(vec![gone.clone()]));
        crate::bin::fd::FAR_LOOKS.set(Some(crate::bin::fd::Far::hung(&[&gone])));
        let link_home = super::trash_named(&items[0]);
        // Known before the home bin is asked for its device: else the answer were that bin.
        let link_bin = super::put_bin(&items[0]);
        // A pipe, which only a rename puts in a bin, is not offered to be deleted for good either.
        let pipe = d.join("pipe");
        let c = std::ffi::CString::new(pipe.to_str().unwrap()).unwrap();
        // SAFETY: a NUL-ended path.
        assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
        let (pipe_plan, pipe_put) = (super::delete_plan(std::slice::from_ref(&pipe), false, false), super::trash_named(&pipe));
        crate::dirs::DATA.set(Some(home.clone()));
        crate::machine::TABLE.set(Some(vec![share.clone(), gone.clone()]));
        crate::bin::fd::FAR_LOOKS.set(Some(crate::bin::fd::Far::hung(&[&share, &gone])));
        let stop = std::sync::Arc::new(AtomicBool::new(false));
        let stopped = run(Op::Trash, &items[1..], Path::new(""), None, &stop, |i| stop.store(i == 0, Ordering::Relaxed));
        let ran = run(Op::Trash, &items, Path::new(""), None, &Default::default(), |_| {});
        let way = super::open_way(&items[1..3]);
        crate::dirs::DATA.set(None);
        crate::machine::TABLE.set(None);
        crate::bin::fd::FAR_LOOKS.set(None);
        assert!(plans.iter().all(|p| !p.forever && !p.must_confirm));
        let said = |top: &Path| crate::t!("bin.disk_silent", "path" => top.display());
        let failed = |r: &crate::undo::Ran| r.failed.iter().map(|(p, e)| (p.clone(), e.to_string())).collect::<Vec<_>>();
        assert_eq!(no_home.unwrap_err().to_string(), said(&home));
        assert_eq!(link_home.unwrap_err().to_string(), said(&gone));
        assert_eq!(link_bin, None);
        assert!(!pipe_plan.forever);
        assert_eq!(pipe_put.unwrap_err().to_string(), said(&gone));
        assert_eq!(failed(&stopped), [(items[1].clone(), said(&share))]);
        assert!(stopped.stopped.is_some());
        assert_eq!(failed(&ran), [(items[1].clone(), said(&share)), (items[2].clone(), said(&gone))]);
        assert_eq!(way, None);
        assert_eq!(std::fs::read_to_string(&items[1]).unwrap(), "share/far.txt");
        assert_eq!(std::fs::read_dir(&share).unwrap().count(), 1, "no bin made there");
        let mut binned: Vec<_> = std::fs::read_dir(home.join("Trash/files")).unwrap().map(|e| e.unwrap().file_name()).collect();
        binned.sort();
        assert_eq!(binned, ["one.txt", "two.txt"]);
    }

    /// F8 in an archive on a silent disk is planned as a put. The disk answers before the put runs:
    /// nothing is taken out of the archive, which the user was not told (one entry, or several at
    /// once); told, it is.
    #[cfg(all(unix, not(any(target_os = "macos", target_os = "ios", target_os = "android", target_os = "illumos", target_os = "solaris"))))]
    #[test]
    fn a_put_never_takes_out_of_an_archive_whose_disk_answers_again() {
        use crate::undo::{Op, run};
        let d = super::Scratch::named("put-silent-archive");
        let d = std::fs::canonicalize(&*d).unwrap();
        let files = ["x.txt", "y.txt", "z.txt"].map(|n| d.join(n));
        files.iter().for_each(|f| std::fs::write(f, "in").unwrap());
        let zip = d.join("a.zip");
        crate::archive::create_locked(&zip, &files, None, false).unwrap();
        let before = std::fs::read(&zip).unwrap();
        let inside = ["x.txt", "y.txt"].map(|n| zip.join(n));
        crate::machine::TABLE.set(Some(vec![d.clone()]));
        crate::bin::fd::FAR_LOOKS.set(Some(crate::bin::fd::Far::hung(&[&d])));
        crate::machine::READS.set(0);
        let plan = super::delete_plan(&inside, false, true);
        let reads = crate::machine::READS.get();
        // It answers.
        crate::bin::fd::FAR_LOOKS.set(None);
        let told = super::delete_plan(&inside, false, true);
        let trash = |items: &[PathBuf]| run(Op::Trash, items, Path::new(""), None, &Default::default(), |_| {});
        let (one, both) = (trash(&inside[..1]), trash(&inside));
        let after = std::fs::read(&zip).unwrap();
        let forever = run(Op::Forever, &inside, Path::new(""), None, &Default::default(), |_| {});
        crate::machine::TABLE.set(None);
        assert!(!plan.forever && told.forever);
        assert_eq!(reads, 1, "the mount table read once for them all");
        for (r, n) in [(&one, 1), (&both, 2)] {
            assert!(r.failed.iter().all(|(_, e)| e.to_string() == crate::t!("undo.no_trash")), "{:?}", r.failed);
            assert_eq!((r.failed.len(), r.rec.is_empty()), (n, true));
        }
        assert!(before == after, "the archive is as it was");
        assert!(forever.failed.is_empty(), "{:?}", forever.failed);
        assert_eq!(crate::archive::list(&zip, usize::MAX).unwrap().0.len(), 1);
    }

    /// Its disk found silent while the put waits for the bin's lock: refused too, never copied
    /// into the home bin.
    #[cfg(all(unix, not(any(target_os = "macos", target_os = "ios", target_os = "android", target_os = "illumos", target_os = "solaris"))))]
    #[test]
    fn a_disk_gone_silent_while_a_put_waits_refuses_it() {
        let d = super::Scratch::named("put-silent-wait");
        let d = std::fs::canonicalize(&*d).unwrap();
        let (home, share) = (d.join("data/Trash"), d.join("share"));
        std::fs::create_dir(&share).unwrap();
        std::fs::set_permissions(&share, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        let item = share.join("far.txt");
        std::fs::write(&item, "far").unwrap();
        crate::xdg_trash::make(&home).unwrap();
        crate::dirs::DATA.set(Some(d.join("data")));
        crate::machine::TABLE.set(Some(vec![share.clone()]));
        super::OFF_HOME.set(true);
        let held = std::cell::RefCell::new(Some(crate::bin::fd::hold(&[crate::bin::fd::Bin::at(home.clone())]).unwrap()));
        let top = share.clone();
        crate::stop::LOOK.set(Some(Box::new(move || {
            // The put waits: now its disk goes silent, and the lock comes free.
            if held.take().is_some() {
                crate::bin::fd::FAR_LOOKS.set(Some(crate::bin::fd::Far::hung(&[&top])));
            }
        })));
        let r = super::trash_named(&item);
        crate::stop::LOOK.set(None);
        super::OFF_HOME.set(false);
        crate::dirs::DATA.set(None);
        crate::machine::TABLE.set(None);
        let waited = crate::bin::fd::FAR_LOOKS.replace(None).is_some();
        assert!(waited, "the put waited for the lock");
        assert_eq!(r.unwrap_err().to_string(), crate::t!("bin.disk_silent", "path" => share.display()));
        assert_eq!(std::fs::read_to_string(&item).unwrap(), "far");
        assert_eq!(std::fs::read_dir(home.join("files")).unwrap().count(), 0);
    }

    /// F8 refused for a folder on the way that others may write (#1264): a folder of the user's
    /// own is offered the fix, which closes it (`go-w`) and lets the put through to the disk's
    /// bin; another owner's, or one an ACL still opens, is not, and says why. Never the home bin.
    #[cfg(all(unix, not(any(target_os = "macos", target_os = "ios", target_os = "android", target_os = "illumos", target_os = "solaris"))))]
    #[test]
    fn an_open_folder_of_the_users_own_is_closed_and_the_put_goes_through() {
        use crate::machine::TABLE;
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let d = super::Scratch::named("put-open-way");
        let top = std::fs::canonicalize(&*d).unwrap();
        std::fs::set_permissions(&top, std::fs::Permissions::from_mode(0o755)).unwrap();
        // SAFETY: getuid cannot fail.
        let uid = unsafe { libc::getuid() };
        let open = top.join("shared");
        std::fs::create_dir(&open).unwrap();
        std::fs::set_permissions(&open, std::fs::Permissions::from_mode(0o777)).unwrap();
        let item = open.join("a.txt");
        std::fs::write(&item, "a").unwrap();
        TABLE.set(Some(vec![top.clone()]));
        super::OFF_HOME.set(true);
        let items = vec![item.clone()];
        let ran = crate::undo::run(crate::undo::Op::Trash, &items, Path::new(""), None, &Default::default(), |_| {});
        assert_eq!(ran.failed.len(), 1, "refused, not put in the home bin");
        assert!(item.exists());
        let (why, fix, kept) = super::open_way(&items).unwrap();
        assert_eq!((why, fix, kept), (crate::t!("bin.open_way_close", "folders" => open.display()), Some(crate::t!("bin.close_and_trash")), items.clone()));
        super::close_on_way(&items).unwrap();
        assert_eq!(std::fs::metadata(&open).unwrap().mode() & 0o777, 0o755);
        assert_eq!(super::open_way(&items), None);
        let ran = crate::undo::run(crate::undo::Op::Trash, &items, Path::new(""), None, &Default::default(), |_| {});
        assert!(ran.failed.is_empty(), "{:?}", ran.failed);
        assert!(top.join(format!(".Trash-{uid}/files/a.txt")).exists(), "into the disk's own bin");
        // On Linux the put's walk needs no reading of the folders on the way: one of the user's
        // own they may not read (`0333`) is offered the fix, and the fix closes it (#1319).
        #[cfg(target_os = "linux")]
        {
            let unread = top.join("drop");
            std::fs::create_dir(&unread).unwrap();
            let item = unread.join("b.txt");
            std::fs::write(&item, "b").unwrap();
            std::fs::set_permissions(&unread, std::fs::Permissions::from_mode(0o333)).unwrap();
            let items = vec![item.clone()];
            let offered = super::open_way(&items).map(|w| w.1.is_some());
            let closed = super::close_on_way(&items).map(|_| std::fs::metadata(&unread).unwrap().mode() & 0o777);
            let ran = crate::undo::run(crate::undo::Op::Trash, &items, Path::new(""), None, &Default::default(), |_| {});
            // Readable again before any assert, so the scratch folder can go whatever fails.
            std::fs::set_permissions(&unread, std::fs::Permissions::from_mode(0o755)).unwrap();
            assert_eq!(offered, Some(true), "offered");
            assert_eq!(closed.unwrap(), 0o311);
            assert!(ran.failed.is_empty(), "{:?}", ran.failed);
            assert!(top.join(format!(".Trash-{uid}/files/b.txt")).exists());
        }
        TABLE.set(None);
        super::OFF_HOME.set(false);
        // Another owner's folder open to all, or one an ACL keeps open: no fix, and why.
        assert_eq!(super::closable(uid + 1, 0, 0o40777, uid, None, None, || false), Some(false));
        assert_eq!(super::closable(uid, 0, 0o40777, uid, None, None, || false), Some(true));
        assert_eq!(super::closable(uid, 0, 0o40755, uid, None, None, || false), None);
        let theirs = super::OpenFolder { folder: open.clone(), owner: uid + 1, gid: 0, closable: false, top: top.clone(), dev: 0, ino: 0 };
        let (why, fix) = super::open_way_said(&[theirs]).unwrap();
        let owner = super::owner_names(uid + 1, 0);
        let owner = owner.split(':').next().unwrap();
        // Root is told that Coxswain changes no other user's folder, even for root (#1299).
        let said = if uid == 0 {
            crate::t!("bin.open_way_root", "folder" => open.display(), "owner" => owner)
        } else {
            crate::t!("bin.open_way_owner", "folder" => open.display(), "owner" => owner)
        };
        assert_eq!((why, fix), (said, None));
    }

    /// The one walk from a disk's top: each folder held with its owner and mode and the mode of
    /// the one before it, and what is no folder on the way told apart: a link, a file, nothing.
    #[cfg(unix)]
    #[test]
    fn the_walk_holds_each_folder_and_says_why_it_stops() {
        use super::{Way, Why};
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let d = super::Scratch::named("way");
        let top = std::fs::canonicalize(&*d).unwrap();
        for (name, mode) in [("a", 0o750), ("a/b", 0o777)] {
            std::fs::create_dir(top.join(name)).unwrap();
            std::fs::set_permissions(top.join(name), std::fs::Permissions::from_mode(mode)).unwrap();
        }
        std::os::unix::fs::symlink("b", top.join("a/link")).unwrap();
        std::fs::write(top.join("a/file"), "x").unwrap();
        let ok = |w: Result<Way, super::NoWay>| w.unwrap_or_else(|n| panic!("{:?} {}", n.why, n.error));
        let at_top = ok(Way::top(&top));
        assert_eq!((at_top.parent, at_top.entered), (None, None));
        let a = ok(at_top.into_folder("a".as_ref()));
        let mut b = ok(a.into_folder("b".as_ref()));
        assert_eq!((b.folder.clone(), b.meta.ino()), (top.join("a/b"), std::fs::metadata(top.join("a/b")).unwrap().ino()));
        assert_eq!(b.parent.map(|m| m & 0o777), Some(0o750));
        // SAFETY: getuid cannot fail.
        let uid = unsafe { libc::getuid() };
        assert!(a.passes(uid) && !b.passes(uid));
        b.mode &= !0o022;
        assert!(b.passes(uid));
        for (name, why) in [("link", Why::Link), ("file", Why::File), ("none", Why::Error), ("..", Why::Link), ("../a", Why::Link), ("b\0", Why::Link)] {
            let no = a.into_folder(name.as_ref()).err().unwrap();
            assert_eq!((no.why, no.folder), (why, top.join("a").join(name)));
        }
    }

    /// When a later folder cannot be closed (swapped since it was looked at), the ones closed
    /// before it are open again as they were, so a refused F8 changes nothing (#1334).
    #[cfg(all(unix, not(any(target_os = "macos", target_os = "ios", target_os = "android", target_os = "illumos", target_os = "solaris"))))]
    #[test]
    fn folders_closed_before_one_that_cannot_be_are_open_again() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let d = super::Scratch::named("close-all");
        let top = std::fs::canonicalize(&*d).unwrap();
        let folder = |name: &str, mode: u32| {
            let folder = top.join(name);
            std::fs::create_dir(&folder).unwrap();
            std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(mode)).unwrap();
            let m = std::fs::metadata(&folder).unwrap();
            super::OpenFolder { folder, owner: m.uid(), gid: m.gid(), closable: true, top: top.clone(), dev: m.dev(), ino: m.ino() }
        };
        let mode = |o: &super::OpenFolder| std::fs::metadata(&o.folder).unwrap().mode() & 0o7777;
        let mut open = vec![folder("a", 0o1777), folder("b", 0o775), folder("c", 0o777)];
        // Another folder by now.
        open[2].ino += 1;
        assert_eq!(super::close_all(&open).unwrap_err().kind(), io::ErrorKind::PermissionDenied);
        assert_eq!(open.iter().map(mode).collect::<Vec<_>>(), [0o1777, 0o775, 0o777]);
        open[2].ino -= 1;
        super::close_all(&open).unwrap();
        assert_eq!(open.iter().map(mode).collect::<Vec<_>>(), [0o1755, 0o755, 0o755]);
    }

    /// A put of many items off the home bin's disk reads the mount table once for the whole
    /// operation, not three times for each item (#1161): counted, with a test's mount table.
    #[cfg(all(unix, not(any(target_os = "macos", target_os = "ios", target_os = "android", target_os = "illumos", target_os = "solaris"))))]
    #[test]
    fn a_put_of_many_reads_the_mount_table_once() {
        use crate::machine::{READS, TABLE};
        let d = super::Scratch::named("put-mounts");
        let top = std::fs::canonicalize(&*d).unwrap();
        std::fs::set_permissions(&top, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        // SAFETY: getuid cannot fail.
        let uid = unsafe { libc::getuid() };
        let items: Vec<PathBuf> = (0..8)
            .map(|i| {
                let p = top.join(format!("f{i}"));
                std::fs::write(&p, "x").unwrap();
                p
            })
            .collect();
        TABLE.set(Some(vec![top.clone()]));
        super::OFF_HOME.set(true);
        READS.set(0);
        let ran = crate::undo::run(crate::undo::Op::Trash, &items, Path::new(""), None, &Default::default(), |_| {});
        let one = READS.get();
        TABLE.set(None);
        super::OFF_HOME.set(false);
        assert!(ran.failed.is_empty(), "{:?}", ran.failed);
        assert!(items.iter().all(|p| !p.exists()));
        // Into the disk's own bin, which the test's mount table made the top of a disk.
        assert!(top.join(format!(".Trash-{uid}/files/f7")).exists());
        assert_eq!(one, 1);
    }

    /// A disk's bin made under umask 002 (its folders `775`, as 2.37 made them): of the user's
    /// own group, a put closes it to `700` and uses it, and the list shows it as it is. Any
    /// other group, or others writing it, is refused either way.
    #[cfg(all(unix, not(any(target_os = "macos", target_os = "ios", target_os = "android", target_os = "illumos", target_os = "solaris"))))]
    #[test]
    fn a_disk_bin_of_the_users_own_group_is_closed_and_used() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let mode = |p: &Path, m: u32| std::fs::set_permissions(p, std::fs::Permissions::from_mode(m)).unwrap();
        let d = super::Scratch::named("disk-bin-group");
        // SAFETY: getuid cannot fail.
        let uid = unsafe { libc::getuid() };
        let top = d.join("top");
        std::fs::create_dir(&top).unwrap();
        let (dev, gid) = (std::fs::metadata(&top).unwrap().dev(), std::fs::metadata(&top).unwrap().gid());
        mode(&top, 0o755);
        let own = top.join(format!(".Trash-{uid}"));
        let open = || {
            for p in [own.clone(), own.join("files"), own.join("info")] {
                std::fs::create_dir_all(&p).unwrap();
                mode(&p, 0o775);
            }
        };
        open();
        // A group the user shares: refused by the list and the put, and left as it is.
        super::PERSONAL_GID.set(Some(None));
        assert!(!super::trusted_disk_bin(&top, &own, uid, dev, false));
        assert_eq!(super::disk_bin(&top, uid, dev), None);
        assert_eq!(std::fs::metadata(&own).unwrap().mode() & 0o777, 0o775);
        // The user's own: listed as it is, nothing changed by the look.
        super::PERSONAL_GID.set(Some(Some(gid)));
        assert!(super::trusted_disk_bin(&top, &own, uid, dev, false));
        assert_eq!(std::fs::metadata(&own.join("info")).unwrap().mode() & 0o777, 0o775);
        // A put uses it, and closes each folder to the user alone.
        assert_eq!(super::disk_bin(&top, uid, dev), Some(own.clone()));
        for p in [own.clone(), own.join("files"), own.join("info")] {
            assert_eq!(std::fs::metadata(&p).unwrap().mode() & 0o777, 0o700, "{}", p.display());
        }
        // An ACL that names a user (its group bits then the ACL's mask): refused to the list, as
        // that user may write it. Where `setfacl` and the disk have ACLs.
        #[cfg(target_os = "linux")]
        {
            open();
            let named = std::process::Command::new("setfacl").arg("-m").arg(format!("u:{}:rwx", uid + 1)).arg(&own).status().is_ok_and(|s| s.success());
            if named {
                assert!(super::acl(&own));
                assert!(!super::trusted_disk_bin(&top, &own, uid, dev, false));
                let _ = std::process::Command::new("setfacl").arg("-b").arg(&own).status();
            }
            assert!(!super::acl(&own));
        }
        // Others writing it: refused, even of the user's own group.
        open();
        mode(&own.join("files"), 0o777);
        assert!(!super::trusted_disk_bin(&top, &own, uid, dev, false));
        assert_eq!(super::disk_bin(&top, uid, dev), None);
        super::PERSONAL_GID.set(None);
    }

    #[cfg(not(windows))]
    #[test]
    fn an_opener_that_stops_with_an_error_says_what_it_said() {
        let exit = |code, text: &str| io::Error::other(crate::tools::Exited { code: Some(code), text: text.into() });
        assert_eq!(super::opener_said(exit(3, "xdg-open: no method available")).to_string(), crate::t!("err.no_application"));
        let mac = exit(1, "No application knows how to open /a/b");
        assert_eq!(super::opener_said(mac).to_string(), crate::t!("err.no_application"));
        for code in [2, 4] {
            assert_eq!(super::opener_said(exit(code, "File /a/b does not exist.\nmore")).to_string(), "File /a/b does not exist.");
        }
        let missing = super::opener_said(io::Error::from(io::ErrorKind::NotFound));
        assert_eq!(missing.kind(), io::ErrorKind::NotFound);
    }

    #[test]
    fn plain_says_system_errors_in_words() {
        let e = io::Error::from_raw_os_error(if cfg!(windows) { 5 } else { 13 });
        assert_eq!(plain_line(&format!("Could not open: {e}")), format!("Could not open: {}", crate::t!("oserr.permission")));
        assert_eq!(plain_line(&io::Error::from(io::ErrorKind::NotFound).to_string()), crate::t!("oserr.not_found"));
        assert_eq!(plain_line("/a/b: entity not found"), format!("/a/b: {}", crate::t!("oserr.not_found")));
        // Only the first line: an opener's stderr can run long.
        assert_eq!(plain_words("\nxdg-open: no method available\nmore\n"), "xdg-open: no method available");
        // Not a system error: left as it is.
        assert_eq!(plain_words("Copied 3 items"), "Copied 3 items");
    }

    #[test]
    fn percent_encode_keeps_the_safe_bytes() {
        assert_eq!(super::percent_encode("a b/é".as_bytes(), |b| b.is_ascii_alphanumeric()), "a%20b%2F%C3%A9");
    }

    #[test]
    fn percent_decode_undoes_two_digits_and_leaves_the_rest() {
        assert_eq!(super::percent_decode(b"a%C3%A6%2f"), "aæ/".as_bytes());
        assert_eq!(super::percent_decode(b"%zz%+1%4"), b"%zz%+1%4");
        assert_eq!(super::percent_decode(b"%+A"), b"%+A");
    }

    use super::*;

    /// Every free name is made one way, the names the old copies of it gave.
    #[test]
    fn numbered_names_split_at_the_last_dot() {
        let n = |name: &str, whole| numbered(name.as_ref(), whole).next().unwrap().to_string_lossy().into_owned();
        for (name, want) in [("a.txt", "a (2).txt"), ("a.tar.gz", "a.tar (2).gz"), (".bashrc", ".bashrc (2)"), ("a.", "a (2)."), ("a.b.", "a.b (2)."), ("..foo", ". (2).foo"), ("noext", "noext (2)")] {
            assert_eq!(n(name, false), want, "{name}");
        }
        assert_eq!(n("photos.2024", true), "photos.2024 (2)", "a folder's whole name");
        assert_eq!(name_candidates("a.txt").take(3).collect::<Vec<_>>(), ["a.txt", "a (2).txt", "a (3).txt"]);
        #[cfg(unix)]
        {
            use std::os::unix::ffi::{OsStrExt, OsStringExt};
            let odd = std::ffi::OsStr::from_bytes(b"caf\xe9.txt");
            assert_eq!(numbered(odd, false).next().unwrap().into_vec(), b"caf\xe9 (2).txt");
        }
    }

    /// A link to nothing (or to itself) is never a program: Enter would try to run it.
    #[cfg(unix)]
    #[test]
    fn dangling_and_looping_links_are_no_programs() {
        let d = std::env::temp_dir().join(format!("coxswain-dangling-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        std::os::unix::fs::symlink("/nonexistent", d.join("gone")).unwrap();
        std::os::unix::fs::symlink("loop2", d.join("loop1")).unwrap();
        std::os::unix::fs::symlink("loop1", d.join("loop2")).unwrap();
        fs::write(d.join("run.sh"), b"#!/bin/sh\n").unwrap();
        fs::set_permissions(d.join("run.sh"), std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        std::os::unix::fs::symlink("run.sh", d.join("run-link")).unwrap();
        let all = list(&d, true).unwrap();
        let exec = |n: &str| all.iter().find(|e| e.name == n).unwrap().is_exec;
        assert!(!exec("gone") && !exec("loop1") && !exec("loop2"));
        assert!(exec("run.sh") && exec("run-link"), "a link to a program is one");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn summary_counts_folders_files_and_bytes() {
        let d = std::env::temp_dir().join(format!("coxswain-summary-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(d.join("sub")).unwrap();
        fs::write(d.join("a.txt"), b"abc").unwrap();
        fs::write(d.join(".hid"), b"12345").unwrap();
        let s = summary(&d, false).unwrap();
        assert_eq!((s.folders, s.files, s.bytes), (1, 1, 3));
        assert!(s.newest > 0);
        assert_eq!(summary(&d, true).unwrap().bytes, 8);
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    #[cfg(windows)]
    fn the_recycle_bin_is_asked_whether_it_has_a_place() {
        let d = std::env::temp_dir().join(format!("cx-recycle-{}", std::process::id()));
        fs::create_dir_all(&d).unwrap();
        fs::write(d.join("a.txt"), b"a").unwrap();
        assert!(trash_takes(&[d.join("a.txt")]));
        // A drive that is not there has no bin: F8 asks before it deletes for good. (Every
        // letter taken: nothing more to check here.)
        let Some(gone) = (b'D'..=b'Z').rev().map(|c| PathBuf::from(format!("{}:\\", c as char))).find(|r| fs::metadata(r).is_err()) else {
            return fs::remove_dir_all(&d).unwrap();
        };
        let file = gone.join("a.txt");
        assert!(!trash_takes(std::slice::from_ref(&file)));
        let plan = delete_plan(&[file], false, false);
        assert!(plan.forever && plan.must_confirm);
        assert_eq!(plan.question, "confirm.no_trash_here");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn delete_plan_asks_and_deletes_for_good_where_there_is_no_trash() {
        let plan = |forever, inside, takes| plan_delete(forever, inside, takes, false);
        let trash = plan(false, false, true);
        assert!(!trash.forever && !trash.must_confirm);
        assert_eq!(trash.question, "confirm.trash");
        let gone = plan(true, false, true);
        assert!(gone.forever && !gone.must_confirm);
        assert_eq!(gone.question, "confirm.delete_forever");
        let none = plan(false, false, false);
        assert!(none.forever && none.must_confirm);
        assert_eq!(none.question, "confirm.no_trash_here");
        assert_eq!(
            plan_delete(false, false, false, true).question,
            "termux.no_trash_storage"
        );
        let inside = plan(false, true, true);
        assert!(inside.forever && !inside.must_confirm);
        assert_eq!(inside.question, "confirm.archive_remove");
        // Asked for good or inside an archive, the trash is not asked about.
        assert!(!delete_plan(&[PathBuf::from("/nowhere")], true, false).must_confirm);
    }

    #[test]
    #[cfg(unix)]
    fn owner_ids_get_their_names() {
        assert!(
            owner_names(0, 0).starts_with("root:"),
            "{}",
            owner_names(0, 0)
        );
        assert_eq!(
            owner_names(4_000_000_001, 4_000_000_002),
            "4000000001:4000000002"
        );
    }

    /// On a Mac the walks leave other apps' data alone: `~/Library` but iCloud Drive and the
    /// cloud folders, the second view of the disk, and the photo and music libraries.
    #[test]
    fn other_apps_data_is_protected() {
        let home = Path::new("/Users/me");
        let p = |s: &str| protected_in(home, Path::new(s));
        for yes in [
            "/Users/me/Library/Containers",
            "/Users/me/Library/Group Containers/x/a.db",
            "/Users/me/Library/Mail/V10",
            "/Users/me/Library/Messages",
            "/Users/me/Library/Safari",
            "/Users/me/Library/Application Support/Slack",
            "/System/Volumes/Data/Users/me/Library/Containers",
            "/private/var/folders/xy/T",
            "/Users/me/.Trash",
            "/Users/me/Pictures/Photos Library.photoslibrary",
            "/Users/me/Music/Music/Music Library.musiclibrary",
        ] {
            assert!(p(yes), "{yes}");
        }
        for no in [
            "/Users/me",
            "/Users/me/Library",
            "/Users/me/Library/CloudStorage/OneDrive-Personal/a.docx",
            "/Users/me/Library/Mobile Documents/com~apple~CloudDocs",
            "/Users/me/Documents",
            "/Users/me/Desktop/Library/notes.txt",
            "/Volumes/USB",
            "/Users/me/Pictures/holiday.jpg",
        ] {
            assert!(!p(no), "{no}");
        }
        assert_eq!(
            protected(Path::new("/Users/me/Library/Containers")),
            cfg!(target_os = "macos") && crate::dirs::home_dir().as_deref() == Some(home)
        );
    }

    /// ZFS's `.zfs` with `snapdir=visible` holds every snapshot again: no walk goes in.
    #[test]
    fn walks_leave_zfs_snapshots_alone() {
        let dir = std::env::temp_dir().join(format!("coxswain-zfsdir-{}", std::process::id()));
        std::fs::create_dir_all(dir.join(".zfs/snapshot/daily")).unwrap();
        std::fs::create_dir_all(dir.join("other/.zfs")).unwrap();
        assert!(protected(&dir.join(".zfs")));
        assert!(
            !protected(&dir.join(".zfs/snapshot/daily")),
            "opened by the user, a snapshot lists as usual"
        );
        assert!(
            !protected(&dir.join("other/.zfs")),
            "a folder of that name without snapshots is a folder"
        );
        assert!(!protected(&dir));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A folder refused once is not asked for again: on a Mac, each ask can be a prompt.
    #[cfg(unix)]
    #[test]
    fn a_refused_folder_is_asked_once() {
        use std::os::unix::fs::PermissionsExt;
        let d = std::env::temp_dir().join(format!("coxswain-refused-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(d.join("shut")).unwrap();
        fs::set_permissions(d.join("shut"), fs::Permissions::from_mode(0o000)).unwrap();
        let refused = std::sync::Mutex::default();
        let first = read_dir_once(&refused, &d.join("shut"));
        fs::set_permissions(d.join("shut"), fs::Permissions::from_mode(0o755)).unwrap();
        // Root reads any folder: nothing is refused then.
        if first.is_err() {
            assert!(
                read_dir_once(&refused, &d.join("shut")).is_err(),
                "not asked again"
            );
        }
        assert!(read_dir_once(&refused, &d).is_ok());
        fs::remove_dir_all(&d).unwrap();
    }

    /// Properties of a folder it may not list say so, not "0 B in 0 files".
    #[cfg(unix)]
    #[test]
    fn properties_of_an_unreadable_folder_say_why() {
        use std::os::unix::fs::PermissionsExt;
        let d = std::env::temp_dir().join(format!("coxswain-props-shut-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(d.join("shut")).unwrap();
        fs::set_permissions(d.join("shut"), fs::Permissions::from_mode(0o000)).unwrap();
        let p = properties(&d.join("shut")).unwrap();
        let root = fs::read_dir(d.join("shut")).is_ok();
        fs::set_permissions(d.join("shut"), fs::Permissions::from_mode(0o755)).unwrap();
        // Root lists any folder.
        if !root {
            assert_eq!(p.unreadable, Some(crate::t!("oserr.permission")));
        }
        assert_eq!(properties(&d).unwrap().unreadable, None);
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn an_error_is_said_in_one_line() {
        assert_eq!(
            cause("/home/me/budget.txt: Permission denied (os error 13)"),
            "Permission denied"
        );
        assert_eq!(
            cause("Neither podman nor docker is installed"),
            "Neither podman nor docker is installed"
        );
        assert_eq!(
            cause("a.txt: locked: wrong password\nb.txt: No space left on device (os error 28)"),
            "Wrong password"
        );
        assert_eq!(cause("a.txt: ნებართვა უარყოფილია"), "ნებართვა უარყოფილია");
    }

    #[test]
    fn watch_settles_changes_before_giving_them_out() {
        use std::time::{Duration, Instant};
        let (t0, ms) = (Instant::now(), |n| Duration::from_millis(n));
        let mut s = Settle::default();
        assert!(s.take(t0).is_empty(), "nothing yet");
        s.add(vec![PathBuf::from("/d/a")], t0);
        s.add(
            vec![PathBuf::from("/d/a"), PathBuf::from("/d/b")],
            t0 + ms(100),
        );
        s.add(vec![], t0 + ms(300));
        assert!(s.take(t0 + ms(300)).is_empty(), "still coming 200 ms ago");
        let mut got = s.take(t0 + ms(350));
        got.sort();
        assert_eq!(
            got,
            [PathBuf::from("/d/a"), PathBuf::from("/d/b")],
            "once, together"
        );
        assert!(s.take(t0 + ms(5000)).is_empty(), "and not again");
        // Changes that never stop are given out every two seconds all the same.
        let mut out = 0;
        for i in 0..50 {
            let now = t0 + ms(10_000 + i * 100);
            s.add(vec![PathBuf::from(format!("/d/log{i}"))], now);
            out += usize::from(!s.take(now).is_empty());
        }
        assert_eq!(out, 2, "in five seconds of changes");
    }

    #[test]
    fn watch_hears_a_folder_change() {
        let d = std::env::temp_dir().join(format!("coxswain-test-watch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let mut w = Watch::default();
        w.set(vec![d.clone()]);
        std::fs::write(d.join("new.txt"), "x").unwrap();
        let end = std::time::Instant::now() + crate::test_limit(std::time::Duration::from_secs(10));
        let mut got = vec![];
        while got.is_empty() && std::time::Instant::now() < end {
            std::thread::sleep(std::time::Duration::from_millis(50));
            got = w.changed();
        }
        assert!(
            got.iter()
                .any(|p| p.file_name().is_some_and(|n| n == "new.txt")),
            "{got:?}"
        );
        std::fs::remove_dir_all(d).unwrap();
    }

    /// A watched folder removed and made again (`rm -rf build && mkdir build`) is watched again:
    /// a file written into the new one is heard (#958). Windows keeps the folder while watched.
    #[test]
    #[cfg(not(windows))]
    fn watch_follows_a_folder_made_again() {
        let d = std::env::temp_dir().join(format!("coxswain-test-again-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let mut w = Watch::default();
        w.set(vec![d.clone()]);
        let heard = |w: &mut Watch, what: &dyn Fn(&[PathBuf]) -> bool| {
            let end = std::time::Instant::now() + crate::test_limit(std::time::Duration::from_secs(10));
            let mut got: Vec<PathBuf> = vec![];
            while !what(&got) && std::time::Instant::now() < end {
                std::thread::sleep(std::time::Duration::from_millis(50));
                got.extend(w.changed());
            }
            got
        };
        std::fs::remove_dir_all(&d).unwrap();
        std::fs::create_dir_all(&d).unwrap();
        let got = heard(&mut w, &|got| !changed_dirs(std::slice::from_ref(&d), got).is_empty());
        assert!(!changed_dirs(std::slice::from_ref(&d), &got).is_empty(), "made again: {got:?}");
        std::fs::write(d.join("after.txt"), "x").unwrap();
        let after = |got: &[PathBuf]| got.iter().any(|p| p.file_name().is_some_and(|n| n == "after.txt"));
        let got = heard(&mut w, &after);
        assert!(after(&got), "written into the new folder: {got:?}");
        std::fs::remove_dir_all(d).unwrap();
    }

    /// A folder whose watch failed (not there yet) is tried again, not taken for watched.
    #[test]
    fn watch_tries_a_failed_folder_again() {
        let d = std::env::temp_dir().join(format!("coxswain-test-later-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let (tx, _rx) = std::sync::mpsc::channel();
        let mut w: crate::DirWatcher = notify::Watcher::new(tx, notify::Config::default()).unwrap();
        let watched = watch_dirs(&mut w, &[], std::slice::from_ref(&d), &[]);
        assert!(watched.is_empty(), "not there: not watched");
        std::fs::create_dir_all(&d).unwrap();
        assert_eq!(watch_dirs(&mut w, &watched, std::slice::from_ref(&d), &[]), [d.clone()], "there now: watched");
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn watch_names_the_folder_a_new_file_lands_in() {
        // Watched by the path the app has (on macOS the temp folder is `/var/...`, its real
        // path `/private/var/...`): a file written there and one renamed in from outside.
        let d = std::env::temp_dir().join(format!("coxswain-test-lands-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("in")).unwrap();
        std::fs::write(d.join("elsewhere.part"), "x").unwrap();
        let dir = d.join("in");
        let mut w = Watch::default();
        w.set(vec![dir.clone()]);
        let heard = |w: &mut Watch, dir: &PathBuf, name: &str| {
            let end = std::time::Instant::now() + crate::test_limit(std::time::Duration::from_secs(10));
            // kqueue and event ports name the folder and only its first entry.
            let folder_only = cfg!(any(target_os = "freebsd", target_os = "netbsd", target_os = "openbsd", target_os = "illumos", target_os = "solaris"));
            let mut got: Vec<PathBuf> = vec![];
            while !(!changed_dirs(std::slice::from_ref(&dir), &got).is_empty()
                && (folder_only || got.iter().any(|p| p.file_name().is_some_and(|n| n == name))))
                && std::time::Instant::now() < end
            {
                std::thread::sleep(std::time::Duration::from_millis(50));
                got.extend(w.changed());
            }
            got
        };
        std::fs::write(dir.join("new.txt"), "x").unwrap();
        let got = heard(&mut w, &dir, "new.txt");
        assert_eq!(changed_dirs(std::slice::from_ref(&dir), &got), [&dir], "written: {got:?}");
        std::fs::rename(d.join("elsewhere.part"), dir.join("done.txt")).unwrap();
        let got = heard(&mut w, &dir, "done.txt");
        assert_eq!(changed_dirs(std::slice::from_ref(&dir), &got), [&dir], "renamed in: {got:?}");
        // A folder gone is still named, by its parent's real path: macOS only, the one system
        // that names changes by it (Windows' real path is the `\\?\` form, never in an event).
        if cfg!(target_os = "macos") {
            let gone = d.join("gone");
            let real_gone = std::fs::canonicalize(&d).unwrap().join("gone");
            assert_eq!(changed_dirs(std::slice::from_ref(&gone), &[real_gone]), [&gone]);
        }
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn fs_resolve_paths() {
        let base = Path::new("/base");
        assert_eq!(resolve(base, " sub/x "), PathBuf::from("/base/sub/x"));
        assert_eq!(resolve(base, "/abs"), PathBuf::from("/abs"));
        let home = crate::dirs::home_dir().unwrap_or_default();
        assert_eq!(resolve(base, "~"), home);
        assert_eq!(resolve(base, "~/x"), home.join("x"));
        assert_eq!(resolve(base, "~x"), PathBuf::from("/base/~x"));
    }

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("coxswain-test-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn fs_list_and_sort() {
        let d = tmp("list");
        for f in ["b10.txt", "b2.txt", "a.rs", ".hidden"] {
            fs::write(d.join(f), f).unwrap();
        }
        fs::create_dir(d.join("zdir")).unwrap();
        let mut v = list(&d, false).unwrap();
        sort(&mut v, SortKey::Name, false);
        let names: Vec<_> = v.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["..", "zdir", "a.rs", "b2.txt", "b10.txt"]);
        sort(&mut v, SortKey::Ext, false);
        assert_eq!(v[2].name, "a.rs");
        assert_eq!(list(&d, true).unwrap().len(), 6);
        fs::remove_dir_all(d).unwrap();
    }

    /// #1842: a sort by size asks each entry's size once, not twice a comparison (a folder's is
    /// a path made and looked up).
    #[test]
    fn a_sort_by_size_asks_each_size_once() {
        let n = 5000;
        let mut v: Vec<Entry> = (0..n).map(|i| Entry { name: format!("d{i}"), is_dir: true, size: 4096, ..Entry::default() }).collect();
        let asked = std::cell::Cell::new(0usize);
        sort_sized(&mut v, SortKey::Size, false, |e| {
            asked.set(asked.get() + 1);
            e.name[1..].parse::<u64>().ok().filter(|k| k % 7 != 0)
        });
        assert_eq!(asked.get(), n, "once an entry");
        let first: Vec<&str> = v[..3].iter().map(|e| e.name.as_str()).collect();
        assert_eq!(first, ["d4999", "d4997", "d4996"], "largest first; d4998 is not measured");
        assert_eq!(v[n - 1].name[1..].parse::<u64>().unwrap() % 7, 0, "unmeasured last");
        // A sort by anything else asks none.
        asked.set(0);
        sort_sized(&mut v, SortKey::Name, false, |_| {
            asked.set(asked.get() + 1);
            None
        });
        assert_eq!(asked.get(), 0);
    }

    /// #1842: quick search compares an ASCII name byte by byte; only the others are normalised.
    #[test]
    fn quick_search_normalises_only_names_that_are_not_ascii() {
        let normalised = || NORMALISED.with(|n| n.get());
        let mut v: Vec<Entry> = (0..10_000).map(|i| Entry { name: format!("file{i}.txt"), ..Entry::default() }).collect();
        v.push(Entry { name: "Ölkarte".into(), ..Entry::default() });
        // NFD, as macOS keeps names: が as か and its mark.
        v.push(Entry { name: "\u{304b}\u{3099}ぞう".into(), ..Entry::default() });
        v.push(Entry { name: "\u{212a}elvin".into(), ..Entry::default() });
        let before = normalised();
        assert_eq!(quick_match(&v, "zzz"), None);
        assert_eq!(normalised() - before, 1 + 3, "the query and the three names that are not ASCII");
        assert_eq!(quick_match(&v, "FILE12."), Some(12));
        assert_eq!(quick_match(&v, "öl"), Some(10_000));
        assert_eq!(quick_match(&v, "\u{304c}"), Some(10_001), "typed composed, found decomposed");
        assert_eq!(quick_match(&v, "kel"), Some(10_002), "the Kelvin sign lowers to an ASCII k");
        assert_eq!(quick_match(&v, "fïle"), None);
    }

    #[test]
    fn by_size_folders_go_by_their_measured_size() {
        let e = |name: &str, is_dir: bool, size: u64| Entry {
            name: name.into(),
            path: PathBuf::from("/d").join(name),
            is_dir,
            size,
            ..Entry::default()
        };
        // A folder's own entry size (4096 on ext4) says nothing about what is in it.
        let all = [
            e("..", true, 4096),
            e("one", true, 4096),
            e("fifty", true, 4096),
            e("five-g", true, 4096),
            e("b-new", true, 9999),
            e("a-new", true, 0),
            e("x.txt", false, 10),
            e("y.txt", false, 20),
        ];
        let measured: std::collections::HashMap<PathBuf, u64> = [("one", 1 << 20), ("fifty", 50 << 20), ("five-g", 5 << 30)]
            .map(|(n, b)| (PathBuf::from("/d").join(n), b))
            .into();
        let order = |measured: &std::collections::HashMap<PathBuf, u64>, reverse: bool| {
            let mut v = all.to_vec();
            sort_in(Path::new("/d"), &mut v, SortKey::Size, reverse, measured);
            v.iter().map(|e| e.name.clone()).collect::<Vec<_>>()
        };
        assert_eq!(order(&measured, false), ["..", "five-g", "fifty", "one", "a-new", "b-new", "y.txt", "x.txt"], "unmeasured after, by name");
        assert_eq!(order(&measured, true), ["..", "one", "fifty", "five-g", "a-new", "b-new", "x.txt", "y.txt"], "unmeasured last either way");
        // Folder sizes off: nothing measured, folders by name, never by their entry size.
        assert_eq!(order(&Default::default(), false), ["..", "a-new", "b-new", "fifty", "five-g", "one", "y.txt", "x.txt"]);
        let mut v = all.to_vec();
        sort(&mut v, SortKey::Size, false);
        assert_eq!(v[1].name, "a-new");
        // Inside an archive a folder's listed size is its real one.
        let d = tmp("size-sort");
        fs::write(d.join("a.zip"), "").unwrap();
        let mut v = all.to_vec();
        sort_in(&d.join("a.zip"), &mut v, SortKey::Size, false, &Default::default());
        assert_eq!(v[1].name, "b-new");
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn a_list_of_commits_stays_newest_first() {
        let e = |name: &str, modified: u64| Entry {
            name: name.into(),
            path: PathBuf::from(name),
            is_dir: true,
            modified,
            created: modified,
            ..Entry::default()
        };
        // As git lists them: newest first; two made in the same second.
        let git = [
            e("..", 0),
            e("f00d123 Third", 30),
            e("a11c0de Second", 20),
            e("beef000 First, again", 10),
            e("0ddba11 First", 10),
        ];
        let order = |v: &[Entry]| {
            v.iter()
                .map(|e| e.name[..2].to_string())
                .collect::<Vec<_>>()
        };
        for key in [
            SortKey::Name,
            SortKey::Ext,
            SortKey::Size,
            SortKey::Time,
            SortKey::Commit,
        ] {
            let mut v = git.to_vec();
            sort_in(Path::new("/r/src/main.rs/@history"), &mut v, key, false, &Default::default());
            assert_eq!(order(&v), ["..", "f0", "a1", "be", "0d"], "{key:?}");
        }
        // Reversed too, and in every branch's history: its graph is drawn in git's order.
        for dir in ["/r/src/main.rs/@history", "/r/src/@history/@all"] {
            let mut v = git.to_vec();
            sort_in(Path::new(dir), &mut v, SortKey::Name, true, &Default::default());
            assert_eq!(order(&v), ["..", "f0", "a1", "be", "0d"]);
        }
        // Anywhere else, as asked.
        let mut v = git.to_vec();
        sort_in(Path::new("/r/src"), &mut v, SortKey::Name, false, &Default::default());
        assert_eq!(order(&v), ["..", "0d", "a1", "be", "f0"]);
    }

    #[test]
    fn fs_natural_order() {
        let names = |v: &[Entry]| v.iter().map(|e| e.name.clone()).collect::<Vec<_>>();
        let mut v: Vec<Entry> = ["x9z", "file10", "B", "file010a", "ab", "file2", "a", "x9y", "abc"]
            .into_iter()
            .map(|n| Entry {
                name: n.into(),
                ..Default::default()
            })
            .collect();
        sort(&mut v, SortKey::Name, false);
        let want = ["a", "ab", "abc", "B", "file2", "file10", "file010a", "x9y", "x9z"];
        assert_eq!(names(&v), want);
        sort(&mut v, SortKey::Name, true);
        assert_eq!(names(&v), want.iter().rev().copied().collect::<Vec<_>>());
    }

    #[test]
    fn fs_copy_move_delete() {
        let d = tmp("ops");
        mkdir(&d.join("src/sub")).unwrap();
        fs::write(d.join("src/sub/f"), "x").unwrap();
        mkdir(&d.join("dst")).unwrap();
        assert_eq!(
            copy(&d.join("src"), &d.join("dst")).unwrap(),
            d.join("dst/src")
        );
        assert_eq!(fs::read_to_string(d.join("dst/src/sub/f")).unwrap(), "x");
        assert!(copy(&d.join("src"), &d.join("src/sub")).is_err());
        // Through a link to the same place (`/home` is `/usr/home` on FreeBSD): refused too, and
        // so is a move.
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&d, d.join("alias")).unwrap();
            assert!(copy(&d.join("alias/src"), &d.join("src/sub")).is_err());
            assert!(copy(&d.join("src"), &d.join("alias/src/sub")).is_err());
            assert!(rename(&d.join("alias/src"), &d.join("src/sub")).is_err());
            assert!(!d.join("src/sub/src").exists());
            fs::remove_file(d.join("alias")).unwrap();
        }
        // Copying a file onto itself or over another file is refused, not truncated.
        assert!(copy(&d.join("src/sub/f"), &d.join("src/sub")).is_err());
        assert_eq!(fs::read_to_string(d.join("src/sub/f")).unwrap(), "x");
        rename(&d.join("src"), &d.join("moved")).unwrap();
        assert!(!d.join("src").exists() && d.join("moved/sub/f").exists());
        fs::write(d.join("dst/moved"), "").unwrap();
        assert!(rename(&d.join("moved"), &d.join("dst")).is_err());
        // Renamed onto itself (as a case change is where case does not count): nothing lost.
        assert_eq!(
            rename(&d.join("moved"), &d.join("moved")).unwrap(),
            d.join("moved")
        );
        assert!(d.join("moved/sub/f").exists());
        assert_eq!(dir_size(&d.join("moved")), (1, 1));
        // A link to nothing at the target is there all the same: not replaced.
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(d.join("nowhere"), d.join("link")).unwrap();
            fs::write(d.join("b.txt"), "b").unwrap();
            assert!(rename(&d.join("b.txt"), &d.join("link")).is_err());
            assert!(fs::symlink_metadata(d.join("link")).unwrap().is_symlink());
            fs::remove_file(d.join("link")).unwrap();
            fs::remove_file(d.join("b.txt")).unwrap();
        }
        fs::write(d.join("a.txt"), "").unwrap();
        assert_eq!(free_name(&d, "a.txt"), d.join("a (2).txt"));
        assert_eq!(free_name(&d, "b.txt"), d.join("b.txt"));
        assert_eq!(free_name(&d, "moved"), d.join("moved (2)"));
        // Numbers below `next` are not tried again; each is still looked at before it is taken.
        fs::write(d.join("a (2).txt"), "").unwrap();
        fs::write(d.join("a (3).txt"), "").unwrap();
        let mut next = 2;
        PROBED.with(|n| n.set(0));
        assert_eq!(free_name_from(&d, "a.txt", &mut next), d.join("a (4).txt"));
        assert_eq!((next, PROBED.with(|n| n.get())), (5, 3));
        fs::write(d.join("a (4).txt"), "").unwrap();
        assert_eq!(free_name_from(&d, "a.txt", &mut next), d.join("a (5).txt"));
        assert_eq!((next, PROBED.with(|n| n.get())), (6, 4), "one try");
        for n in 2..=4 {
            fs::remove_file(d.join(format!("a ({n}).txt"))).unwrap();
        }
        let scratch = Scratch::new().unwrap();
        #[cfg(unix)]
        assert_eq!(
            std::os::unix::fs::PermissionsExt::mode(
                &fs::metadata(&scratch.0).unwrap().permissions()
            ) & 0o777,
            0o700
        );
        let kept = scratch.0.clone();
        drop(scratch);
        assert!(!kept.exists());
        delete(&d.join("moved")).unwrap();
        assert!(!d.join("moved").exists());
        fs::remove_dir_all(d).unwrap();
    }

    /// A rename refused while a scanner holds what was written goes through once it lets go; one
    /// refused for another reason, or held for good, gives its own error.
    #[test]
    fn a_rename_held_for_a_moment_is_tried_again() {
        let tried = |free_at: usize, kind: io::ErrorKind| {
            let mut n = 0;
            let held = |e: &io::Error| e.kind() == io::ErrorKind::PermissionDenied;
            let r = super::again_while(held, 9, std::time::Duration::ZERO, || {
                n += 1;
                if n < free_at { Err(kind.into()) } else { Ok(()) }
            });
            (n, r.map_err(|e| e.kind()))
        };
        assert_eq!(tried(1, io::ErrorKind::PermissionDenied), (1, Ok(())));
        assert_eq!(tried(4, io::ErrorKind::PermissionDenied), (4, Ok(())));
        assert_eq!(tried(99, io::ErrorKind::PermissionDenied), (10, Err(io::ErrorKind::PermissionDenied)));
        assert_eq!(tried(4, io::ErrorKind::AlreadyExists), (1, Err(io::ErrorKind::AlreadyExists)));
    }

    /// The first item of an operation (`undo::run_each`) that stays held is waited for, each later
    /// one is tried once; one let go of in time, or refused for another reason, changes nothing,
    /// and the next operation waits again.
    #[test]
    fn an_operation_waits_for_one_held_item_only() {
        let (busy, denied) = (io::ErrorKind::ResourceBusy, io::ErrorKind::PermissionDenied);
        let tries = |free_at: u32, kind: io::ErrorKind| {
            let mut n = 0;
            let r = super::again_in_job(|e| e.kind() == busy, std::time::Duration::ZERO, || {
                n += 1;
                if n < free_at { Err(io::Error::from(kind)) } else { Ok(()) }
            });
            (n, r)
        };
        let all = super::SHORT + 1;
        let items: Vec<_> = (0..300).map(|i| std::path::PathBuf::from(i.to_string())).collect();
        for _ in 0..2 {
            let mut each = vec![];
            let ran = crate::undo::run_each(crate::undo::Op::Forever, &items, &Default::default(), &Default::default(), |_| {}, |_, p| {
                let (n, r) = match p.to_str() {
                    Some("0") => tries(99, denied),
                    Some("1") => tries(5, busy),
                    _ => tries(99, busy),
                };
                each.push(n);
                r
            });
            assert_eq!(ran.failed.len(), 299);
            assert_eq!((&each[..3], each[3..].iter().sum::<u32>()), (&[1, 5, all][..], 297));
        }
        assert_eq!([tries(99, busy).0, tries(99, busy).0], [all, all], "outside one each waits");
    }

    /// Replacing a file waits for a program that reads it, but for nothing that no wait mends: a
    /// read-only file, or Stop.
    #[cfg(windows)]
    #[test]
    fn replacing_a_file_waits_only_for_what_passes() {
        use std::os::windows::fs::OpenOptionsExt;
        let d = Scratch::named("replace-waits");
        let (tmp, to) = (d.join("tmp"), d.join("to"));
        let write = || (fs::write(&tmp, "new").unwrap(), fs::write(&to, "old").unwrap());
        let open = || fs::OpenOptions::new().read(true).share_mode(1).open(&to).unwrap();
        write();
        let held = open();
        super::ON_HELD.set(Some(Box::new(move || drop(held))));
        super::replace_held(&tmp, &to).unwrap();
        assert!(super::ON_HELD.take().is_none(), "it waited");
        assert_eq!(fs::read_to_string(&to).unwrap(), "new");
        // Read-only: whether Windows takes it or not, at once.
        write();
        let read_only = |on: bool| {
            let mut p = fs::metadata(&to).unwrap().permissions();
            p.set_readonly(on);
            fs::set_permissions(&to, p).unwrap();
        };
        read_only(true);
        super::ON_HELD.set(Some(Box::new(|| ())));
        let _ = super::replace_held(&tmp, &to);
        assert!(super::ON_HELD.take().is_some(), "no wait for a read-only file");
        read_only(false);
        write();
        let held = open();
        super::ON_HELD.set(Some(Box::new(|| ())));
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
        let e = crate::stop::during(&stop, || super::replace_held(&tmp, &to)).unwrap_err();
        assert!(super::ON_HELD.take().is_some(), "no wait after Stop");
        assert!(crate::stop::is(&e), "{e:?}");
        drop(held);
    }

    /// A folder just written, one of its files still read by another program (a virus scanner):
    /// Windows refuses to rename it, and it gets its name once the reader lets go (#2022). Onto a
    /// name that is taken it is refused, and both stay.
    #[cfg(windows)]
    #[test]
    fn a_folder_with_an_open_file_gets_its_name_once_it_is_let_go() {
        use std::os::windows::fs::OpenOptionsExt;
        let d = Scratch::named("folder-held");
        let (new, to, taken) = (d.join("new"), d.join("to"), d.join("taken"));
        fs::create_dir_all(new.join("sub")).unwrap();
        fs::write(new.join("sub/a.txt"), "ours").unwrap();
        fs::create_dir(&taken).unwrap();
        fs::write(taken.join("b.txt"), "theirs").unwrap();
        // Read alone shared (FILE_SHARE_READ), as a program that knows nothing of us has it.
        let open = |at: &Path| fs::OpenOptions::new().read(true).share_mode(1).open(at.join("sub/a.txt")).unwrap();
        let held = open(&new);
        let refused = super::rename_new(&new, &to).unwrap_err();
        assert!(matches!(refused.raw_os_error(), Some(5 | 32)), "{refused:?}");
        super::ON_HELD.set(Some(Box::new(move || drop(held))));
        super::put(&new, &to).unwrap();
        assert!(super::ON_HELD.take().is_none(), "it waited");
        assert_eq!(fs::read_to_string(to.join("sub/a.txt")).unwrap(), "ours");
        // The plain rename, with the same wait.
        let held = open(&to);
        super::ON_HELD.set(Some(Box::new(move || drop(held))));
        super::while_held(super::LONG, || fs::rename(&to, &new)).unwrap();
        assert!(super::ON_HELD.take().is_none(), "it waited");
        assert!(new.join("sub/a.txt").exists() && !to.exists());
        assert_eq!(super::put(&new, &taken).unwrap_err().kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read_to_string(taken.join("b.txt")).unwrap(), "theirs");
        assert!(new.join("sub/a.txt").exists());
    }

    /// A folder Coxswain's own git works in, as it does while it reads a panel's status, is
    /// deleted, renamed, moved and put in the bin once git is done: Windows refuses each until
    /// then. It is in the bin once, whole. git is asked for an answer first: a program just
    /// started is in its folder only once it runs, and until then nothing holds it.
    #[cfg(windows)]
    #[test]
    fn a_folder_git_works_in_goes_once_it_is_done() {
        use std::io::{BufRead, Write};
        use std::process::Stdio;
        let d = Scratch::named("work-held");
        let name = format!("cx-held-{}", std::process::id());
        let at = d.join(&name);
        // `way` is refused while git works in the folder, and goes through once it is done.
        let once_done = |what: &str, way: &dyn Fn()| {
            fs::create_dir_all(at.join("sub")).unwrap();
            fs::write(at.join("sub/a.txt"), "a").unwrap();
            assert!(std::process::Command::new("git").args(["init", "-q", "--template="]).arg(&at).status().unwrap().success());
            let mut git = crate::git::command(&at).args(["cat-file", "--batch-check"]).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
            git.stdin.as_mut().unwrap().write_all(b"HEAD\n").unwrap();
            let mut said = String::new();
            std::io::BufReader::new(git.stdout.as_mut().unwrap()).read_line(&mut said).unwrap();
            assert_eq!(said.trim(), "HEAD missing", "{what}");
            // Each refused without the wait, and nothing done: removed, renamed, binned.
            let (gone, renamed, binned) = (fs::remove_dir(&at), super::rename_new(&at, &d.join("refused")), crate::os_bin::put(&at));
            let all = format!("{what}: {gone:?}, {renamed:?}, {binned:?}");
            assert_eq!(gone.unwrap_err().raw_os_error(), Some(32), "{all}");
            assert!(matches!(renamed.unwrap_err().raw_os_error(), Some(5 | 32)), "{all}");
            assert!(binned.is_err() && at.join("sub/a.txt").exists(), "{all}");
            super::ON_HELD.set(Some(Box::new(move || {
                drop(git.stdin.take());
                git.wait().unwrap();
            })));
            way();
            assert!(super::ON_HELD.take().is_none(), "{what}: it waited");
            assert!(!at.exists(), "{what}");
        };
        let whole = |p: &Path| fs::read_to_string(p.join("sub/a.txt")).unwrap() == "a";
        once_done("delete", &|| super::delete(&at).unwrap());
        once_done("rename", &|| assert!(whole(&super::rename(&at, &d.join("renamed")).unwrap())));
        once_done("across disks", &|| {
            super::ACROSS.set(true);
            let to = super::rename(&at, &d.join("across"));
            super::ACROSS.set(false);
            assert!(whole(&to.unwrap()));
        });
        once_done("rename many", &|| {
            let plan = [crate::rename::Planned { from: name.clone(), to: "many".into(), conflict: None }];
            crate::rename::apply(&d, &plan).unwrap();
            assert!(whole(&d.join("many")));
        });
        once_done("into a zip", &|| {
            fs::write(d.join("x.txt"), "x").unwrap();
            crate::archive::create(&d.join("all.zip"), &[d.join("x.txt")]).unwrap();
            super::rename(&at, &d.join("all.zip")).unwrap();
        });
        once_done("bin", &|| super::trash(&at).unwrap());
        let binned: Vec<_> = crate::os_bin::list().unwrap().into_iter().filter(|e| e.name.to_string_lossy().starts_with(&name)).collect();
        assert_eq!(binned.len(), 1, "{binned:?}");
        crate::os_bin::restore(&binned[0], at.file_name().unwrap()).unwrap();
        assert!(whole(&at));
    }

    /// Another program holds the file a save replaces (#2024): the save waits a moment for it.
    /// Held for good, the save fails, the old file stays and nothing is left beside it. What the
    /// other program wrote meanwhile is never replaced.
    #[cfg(windows)]
    #[test]
    fn a_save_waits_for_a_reader_and_never_replaces_what_it_wrote() {
        use std::os::windows::fs::OpenOptionsExt;
        let d = Scratch::named("replace-held");
        let f = d.join("state.json");
        fs::write(&f, "old").unwrap();
        // Shared for reading and writing (1 and 2), not for deleting: no rename over it.
        let hold = || fs::OpenOptions::new().read(true).share_mode(3).open(&f).unwrap();
        let held = hold();
        super::ON_HELD.set(Some(Box::new(move || drop(held))));
        super::replace(&f, b"new", false).unwrap();
        assert!(super::ON_HELD.take().is_none(), "it waited");
        assert_eq!(fs::read_to_string(&f).unwrap(), "new");
        let held = hold();
        let e = super::replace(&f, b"newer", false).unwrap_err();
        assert!(matches!(e.raw_os_error(), Some(5 | 32)), "{e:?}");
        assert_eq!(fs::read_to_string(&f).unwrap(), "new");
        let at = f.clone();
        super::ON_HELD.set(Some(Box::new(move || {
            fs::write(at, "written elsewhere").unwrap();
            drop(held);
        })));
        let e = super::replace(&f, b"newer", false).unwrap_err();
        assert_eq!(e.downcast::<crate::edit::SaveError>().unwrap(), crate::edit::SaveError::Changed);
        assert_eq!(fs::read_to_string(&f).unwrap(), "written elsewhere");
        assert_eq!(fs::read_dir(&*d).unwrap().count(), 1, "nothing left beside it");
    }

    /// F6: what another program makes at the new name after the look at it is never replaced
    /// (#1526), whatever is moved (a file, a folder, a link as a link) and whatever came; the
    /// move is refused as `exists` and what was to move stays. Nothing there: it goes in.
    #[test]
    fn a_move_never_replaces_what_came_meanwhile() {
        let d = Scratch::named("move-meanwhile");
        mkdir(&d.join("sub")).unwrap();
        mkdir(&d.join("other")).unwrap();
        fs::write(d.join("a.txt"), "ours").unwrap();
        fs::write(d.join("sub/in"), "ours").unwrap();
        let refused = |from: &str, to: &str, came: fn(&Path)| {
            super::MEANWHILE.set(Some(came));
            let r = rename(&d.join(from), &d.join(to));
            super::MEANWHILE.set(None);
            let to = if d.join(to).is_dir() && to == "other" { d.join(to).join(from) } else { d.join(to) };
            assert_eq!(r.unwrap_err().to_string(), super::exists(&to).to_string(), "{from}");
        };
        refused("a.txt", "b.txt", |to| fs::write(to, "theirs").unwrap());
        assert_eq!(fs::read_to_string(d.join("a.txt")).unwrap(), "ours");
        assert_eq!(fs::read_to_string(d.join("b.txt")).unwrap(), "theirs");
        // Into another folder.
        refused("a.txt", "other", |to| fs::write(to, "theirs").unwrap());
        assert_eq!(fs::read_to_string(d.join("other/a.txt")).unwrap(), "theirs");
        // A folder, where an empty one came: a rename would take its place.
        refused("sub", "new", |to| mkdir(to).unwrap());
        assert!(d.join("sub/in").exists() && !d.join("new/in").exists());
        #[cfg(unix)]
        {
            // A link where a link to nothing came: both stay as they are.
            std::os::unix::fs::symlink("a.txt", d.join("link")).unwrap();
            refused("link", "link2", |to| std::os::unix::fs::symlink("nowhere", to).unwrap());
            assert_eq!(fs::read_link(d.join("link2")).unwrap(), Path::new("nowhere"));
            rename(&d.join("link"), &d.join("link3")).unwrap();
            assert_eq!(fs::read_link(d.join("link3")).unwrap(), Path::new("a.txt"));
        }
        rename(&d.join("a.txt"), &d.join("c.txt")).unwrap();
        rename(&d.join("sub"), &d.join("sub2")).unwrap();
        assert!(!d.join("a.txt").exists() && d.join("c.txt").exists() && d.join("sub2/in").exists());
    }

    /// Linux, macOS and FreeBSD 15.1 do have a rename that replaces nothing, and it is the one
    /// called: were it not, the look before a rename would hide that from every other test.
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "freebsd"))]
    #[test]
    fn the_systems_no_replace_is_used() {
        use std::os::unix::ffi::OsStrExt;
        #[cfg(target_os = "freebsd")]
        {
            let out = std::process::Command::new("uname").arg("-K").output().unwrap().stdout;
            // As `no_replace` asks.
            if !matches!(String::from_utf8(out).unwrap().trim().parse::<u32>().unwrap(), 1_501_000..1_600_000 | 1_600_013..) {
                return;
            }
        }
        let d = Scratch::named("move-flag");
        fs::write(d.join("a"), "").unwrap();
        fs::write(d.join("b"), "").unwrap();
        let c = |n: &str| std::ffi::CString::new(d.join(n).as_os_str().as_bytes()).unwrap();
        let go = |to: &str| crate::pinned::dir::no_replace(libc::AT_FDCWD, &c("a"), libc::AT_FDCWD, &c(to));
        assert_eq!(go("b"), Some(-1));
        assert_eq!(io::Error::last_os_error().raw_os_error(), Some(libc::EEXIST));
        assert_eq!(go("c"), Some(0));
    }

    /// A system or a disk without a rename that replaces nothing (#1526): the move goes through
    /// all the same, and refuses what is there when it looks, right before the rename.
    #[cfg(unix)]
    #[test]
    fn a_move_without_the_systems_no_replace_looks_first() {
        let d = Scratch::named("move-no-flag");
        crate::pinned::dir::NO_FLAG.set(true);
        fs::write(d.join("a.txt"), "ours").unwrap();
        rename(&d.join("a.txt"), &d.join("b.txt")).unwrap();
        super::MEANWHILE.set(Some(|to| fs::write(to, "theirs").unwrap()));
        let r = rename(&d.join("b.txt"), &d.join("c.txt"));
        super::MEANWHILE.set(None);
        crate::pinned::dir::NO_FLAG.set(false);
        assert_eq!(r.unwrap_err().to_string(), super::exists(&d.join("c.txt")).to_string());
        assert_eq!(fs::read_to_string(d.join("b.txt")).unwrap(), "ours");
        assert_eq!(fs::read_to_string(d.join("c.txt")).unwrap(), "theirs");
    }

    /// A path past Windows' 260 characters is renamed and copied as any other.
    #[test]
    fn a_long_path_is_moved_and_never_replaced() {
        let d = Scratch::named("move-long");
        let deep = d.join("x".repeat(120)).join("y".repeat(120));
        mkdir(&deep).unwrap();
        fs::write(d.join("a"), "a").unwrap();
        let (to, next) = (deep.join("a"), deep.join("b"));
        rename(&d.join("a"), &to).unwrap();
        copy(&to, &next).unwrap();
        assert_eq!(super::rename_new(&to, &next).unwrap_err().to_string(), super::exists(&next).to_string());
        rename(&to, &d.join("a")).unwrap();
        assert!(d.join("a").exists() && next.exists() && !to.exists());
    }

    /// What is the same file is no file in the way: a new case of the name is given where case
    /// does not count, and a move onto another name of the file (a hard link) is no error and
    /// loses neither, as before.
    #[test]
    fn a_move_onto_the_file_itself_is_not_refused() {
        let d = Scratch::named("move-same");
        fs::write(d.join("Notes"), "n").unwrap();
        mkdir(&d.join("Sub")).unwrap();
        for (from, to) in [("Notes", "notes"), ("Sub", "sub")] {
            rename(&d.join(from), &d.join(to)).unwrap();
            let names: Vec<_> = fs::read_dir(&*d).unwrap().map(|e| e.unwrap().file_name()).collect();
            assert!(names.iter().any(|n| n == to) && names.iter().all(|n| n != from), "{names:?}");
        }
        #[cfg(unix)]
        {
            fs::hard_link(d.join("notes"), d.join("twin")).unwrap();
            rename(&d.join("notes"), &d.join("twin")).unwrap();
            assert_eq!(fs::read_to_string(d.join("twin")).unwrap(), "n");
        }
        // Where links may be made (Developer Mode): a link onto the file it leads to is refused.
        #[cfg(windows)]
        if std::os::windows::fs::symlink_file(d.join("notes"), d.join("link")).is_ok() {
            assert_eq!(rename(&d.join("link"), &d.join("notes")).unwrap_err().kind(), io::ErrorKind::AlreadyExists);
            assert_eq!(rename(&d.join("notes"), &d.join("link")).unwrap_err().kind(), io::ErrorKind::AlreadyExists);
            assert_eq!(fs::read_to_string(d.join("notes")).unwrap(), "n");
        }
    }

    /// A file another program makes at the target right before `put`'s rename is never replaced
    /// (#1332): the put is refused as taken, and the copy stays under its passing name. A folder
    /// made there meanwhile stays too, and one put where nothing is goes in.
    #[test]
    fn put_never_replaces_a_file_made_meanwhile() {
        let d = tmp("put-meanwhile");
        let (tmp, to) = (d.join(".a.txt.tmp"), d.join("a.txt"));
        fs::write(&tmp, "ours").unwrap();
        super::CAME.set(true);
        let r = super::put(&tmp, &to);
        super::CAME.set(false);
        assert_eq!(fs::read_to_string(&to).unwrap(), "theirs");
        assert_eq!(fs::read_to_string(&tmp).unwrap(), "ours");
        assert_eq!(r.unwrap_err().to_string(), super::exists(&to).to_string());
        assert_eq!(super::put(&tmp, &to).unwrap_err().kind(), io::ErrorKind::AlreadyExists);
        let (folder, there) = (d.join(".sub.tmp"), d.join("sub"));
        fs::create_dir(&folder).unwrap();
        fs::create_dir(&there).unwrap();
        assert_eq!(super::put(&folder, &there).unwrap_err().kind(), io::ErrorKind::AlreadyExists);
        fs::remove_dir(&there).unwrap();
        super::put(&folder, &there).unwrap();
        assert!(there.is_dir() && !folder.exists());
        fs::remove_dir_all(d).unwrap();
    }

    /// A small file is read whole; one past the cap, a pipe, a folder or an endless device is
    /// an error at once.
    #[cfg(unix)]
    #[test]
    fn fs_read_small_reads_only_small_plain_files() {
        use std::os::unix::ffi::OsStrExt;
        let d = tmp("small");
        fs::write(d.join("four"), "four").unwrap();
        assert_eq!(read_small(&d.join("four"), 4).unwrap(), "four");
        assert_eq!(read_small(&d.join("four"), 3).unwrap_err().kind(), io::ErrorKind::InvalidData);
        let pipe = std::ffi::CString::new(d.join("pipe").as_os_str().as_bytes()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(pipe.as_ptr(), 0o600) }, 0);
        assert!(read_small(&d.join("pipe"), 4).is_err());
        assert!(read_small(&d, 4).is_err());
        assert!(read_small(Path::new("/dev/zero"), 4).is_err());
        assert_eq!(read_small(&d.join("none"), 4).unwrap_err().kind(), io::ErrorKind::NotFound);
        fs::remove_dir_all(d).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn fs_copy_refuses_pipes_keeps_dates_and_a_move_into_an_archive_keeps_links() {
        use std::os::unix::ffi::OsStrExt;
        let d = tmp("special");
        mkdir(&d.join("src")).unwrap();
        fs::write(d.join("src/real.txt"), "x").unwrap();
        let old = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000);
        fs::File::open(d.join("src/real.txt")).unwrap().set_modified(old).unwrap();
        let pipe = std::ffi::CString::new(d.join("src/pipe").as_os_str().as_bytes()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(pipe.as_ptr(), 0o600) }, 0);
        // A pipe is refused, not waited on for ever; the folder it is in leaves nothing behind,
        // so trying again is not refused as "exists".
        let err = |r: io::Result<PathBuf>| r.unwrap_err().kind();
        assert_eq!(err(copy(&d.join("src/pipe"), &d)), io::ErrorKind::Unsupported);
        assert_eq!(err(copy(&d.join("src"), &d.join("out"))), io::ErrorKind::Unsupported);
        assert_eq!(fs::read_dir(&d).unwrap().count(), 1, "no copy, no passing name");
        fs::remove_file(d.join("src/pipe")).unwrap();
        copy(&d.join("src"), &d.join("out")).unwrap();
        assert_eq!(fs::metadata(d.join("out/real.txt")).unwrap().modified().unwrap(), old);
        // Moved into a zip, a link the zip would leave out stops the move before anything is
        // deleted.
        std::os::unix::fs::symlink("real.txt", d.join("src/lnk")).unwrap();
        crate::archive::create(&d.join("a.zip"), &[d.join("out/real.txt")]).unwrap();
        assert_eq!(err(rename(&d.join("src"), &d.join("a.zip"))), io::ErrorKind::Unsupported);
        assert!(fs::symlink_metadata(d.join("src/lnk")).unwrap().is_symlink());
        assert!(d.join("src/real.txt").exists());
        fs::remove_dir_all(d).unwrap();
    }

    /// What a put from another disk is not handed (#978): a pipe, and a folder holding one; a
    /// link goes as a link (#997), alone or inside a folder.
    #[cfg(all(unix, not(any(target_os = "macos", target_os = "ios", target_os = "android", target_os = "illumos", target_os = "solaris"))))]
    #[test]
    fn a_put_from_another_disk_is_not_handed_pipes() {
        use std::os::unix::ffi::OsStrExt;
        let d = tmp("bin-copies");
        mkdir(&d.join("dir")).unwrap();
        fs::write(d.join("dir/a.txt"), "a").unwrap();
        std::os::unix::fs::symlink(d.join("dir"), d.join("link")).unwrap();
        std::os::unix::fs::symlink("a.txt", d.join("dir/inner")).unwrap();
        assert!(copies(&d.join("dir/a.txt")));
        assert!(copies(&d.join("dir")), "a link inside is moved as a link");
        assert!(copies(&d.join("link")));
        assert!(!copies(&d.join("nothing")));
        let pipe = std::ffi::CString::new(d.join("dir/pipe").as_os_str().as_bytes()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(pipe.as_ptr(), 0o600) }, 0);
        assert!(!copies(&d.join("dir")));
        // Where the bin takes it by a rename (the test home's disk), all of them still go.
        if trash_renames(&d.join("link")) {
            assert!(trash_takes(&[d.join("link"), d.join("dir")]));
        }
        fs::remove_dir_all(d).unwrap();
    }

    /// A link to a folder (a junction on Windows) is deleted for good as a link, and moved to
    /// another disk without staying behind; what it leads to is never touched (#980).
    #[test]
    fn a_link_to_a_folder_is_deleted_and_moved_as_a_link() {
        let d = tmp("folder-link");
        mkdir(&d.join("target")).unwrap();
        fs::write(d.join("target/keep.txt"), "k").unwrap();
        crate::pinned::link_dir(&d.join("target"), &d.join("gone"));
        delete(&d.join("gone")).unwrap();
        assert!(fs::symlink_metadata(d.join("gone")).is_err());
        mkdir(&d.join("src")).unwrap();
        crate::pinned::link_dir(&d.join("target"), &d.join("src").join("link"));
        ACROSS.set(true);
        let moved = rename(&d.join("src"), &d.join("dst"));
        ACROSS.set(false);
        moved.unwrap();
        assert!(fs::symlink_metadata(d.join("src")).is_err(), "not left behind");
        assert!(fs::symlink_metadata(d.join("dst/link")).unwrap().file_type().is_symlink());
        // Still a junction, which needs no right of its own, not a symbolic link (#1049).
        #[cfg(windows)]
        assert!(junction_data(&d.join("dst/link")).unwrap().is_some());
        assert_eq!(fs::read_to_string(d.join("dst/link/keep.txt")).unwrap(), "k", "it leads where it did");
        // Copied (F5) too, and never made onto what is there.
        copy(&d.join("dst"), &d.join("copied")).unwrap();
        #[cfg(windows)]
        {
            assert!(junction_data(&d.join("copied/link")).unwrap().is_some());
            let data = junction_data(&d.join("dst/link")).unwrap().unwrap();
            assert!(make_junction(&data, &d.join("target")).is_err());
            assert_eq!(fs::read_to_string(d.join("target/keep.txt")).unwrap(), "k");
        }
        delete(&d.join("copied")).unwrap();
        delete(&d.join("dst/link")).unwrap();
        assert!(fs::symlink_metadata(d.join("dst/link")).is_err());
        assert_eq!(fs::read_to_string(d.join("target/keep.txt")).unwrap(), "k");
        fs::remove_dir_all(d).unwrap();
    }

    /// An archive moved or copied into itself, or a folder that holds it moved into it (#976),
    /// is refused, and the archive is still there with what it held.
    #[test]
    fn an_archive_is_not_moved_into_itself() {
        let d = tmp("into-itself");
        mkdir(&d.join("box")).unwrap();
        fs::write(d.join("box/a.txt"), "a").unwrap();
        let zp = d.join("box/a.zip");
        crate::archive::create(&zp, &[d.join("box/a.txt")]).unwrap();
        let held = fs::read(&zp).unwrap();
        let err = |r: io::Result<PathBuf>| r.unwrap_err().kind();
        assert_eq!(err(rename(&zp, &zp)), io::ErrorKind::InvalidInput);
        assert_eq!(err(copy(&zp, &zp)), io::ErrorKind::InvalidInput);
        assert_eq!(err(rename(&d.join("box"), &zp)), io::ErrorKind::InvalidInput);
        assert_eq!(err(copy(&d.join("box"), &zp)), io::ErrorKind::InvalidInput);
        #[cfg(unix)]
        {
            // Reached through a link to it, too.
            std::os::unix::fs::symlink(&zp, d.join("lnk.zip")).unwrap();
            assert_eq!(err(rename(&zp, &d.join("lnk.zip"))), io::ErrorKind::InvalidInput);
            fs::remove_file(d.join("lnk.zip")).unwrap();
        }
        // Its own name in another case, where case does not count: renamed, not lost.
        if d.join("box/A.ZIP").exists() {
            rename(&zp, &d.join("box/A.zip")).unwrap();
            rename(&d.join("box/A.zip"), &zp).unwrap();
        }
        #[cfg(unix)]
        {
            // Another name of the same file (a hard link) is no case rename: refused, both kept.
            fs::hard_link(&zp, d.join("box/h.zip")).unwrap();
            assert_eq!(err(rename(&zp, &d.join("box/h.zip"))), io::ErrorKind::InvalidInput);
            assert!(zp.exists());
            fs::remove_file(d.join("box/h.zip")).unwrap();
        }
        assert_eq!(fs::read(&zp).unwrap(), held, "the archive is as it was");
        assert!(d.join("box/a.txt").exists());
        // Another file still goes in.
        fs::write(d.join("b.txt"), "b").unwrap();
        rename(&d.join("b.txt"), &zp).unwrap();
        assert!(!d.join("b.txt").exists());
        assert!(list_with_archive(&zp, true).unwrap().0.iter().any(|e| e.name == "b.txt"));
        fs::remove_dir_all(d).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn fs_lock_down_makes_old_installs_private() {
        use std::os::unix::fs::PermissionsExt;
        let d = std::env::temp_dir().join(format!("coxswain-lockdown-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(d.join("previews")).unwrap();
        fs::write(d.join("index.bin"), b"names").unwrap();
        for p in [&d, &d.join("previews")] {
            fs::set_permissions(p, fs::Permissions::from_mode(0o755)).unwrap();
        }
        fs::set_permissions(d.join("index.bin"), fs::Permissions::from_mode(0o644)).unwrap();
        lock_down_in(&d).unwrap();
        let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(
            (
                mode(&d),
                mode(&d.join("previews")),
                mode(&d.join("index.bin"))
            ),
            (0o700, 0o700, 0o600)
        );
        fs::remove_dir_all(d).unwrap();
    }
}
