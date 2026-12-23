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
use std::path::Path;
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
    _job: Job,
}

impl Child {
    pub(crate) fn id(&self) -> u32 {
        self.pid
    }

    /// Stopped by its own handle (one that has ended already is left as it is).
    pub(crate) fn kill(&mut self) -> io::Result<()> {
        // SAFETY: our own process handle.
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
/// one plugin's sandbox cannot read another's folder.
struct Sid(PSID);

impl Drop for Sid {
    fn drop(&mut self) {
        // SAFETY: a SID the system made for us, freed once.
        unsafe { windows_sys::Win32::Security::FreeSid(self.0) };
    }
}

fn container(dir: &Path) -> io::Result<Sid> {
    use sha2::Digest as _;
    // One folder, one container, however its path is written: canonical, in one case, as
    // Windows paths are compared.
    let canonical = std::fs::canonicalize(dir)?;
    let hash = sha2::Sha256::digest(canonical.to_string_lossy().to_lowercase().as_bytes());
    let name: String = hash[..8].iter().map(|b| format!("{b:02x}")).collect();
    let name = wide(OsStr::new(&format!("coxswain.plugin.{name}")));
    let mut sid: PSID = std::ptr::null_mut();
    // SAFETY: a name of ours and a place for the SID.
    let hr = unsafe { windows_sys::Win32::Security::Isolation::DeriveAppContainerSidFromAppContainerName(name.as_ptr(), &mut sid) };
    if hr < 0 {
        return Err(io::Error::from_raw_os_error(hr));
    }
    let sid = Sid(sid);
    grant(dir, &sid).map_err(|e| io::Error::new(e.kind(), format!("read access to {}: {e}", dir.display())))?;
    // An AppContainer cannot pass through a folder it has no entry for, as everyone else may
    // (`Everyone` does not take it in): each folder above, up to the drive, lets it through,
    // to list or read nothing.
    for up in canonical.ancestors().skip(1) {
        through(up, &sid).map_err(|e| io::Error::new(e.kind(), format!("a way through {} for the sandbox: {e}", up.display())))?;
    }
    Ok(sid)
}

/// `dir` and all in it readable and runnable by the AppContainer `sid`, as an ACE that its files
/// inherit: what the program needs to load itself and its own libraries, and nothing more.
fn grant(dir: &Path, sid: &Sid) -> io::Result<()> {
    use windows_sys::Win32::Security::Authorization::*;
    use windows_sys::Win32::Security::{ACL, DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, SUB_CONTAINERS_AND_OBJECTS_INHERIT};
    use windows_sys::Win32::Storage::FileSystem::{FILE_GENERIC_EXECUTE, FILE_GENERIC_READ};
    let path = wide(dir.as_os_str());
    // SAFETY: the system fills in the folder's ACL and its descriptor, both freed with LocalFree;
    // the new entry names our SID, which outlives the calls.
    unsafe {
        let (mut dacl, mut sd): (*mut ACL, PSECURITY_DESCRIPTOR) = (std::ptr::null_mut(), std::ptr::null_mut());
        let e = GetNamedSecurityInfoW(path.as_ptr(), SE_FILE_OBJECT, DACL_SECURITY_INFORMATION, std::ptr::null_mut(), std::ptr::null_mut(), &mut dacl, std::ptr::null_mut(), &mut sd);
        if e != 0 {
            return Err(io::Error::from_raw_os_error(e as i32));
        }
        if granted(dacl, sid, FILE_GENERIC_READ | FILE_GENERIC_EXECUTE, true) {
            LocalFree(sd);
            return Ok(());
        }
        let ea = EXPLICIT_ACCESS_W {
            grfAccessPermissions: FILE_GENERIC_READ | FILE_GENERIC_EXECUTE,
            grfAccessMode: GRANT_ACCESS,
            grfInheritance: SUB_CONTAINERS_AND_OBJECTS_INHERIT,
            Trustee: TRUSTEE_W { pMultipleTrustee: std::ptr::null_mut(), MultipleTrusteeOperation: NO_MULTIPLE_TRUSTEE, TrusteeForm: TRUSTEE_IS_SID, TrusteeType: TRUSTEE_IS_WELL_KNOWN_GROUP, ptstrName: sid.0.cast() },
        };
        let mut new: *mut ACL = std::ptr::null_mut();
        let e = SetEntriesInAclW(1, &ea, dacl, &mut new);
        let e = if e == 0 { SetNamedSecurityInfoW(path.as_ptr(), SE_FILE_OBJECT, DACL_SECURITY_INFORMATION, std::ptr::null_mut(), std::ptr::null_mut(), new, std::ptr::null()) } else { e };
        if !new.is_null() {
            LocalFree(new.cast());
        }
        LocalFree(sd);
        if e != 0 {
            return Err(io::Error::from_raw_os_error(e as i32));
        }
    }
    Ok(())
}

/// Whether `dacl` already allows `sid` `want`, and when `inherited` so for all in the folder:
/// the entry `grant` or `through` wrote at an earlier start.
///
/// # Safety
/// `dacl` is null or an ACL the system gave.
unsafe fn granted(dacl: *mut windows_sys::Win32::Security::ACL, sid: &Sid, want: u32, inherited: bool) -> bool {
    use windows_sys::Win32::Security::{ACCESS_ALLOWED_ACE, CONTAINER_INHERIT_ACE, EqualSid, GetAce, OBJECT_INHERIT_ACE};
    if dacl.is_null() {
        return false;
    }
    // SAFETY: indexes below the ACL's own count; each ACE read by its header's type first.
    unsafe {
        for i in 0..u32::from((*dacl).AceCount) {
            let mut ace: *mut std::ffi::c_void = std::ptr::null_mut();
            if GetAce(dacl, i, &mut ace) == 0 {
                continue;
            }
            let a = &*(ace as *const ACCESS_ALLOWED_ACE);
            // ACCESS_ALLOWED_ACE_TYPE is 0.
            let inherit = if inherited { (CONTAINER_INHERIT_ACE | OBJECT_INHERIT_ACE) as u8 } else { 0 };
            if a.Header.AceType == 0 && a.Header.AceFlags & inherit == inherit && a.Mask & want == want && EqualSid((&raw const a.SidStart).cast_mut().cast(), sid.0) != 0 {
                return true;
            }
        }
    }
    false
}

/// `sid` may pass through the folder `dir` (traverse, and read its attributes), for this folder
/// alone: no entry its files or folders inherit. Written with `SetFileSecurityW`, which, unlike
/// `SetNamedSecurityInfoW`, does not walk all below it again (a drive, a profile).
fn through(dir: &Path, sid: &Sid) -> io::Result<()> {
    use windows_sys::Win32::Security::Authorization::*;
    use windows_sys::Win32::Security::*;
    use windows_sys::Win32::Storage::FileSystem::{FILE_READ_ATTRIBUTES, FILE_TRAVERSE, SYNCHRONIZE};
    let want = FILE_TRAVERSE | FILE_READ_ATTRIBUTES | SYNCHRONIZE;
    let path = wide(dir.as_os_str());
    // SAFETY: the system fills in the folder's ACL and descriptor, freed with LocalFree; the new
    // descriptor is ours and points at the new ACL until both are freed after the write.
    unsafe {
        let (mut dacl, mut sd): (*mut ACL, PSECURITY_DESCRIPTOR) = (std::ptr::null_mut(), std::ptr::null_mut());
        let e = GetNamedSecurityInfoW(path.as_ptr(), SE_FILE_OBJECT, DACL_SECURITY_INFORMATION, std::ptr::null_mut(), std::ptr::null_mut(), &mut dacl, std::ptr::null_mut(), &mut sd);
        if e != 0 {
            return Err(io::Error::from_raw_os_error(e as i32));
        }
        if granted(dacl, sid, want, false) {
            LocalFree(sd);
            return Ok(());
        }
        let ea = EXPLICIT_ACCESS_W {
            grfAccessPermissions: want,
            grfAccessMode: GRANT_ACCESS,
            grfInheritance: NO_INHERITANCE,
            Trustee: TRUSTEE_W { pMultipleTrustee: std::ptr::null_mut(), MultipleTrusteeOperation: NO_MULTIPLE_TRUSTEE, TrusteeForm: TRUSTEE_IS_SID, TrusteeType: TRUSTEE_IS_WELL_KNOWN_GROUP, ptstrName: sid.0.cast() },
        };
        let mut new: *mut ACL = std::ptr::null_mut();
        let mut e = SetEntriesInAclW(1, &ea, dacl, &mut new);
        if e == 0 {
            // The folder's own flags kept: whether it inherits from above, or is shut off.
            let (mut control, mut revision) = (0u16, 0u32);
            GetSecurityDescriptorControl(sd, &mut control, &mut revision);
            let mut out: SECURITY_DESCRIPTOR = std::mem::zeroed();
            let keep = control & (SE_DACL_AUTO_INHERITED | SE_DACL_PROTECTED);
            let ok = InitializeSecurityDescriptor((&raw mut out).cast(), 1) != 0
                && SetSecurityDescriptorDacl((&raw mut out).cast(), 1, new, 0) != 0
                && SetSecurityDescriptorControl((&raw mut out).cast(), SE_DACL_AUTO_INHERITED | SE_DACL_PROTECTED, keep) != 0
                && SetFileSecurityW(path.as_ptr(), DACL_SECURITY_INFORMATION, (&raw mut out).cast()) != 0;
            if !ok {
                e = io::Error::last_os_error().raw_os_error().unwrap_or(5) as u32;
            }
        }
        if !new.is_null() {
            LocalFree(new.cast());
        }
        LocalFree(sd);
        if e != 0 {
            return Err(io::Error::from_raw_os_error(e as i32));
        }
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

/// `entry` started in `dir` with an empty environment but `SystemRoot`, no window, its pipes
/// alone inherited, held by its job before it runs, and in its AppContainer when `sandboxed`.
pub(crate) fn spawn(entry: &Path, dir: &Path, memory: u64, sandboxed: bool) -> io::Result<Spawned> {
    let (in_r, in_w) = pipe(true)?;
    let (out_r, out_w) = pipe(false)?;
    let (err_r, err_w) = pipe(false)?;
    // Each step names itself in what fails, as which one did is not otherwise plain.
    let step = |what: &'static str| move |e: io::Error| io::Error::new(e.kind(), format!("{what}: {e}"));
    let sid = if sandboxed { Some(container(dir).map_err(step("its AppContainer"))?) } else { None };
    let job = job(memory, sandboxed)?;
    let inherit: [HANDLE; 3] = [in_r.as_raw_handle(), out_w.as_raw_handle(), err_w.as_raw_handle()];
    let caps = SECURITY_CAPABILITIES { AppContainerSid: sid.as_ref().map_or(std::ptr::null_mut(), |s| s.0), Capabilities: std::ptr::null_mut(), CapabilityCount: 0, Reserved: 0 };
    let count = if sandboxed { 2 } else { 1 };
    let app = wide(entry.as_os_str());
    let mut cmd: Vec<u16> = std::iter::once(u16::from(b'"')).chain(entry.as_os_str().encode_wide()).chain([u16::from(b'"'), 0]).collect();
    let mut env: Vec<u16> = Vec::new();
    if let Some(root) = std::env::var_os("SystemRoot") {
        env.extend(OsStr::new("SystemRoot=").encode_wide().chain(root.encode_wide()).chain([0]));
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
            child: Child { process, pid: pi.dwProcessId, _job: job },
            stdin: in_w.into(),
            stdout: out_r.into(),
            stderr: err_r.into(),
        })
    }
}
