//! Windows: every program is started by `CreateProcessW` itself, suspended, with the three pipes
//! as the only handles it inherits (`PROC_THREAD_ATTRIBUTE_HANDLE_LIST`), and resumed only once
//! its job holds it (its memory, and the end of all it started when Coxswain lets it go). An
//! untrusted program also runs in an AppContainer of its own with no capabilities (no network,
//! none of the user's files: only what grants an AppContainer access, its own folder among
//! them), and its job allows one process, so it starts none.

use std::ffi::OsStr;
use std::io;
use std::os::windows::ffi::OsStrExt as _;
use std::os::windows::io::{AsRawHandle as _, FromRawHandle as _, OwnedHandle};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::process::ExitStatus;
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, HANDLE_FLAG_INHERIT, LocalFree, SetHandleInformation, WAIT_OBJECT_0};
use windows_sys::Win32::Security::{PSID, SECURITY_ATTRIBUTES, SECURITY_CAPABILITIES};
use windows_sys::Win32::System::JobObjects::*;
use windows_sys::Win32::System::Threading::*;

/// A job holding the program to its limits, which stops it (and anything it started) when
/// Coxswain closes the job's handle (`Child`'s drop) or ends.
struct Job(HANDLE);

// SAFETY: a kernel handle, usable from any thread.
unsafe impl Send for Job {}
unsafe impl Sync for Job {}

impl Drop for Job {
    fn drop(&mut self) {
        // SAFETY: the job's own handle, closed once.
        unsafe { CloseHandle(self.0) };
    }
}

/// A started program, as `std::process::Child` is one elsewhere.
pub(crate) struct Child {
    process: OwnedHandle,
    pid: u32,
    job: Arc<Job>,
    /// The copy it runs from, held while it runs (sandboxed), or until its job is stopped by
    /// `stop_all`, which then lets go of it.
    _copy: Held,
}

impl Child {
    pub(crate) fn id(&self) -> u32 {
        self.pid
    }

    /// Stopped by its own handle, and anything it started with it, as its job holds them all
    /// (one that has ended already is left as it is).
    pub(crate) fn kill(&mut self) -> io::Result<()> {
        // SAFETY: our own job's and process's handles.
        unsafe { TerminateJobObject(self.job.0, 1) };
        // SAFETY: as above.
        if unsafe { TerminateProcess(self.process.as_raw_handle(), 1) } == 0 && self.try_wait()?.is_none() {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    pub(crate) fn wait(&mut self) -> io::Result<ExitStatus> {
        // SAFETY: our own process handle.
        unsafe { WaitForSingleObject(self.process.as_raw_handle(), INFINITE) };
        self.status()
    }

    pub(crate) fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        // SAFETY: our own process handle; a wait of no time.
        if unsafe { WaitForSingleObject(self.process.as_raw_handle(), 0) } == WAIT_OBJECT_0 { self.status().map(Some) } else { Ok(None) }
    }

    /// The processor time it has taken.
    pub(crate) fn cpu(&self) -> Option<std::time::Duration> {
        let mut t = [windows_sys::Win32::Foundation::FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 }; 4];
        let [made, ended, kernel, user] = &mut t;
        // SAFETY: our own process handle, and places for the four times.
        if unsafe { windows_sys::Win32::System::Threading::GetProcessTimes(self.process.as_raw_handle(), made, ended, kernel, user) } == 0 {
            return None;
        }
        // In 100-nanosecond units.
        let time = |t: &windows_sys::Win32::Foundation::FILETIME| u64::from(t.dwHighDateTime) << 32 | u64::from(t.dwLowDateTime);
        Some(std::time::Duration::from_nanos((time(&t[2]) + time(&t[3])).saturating_mul(100)))
    }

    fn status(&self) -> io::Result<ExitStatus> {
        let mut code = 0u32;
        // SAFETY: our own process handle, and a place for the code.
        if unsafe { GetExitCodeProcess(self.process.as_raw_handle(), &mut code) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(std::os::windows::process::ExitStatusExt::from_raw(code))
    }
}

/// A program started: it, and Coxswain's ends of its stdin, stdout and stderr.
pub(crate) struct Spawned {
    pub(crate) child: Child,
    pub(crate) stdin: std::fs::File,
    pub(crate) stdout: std::fs::File,
    pub(crate) stderr: std::fs::File,
}

fn wide(s: &OsStr) -> Vec<u16> {
    s.encode_wide().chain([0]).collect()
}

/// A pipe: (read end, write end), the end the child gets inheritable, the other not.
fn pipe(child_reads: bool) -> io::Result<(OwnedHandle, OwnedHandle)> {
    let sa = SECURITY_ATTRIBUTES { nLength: size_of::<SECURITY_ATTRIBUTES>() as u32, lpSecurityDescriptor: std::ptr::null_mut(), bInheritHandle: 1 };
    let (mut r, mut w): (HANDLE, HANDLE) = (std::ptr::null_mut(), std::ptr::null_mut());
    // SAFETY: two places for the handles, and our attributes.
    if unsafe { windows_sys::Win32::System::Pipes::CreatePipe(&mut r, &mut w, &sa, 0) } == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the two handles the system just made, ours alone.
    let (r, w) = unsafe { (OwnedHandle::from_raw_handle(r), OwnedHandle::from_raw_handle(w)) };
    let ours = if child_reads { &w } else { &r };
    // SAFETY: our own handle.
    if unsafe { SetHandleInformation(ours.as_raw_handle(), HANDLE_FLAG_INHERIT, 0) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok((r, w))
}

/// The AppContainer for the program in `dir`: one per folder, named by the folder's hash, so
/// one plugin's sandbox cannot read another's copy.
struct Sid(PSID);

impl Drop for Sid {
    fn drop(&mut self) {
        // SAFETY: a SID the system made for us, freed once.
        unsafe { windows_sys::Win32::Security::FreeSid(self.0) };
    }
}

/// The AppContainer's name for the plugin folder `dir`: however its path is written, canonical
/// and in one case, as Windows compares paths.
fn name_of(dir: &Path) -> io::Result<String> {
    use sha2::Digest as _;
    let canonical = std::fs::canonicalize(dir)?;
    let hash = sha2::Sha256::digest(canonical.to_string_lossy().to_lowercase().as_bytes());
    let name: String = hash[..8].iter().map(|b| format!("{b:02x}")).collect();
    Ok(format!("coxswain.plugin.{name}"))
}

/// A program this Coxswain started: its AppContainer's name, its job, and the copy it runs from
/// (sandboxed), with the hold on it.
struct Run {
    name: String,
    job: std::sync::Weak<Job>,
    copy: std::sync::Weak<std::sync::Mutex<Option<RunCopy>>>,
}

/// A program's copy and the hold on it, shared by its `Child` and `LIVE`.
type Held = Arc<std::sync::Mutex<Option<RunCopy>>>;

/// The programs this Coxswain started, so a plugin's removal stops its sessions first.
static LIVE: std::sync::Mutex<Vec<Run>> = std::sync::Mutex::new(Vec::new());

/// The live programs of the plugin folder named `name`: their jobs and copies.
fn live_of(name: &str) -> Vec<(Arc<Job>, Option<Held>)> {
    let mut live = LIVE.lock().unwrap_or_else(|e| e.into_inner());
    live.retain(|r| r.job.strong_count() > 0);
    live.iter().filter(|r| r.name == name).filter_map(|r| Some((r.job.upgrade()?, r.copy.upgrade()))).collect()
}

/// The copies this Coxswain's programs of `name` run from (their keys).
fn our_copies(name: &str) -> Vec<String> {
    live_of(name)
        .into_iter()
        .filter_map(|(_, c)| c?.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|c| c.run.file_name()).map(|n| n.to_string_lossy().into_owned()))
        .collect()
}

/// Every program of the plugin folder named `name` this Coxswain runs, stopped, with anything
/// they started, and waited for a moment; once a job has no process left, its hold on its copy
/// is let go, so the copy can go.
fn stop_all(name: &str) {
    for (j, copy) in live_of(name) {
        // SAFETY: the job's own handle, open while `j` is.
        unsafe { TerminateJobObject(j.0, 1) };
        // Its processes gone: the job's count of them falls to none.
        for _ in 0..250 {
            let mut info: JOBOBJECT_BASIC_ACCOUNTING_INFORMATION = unsafe { std::mem::zeroed() };
            // SAFETY: the job's handle and a place for its counts.
            let ok = unsafe { QueryInformationJobObject(j.0, JobObjectBasicAccountingInformation, (&raw mut info).cast(), size_of_val(&info) as u32, std::ptr::null_mut()) };
            if ok == 0 || info.ActiveProcesses == 0 {
                if ok != 0
                    && let Some(c) = &copy
                {
                    c.lock().unwrap_or_else(|e| e.into_inner()).take();
                }
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }
}

/// The AppContainer for the plugin in `dir` (made at the first start), and its folder:
/// `%LOCALAPPDATA%\Packages\<name>`.
fn profile(name: &str, make: bool) -> io::Result<(Sid, PathBuf, bool)> {
    use windows_sys::Win32::Security::Isolation::*;
    let w = wide(OsStr::new(name));
    let mut sid: PSID = std::ptr::null_mut();
    // SAFETY: names of ours and a place for the SID.
    let hr = if make { unsafe { CreateAppContainerProfile(w.as_ptr(), w.as_ptr(), w.as_ptr(), std::ptr::null(), 0, &mut sid) } } else { ALREADY };
    let made = make && hr >= 0;
    // Made at an earlier start: its SID from its name.
    let hr = if hr == ALREADY {
        // SAFETY: as above.
        unsafe { DeriveAppContainerSidFromAppContainerName(w.as_ptr(), &mut sid) }
    } else {
        hr
    };
    if hr < 0 {
        return Err(io::Error::from_raw_os_error(hr));
    }
    let sid = Sid(sid);
    let ac = folder_of(&sid)?;
    // The folder Windows names is trusted only as `…\<name>\AC`, as every AppContainer's is.
    let top = ac
        .parent()
        .filter(|top| ac.file_name().is_some_and(|n| n.eq_ignore_ascii_case("AC")) && top.file_name().is_some_and(|n| n.eq_ignore_ascii_case(name)))
        .map(Path::to_path_buf)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, format!("{}: not the folder of the AppContainer {name}", ac.display())))?;
    Ok((sid, top, made))
}

/// HRESULT_FROM_WIN32(ERROR_ALREADY_EXISTS).
const ALREADY: i32 = 0x8007_00B7_u32 as i32;

/// A copy of a plugin folder its program runs from, and the hold that keeps it while it runs:
/// a shared lock, which a clean-up must take alone before the copy may go.
pub(crate) struct RunCopy {
    pub(crate) run: PathBuf,
    _in_use: std::fs::File,
}

/// The AppContainer for the plugin in `dir`, and the folder its program `entry` runs from: a copy
/// of the plugin (its `plugin.toml`, its entry and `web\`, nothing else) in the AppContainer's
/// own folder, which it can reach wherever the plugin is installed, with no change to the
/// permissions of the user's folders. Everything in that folder of its own is held to reading
/// and running for it: it writes nothing there.
///
/// One start at a time makes or picks the copy, in this Coxswain or another (a lock in the
/// folder, out of the AppContainer's reach). Each copy is named by what it holds and made beside
/// it first, then renamed into place, so a program never runs from a half-made copy; an older
/// copy goes only once nothing runs from it.
fn container(dir: &Path, entry: &Path) -> io::Result<(Sid, RunCopy)> {
    let name = name_of(dir)?;
    let (sid, top, made) = profile(&name, true)?;
    let held = |e: io::Error| io::Error::new(e.kind(), format!("{}: {e}", top.display()));
    let locks = top.join(LOCKS);
    std::fs::create_dir_all(&locks)?;
    // The locks folder out of its reach before a lock is made in it (they inherit its hold),
    // then this start alone, then the rest held.
    hold_one(&locks, &sid, &locks, false).map_err(held)?;
    let _alone = alone(&locks)?;
    // Removed while this start waited (`forget`): nothing is made again.
    if std::fs::symlink_metadata(locks.join("starts.lock")).is_err() {
        return Err(io::Error::other(format!("{}: removed meanwhile", top.display())));
    }
    let ac = top.join("AC");
    if made {
        std::fs::create_dir_all(&ac)?;
    } else if !ac.is_dir() {
        return Err(io::Error::other(format!("{}: its AppContainer has no AC folder", top.display())));
    }
    let marker = locks.join("held");
    if made || !marker.exists() {
        // All the profile made: its folders, such as `AC\Temp`, writable for it by default.
        hold_tree(&top, &sid, &locks, true).map_err(held)?;
        std::fs::write(&marker, b"")?;
    } else {
        // Each later start: the folders whose holds what is made in them inherits, and all
        // that is in them but the copies, which Windows or the profile may have added since.
        for d in [&top, &ac] {
            hold_one(d, &sid, &locks, true).map_err(held)?;
            for e in std::fs::read_dir(d)? {
                let e = e?;
                let n = e.file_name().to_string_lossy().into_owned();
                if (d == &ac && n.starts_with("c-")) || (d == &top && (e.path() == locks || n == "AC")) {
                    continue;
                }
                hold_tree(&e.path(), &sid, &locks, true).map_err(held)?;
            }
        }
    }
    let want = wanted(dir, entry)?;
    let key = {
        use sha2::Digest as _;
        let mut h = sha2::Sha256::new();
        for (rel, len, when) in &want {
            h.update(format!("{}\t{len}\t{when}\n", rel.display()).as_bytes());
        }
        let d = h.finalize();
        format!("c-{}", d[..8].iter().map(|b| format!("{b:02x}")).collect::<String>())
    };
    let run = ac.join(&key);
    if !whole(&run, &want) {
        if run.exists() {
            // Not the copy it should be (a file gone or changed): it goes, unless a program
            // runs from it.
            let held = lock_file(&locks, &key)?;
            held.try_lock().map_err(|_| io::Error::other(format!("{}: damaged, and in use", run.display())))?;
            std::fs::remove_dir_all(&run)?;
        }
        let new = ac.join(format!("{key}.new"));
        if new.exists() {
            std::fs::remove_dir_all(&new)?;
        }
        for (rel, _, _) in &want {
            let to = new.join(rel);
            if let Some(up) = to.parent() {
                std::fs::create_dir_all(up)?;
            }
            std::fs::copy(dir.join(rel), &to)?;
        }
        std::fs::rename(&new, &run)?;
        hold_tree(&run, &sid, &locks, true).map_err(held)?;
    }
    let in_use = lock_file(&locks, &key)?;
    in_use.lock_shared()?;
    sweep(&ac, &locks, &key);
    Ok((sid, RunCopy { run, _in_use: in_use }))
}

/// The folder in the AppContainer's own that holds its locks: the user's alone.
const LOCKS: &str = "coxswain";

/// The lock file of the copy `key`, or of the whole folder (`key` "starts"), in `locks`.
fn lock_file(locks: &Path, key: &str) -> io::Result<std::fs::File> {
    std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(locks.join(format!("{key}.lock")))
}

/// The AppContainer's folder for this start alone, waited for a while at most.
fn alone(locks: &Path) -> io::Result<std::fs::File> {
    let f = lock_file(locks, "starts")?;
    let began = std::time::Instant::now();
    loop {
        match f.try_lock() {
            Ok(()) => return Ok(f),
            Err(std::fs::TryLockError::WouldBlock) if began.elapsed() < std::time::Duration::from_secs(30) => std::thread::sleep(std::time::Duration::from_millis(20)),
            Err(std::fs::TryLockError::WouldBlock) => return Err(io::Error::other(format!("{}: held by another start", locks.display()))),
            Err(std::fs::TryLockError::Error(e)) => return Err(e),
        }
    }
}

/// What a copy of the plugin in `dir` holds: its `plugin.toml` (when there is one), its entry and
/// `web\`, each with its length and time, sorted.
fn wanted(dir: &Path, entry: &Path) -> io::Result<Vec<(PathBuf, u64, u128)>> {
    fn add(dir: &Path, rel: PathBuf, out: &mut Vec<(PathBuf, u64, u128)>) -> io::Result<()> {
        let m = std::fs::symlink_metadata(dir.join(&rel))?;
        if m.is_dir() {
            for e in std::fs::read_dir(dir.join(&rel))? {
                add(dir, rel.join(e?.file_name()), out)?;
            }
        } else if m.is_file() {
            let when = m.modified()?.duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
            out.push((rel, m.len(), when));
        }
        Ok(())
    }
    let mut out = Vec::new();
    let rel = entry.strip_prefix(dir).map_err(|_| io::Error::other("the program is not in its folder"))?;
    add(dir, rel.to_path_buf(), &mut out)?;
    for more in ["plugin.toml", "web"] {
        if rel != Path::new(more) && std::fs::symlink_metadata(dir.join(more)).is_ok() {
            add(dir, PathBuf::from(more), &mut out)?;
        }
    }
    out.sort();
    Ok(out)
}

/// Whether the copy `run` holds every file of `want`, each of its length.
fn whole(run: &Path, want: &[(PathBuf, u64, u128)]) -> bool {
    want.iter().all(|(rel, len, _)| std::fs::symlink_metadata(run.join(rel)).is_ok_and(|m| m.is_file() && m.len() == *len))
}

/// The copies in `ac` but `keep` that no program runs from any more, and any half made, removed.
fn sweep(ac: &Path, locks: &Path, keep: &str) {
    let Ok(all) = std::fs::read_dir(ac) else { return };
    for e in all.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let key = name.strip_suffix(".new").unwrap_or(&name);
        if !key.starts_with("c-") || key == keep {
            continue;
        }
        if name.ends_with(".new") {
            // Half made: only a start holds it, and this one is alone.
            let _ = std::fs::remove_dir_all(e.path());
            continue;
        }
        let Ok(held) = lock_file(locks, key) else { continue };
        if held.try_lock().is_ok() && std::fs::remove_dir_all(e.path()).is_ok() {
            drop(held);
            let _ = std::fs::remove_file(locks.join(format!("{key}.lock")));
        }
    }
}

/// The AppContainer's own folder (`…\Packages\<name>\AC`).
fn folder_of(sid: &Sid) -> io::Result<PathBuf> {
    use std::os::windows::ffi::OsStringExt as _;
    // SAFETY: the strings the system hands back are read to their end and freed once each.
    unsafe {
        let mut text: windows_sys::core::PWSTR = std::ptr::null_mut();
        if windows_sys::Win32::Security::Authorization::ConvertSidToStringSidW(sid.0, &mut text) == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut path: windows_sys::core::PWSTR = std::ptr::null_mut();
        let hr = windows_sys::Win32::Security::Isolation::GetAppContainerFolderPath(text, &mut path);
        LocalFree(text.cast());
        if hr < 0 {
            return Err(io::Error::from_raw_os_error(hr));
        }
        let len = (0..).take_while(|&i| *path.add(i) != 0).count();
        let p = std::ffi::OsString::from_wide(std::slice::from_raw_parts(path, len));
        windows_sys::Win32::System::Com::CoTaskMemFree(path.cast());
        Ok(p.into())
    }
}

/// Everything in `top`, the AppContainer's folder, held: the user may do anything, the
/// AppContainer `sid` only read and run (by default it could write there, and in what its
/// profile made, such as `AC\Temp`), nothing inherited from above; its locks (`LOCKS`) the
/// user's alone. Each folder and file is set through a handle of its own, opened without
/// following a link, and a link (a reparse point of any kind) is refused, so no folder of the
/// user's is ever touched. A folder Coxswain made for this.
fn hold_tree(path: &Path, sid: &Sid, locks: &Path, its: bool) -> io::Result<()> {
    let (dir, its) = hold_one(path, sid, locks, its)?;
    if dir {
        for e in std::fs::read_dir(path)? {
            hold_tree(&e?.path(), sid, locks, its)?;
        }
    }
    Ok(())
}

/// `path` alone held as `hold_tree` holds each: whether it is a folder, and whether the
/// AppContainer may read it (not in `locks`).
fn hold_one(path: &Path, sid: &Sid, locks: &Path, its: bool) -> io::Result<(bool, bool)> {
    use std::os::windows::fs::{MetadataExt as _, OpenOptionsExt as _};
    use windows_sys::Win32::Storage::FileSystem::*;
    let f = std::fs::OpenOptions::new()
        .access_mode(READ_CONTROL | WRITE_DAC | FILE_READ_ATTRIBUTES)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .map_err(|e| io::Error::new(e.kind(), format!("{}: {e}", path.display())))?;
    let m = f.metadata()?;
    if m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(io::Error::other(format!("{}: a link, not followed", path.display())));
    }
    let its = its && path != locks;
    dacl(&f, its.then_some(sid), m.is_dir())?;
    Ok((m.is_dir(), its))
}

/// `f`'s DACL: the user may do anything, `sid` (when given) read and run; protected from what
/// is above, and, on a folder, inherited by what is made in it.
fn dacl(f: &std::fs::File, sid: Option<&Sid>, dir: bool) -> io::Result<()> {
    use windows_sys::Win32::Security::Authorization::*;
    use windows_sys::Win32::Security::{ACL, DACL_SECURITY_INFORMATION, NO_INHERITANCE, PROTECTED_DACL_SECURITY_INFORMATION, SUB_CONTAINERS_AND_OBJECTS_INHERIT};
    use windows_sys::Win32::Storage::FileSystem::{FILE_ALL_ACCESS, FILE_GENERIC_EXECUTE, FILE_GENERIC_READ};
    let user = wide(OsStr::new("CURRENT_USER"));
    let entry = |rights: u32, form, name: *mut u16| EXPLICIT_ACCESS_W {
        grfAccessPermissions: rights,
        grfAccessMode: SET_ACCESS,
        grfInheritance: if dir { SUB_CONTAINERS_AND_OBJECTS_INHERIT } else { NO_INHERITANCE },
        Trustee: TRUSTEE_W { pMultipleTrustee: std::ptr::null_mut(), MultipleTrusteeOperation: NO_MULTIPLE_TRUSTEE, TrusteeForm: form, TrusteeType: TRUSTEE_IS_UNKNOWN, ptstrName: name },
    };
    let mut entries = vec![entry(FILE_ALL_ACCESS, TRUSTEE_IS_NAME, user.as_ptr().cast_mut())];
    if let Some(sid) = sid {
        entries.push(entry(FILE_GENERIC_READ | FILE_GENERIC_EXECUTE, TRUSTEE_IS_SID, sid.0.cast()));
    }
    // SAFETY: a new ACL from our entries, set on our own handle and freed once.
    unsafe {
        let mut acl: *mut ACL = std::ptr::null_mut();
        let e = SetEntriesInAclW(entries.len() as u32, entries.as_ptr(), std::ptr::null(), &mut acl);
        let e = if e == 0 {
            SetSecurityInfo(f.as_raw_handle(), SE_FILE_OBJECT, DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION, std::ptr::null_mut(), std::ptr::null_mut(), acl, std::ptr::null())
        } else {
            e
        };
        if !acl.is_null() {
            LocalFree(acl.cast());
        }
        if e != 0 {
            return Err(io::Error::from_raw_os_error(e as i32));
        }
    }
    Ok(())
}

/// The AppContainer of the plugin folder `dir`, with its folder and copies, removed with the
/// plugin, once this Coxswain's sessions of it have stopped; nothing when it has none. What
/// cannot go (a copy another Coxswain runs from, a file that will not go) is named, with the
/// folder it is in, and the AppContainer is kept, so the next try finds it.
pub(crate) fn forget(dir: &Path) -> Result<(), (PathBuf, io::Error)> {
    // A plugin folder that is gone has no name to find its AppContainer by.
    let Ok(name) = name_of(dir) else { return Ok(()) };
    let top = match profile(&name, false) {
        Ok((_, top, _)) => top,
        // A folder Windows names that is not an AppContainer's: its sessions stopped, but the
        // folder and the profile (whose deletion would take that folder) kept, and said.
        Err(e) if e.kind() == io::ErrorKind::InvalidData => {
            stop_all(&name);
            return Err((PathBuf::from(&name), e));
        }
        // No folder to be found for it: most often no profile at all (a plugin with no
        // program, a file). Its profile, should it have one, deleted all the same, so none is
        // left behind; what Windows answers for one that never was does not matter.
        Err(_) => {
            stop_all(&name);
            let _ = delete(&name);
            return Ok(());
        }
    };
    match std::fs::symlink_metadata(&top) {
        Ok(_) => {}
        // Its folder gone already: nothing is left on the disk, and a profile entry Windows
        // will not delete holds nothing.
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            stop_all(&name);
            let _ = delete(&name);
            return Ok(());
        }
        // There but not to be looked at: kept, profile and all, and said.
        Err(e) => return Err((top, e)),
    }
    // A link where its folder should be is refused, and what it points to never touched.
    refuse_link(&top)?;
    let locks = top.join(LOCKS);
    let mut held = Vec::new();
    if locks.is_dir() {
        held.push(alone(&locks).map_err(|e| (locks.clone(), e))?);
        // First whether another Coxswain runs one, before this one's sessions are stopped.
        let ours = our_copies(&name);
        let mut busy = Vec::new();
        let copies = match std::fs::read_dir(top.join("AC")) {
            Ok(all) => all.collect::<io::Result<Vec<_>>>().map_err(|e| (top.join("AC"), e))?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err((top.join("AC"), e)),
        };
        for e in copies {
            let key = e.file_name().to_string_lossy().into_owned();
            if !key.starts_with("c-") || key.ends_with(".new") {
                continue;
            }
            let f = lock_file(&locks, &key).map_err(|e| (locks.clone(), e))?;
            if f.try_lock().is_ok() {
                held.push(f);
            } else if ours.contains(&key) {
                busy.push((e.path(), f));
            } else {
                return Err((e.path(), io::Error::other("another Coxswain runs the program from it")));
            }
        }
        stop_all(&name);
        for (path, f) in busy {
            if f.try_lock().is_err() {
                return Err((path, io::Error::other("another Coxswain runs the program from it")));
            }
            held.push(f);
        }
    } else {
        stop_all(&name);
    }
    // Its folder, by Coxswain itself, which may do anything there: all but the locks while they
    // are held, then the locks too (a held file goes, as it is open to be deleted).
    clear(&top, &locks)?;
    let _ = remove(&locks);
    drop(held);
    remove(&top)?;
    // Only then its profile: one whose folder stays is kept, for the next try to find it.
    delete(&name).map_err(|e| (top, e))
}

/// `path` refused when it is a link (a reparse point of any kind), looked at without following it.
fn refuse_link(path: &Path) -> Result<(), (PathBuf, io::Error)> {
    use std::os::windows::fs::MetadataExt as _;
    let m = std::fs::symlink_metadata(path).map_err(|e| (path.to_path_buf(), e))?;
    if m.file_attributes() & windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err((path.to_path_buf(), io::Error::other("a link, not followed")));
    }
    Ok(())
}

/// What is in the folder `top` but `keep`, removed (`remove`).
fn clear(top: &Path, keep: &Path) -> Result<(), (PathBuf, io::Error)> {
    let all = match std::fs::read_dir(top) {
        Ok(all) => all,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err((top.to_path_buf(), e)),
    };
    for e in all {
        let p = e.map_err(|e| (top.to_path_buf(), e))?.path();
        if p != keep {
            remove(&p)?;
        }
    }
    Ok(())
}

/// `path` removed, and all in it, never through a link: a link (a reparse point of any kind) is
/// removed itself, what it points to left as it is, a link to a folder whose target is gone too.
/// One that is gone already is done. A file still held by a program just stopped is tried
/// again for a while (`again`); what refuses is named.
fn remove(path: &Path) -> Result<(), (PathBuf, io::Error)> {
    use std::os::windows::fs::MetadataExt as _;
    use windows_sys::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT};
    let m = match std::fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err((path.to_path_buf(), e)),
    };
    let (folder, link) = (m.file_attributes() & FILE_ATTRIBUTE_DIRECTORY != 0, m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0);
    let named = |e| (path.to_path_buf(), e);
    if folder && !link {
        clear(path, Path::new(""))?;
    }
    if folder { again(|| std::fs::remove_dir(path)) } else { again(|| std::fs::remove_file(path)) }.map_err(named)
}

/// `step` until it succeeds, tried again for two seconds at most while what it removes is still
/// held (a sharing violation, access denied, a folder not yet empty); gone already is done.
fn again(mut step: impl FnMut() -> io::Result<()>) -> io::Result<()> {
    // ERROR_ACCESS_DENIED, ERROR_SHARING_VIOLATION, ERROR_DIR_NOT_EMPTY.
    const HELD: [i32; 3] = [5, 32, 145];
    let mut tries = 0;
    loop {
        match step() {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(e) if tries < 20 && e.raw_os_error().is_some_and(|c| HELD.contains(&c)) => {
                tries += 1;
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            done => return done,
        }
    }
}

/// The folder of the AppContainer of the plugin folder `dir`, when it has one (for tests).
#[cfg(test)]
pub(crate) fn profile_folder(dir: &Path) -> Option<PathBuf> {
    profile(&name_of(dir).ok()?, false).ok().map(|(_, top, _)| top)
}

/// The AppContainer profile `name` deleted. One that is not there is no fault; any other
/// failure names the profile left, with its number.
fn delete(name: &str) -> io::Result<()> {
    let w = wide(OsStr::new(name));
    // SAFETY: a name of ours.
    let hr = unsafe { windows_sys::Win32::Security::Isolation::DeleteAppContainerProfile(w.as_ptr()) };
    // HRESULT_FROM_WIN32 of ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND and ERROR_NOT_FOUND.
    if hr < 0 && ![0x8007_0002_u32, 0x8007_0003, 0x8007_0490].contains(&(hr as u32)) {
        return Err(io::Error::other(format!("its AppContainer profile {name} is left ({:#010x}: {})", hr as u32, io::Error::from_raw_os_error(hr))));
    }
    Ok(())
}

/// The job for one program: `memory` at most, killed when its handle closes, and when
/// `sandboxed` one process alone and no reach into the desktop.
fn job(memory: u64, sandboxed: bool) -> io::Result<Job> {
    // SAFETY: a job of our own, its limit structs zeroed then filled.
    unsafe {
        let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        if job.is_null() {
            return Err(io::Error::last_os_error());
        }
        let job = Job(job);
        let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_PROCESS_MEMORY | JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        info.ProcessMemoryLimit = memory as usize;
        if sandboxed {
            info.BasicLimitInformation.LimitFlags |= JOB_OBJECT_LIMIT_ACTIVE_PROCESS;
            info.BasicLimitInformation.ActiveProcessLimit = 1;
        }
        if SetInformationJobObject(job.0, JobObjectExtendedLimitInformation, (&raw const info).cast(), size_of_val(&info) as u32) == 0 {
            return Err(io::Error::last_os_error());
        }
        if sandboxed {
            let ui = JOBOBJECT_BASIC_UI_RESTRICTIONS {
                UIRestrictionsClass: JOB_OBJECT_UILIMIT_DESKTOP
                    | JOB_OBJECT_UILIMIT_DISPLAYSETTINGS
                    | JOB_OBJECT_UILIMIT_EXITWINDOWS
                    | JOB_OBJECT_UILIMIT_GLOBALATOMS
                    | JOB_OBJECT_UILIMIT_HANDLES
                    | JOB_OBJECT_UILIMIT_READCLIPBOARD
                    | JOB_OBJECT_UILIMIT_SYSTEMPARAMETERS
                    | JOB_OBJECT_UILIMIT_WRITECLIPBOARD,
            };
            if SetInformationJobObject(job.0, JobObjectBasicUIRestrictions, (&raw const ui).cast(), size_of_val(&ui) as u32) == 0 {
                return Err(io::Error::last_os_error());
            }
        }
        Ok(job)
    }
}

/// `entry` started in `dir` with an empty environment but `SystemRoot` (and, sandboxed, its
/// AppContainer's folders), no window, its pipes
/// alone inherited, held by its job before it runs, and in its AppContainer when `sandboxed`.
pub(crate) fn spawn(entry: &Path, dir: &Path, memory: u64, sandboxed: bool) -> io::Result<Spawned> {
    let (in_r, in_w) = pipe(true)?;
    let (out_r, out_w) = pipe(false)?;
    let (err_r, err_w) = pipe(false)?;
    // Each step names itself in what fails, as which one did is not otherwise plain.
    let step = |what: &'static str| move |e: io::Error| io::Error::new(e.kind(), format!("{what}: {e}"));
    let name = name_of(dir).map_err(step("its folder"))?;
    let boxed = if sandboxed { Some(container(dir, entry).map_err(step("its AppContainer"))?) } else { None };
    // Sandboxed, the program runs from its copy in the AppContainer's folder.
    let (entry, dir) = match &boxed {
        Some((_, copy)) => (copy.run.join(entry.strip_prefix(dir).map_err(|_| io::Error::other("the program is not in its folder"))?), copy.run.clone()),
        None => (entry.to_path_buf(), dir.to_path_buf()),
    };
    let (entry, dir) = (entry.as_path(), dir.as_path());
    let (sid, copy) = match boxed {
        Some((sid, copy)) => (Some(sid), Some(copy)),
        None => (None, None),
    };
    // Its AppContainer's folder (`…\Packages\<name>\AC`), sandboxed.
    let ac = copy.as_ref().and_then(|c| c.run.parent()).map(Path::to_path_buf);
    let job = Arc::new(job(memory, sandboxed)?);
    // In `LIVE` before it starts, so a removal meanwhile knows the copy is this Coxswain's.
    let copy: Held = Arc::new(std::sync::Mutex::new(copy));
    {
        let mut live = LIVE.lock().unwrap_or_else(|e| e.into_inner());
        live.retain(|r| r.job.strong_count() > 0);
        live.push(Run { name, job: Arc::downgrade(&job), copy: Arc::downgrade(&copy) });
    }
    let inherit: [HANDLE; 3] = [in_r.as_raw_handle(), out_w.as_raw_handle(), err_w.as_raw_handle()];
    let caps = SECURITY_CAPABILITIES { AppContainerSid: sid.as_ref().map_or(std::ptr::null_mut(), |s| s.0), Capabilities: std::ptr::null_mut(), CapabilityCount: 0, Reserved: 0 };
    let count = if sandboxed { 2 } else { 1 };
    let app = wide(entry.as_os_str());
    let mut cmd: Vec<u16> = std::iter::once(u16::from(b'"')).chain(entry.as_os_str().encode_wide()).chain([u16::from(b'"'), 0]).collect();
    // `SystemRoot`, which DLLs need to load. Sandboxed, also the folders Windows points an
    // AppContainer's environment into its own folder (`APPDATA`, `LOCALAPPDATA`, `TEMP`, `TMP`,
    // `USERPROFILE`): without them CreateProcessW fails with ERROR_ENVVAR_NOT_FOUND. Each names
    // a folder of its own, none of the user's. Sorted, as Windows keeps an environment.
    let mut vars: Vec<(&str, std::ffi::OsString)> = Vec::new();
    if let Some(root) = std::env::var_os("SystemRoot") {
        vars.push(("SystemRoot", root));
    }
    if let Some(ac) = &ac {
        let temp = ac.join("Temp").into_os_string();
        vars.extend([("APPDATA", ac.clone().into_os_string()), ("LOCALAPPDATA", ac.clone().into_os_string()), ("TEMP", temp.clone()), ("TMP", temp), ("USERPROFILE", ac.clone().into_os_string())]);
    }
    vars.sort_by_key(|(k, _)| k.to_ascii_uppercase());
    let mut env: Vec<u16> = Vec::new();
    for (k, v) in &vars {
        env.extend(OsStr::new(k).encode_wide().chain([u16::from(b'=')]).chain(v.encode_wide()).chain([0]));
    }
    env.extend([0, 0]);
    let cwd = wide(dir.as_os_str());
    // SAFETY: the attribute list lives in our buffer until it is deleted below; the handles,
    // capabilities, strings and structs it and CreateProcessW are given live until after the call.
    unsafe {
        let mut size = 0usize;
        InitializeProcThreadAttributeList(std::ptr::null_mut(), count, 0, &mut size);
        let mut buf = vec![0u64; size.div_ceil(8)];
        let list: LPPROC_THREAD_ATTRIBUTE_LIST = buf.as_mut_ptr().cast();
        if InitializeProcThreadAttributeList(list, count, 0, &mut size) == 0 {
            return Err(io::Error::last_os_error());
        }
        let ok = UpdateProcThreadAttribute(list, 0, PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize, inherit.as_ptr().cast(), size_of_val(&inherit), std::ptr::null_mut(), std::ptr::null()) != 0
            && (!sandboxed || UpdateProcThreadAttribute(list, 0, PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES as usize, (&raw const caps).cast(), size_of_val(&caps), std::ptr::null_mut(), std::ptr::null()) != 0);
        if !ok {
            let e = io::Error::last_os_error();
            DeleteProcThreadAttributeList(list);
            return Err(e);
        }
        let mut si: STARTUPINFOEXW = std::mem::zeroed();
        si.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
        si.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
        (si.StartupInfo.hStdInput, si.StartupInfo.hStdOutput, si.StartupInfo.hStdError) = (inherit[0], inherit[1], inherit[2]);
        si.lpAttributeList = list;
        let mut pi: PROCESS_INFORMATION = std::mem::zeroed();
        let flags = CREATE_SUSPENDED | CREATE_NO_WINDOW | EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT;
        let made = CreateProcessW(app.as_ptr(), cmd.as_mut_ptr(), std::ptr::null(), std::ptr::null(), 1, flags, env.as_ptr().cast(), cwd.as_ptr(), &si.StartupInfo, &mut pi);
        let e = io::Error::last_os_error();
        DeleteProcThreadAttributeList(list);
        if made == 0 {
            return Err(step("CreateProcessW")(e));
        }
        let process = OwnedHandle::from_raw_handle(pi.hProcess);
        let thread = OwnedHandle::from_raw_handle(pi.hThread);
        if AssignProcessToJobObject(job.0, process.as_raw_handle()) == 0 {
            let e = step("its job")(io::Error::last_os_error());
            TerminateProcess(process.as_raw_handle(), 1);
            return Err(e);
        }
        if ResumeThread(thread.as_raw_handle()) == u32::MAX {
            let e = io::Error::last_os_error();
            TerminateProcess(process.as_raw_handle(), 1);
            return Err(e);
        }
        drop((in_r, out_w, err_w));
        Ok(Spawned {
            child: Child { process, pid: pi.dwProcessId, job, _copy: copy },
            stdin: in_w.into(),
            stdout: out_r.into(),
            stderr: err_r.into(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::windows::fs::OpenOptionsExt as _;

    /// A folder of the test's own, empty.
    fn scratch(test: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("coxswain-sandbox-{test}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// A junction `link` to `target` (no rights needed for one).
    fn junction(link: &Path, target: &Path) {
        let ok = std::process::Command::new("cmd").arg("/C").arg("mklink").arg("/J").arg(link).arg(target).output().unwrap();
        assert!(ok.status.success(), "mklink /J: {}", String::from_utf8_lossy(&ok.stderr));
    }

    /// A link where an AppContainer's folder should be is refused, and removing one, or a folder
    /// holding one, removes the link alone: what it points to stays as it was.
    #[test]
    fn a_link_is_never_followed_when_a_folder_is_removed() {
        let d = scratch("link");
        let target = d.join("target");
        std::fs::create_dir_all(&target).unwrap();
        std::fs::write(target.join("keep"), "mine").unwrap();
        let top = d.join("top");
        junction(&top, &target);
        assert!(refuse_link(&top).is_err());
        remove(&top).unwrap();
        assert!(std::fs::symlink_metadata(&top).is_err(), "the link is gone");
        let inside = d.join("inside");
        std::fs::create_dir_all(&inside).unwrap();
        junction(&inside.join("link"), &target);
        remove(&inside).unwrap();
        assert!(!inside.exists());
        assert_eq!(std::fs::read_to_string(target.join("keep")).unwrap(), "mine", "the target is untouched");
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// A file held for a moment, as a program just stopped holds its own, is tried again.
    #[test]
    fn a_file_held_for_a_moment_is_removed_once_let_go() {
        let d = scratch("held");
        std::fs::write(d.join("held"), "x").unwrap();
        let f = std::fs::OpenOptions::new().read(true).share_mode(0).open(d.join("held")).unwrap();
        let let_go = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(300));
            drop(f);
        });
        remove(&d).unwrap();
        let_go.join().unwrap();
        assert!(!d.exists());
    }

    /// An AppContainer of the test's own, for the folder `dir`: deleted, its folder too, when the
    /// test ends however it ends.
    struct Own(String);

    impl Own {
        fn new(dir: &Path) -> (Own, PathBuf) {
            // The guard first, so a failure below (or a profile left by an earlier run) is
            // cleaned up all the same.
            let own = Own(name_of(dir).unwrap());
            let (_, top, made) = profile(&own.0, true).unwrap();
            assert!(made, "a new profile");
            assert!(registered(&own.0), "a new profile is found where Windows keeps them");
            (own, top)
        }
    }

    /// Whether Windows holds a profile for the AppContainer `name`: its entry under the
    /// current user's AppContainer mappings, looked at without making or changing anything.
    fn registered(name: &str) -> bool {
        let Ok((sid, _, _)) = profile(name, false) else { return false };
        // SAFETY: the SID's text is read to its end and freed once.
        let text = unsafe {
            let mut t: windows_sys::core::PWSTR = std::ptr::null_mut();
            assert_ne!(windows_sys::Win32::Security::Authorization::ConvertSidToStringSidW(sid.0, &mut t), 0);
            let len = (0..).take_while(|&i| *t.add(i) != 0).count();
            let s = String::from_utf16_lossy(std::slice::from_raw_parts(t, len));
            LocalFree(t.cast());
            s
        };
        let key = format!(r"HKCU\Software\Classes\Local Settings\Software\Microsoft\Windows\CurrentVersion\AppContainer\Mappings\{text}");
        std::process::Command::new("reg").args(["query", &key]).output().unwrap().status.success()
    }

    impl Drop for Own {
        fn drop(&mut self) {
            if let Ok((_, top, _)) = profile(&self.0, false) {
                let _ = remove(&top);
            }
            let _ = delete(&self.0);
        }
    }

    /// An AppContainer whose folder cannot be removed is kept, with the file that refused
    /// named, so the next try finds both; that try removes them.
    #[test]
    fn an_appcontainer_whose_folder_stays_is_kept() {
        let dir = scratch("kept");
        let (own, top) = Own::new(&dir);
        std::fs::create_dir_all(top.join("AC")).unwrap();
        let stuck = top.join("AC").join("stuck");
        std::fs::write(&stuck, "x").unwrap();
        let f = std::fs::OpenOptions::new().read(true).share_mode(0).open(&stuck).unwrap();
        let (left, e) = forget(&dir).unwrap_err();
        assert_eq!(left, stuck, "{e}");
        assert!(top.exists(), "its folder is kept");
        assert!(registered(&own.0), "its profile is kept");
        drop(f);
        forget(&dir).unwrap();
        assert!(!top.exists());
        assert!(!registered(&own.0), "its profile is gone");
        drop(own);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A junction where an AppContainer's folder is: forget refuses it and keeps the profile,
    /// and what the junction points to is untouched.
    #[test]
    fn forget_refuses_a_link_at_the_appcontainers_folder() {
        let dir = scratch("toplink");
        let target = scratch("toplink-target");
        std::fs::write(target.join("keep"), "mine").unwrap();
        let (own, top) = Own::new(&dir);
        remove(&top).unwrap();
        junction(&top, &target);
        let (left, _) = forget(&dir).unwrap_err();
        assert_eq!(left, top);
        assert_eq!(std::fs::read_to_string(target.join("keep")).unwrap(), "mine", "the target is untouched");
        assert!(registered(&own.0), "its profile is kept");
        // The link alone goes (`Own`), then the test's folders.
        drop(own);
        assert_eq!(std::fs::read_to_string(target.join("keep")).unwrap(), "mine");
        std::fs::remove_dir_all(&target).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A plugin with no program (a WebAssembly one) has no AppContainer: forgetting its folder
    /// and its entry file succeeds, and makes none.
    #[test]
    fn a_plugin_with_no_program_is_forgotten_at_once() {
        let dir = scratch("noprogram");
        let version = dir.join("1.0.0");
        std::fs::create_dir_all(&version).unwrap();
        std::fs::write(version.join("plugin.wasm"), "\0asm").unwrap();
        for d in [&dir, &version, &version.join("plugin.wasm")] {
            forget(d).unwrap();
            let name = name_of(d).unwrap();
            assert!(profile(&name, false).map_or(true, |(_, top, _)| !top.exists()), "{} has no AppContainer", d.display());
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
