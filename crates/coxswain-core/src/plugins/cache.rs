//! Compiled plugins kept per Coxswain version (#1201): Cranelift's code for a component, made
//! once (at install, or at first use when it is missing) in a child process stopped on a
//! deadline and held to a memory limit, and loaded from the cache folder after that.
//!
//! wasmtime's `deserialize` runs whatever machine code it is given. The boundary is the user's
//! own: the cache folder is trusted as theirs, so it must be theirs alone (on Unix owned by this
//! user, writable by nobody else, reached without following a link; files in it owned by this
//! user, writable by nobody else, with one name only). A file is taken only when its header
//! (mark, the full key, the body's length and SHA-256) matches in full before wasmtime sees a
//! byte: a check against damage and mix-ups, not an authentication. Someone who can write as
//! this user can write a valid file, as they could change the app itself.
//!
//! The key covers the plugin's SHA-256, Coxswain's version and the engine's settings, so
//! another plugin, another version or another engine never meets the file. A file that fails
//! the checks is deleted and compiled again. Files are written to a temporary name and renamed;
//! the folder is capped, the least recently used going first.

use super::Error;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime};

/// The hidden argument the apps start themselves with to compile one plugin: the `.wasm` on
/// stdin, the key it must have in `KEY`; the child writes its cache file, which the parent then
/// checks like any other.
pub const ARG: &str = "--plugin-compile";
/// The child's exit status for a failure that may pass: EX_TEMPFAIL, which no C runtime's
/// `abort` uses (3 is MSVC's).
const AGAIN: i32 = 75;
const KEY: &str = "COXSWAIN_PLUGIN_KEY";
const MAGIC: &[u8; 8] = b"CXPLGC01";
const HEADER: usize = 8 + 32 + 8 + 32;
/// One compiled plugin at most, and the folder at most: the least recently used go past it.
const MAX_FILE: u64 = 256 * 1024 * 1024;
pub const MAX_FOLDER: u64 = 1024 * 1024 * 1024;
/// The child's address space. Measured (#1216, 8 threads): componentize-py's component peaks
/// at 0.5 GB, componentize-js's at 0.6 GB, sixteen functions at `wasm::screen`'s caps at 1.1 GB.
pub const CHILD_MEMORY: u64 = 4 * 1024 * 1024 * 1024;
/// The child's compiling threads at most, so its memory per thread is known.
pub const CHILD_THREADS: usize = 8;
/// Temporary files and locks a stopped run left are deleted after this.
const STALE: Duration = Duration::from_secs(24 * 3600);
const SUFFIX: &str = ".cwasm";

/// How long the child may compile: 60 s with four cores or more, longer with fewer, since
/// Cranelift runs on every core (240 s on one).
pub fn deadline() -> Duration {
    let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
    Duration::from_secs(60 * 4 / cores.clamp(1, 4) as u64)
}

/// Where compiled plugins are kept: the cache folder's `plugins/` (Disk use lists it).
pub fn folder() -> Option<PathBuf> {
    crate::helper::folder().map(|d| d.join("plugins"))
}

/// The cache folder that could not be used at the last load, and why: for the notice. None once
/// it can be again.
pub static UNUSABLE: Mutex<Option<(PathBuf, String)>> = Mutex::new(None);

pub(super) fn unusable(why: Option<(PathBuf, String)>) {
    *UNUSABLE.lock().unwrap_or_else(|e| e.into_inner()) = why;
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// What a compiled plugin is for: this plugin, this Coxswain, this engine.
#[derive(Clone)]
pub(super) struct Key {
    wasm: [u8; 32],
    /// This Coxswain and engine, whatever the plugin.
    build: [u8; 32],
    full: [u8; 32],
}

impl Key {
    pub(super) fn new(engine: &wasmtime::Engine, wasm: &[u8]) -> Key {
        Key::of(engine, wasm, crate::update::VERSION)
    }

    fn of(engine: &wasmtime::Engine, wasm: &[u8], version: &str) -> Key {
        use std::hash::{Hash, Hasher};
        let mut h = std::hash::DefaultHasher::new();
        engine.precompile_compatibility_hash().hash(&mut h);
        let plugin: [u8; 32] = Sha256::digest(wasm).into();
        let mut k = Sha256::new();
        k.update(b"coxswain plugin cache\0");
        k.update(version.as_bytes());
        k.update(b"\0");
        k.update(h.finish().to_le_bytes());
        let build: [u8; 32] = k.clone().finalize().into();
        k.update(plugin);
        Key {
            wasm: plugin,
            build,
            full: k.finalize().into(),
        }
    }

    /// The file's name: the plugin's hash first, so removing a plugin finds its files; then the
    /// build's, so another Coxswain's files are told apart (`trim`).
    fn name(&self) -> String {
        format!("{}-{}-{}{SUFFIX}", hex(&self.wasm), hex(&self.build[..8]), hex(&self.full[..16]))
    }
}

/// The cache folder, held open and checked to be the user's alone.
pub(super) struct Dir {
    path: PathBuf,
    #[cfg(unix)]
    fd: std::os::fd::OwnedFd,
    /// Held open, without sharing deletion, so the folder cannot be renamed away or replaced by
    /// a junction while it is used (Windows opens its files by path).
    #[cfg(not(unix))]
    _held: File,
}

#[cfg(unix)]
mod sys {
    use std::ffi::CString;
    use std::fs::File;
    use std::io;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::ffi::OsStrExt;
    use std::path::Path;

    fn c(s: &str) -> io::Result<CString> {
        CString::new(s).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))
    }

    fn stat(fd: i32) -> io::Result<libc::stat> {
        let mut st: libc::stat = unsafe { std::mem::zeroed() };
        // SAFETY: fstat writes the struct it is given, for a descriptor we hold open.
        if unsafe { libc::fstat(fd, &mut st) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(st)
    }

    /// Owned by this user and writable by nobody else.
    fn alone(st: &libc::stat) -> bool {
        // SAFETY: geteuid has no preconditions.
        st.st_uid == unsafe { libc::geteuid() } && st.st_mode & 0o022 == 0
    }

    fn not_alone(what: &str) -> io::Error {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("{what} is not this user's alone"),
        )
    }

    pub fn open_dir(path: &Path) -> io::Result<OwnedFd> {
        let fd = open_dir_any(path)?;
        if !alone(&stat(fd.as_raw_fd())?) {
            return Err(not_alone(&path.display().to_string()));
        }
        Ok(fd)
    }

    /// The folder at `path`, never through a link, whoever owns it.
    pub fn open_dir_any(path: &Path) -> io::Result<OwnedFd> {
        let p = CString::new(path.as_os_str().as_bytes())
            .map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
        // SAFETY: a NUL-terminated path; the descriptor is owned below.
        let fd = unsafe {
            libc::open(
                p.as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: a descriptor just opened and owned by nobody else.
        Ok(unsafe { OwnedFd::from_raw_fd(fd) })
    }

    fn at(dir: &OwnedFd, name: &str, flags: i32, mode: libc::mode_t) -> io::Result<File> {
        let n = c(name)?;
        // SAFETY: a NUL-terminated name relative to a folder we hold open.
        let fd = unsafe {
            libc::openat(
                dir.as_raw_fd(),
                n.as_ptr(),
                flags | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                libc::c_uint::from(mode),
            )
        };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: a descriptor just opened and owned by nobody else.
        Ok(unsafe { File::from_raw_fd(fd) })
    }

    /// A plain file of this user's alone, with one name, opened to read.
    pub fn open_file(dir: &OwnedFd, name: &str) -> io::Result<File> {
        let f = at(dir, name, libc::O_RDONLY | libc::O_NONBLOCK, 0)?;
        let st = stat(f.as_raw_fd())?;
        if st.st_mode & libc::S_IFMT != libc::S_IFREG || st.st_nlink != 1 || !alone(&st) {
            return Err(not_alone(name));
        }
        Ok(f)
    }

    /// A new file only this user can read, created through the folder's handle.
    pub fn create(dir: &OwnedFd, name: &str) -> io::Result<File> {
        at(
            dir,
            name,
            libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL,
            0o600,
        )
    }

    /// A lock file (created when missing), opened through the folder's handle.
    pub fn lock_file(dir: &OwnedFd, name: &str) -> io::Result<File> {
        at(dir, name, libc::O_RDWR | libc::O_CREAT, 0o600)
    }

    pub fn rename(dir: &OwnedFd, from: &str, to: &str) -> io::Result<()> {
        let (f, t) = (c(from)?, c(to)?);
        // SAFETY: NUL-terminated names relative to a folder we hold open.
        if unsafe { libc::renameat(dir.as_raw_fd(), f.as_ptr(), dir.as_raw_fd(), t.as_ptr()) } != 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    pub fn remove(dir: &OwnedFd, name: &str) -> io::Result<()> {
        let n = c(name)?;
        // SAFETY: a NUL-terminated name relative to a folder we hold open.
        if unsafe { libc::unlinkat(dir.as_raw_fd(), n.as_ptr(), 0) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
}

#[cfg(not(unix))]
mod sys {
    use std::fs::{File, OpenOptions};
    use std::io;
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    use std::path::Path;

    const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    const GENERIC_READ: u32 = 0x8000_0000;
    const FILE_WRITE_ATTRIBUTES: u32 = 0x100;

    fn plain(f: &File, what: &str, dir: bool) -> io::Result<()> {
        let m = f.metadata()?;
        if m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 || m.is_dir() != dir {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("{what} is a link or not what it should be"),
            ));
        }
        Ok(())
    }

    const FILE_SHARE_READ: u32 = 1;
    const FILE_SHARE_WRITE: u32 = 2;

    /// The folder, opened without following a link (a junction or a symbolic link) and held
    /// so that it cannot be renamed or deleted while open.
    pub fn open_dir(path: &Path) -> io::Result<File> {
        let f = OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS)
            .open(path)?;
        plain(&f, &path.display().to_string(), true)?;
        Ok(f)
    }

    pub fn open_file(path: &Path) -> io::Result<File> {
        let f = OpenOptions::new()
            .access_mode(GENERIC_READ | FILE_WRITE_ATTRIBUTES)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)?;
        plain(&f, &path.display().to_string(), false)?;
        Ok(f)
    }
}

impl Dir {
    /// The folder at `path`, made (only this user may enter it) when `create`.
    pub(super) fn open(path: &Path, create: bool) -> std::io::Result<Dir> {
        if create {
            let mut b = std::fs::DirBuilder::new();
            b.recursive(true);
            #[cfg(unix)]
            std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
            b.create(path)?;
        }
        #[cfg(unix)]
        return Ok(Dir {
            path: path.to_path_buf(),
            fd: sys::open_dir(path)?,
        });
        #[cfg(not(unix))]
        Ok(Dir {
            _held: sys::open_dir(path)?,
            path: path.to_path_buf(),
        })
    }

    fn open_file(&self, name: &str) -> std::io::Result<File> {
        #[cfg(unix)]
        return sys::open_file(&self.fd, name);
        #[cfg(not(unix))]
        sys::open_file(&self.path.join(name))
    }

    fn create(&self, name: &str) -> std::io::Result<File> {
        #[cfg(unix)]
        return sys::create(&self.fd, name);
        #[cfg(not(unix))]
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(self.path.join(name))
    }

    fn lock_file(&self, name: &str) -> std::io::Result<File> {
        #[cfg(unix)]
        return sys::lock_file(&self.fd, name);
        #[cfg(not(unix))]
        std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(self.path.join(name))
    }

    fn rename(&self, from: &str, to: &str) -> std::io::Result<()> {
        #[cfg(unix)]
        return sys::rename(&self.fd, from, to);
        #[cfg(not(unix))]
        std::fs::rename(self.path.join(from), self.path.join(to))
    }

    fn remove(&self, name: &str) {
        #[cfg(unix)]
        let _ = sys::remove(&self.fd, name);
        #[cfg(not(unix))]
        let _ = std::fs::remove_file(self.path.join(name));
    }

    /// Each entry's name, size, last change and whether it is a plain file (links are not).
    fn entries(&self) -> Vec<(String, u64, SystemTime, bool)> {
        std::fs::read_dir(&self.path)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| {
                // Of the entry itself, never of what a link points at.
                let m = e.metadata().ok()?;
                Some((
                    e.file_name().to_string_lossy().into_owned(),
                    m.len(),
                    m.modified().unwrap_or(SystemTime::UNIX_EPOCH),
                    m.is_file(),
                ))
            })
            .collect()
    }
}

/// The compiled code for `key`, when the file is whole and of this user's alone; a file that
/// fails a check is deleted, one that cannot be opened or read now is left alone. A file taken
/// is marked used now, so the cap takes the least recently used first.
pub(super) fn read(dir: &Dir, key: &Key) -> Option<Vec<u8>> {
    let name = key.name();
    let f = match dir.open_file(&name) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::InvalidData => {
            dir.remove(&name);
            return None;
        }
        Err(_) => return None,
    };
    let len = f.metadata().ok()?.len();
    if !(HEADER as u64..=MAX_FILE).contains(&len) {
        dir.remove(&name);
        return None;
    }
    let mut all = Vec::new();
    (&f).take(MAX_FILE + 1).read_to_end(&mut all).ok()?;
    let whole = all.len() >= HEADER && {
        let (head, body) = all.split_at(HEADER);
        let digest: [u8; 32] = Sha256::digest(body).into();
        head[..8] == MAGIC[..]
            && head[8..40] == key.full
            && head[40..48] == (body.len() as u64).to_le_bytes()
            && head[48..80] == digest
    };
    if !whole {
        dir.remove(&name);
        return None;
    }
    let _ = f.set_modified(SystemTime::now());
    all.drain(..HEADER);
    Some(all)
}

/// Writes `body` for `key`: to a temporary name only this user can read, on the disk, then
/// renamed; then the folder is brought back under its cap.
pub(super) fn write(dir: &Dir, key: &Key, body: &[u8]) -> std::io::Result<()> {
    write_capped(dir, key, body, MAX_FOLDER)
}

fn write_capped(dir: &Dir, key: &Key, body: &[u8], cap: u64) -> std::io::Result<()> {
    if body.len() as u64 > MAX_FILE - HEADER as u64 {
        return Err(std::io::Error::other(
            "the compiled plugin is too large to keep",
        ));
    }
    let tmp = format!(
        ".tmp-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos())
    );
    let done = (|| {
        let mut f = dir.create(&tmp)?;
        f.write_all(MAGIC)?;
        f.write_all(&key.full)?;
        f.write_all(&(body.len() as u64).to_le_bytes())?;
        f.write_all(&Sha256::digest(body))?;
        f.write_all(body)?;
        f.sync_all()?;
        drop(f);
        dir.rename(&tmp, &key.name())
    })();
    if done.is_err() {
        dir.remove(&tmp);
    }
    done?;
    trim(dir, cap, &key.name());
    Ok(())
}

/// The build part of a compiled plugin's file name (`Key::name`).
fn build_of(name: &str) -> Option<&str> {
    name.split('-').nth(1)
}

/// Deletes the least recently used compiled plugins until the folder holds at most `cap` bytes,
/// counting temporary files too, never `keep`; and temporary files and locks older than a day,
/// and code another build of Coxswain compiled (an older version's) unused for a day.
fn trim(dir: &Dir, cap: u64, keep: &str) {
    let mut total = 0;
    let mut files = Vec::new();
    for (name, len, when, plain) in dir.entries() {
        let stale = when.elapsed().is_ok_and(|a| a > STALE);
        if !plain {
            continue;
        }
        if name.starts_with(".tmp-") {
            if stale {
                dir.remove(&name);
            } else {
                total += len;
            }
        } else if name.ends_with(".lock") {
            // A lock somebody holds is never swept, however old.
            if stale && dir.lock_file(&name).is_ok_and(|f| f.try_lock().is_ok()) {
                dir.remove(&name);
            } else {
                total += len;
            }
        } else if name.ends_with(SUFFIX) {
            if stale && build_of(&name) != build_of(keep) {
                dir.remove(&name);
                continue;
            }
            total += len;
            if name != keep {
                files.push((when, len, name));
            }
        }
    }
    files.sort();
    for (_, len, name) in files {
        if total <= cap {
            break;
        }
        dir.remove(&name);
        total -= len;
    }
}

/// Deletes every compiled copy of the plugin whose `.wasm` is `wasm`, and their locks (its
/// removal, or an install declined).
pub fn forget(wasm: &[u8]) {
    if let Some(f) = folder() {
        forget_in(&f, wasm);
    }
}

fn forget_in(folder: &Path, wasm: &[u8]) {
    let prefix = format!("{}-", hex(&Sha256::digest(wasm)));
    let Ok(dir) = Dir::open(folder, false) else {
        // A folder others may write (#1335) still loses what this plugin left there before: only
        // plain files by its own names, removed through the folder opened without following a
        // link, the folder itself not one either (#1528). Elsewhere (Windows: a link or a folder
        // that cannot be opened) nothing is touched.
        #[cfg(unix)]
        if let Ok(fd) = sys::open_dir_any(folder) {
            for e in std::fs::read_dir(folder).into_iter().flatten().flatten() {
                let name = e.file_name().to_string_lossy().into_owned();
                if name.starts_with(&prefix) && e.file_type().is_ok_and(|t| t.is_file()) {
                    let _ = sys::remove(&fd, &name);
                }
            }
        }
        return;
    };
    for (name, ..) in dir.entries() {
        if name.starts_with(&prefix) {
            dir.remove(&name);
        }
    }
}

/// The folder swept as a write sweeps it (`trim`), at each load: another build's code goes a
/// day after it was last used, though this one compiles nothing new.
pub(super) fn sweep(dir: &Dir, key: &Key) {
    trim(dir, MAX_FOLDER, &key.name());
}

/// Whether the lock `lock` took for `key` is still in the folder: `forget` (the plugin removed)
/// deletes it, held or not, so a compile it held finds that out and drops what it wrote.
pub(super) fn still_locked(dir: &Dir, key: &Key) -> bool {
    let lock = format!("{}.lock", key.name());
    dir.entries().iter().any(|(n, ..)| *n == lock)
}

/// Deletes the cache file for `key` (one wasmtime refused).
pub(super) fn drop_file(dir: &Dir, key: &Key) {
    dir.remove(&key.name());
}

/// Held while `key` is compiled, so two loads start one child: the second waits (asking again,
/// never blocking, so a network file system cannot hang it) until the first is done or the
/// compile's deadline has passed, then finds the file. None when no lock can be had in that time
/// (it is compiled without one). A lock taken is marked used now.
pub(super) fn lock(dir: &Dir, key: &Key) -> Option<File> {
    let f = dir.lock_file(&format!("{}.lock", key.name())).ok()?;
    let started = Instant::now();
    let wait = deadline() + Duration::from_secs(5);
    loop {
        match f.try_lock() {
            Ok(()) => break,
            Err(std::fs::TryLockError::WouldBlock) if started.elapsed() < wait => {
                std::thread::sleep(Duration::from_millis(50))
            }
            Err(_) => return None,
        }
    }
    let _ = f.set_modified(SystemTime::now());
    Some(f)
}

/// Releases the lock of a key whose compile failed. One that stays failed (not tried again in
/// this run) has its lock file removed too; one that may pass (`again`) keeps it, as another
/// load may be waiting on it (`trim` sweeps old locks).
pub(super) fn unlock_failed(dir: &Dir, key: &Key, lock: Option<File>, again: bool) {
    drop(lock);
    if !again {
        dir.remove(&format!("{}.lock", key.name()));
    }
}

/// Keys whose compile failed in this run: not tried again until the next. A failure that may
/// pass (`Error::Again`) is not kept here.
static FAILED: OnceLock<Mutex<HashMap<[u8; 32], Error>>> = OnceLock::new();

pub(super) fn failed(key: &Key) -> Option<Error> {
    FAILED.get()?.lock().ok()?.get(&key.full).cloned()
}

pub(super) fn note_failed(key: &Key, e: &Error) {
    if let Ok(mut m) = FAILED.get_or_init(Default::default).lock() {
        m.insert(key.full, e.clone());
    }
}

/// How the apps start a compile: themselves, with `ARG`. None in a program that has not
/// registered (a test, a library user): it compiles in its own process, under the tighter caps
/// (`wasm::IN_PROCESS`).
static COMPILER: OnceLock<PathBuf> = OnceLock::new();

/// At the start of each app's `main`: when started with `ARG`, compiles and exits; otherwise
/// makes this program the one that compiles.
pub fn start() {
    if std::env::args_os().nth(1).is_some_and(|a| a == ARG) {
        std::process::exit(child());
    }
    if let Ok(exe) = std::env::current_exe() {
        let _ = COMPILER.set(exe);
    }
}

/// The child's own limits, set before it reads a byte: an address space of `CHILD_MEMORY`
/// (`limit_process`), no core file. Its compiling threads are at most `CHILD_THREADS`.
fn limit_child() {
    limit_process(CHILD_MEMORY, None);
    let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
    let _ = rayon::ThreadPoolBuilder::new()
        .num_threads(cores.min(CHILD_THREADS))
        .build_global();
}

/// This process's memory held to `bytes`, and no core file: its address space on Unix (enforced
/// on Linux, the BSDs and illumos; macOS does not enforce it, so a parent watches the child's
/// footprint with `resident`), a job of its own on Windows. With `cpu`, its processor time too
/// (user time on Windows), against a child its parent can no longer stop. False when a limit
/// could not be set.
pub(super) fn limit_process(bytes: u64, cpu: Option<Duration>) -> bool {
    #[cfg(unix)]
    {
        let set = |what, n: u64| {
            let r = libc::rlimit {
                rlim_cur: n as libc::rlim_t,
                rlim_max: n as libc::rlim_t,
            };
            // SAFETY: setrlimit reads the struct it is given.
            unsafe { libc::setrlimit(what, &r) == 0 }
        };
        set(libc::RLIMIT_CORE, 0);
        // macOS may refuse an address space it would not enforce anyway: there the parent's
        // watch on the footprint is the cap.
        let space = set(libc::RLIMIT_AS, bytes) || cfg!(target_os = "macos");
        space && cpu.is_none_or(|t| set(libc::RLIMIT_CPU, t.as_secs().max(1)))
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::JobObjects::{
            AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_PROCESS_MEMORY,
            JOB_OBJECT_LIMIT_PROCESS_TIME, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
            JobObjectExtendedLimitInformation, SetInformationJobObject,
        };
        use windows_sys::Win32::System::Threading::GetCurrentProcess;
        // SAFETY: a job of our own, its limit struct zeroed then filled, for this process; the
        // job's handle stays open for the life of the process, as the limit must.
        unsafe {
            let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            if job.is_null() {
                return false;
            }
            let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_PROCESS_MEMORY;
            info.ProcessMemoryLimit = bytes as usize;
            if let Some(t) = cpu {
                info.BasicLimitInformation.LimitFlags |= JOB_OBJECT_LIMIT_PROCESS_TIME;
                // In 100-nanosecond units.
                info.BasicLimitInformation.PerProcessUserTimeLimit = (t.as_nanos() / 100) as i64;
            }
            SetInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                (&raw const info).cast(),
                std::mem::size_of_val(&info) as u32,
            ) != 0
                && AssignProcessToJobObject(job, GetCurrentProcess()) != 0
        }
    }
}

/// The child: reads the `.wasm` from stdin, compiles it under the child's caps and writes its
/// cache file. Exit 0 when written; 1 with the reason on stderr.
pub(super) fn child() -> i32 {
    use std::io::IsTerminal;
    if std::io::stdin().is_terminal() {
        eprintln!("{ARG} is for Coxswain itself: it reads a plugin on its standard input");
        return 2;
    }
    limit_child();
    let mut wasm = Vec::new();
    let got = std::io::stdin()
        .take(super::wasm::CHILD.wasm_bytes as u64 + 1)
        .read_to_end(&mut wasm)
        .map_err(|e| Error::Again(format!("the plugin could not be read: {e}")))
        .and_then(|_| {
            // The app that started this is another version (updated in place while it ran):
            // refused before any work.
            let key = Key::new(&super::wasm::engine_with(true)?, &wasm);
            if std::env::var(KEY).ok().as_deref() != Some(hex(&key.full).as_str()) {
                return Err(Error::Again(
                    "Coxswain was updated while it ran: start it again".into(),
                ));
            }
            let (_, body) = super::wasm::compile(&wasm, &super::wasm::CHILD)?;
            // Too large is so every time; a folder or a write that fails may pass.
            if body.len() as u64 > MAX_FILE - HEADER as u64 {
                return Err(Error::Load("the compiled plugin is too large to keep".into()));
            }
            let kept = |e: std::io::Error| Error::Again(format!("the compiled plugin cannot be kept: {e}"));
            let dir = folder()
                .ok_or_else(|| Error::Load("no cache folder".into()))
                .and_then(|f| Dir::open(&f, true).map_err(kept))?;
            write(&dir, &key, &body).map_err(kept)
        });
    match got {
        Ok(()) => 0,
        Err(e) => {
            // The parent says *cannot be loaded* itself. Exit `AGAIN`: a failure that may pass
            // (this run is another version, the cache could not be written), tried again later.
            match e {
                Error::Load(m) => eprintln!("{m}"),
                Error::Again(m) => {
                    eprintln!("{m}");
                    return AGAIN;
                }
                e => eprintln!("{e}"),
            }
            1
        }
    }
}

/// Compiles `wasm` in a child process into `dir`, stopping it (by its own PID) past
/// `deadline`. None when this program registered no compiler: the caller compiles in its own.
pub(super) fn compile_in_child(dir: &Dir, key: &Key, wasm: &[u8]) -> Option<Result<(), Error>> {
    let exe = COMPILER.get()?;
    let mut c = Command::new(exe);
    c.arg(ARG);
    let limit = deadline();
    Some(run_child(c, dir, key, wasm, limit, &|_, waited| {
        waited < limit
    }))
}

/// `compile_in_child` with the child's command given, waited for while `keep_waiting(its PID,
/// time waited)` (the deadline, which its message names). The environment is passed untouched,
/// so an AppImage's child finds its libraries as the app did.
pub(super) fn run_child(
    mut c: Command,
    dir: &Dir,
    key: &Key,
    wasm: &[u8],
    deadline: Duration,
    keep_waiting: &dyn Fn(u32, Duration) -> bool,
) -> Result<(), Error> {
    c.env(KEY, hex(&key.full))
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    // CREATE_NO_WINDOW: the desktop app's child flashes no console.
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut c, 0x0800_0000);
    let cannot = |e: std::io::Error| Error::Again(format!("the compiler cannot be started: {e}"));
    let mut child = c.spawn().map_err(cannot)?;
    let pid = child.id();
    let (Some(mut stdin), Some(mut stderr)) = (child.stdin.take(), child.stderr.take()) else {
        let _ = child.kill();
        let _ = child.wait();
        return Err(Error::Again("the compiler cannot be started".into()));
    };
    let wasm = wasm.to_vec();
    // A child that stops reading cannot hold the write: it runs on a thread of its own.
    let feeder = std::thread::spawn(move || {
        let _ = stdin.write_all(&wasm);
    });
    let said = std::thread::spawn(move || {
        let mut s = Vec::new();
        let _ = (&mut stderr).take(4096).read_to_end(&mut s);
        // The rest is read and dropped, so the child never blocks on a full pipe.
        let _ = std::io::copy(&mut stderr, &mut std::io::sink());
        String::from_utf8_lossy(&s).into_owned()
    });
    let started = Instant::now();
    // macOS does not enforce the child's address space: its footprint is watched here.
    let over = |_pid: u32| {
        #[cfg(target_os = "macos")]
        return past(resident(_pid), CHILD_MEMORY);
        #[cfg(not(target_os = "macos"))]
        false
    };
    let mut too_large;
    let status = loop {
        too_large = over(pid);
        match child.try_wait() {
            Ok(Some(s)) => break Some(s),
            Ok(None) if !too_large && keep_waiting(pid, started.elapsed()) => {
                std::thread::sleep(Duration::from_millis(20))
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
        }
    };
    let _ = feeder.join();
    let said = said.join().unwrap_or_default();
    if !status.is_some_and(|s| s.success()) {
        // What a stopped child was writing.
        let prefix = format!(".tmp-{pid}-");
        for (name, ..) in dir.entries() {
            if name.starts_with(&prefix) {
                dir.remove(&name);
            }
        }
    }
    match status {
        None if too_large => Err(Error::Load(format!(
            "compiling took more than {} GiB",
            CHILD_MEMORY >> 30
        ))),
        None => Err(Error::Again(format!(
            "compiling took longer than {} s",
            deadline.as_secs()
        ))),
        Some(s) if s.success() => Ok(()),
        Some(s) => {
            // The child says why it gives up. One that ended with an exit code and no word did not
            // (Task Manager ends a program with code 1, the child's own): may pass (#1338).
            // Twice in a run is no passing fault: it is not tried a third time (#1528).
            let mute = said.trim().is_empty() && s.code().is_some() && first_mute(key);
            let said = super::content::plain_error(
                said.lines()
                    .next()
                    .unwrap_or("the compiler stopped (out of memory?)"),
            );
            // Stopped from outside (the system short of memory, a user): may pass. The child's
            // own memory limit ends it with an abort and a message instead.
            #[cfg(unix)]
            let killed = matches!(
                std::os::unix::process::ExitStatusExt::signal(&s),
                Some(libc::SIGKILL | libc::SIGTERM)
            );
            #[cfg(not(unix))]
            let killed = false;
            Err(if killed || mute || s.code() == Some(AGAIN) { Error::Again(said) } else { Error::Load(said) })
        }
    }
}

/// Whether a child whose footprint is `footprint` is past `cap`, where watching it is the cap
/// (macOS): a footprint that cannot be read counts as past, so the watch never fails open. Read
/// before the child's exit is looked at, so one that has just ended keeps its own status.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(super) fn past(footprint: Option<u64>, cap: u64) -> bool {
    footprint.is_none_or(|r| r > cap)
}

/// Keys whose compile child ended without a word in this run.
static MUTE: Mutex<Vec<[u8; 32]>> = Mutex::new(Vec::new());

/// Whether this is the first time in this run that `key`'s compile ended without a word.
fn first_mute(key: &Key) -> bool {
    let mut m = MUTE.lock().unwrap_or_else(|e| e.into_inner());
    let first = !m.contains(&key.full);
    if first {
        m.push(key.full);
    }
    first
}

/// A process's physical footprint in bytes, compressed memory included (macOS).
#[cfg(target_os = "macos")]
pub(super) fn resident(pid: u32) -> Option<u64> {
    let mut info: libc::rusage_info_v2 = unsafe { std::mem::zeroed() };
    // SAFETY: proc_pid_rusage writes a `rusage_info_v2` for `RUSAGE_INFO_V2` into the struct it
    // is given.
    let got = unsafe {
        libc::proc_pid_rusage(
            pid as libc::c_int,
            libc::RUSAGE_INFO_V2,
            (&raw mut info).cast(),
        )
    };
    (got == 0).then_some(info.ri_phys_footprint)
}

#[cfg(test)]
mod tests;
