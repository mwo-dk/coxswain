//! Proposed edits (`docs/plugins/interactive.md`, *Proposed edits*): a session never writes a
//! file. It proposes a change to file 0, or a new file beside it; Coxswain fetches the new bytes,
//! keeps the changed file aside, shows the difference with Compare, and writes only on Save.
//!
//! The steps, each safe to stop after:
//!
//! 1. [`Seen::of`] when the session opens: file 0 as it was read (size, time, which file).
//! 2. [`stage`]: refused before anything is fetched when the file cannot be changed here (a link,
//!    not the user's, read-only, no file on disk) or the new name is no plain name; then the new
//!    bytes are fetched in calls of at most 1 MiB and the whole new file is written into a folder
//!    of this run's own in the temporary folder (`replace::keep_dir`: 0700, locked while the app
//!    runs, swept once it has ended). The user's folder is not touched.
//! 3. [`Staged::save`]: file 0 must be exactly as seen, then the file as it was is kept aside
//!    for Undo and the new one replaces it atomically through its held folder
//!    (`pinned::Place::rewrite_from`: a passing name beside it with its group and mode, synced,
//!    renamed over it, while it is still not written since: looked at once more right before);
//!    a new file is written under a passing name and given its name only when
//!    whole, never over anything there (`fs::put`), a free name taken when it is taken. Either way
//!    a [`Record`] for Undo comes back.
//!    It may take as long as the file is large: never on a thread that draws. Its `stop` ends it at
//!    any point before that rename, with the file as it was and nothing left behind.
//! 4. [`Staged::discard`]: the copy kept aside goes.
//!
//! A crash at any point leaves file 0 whole: before the rename it is untouched, after it the new
//! file is whole. A passing name a crash leaves in the user's folder is noted
//! (`spill::staging_in`), and the next start removes it.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use super::{Change, Error, Files, Proposal, Source, MAX_CHUNK, place};
use crate::pinned::{self, Kind as Entry};
use crate::t;
use crate::undo::{Kind, Record};

/// The new bytes of one proposal: at most 64 MiB, or four times file 0's size when that is more.
pub fn most(size: u64) -> u64 {
    (64u64 << 20).max(size.saturating_mul(4))
}

/// File 0 as the session read it, taken when it opens: what Save checks it still is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Seen {
    path: PathBuf,
    stat: Option<pinned::Stat>,
    /// The archive file 0 is inside (a path through it, or a copy taken out to show it): then
    /// it is never changed, and a new file goes where the user says (`place`).
    archived: Option<place::Archived>,
    /// The content (BLAKE3) of a file this session's own Save wrote.
    sum: Option<String>,
}

impl Seen {
    /// File 0 of `files` as it is now (never through a link). None when file 0 is no file on
    /// disk (a member of an archive, a stream): then nothing can be proposed for it.
    pub fn of(files: &Files) -> Option<Seen> {
        let Some(Source::Path(path)) = files.source(0) else { return None };
        let stat = pinned::place(&path).and_then(|p| p.stat()).ok();
        // Its archive gone, or a copy in the cache whose archive is not known: nothing can be
        // proposed, rather than a new file in the cache beside the copy.
        let archived = place::archived(&path).ok()?;
        Some(Seen { path, stat, archived, sum: None })
    }

    /// The archive file 0 is inside, if it is.
    pub fn archived(&self) -> Option<&place::Archived> {
        self.archived.as_ref()
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    fn size(&self) -> u64 {
        self.stat.map_or(0, |s| s.size)
    }

    /// Whether `now` is still the file the session read: same file, size and time of last write,
    /// and not made read-only since.
    fn still(&self, now: &pinned::Stat) -> bool {
        self.stat.is_some_and(|s| now.id.same_not_reused(&s.id) && (now.size, now.modified) == (s.size, s.modified)) && now.kind == Entry::File && !read_only(now)
    }

    /// File 0 opened to read, while it is as the session read it. Its ctime may have moved by
    /// itself (FreeBSD's UFS does that up to seconds after a file is renamed into its name): a
    /// file Save wrote is then read whole and compared. Of any other file the content was not
    /// kept, so it is taken on FreeBSD alone (not on ZFS), with the owner, group, bits and flags it had.
    fn open(&self, s: &pinned::Stat, stop: &AtomicBool) -> std::io::Result<std::fs::File> {
        let (mut f, now) = crate::replace::open_same(&pinned::place(&self.path)?, &s.id)?;
        let same = self.still(&now)
            && (now.id == s.id
                || match &self.sum {
                    Some(sum) => {
                        let same = crate::replace::sum_of(&mut Until(&mut f, stop))? == *sum;
                        std::io::Seek::rewind(&mut f)?;
                        same
                    }
                    None => pinned::settles_ctime(&self.path) && (now.mode, now.uid, now.gid, now.nlink, now.flags) == (s.mode, s.uid, s.gid, s.nlink, s.flags),
                });
        if same { Ok(f) } else { Err(pinned::changed()) }
    }
}

/// A proposal fetched and kept aside, waiting for Save or Discard.
#[derive(Debug)]
pub struct Staged {
    /// The session's line saying what changes.
    pub summary: String,
    pub change: Change,
    /// What Compare shows on the left: file 0, or an empty file for a new one.
    pub old: PathBuf,
    /// The file as it would be after Save, kept aside.
    pub new: PathBuf,
    /// Where Save writes: file 0, or the new file's place (another free name if it is taken by
    /// then).
    pub target: PathBuf,
    dir: PathBuf,
    seen: Seen,
}

/// Why nothing is staged or saved, in the user's words.
fn no(key: &str) -> String {
    t!(key)
}

/// A name a new file may have: one plain name, no folder, no `..`, nothing that talks to a
/// terminal, no longer than a name may be.
fn plain_name(name: &str) -> bool {
    // A name Windows keeps for a device, whatever its extension.
    let stem = name.split('.').next().unwrap_or("").to_ascii_uppercase();
    let device = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (stem.len() == 4 && (stem.starts_with("COM") || stem.starts_with("LPT")) && stem.as_bytes()[3].is_ascii_digit());
    !name.is_empty()
        && name != "."
        && name != ".."
        && name.len() <= 255
        && !device
        // Control characters, and the invisible ones that turn or hide text.
        && !name.chars().any(|c| c.is_control() || matches!(c, '/' | '\\' | ':' | '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{FEFF}'))
        && !name.ends_with(['.', ' '])
        // And what a file the user places may not be (a hidden name, CONIN$, COM¹).
        && super::place::sane(name)
}

/// File 0's folder, where an edit's passing name is written: refused before fetching when the
/// user may not write there.
fn folder_writable(seen: &Seen) -> Result<(), String> {
    if may_write_in(seen.path.parent().unwrap_or(Path::new("."))) { Ok(()) } else { Err(no("propose.no_write")) }
}

/// Whether its owner may not write it.
fn read_only(s: &pinned::Stat) -> bool {
    if cfg!(windows) { s.mode & 1 != 0 } else { s.mode & 0o200 == 0 }
}

/// Whether file 0 may be changed in place: a plain file of the user's, not read-only, with no
/// second name and nothing a file written anew would lose.
fn changeable(seen: &Seen) -> Result<pinned::Stat, String> {
    // Inside an archive: what is on the disk is at most a copy taken out to be shown.
    if seen.archived.is_some() {
        return Err(no("propose.in_archive"));
    }
    let s = seen.stat.ok_or_else(|| no("propose.gone"))?;
    match s.kind {
        Entry::File => {}
        Entry::Link => return Err(no("pinned.link")),
        _ => return Err(no("pinned.special")),
    }
    if s.nlink > 1 {
        return Err(no("pinned.hard_link"));
    }
    #[cfg(unix)]
    {
        // SAFETY: geteuid has no preconditions.
        if s.uid != unsafe { libc::geteuid() } {
            return Err(no("pinned.not_yours"));
        }
        if read_only(&s) {
            return Err(no("replace.read_only"));
        }
        if s.mode & 0o6000 != 0 {
            return Err(no("pinned.setid"));
        }
        if pinned::foreign_flags(&s) {
            return Err(no("pinned.extra"));
        }
    }
    #[cfg(windows)]
    if read_only(&s) {
        return Err(no("replace.read_only"));
    }
    Ok(s)
}

/// Whether the user may make a file in `dir`.
fn may_write_in(dir: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        let Ok(c) = std::ffi::CString::new(dir.as_os_str().as_bytes()) else { return false };
        // SAFETY: a NUL-terminated path.
        unsafe { libc::access(c.as_ptr(), libc::W_OK) == 0 }
    }
    #[cfg(not(unix))]
    std::fs::metadata(dir).is_ok_and(|m| m.is_dir())
}

/// Room for `bytes` more on the disk `dir` is on, with a margin; a disk that does not say has
/// room (the write itself then fails cleanly).
fn room(dir: &Path, bytes: u64) -> bool {
    crate::fs::free_space(dir).is_none_or(|free| free >= bytes.saturating_add(1 << 20))
}

/// A writer that, in tests, runs out of room after `FULL_AFTER` bytes: a full disk.
struct Out<W>(W);

#[cfg(test)]
thread_local! {
    static FULL_AFTER: std::cell::Cell<u64> = const { std::cell::Cell::new(u64::MAX) };
}

impl<W: Write> Write for Out<W> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        #[cfg(test)]
        {
            let left = FULL_AFTER.get();
            if left < buf.len() as u64 {
                return Err(std::io::Error::from(std::io::ErrorKind::StorageFull));
            }
            FULL_AFTER.set(left - buf.len() as u64);
        }
        self.0.write(buf)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.0.flush()
    }
}

/// A reader that passes on what it reads through `Out`'s room: what is copied into the user's
/// folder runs out of room as a write there would.
struct In<R>(R);

impl<R: Read> Read for In<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.0.read(buf)?;
        Out(std::io::sink()).write_all(&buf[..n])?;
        Ok(n)
    }
}

/// A reader that ends with an error once `stop` is set: a copy of a very large file left at once.
struct Until<'a, R>(R, &'a AtomicBool);

impl<R: Read> Read for Until<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        going(self.1).map_err(std::io::Error::other)?;
        self.0.read(buf)
    }
}

/// An error once `stop` is set.
fn going(stop: &AtomicBool) -> Result<(), String> {
    if stop.load(Ordering::Relaxed) { Err(Error::Stopped.to_string()) } else { Ok(()) }
}

/// Where proposed changes and Undo's copies of them are kept: `proposed/` in Coxswain's cache
/// folder, on disk (the temporary folder is often a small RAM disk, and gone after a crash),
/// for this user alone. Copies of runs that ended (a crash) are swept on the way.
pub fn kept_folder() -> std::io::Result<PathBuf> {
    #[cfg(test)]
    keep_in(std::env::temp_dir().join(format!("coxswain-test-proposed-{}", std::process::id())));
    let base = match KEPT_IN.get() {
        Some(b) => b.clone(),
        None => crate::helper::folder().ok_or_else(|| std::io::Error::other(t!("err.no_cache_folder")))?.join("proposed"),
    };
    if let Some(up) = base.parent() {
        std::fs::create_dir_all(up)?;
    }
    match crate::fs::private_dir(&base) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e),
    }
    // Only a folder of this user's own, closed to others, never through a link.
    let m = std::fs::symlink_metadata(&base)?;
    if !m.is_dir() {
        return Err(pinned::changed());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        // SAFETY: geteuid has no preconditions.
        if m.uid() != unsafe { libc::geteuid() } || m.mode() & 0o077 != 0 {
            return Err(pinned::changed());
        }
    }
    crate::replace::sweep_in(&base);
    Ok(base)
}

/// Another folder for the copies, for the whole run: the apps' tests, which must not write in
/// the user's own cache. The first call wins.
#[doc(hidden)]
pub fn keep_in(dir: PathBuf) {
    let _ = KEPT_IN.set(dir);
}

static KEPT_IN: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

/// At start: copies kept by runs that ended without tidying (a crash) removed.
pub fn sweep() {
    if let Some(base) = crate::helper::folder().map(|d| d.join("proposed")).filter(|b| b.is_dir()) {
        crate::replace::sweep_in(&base);
    }
}

/// A new file in `dir`, for this user alone, never one that is there.
fn private_file(path: &Path) -> std::io::Result<std::fs::File> {
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    o.open(path)
}

/// A proposal being staged, a chunk at a time.
struct Staging {
    proposal: Proposal,
    seen: Seen,
    old: PathBuf,
    new: PathBuf,
    target: PathBuf,
    dir: PathBuf,
    len: u64,
    at: u64,
    out: Option<Out<std::io::BufWriter<std::fs::File>>>,
    /// File 0 held open at the end of the range replaced: the bytes to skip, then to copy.
    rest: Option<(std::fs::File, u64, u64)>,
}

/// Fetches the proposal's new bytes from `fetch` (the session's `proposed`, at most
/// [`MAX_CHUNK`] a call) and writes the file as it would be after Save into a folder of this
/// run's own, with file 0's other bytes around them for an append or a splice. Refused before
/// anything is fetched when the change cannot be made here. `stop`, set from another thread, ends
/// it between two reads or chunks, with nothing left behind. It copies as much as file 0 holds:
/// never on a thread that draws.
pub fn stage(seen: &Seen, proposal: &Proposal, stop: &AtomicBool, mut fetch: impl FnMut(u64, &mut Vec<u8>) -> Result<(), Error>) -> Result<Staged, String> {
    let mut st = begin(seen, proposal, stop)?;
    let mut buf = Vec::with_capacity(MAX_CHUNK);
    while let Some(at) = st.next() {
        going(stop)?;
        buf.clear();
        fetch(at, &mut buf).map_err(|e| e.to_string())?;
        st.feed(&buf)?;
    }
    st.finish(stop)
}

/// The checks, the folder and file 0's bytes before the change.
fn begin(seen: &Seen, proposal: &Proposal, stop: &AtomicBool) -> Result<Staging, String> {
    let (len, target) = match &proposal.change {
        Change::NewFile(name, len) => {
            if !plain_name(name) {
                return Err(t!("propose.bad_name", "name" => crate::meaning::printable(name)));
            }
            // Inside an archive the user says where at Save: beside the archive by default.
            if let Some(a) = &seen.archived {
                (*len, a.archive.parent().unwrap_or(Path::new(".")).join(name))
            } else {
                let dir = seen.path.parent().unwrap_or(Path::new("."));
                if !may_write_in(dir) {
                    return Err(no("propose.no_write"));
                }
                (*len, dir.join(name))
            }
        }
        Change::Append(len) | Change::Whole(len) => {
            changeable(seen)?;
            folder_writable(seen)?;
            (*len, seen.path.clone())
        }
        Change::Splice(r, len) => {
            let s = changeable(seen)?;
            folder_writable(seen)?;
            if r.start > r.end || r.end > s.size {
                return Err(no("propose.bad_range"));
            }
            (*len, seen.path.clone())
        }
    };
    if len > most(seen.size()) {
        return Err(no("propose.too_big"));
    }
    // The whole new file, kept aside, then (an edit) the file as it was, kept for Undo; the new
    // file once more under its passing name beside the target.
    let whole = match &proposal.change {
        Change::Append(n) => seen.size().saturating_add(*n),
        Change::Splice(r, n) => seen.size() - (r.end - r.start) + n,
        Change::Whole(n) | Change::NewFile(_, n) => *n,
    };
    let kept = if matches!(proposal.change, Change::NewFile(..)) { 0 } else { seen.size() };
    let base = kept_folder().map_err(|_| no("replace.no_keep"))?;
    if !room(&base, whole.saturating_add(kept)) || !room(target.parent().unwrap_or(Path::new(".")), whole) {
        return Err(no("propose.no_room"));
    }
    let dir = crate::replace::keep_dir_in(&base).map_err(|_| no("replace.no_keep"))?;
    let gone = |e: String| {
        crate::replace::release(&dir);
        let _ = std::fs::remove_dir_all(&dir);
        e
    };
    let new = dir.join("new");
    let old = match proposal.change {
        Change::NewFile(..) => dir.join("none"),
        _ => seen.path.clone(),
    };
    let started = (|| {
        if matches!(proposal.change, Change::NewFile(..)) {
            private_file(&old).map_err(|e| e.to_string())?;
        }
        let mut out = Out(std::io::BufWriter::new(private_file(&new).map_err(|e| e.to_string())?));
        let rest = write_before(seen, &proposal.change, &mut out, stop)?;
        Ok((out, rest))
    })();
    match started {
        Ok((out, rest)) => Ok(Staging { proposal: proposal.clone(), seen: seen.clone(), old, new, target, dir, len, at: 0, out: Some(out), rest }),
        Err(e) => Err(gone(e)),
    }
}

impl Staging {
    /// The offset of the next chunk to fetch, or none when every byte has come.
    fn next(&self) -> Option<u64> {
        (self.at < self.len).then_some(self.at)
    }

    /// The chunk fetched at [`next`](Self::next). Each call gives a whole chunk (the last what is
    /// left): less or more, and the session does not give what it proposed (nor ties the app up
    /// a byte at a time).
    fn feed(&mut self, chunk: &[u8]) -> Result<(), String> {
        let want = (self.len - self.at).min(MAX_CHUNK as u64) as usize;
        let r = if chunk.len() != want {
            Err(no("propose.short"))
        } else {
            self.out.as_mut().map_or(Ok(()), |o| o.write_all(chunk).map_err(|e| e.to_string()))
        };
        self.at += chunk.len() as u64;
        r.map_err(|e| self.gone(e))
    }

    /// File 0's bytes after the change, then the file synced and kept.
    fn finish(mut self, stop: &AtomicBool) -> Result<Staged, String> {
        let done = (|| {
            let mut out = self.out.take().ok_or_else(|| no("propose.short"))?;
            if let Some((mut f, skip, rest)) = self.rest.take() {
                let io = |e: std::io::Error| e.to_string();
                std::io::copy(&mut Until((&mut f).take(skip), stop), &mut std::io::sink()).map_err(io)?;
                let n = std::io::copy(&mut Until(f.take(rest), stop), &mut out).map_err(io)?;
                if n != rest {
                    return Err(no("propose.changed"));
                }
            }
            out.flush().map_err(|e| e.to_string())?;
            let f = out.0.into_inner().map_err(|e| e.error().to_string())?;
            f.sync_all().map_err(|e| e.to_string())?;
            going(stop)
        })();
        match done {
            Ok(()) => {
                let dir = std::mem::take(&mut self.dir);
                Ok(Staged { summary: self.proposal.summary.clone(), change: self.proposal.change.clone(), old: self.old.clone(), new: self.new.clone(), target: self.target.clone(), dir, seen: self.seen.clone() })
            }
            Err(e) => Err(self.gone(e)),
        }
    }

    /// What was kept aside removed, `why` passed on.
    fn gone(&mut self, why: String) -> String {
        self.out = None;
        self.rest = None;
        let dir = std::mem::take(&mut self.dir);
        if !dir.as_os_str().is_empty() {
            crate::replace::release(&dir);
            let _ = std::fs::remove_dir_all(&dir);
        }
        why
    }
}

/// A staging left (a fault, Esc, the preview closed) removes what it kept aside.
impl Drop for Staging {
    fn drop(&mut self) {
        self.gone(String::new());
    }
}

/// A staged proposal left without Save or Discard (another one staged over it, the preview
/// closed) removes what it kept aside, as Discard does.
impl Drop for Staged {
    fn drop(&mut self) {
        let dir = std::mem::take(&mut self.dir);
        if !dir.as_os_str().is_empty() {
            crate::replace::release(&dir);
            let _ = std::fs::remove_dir_all(&dir);
        }
    }
}

/// File 0's bytes before the change into `out`; for an append or a splice, file 0 held open at
/// the end of the range replaced, with the bytes to skip and to copy after it.
fn write_before(seen: &Seen, change: &Change, out: &mut impl Write, stop: &AtomicBool) -> Result<Option<(std::fs::File, u64, u64)>, String> {
    let keep = match change {
        Change::Append(_) => Some((seen.size(), seen.size())),
        Change::Splice(r, _) => Some((r.start, r.end)),
        Change::Whole(_) | Change::NewFile(..) => None,
    };
    let Some((before, after)) = keep else { return Ok(None) };
    let s = changeable(seen)?;
    let mut f = seen.open(&s, stop).map_err(|_| no("propose.changed"))?;
    let n = std::io::copy(&mut Until((&mut f).take(before), stop), out).map_err(|e| e.to_string())?;
    if n != before {
        return Err(no("propose.changed"));
    }
    Ok(Some((f, after - before, seen.size() - after)))
}

/// What Save did: the line to say, the file written, and the record that undoes it.
#[derive(Debug)]
pub struct Saved {
    pub said: String,
    pub path: PathBuf,
    pub record: Record,
    /// File 0 as written by this Save, for the session's next proposal (none: unchanged).
    pub seen: Option<Seen>,
}

impl Staged {
    /// The name Compare shows for the right side: the target's, as it would be.
    pub fn name(&self) -> String {
        crate::meaning::printable(&self.target.file_name().unwrap_or_default().to_string_lossy())
    }

    /// Whether this is a new file, not a change to file 0.
    pub fn is_new(&self) -> bool {
        matches!(self.change, Change::NewFile(..))
    }

    /// Save: a new file under a free name, or file 0 replaced while it is exactly as seen. The
    /// copy kept aside goes either way; what failed is said and nothing is half written.
    pub fn save(self) -> Result<Saved, String> {
        self.save_to(&place::Place::Beside, &Arc::default())
    }

    /// The archive file 0 is inside: Save then asks where a new file goes.
    pub fn archived(&self) -> Option<&place::Archived> {
        self.seen.archived.as_ref()
    }

    /// Save, a new file made from a file inside an archive put where the user chose (`to`):
    /// beside the archive, in a folder, or into the archive. Elsewhere `to` is not looked at.
    /// `stop`, set from another thread before the last rename, leaves everything as it was, as
    /// Discard does; after it the save is done.
    pub fn save_to(mut self, to: &place::Place, stop: &Arc<AtomicBool>) -> Result<Saved, String> {
        // A folder as typed: `~` is the home folder; empty or relative is refused, never Beside.
        let typed = |dir: &Path| (!dir.as_os_str().to_string_lossy().trim().is_empty()).then(|| crate::fs::resolve(Path::new(""), &dir.to_string_lossy())).filter(|d| d.is_absolute() && d.is_dir());
        let r = match (&self.seen.archived, to) {
            (Some(_), place::Place::Folder(dir)) => match typed(dir) {
                Some(dir) => self.make_in(&dir, stop),
                None => Err(no("chess.save_folder_bad")),
            },
            (Some(a), place::Place::Inside) if self.is_new() => crate::stop::during(stop, || self.inside(a)),
            _ if self.is_new() => self.make_in(self.target.parent().unwrap_or(Path::new(".")), stop),
            _ => self.replace(stop),
        };
        // The new bytes kept aside are not needed any more; a replace keeps its `was` for Undo.
        let _ = std::fs::remove_file(&self.new);
        let _ = std::fs::remove_file(self.dir.join("none"));
        // A replace that worked keeps its folder, `was` in it, for Undo; otherwise `Drop` removes it.
        if r.is_ok() && !self.is_new() {
            self.dir = PathBuf::new();
        }
        // Stopped: said as Discard is, which it comes to.
        r.map_err(|why| if stop.load(Ordering::Relaxed) { no("propose.discarded") } else { why })
    }

    /// Discard: the copy kept aside goes; nothing else was touched.
    pub fn discard(self) {}

    /// Into the archive file 0 is inside, next to it there (text only): no Undo, as for an
    /// archive's other changes.
    fn inside(&self, a: &place::Archived) -> Result<Saved, String> {
        let bytes = std::fs::read(&self.new).map_err(|e| e.to_string())?;
        let name = self.target.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let made = place::write_new(a, &place::Place::Inside, &name, &bytes)?;
        let said = t!("propose.made", "name" => crate::meaning::printable(&made));
        Ok(Saved { said, path: a.archive.clone(), record: Record::new(Kind::New), seen: None })
    }

    fn make_in(&self, dir: &Path, stop: &AtomicBool) -> Result<Saved, String> {
        let name = self.target.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let mut to = crate::fs::free_name(dir, &name);
        let tmp = crate::fs::beside(&to);
        let io = |e: std::io::Error| e.to_string();
        let written = (|| {
            let mut o = std::fs::OpenOptions::new();
            // Made with the user's own mode for new files (the umask applies).
            o.write(true).create_new(true);
            let f = o.open(&tmp).map_err(io)?;
            let mut out = Out(std::io::BufWriter::new(f));
            std::io::copy(&mut Until(std::fs::File::open(&self.new).map_err(io)?, stop), &mut out).map_err(io)?;
            let f = out.0.into_inner().map_err(|e| e.error().to_string())?;
            f.sync_all().map_err(io)?;
            drop(f);
            // Never over a file that came meanwhile: the next free name then.
            for _ in 0..100 {
                #[cfg(test)]
                pinned::meanwhile("put");
                going(stop)?;
                match crate::fs::put(&tmp, &to) {
                    Ok(()) => return Ok(()),
                    Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => to = crate::fs::free_name(dir, &name),
                    Err(e) => return Err(io(e)),
                }
            }
            Err(no("propose.no_name"))
        })();
        if let Err(e) = written {
            let _ = std::fs::remove_file(&tmp);
            return Err(e);
        }
        let mut record = Record::new(Kind::New);
        record.done(&self.seen.path, &to);
        let said = t!("propose.made", "name" => crate::meaning::printable(&to.file_name().unwrap_or_default().to_string_lossy()));
        Ok(Saved { said, path: to, record, seen: None })
    }

    fn replace(&self, stop: &AtomicBool) -> Result<Saved, String> {
        let io = |e: std::io::Error| e.to_string();
        let place = pinned::place(&self.seen.path).map_err(io)?;
        let seen = self.seen.stat.ok_or_else(|| no("propose.gone"))?;
        // The file as it is, kept for Undo, from one handle checked to be the file the session read.
        let was = self.dir.join("was");
        let (mut f, now) = crate::replace::open_same(&place, &seen.id).map_err(|_| no("propose.changed"))?;
        if !self.seen.still(&now) {
            return Err(no("propose.changed"));
        }
        // An ACL or extended attributes a file written anew would lose: refused, as Replace does.
        #[cfg(unix)]
        if pinned::extra_permissions(&f) {
            return Err(no("pinned.extra"));
        }
        #[cfg(test)]
        pinned::meanwhile("kept");
        let kept = (|| {
            let mut out = Out(std::io::BufWriter::new(private_file(&was)?));
            std::io::copy(&mut Until(&mut f, stop), &mut out)?;
            out.0.into_inner().map_err(|e| e.into_error())?.sync_all()
        })();
        // Closed before the rename: Windows' plain rename refuses a target held open.
        drop(f);
        if let Err(e) = kept {
            let _ = std::fs::remove_file(&was);
            return Err(io(e));
        }
        // Everything that can fail is done before the rename: after it, nothing may say "failed"
        // and take Undo's copy away.
        let hash = |p: &Path| crate::replace::sum_of(&mut Until(std::fs::File::open(p)?, stop));
        let sum = match hash(&self.new) {
            Ok(s) => s,
            Err(e) => {
                let _ = std::fs::remove_file(&was);
                return Err(io(e));
            }
        };
        crate::spill::staging_in(self.seen.path.parent().unwrap_or(Path::new(".")));
        // Its ctime moved by itself: the copy for Undo says what it was, unless the file was written
        // before that was made, over what the session read.
        let content = || if self.seen.still(&place.stat()?) { hash(&was) } else { Err(pinned::changed()) };
        let id = match crate::replace::rewrite_same(&place, &self.seen.path, &now, content, || Ok(In(Until(std::fs::File::open(&self.new)?, stop))), &|| going(stop).map_err(std::io::Error::other)) {
            Ok(id) => id,
            Err(e) => {
                let _ = std::fs::remove_file(&was);
                return Err(if e.to_string() == t!("pinned.changed") { no("propose.changed") } else { io(e) });
            }
        };
        let pin = pinned::Pin { dir: place.dir_id(), file: id, sum: Some(sum.clone()) };
        // What the session reads from now on: the file written, as written; another file there
        // already (written over in this instant) leaves none, so the next Save refuses. One the
        // system would not describe (`Id::untold`) is taken by its content, read whole.
        let told = place.stat().ok().filter(|s| s.kind == Entry::File).and_then(|s| {
            if !id.is_untold() {
                return s.id.same_file(&id).then_some(s);
            }
            // No more read than Save wrote, and the file kept as the handle read has it.
            let len = std::fs::metadata(&self.new).ok().map(|m| m.len()).filter(|&l| l == s.size)?;
            let (f, at) = crate::replace::open_same(&place, &s.id).ok()?;
            (at.size == len && crate::replace::sum_of(&mut std::io::Read::take(f, len + 1)).is_ok_and(|h| h == sum)).then_some(at)
        });
        let seen = told.map(|s| Seen { path: self.seen.path.clone(), stat: Some(s), archived: None, sum: Some(sum) });
        let mut record = Record::new(Kind::Edit);
        record.done_pinned(&was, &self.seen.path, pin, now.id);
        let said = t!("propose.saved", "name" => crate::meaning::printable(&self.seen.path.file_name().unwrap_or_default().to_string_lossy()));
        Ok(Saved { said, path: self.seen.path.clone(), record, seen: Some(seen.unwrap_or(Seen { path: self.seen.path.clone(), stat: None, archived: None, sum: None })) })
    }
}

#[cfg(test)]
mod tests;
