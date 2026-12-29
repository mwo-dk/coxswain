//! Limits a child process sets on itself, and the watch its parent keeps where they are not
//! enforced: the child that compiles a plugin (`plugins::cache`, wasmtime only), the one that
//! draws a plugin's SVG (`plugins::svg`) and the one that runs an SQL query (`sql`).
// Each is used by a feature (`plugins`, `sql`): a build with neither uses none.
#![allow(dead_code)]

use std::time::Duration;

/// This process's memory held to `bytes`, and no core file: its address space on Unix (enforced
/// on Linux, the BSDs and illumos; macOS does not enforce it, so a parent watches the child's
/// footprint with `resident`), a job of its own on Windows. With `cpu`, its processor time too
/// (user time on Windows): what its work may cost, on a busy machine too, and also when its parent
/// can no longer stop it. False when a limit
/// could not be set.
pub(crate) fn limit_process(bytes: u64, cpu: Option<Duration>) -> bool {
    limit(bytes, bytes, false, cpu)
}

/// This process's private memory held to `data` where the system counts it (`RLIMIT_DATA` on
/// Linux and Android, whose data size holds every private writable map, so what is only reserved
/// does not count; and on OpenBSD, whose data size holds the heap and anonymous maps), else its address space to `space` (FreeBSD, NetBSD, DragonFly,
/// illumos, where reserved memory counts too), a job's memory limit of `data` on Windows; macOS
/// enforces neither, so a parent watches the footprint (`resident`) against `data`. No core
/// file. False when a limit could not be set.
pub(crate) fn limit_private(data: u64, space: u64) -> bool {
    limit(data, space, true, None)
}

fn limit(data: u64, space: u64, private: bool, cpu: Option<Duration>) -> bool {
    #[cfg(windows)]
    let _ = (space, private);
    #[cfg(unix)]
    {
        // Never above the hard limit the process has (a login class's datasize on OpenBSD):
        // lowering it needs no privilege, raising it does.
        let set_to = |what, soft: u64, hard: u64| {
            let mut old = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
            // SAFETY: getrlimit writes the struct it is given.
            let most = if unsafe { libc::getrlimit(what, &mut old) } == 0 { old.rlim_max } else { hard as libc::rlim_t };
            let r = libc::rlimit { rlim_cur: (soft as libc::rlim_t).min(most), rlim_max: (hard as libc::rlim_t).min(most) };
            // SAFETY: setrlimit reads the struct it is given.
            unsafe { libc::setrlimit(what, &r) == 0 }
        };
        let set = |what, n: u64| set_to(what, n, n);
        set(libc::RLIMIT_CORE, 0);
        // OpenBSD has no address-space limit: its data size holds the heap and anonymous maps.
        #[cfg(target_os = "openbsd")]
        let held = {
            let _ = (space, private);
            set(libc::RLIMIT_DATA, data)
        };
        // Linux's data size counts every private writable map (since Linux 4.7), not what is
        // only reserved.
        #[cfg(any(target_os = "linux", target_os = "android"))]
        let held = if private { set(libc::RLIMIT_DATA, data) } else { set(libc::RLIMIT_AS, space) };
        // macOS may refuse an address space it would not enforce anyway: there the parent's
        // watch on the footprint is the cap.
        #[cfg(not(any(target_os = "openbsd", target_os = "linux", target_os = "android")))]
        let held = {
            let _ = (data, private);
            set(libc::RLIMIT_AS, space) || cfg!(target_os = "macos")
        };
        // The hard limit a second later: at the soft one the system sends SIGXCPU, which says why
        // the process ended; at the hard one, SIGKILL.
        held && cpu.is_none_or(|t| set_to(libc::RLIMIT_CPU, t.as_secs().max(1), t.as_secs().max(1) + 1))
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
            info.ProcessMemoryLimit = data as usize;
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

/// Whether a child whose footprint is `footprint` is past `cap`, where watching it is the cap
/// (macOS): a footprint that cannot be read counts as past, so the watch never fails open. Read
/// before the child's exit is looked at, so one that has just ended keeps its own status.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn past(footprint: Option<u64>, cap: u64) -> bool {
    footprint.is_none_or(|r| r > cap)
}

/// The status of a child that was killed, when it had ended by itself first (an exit code, not
/// the kill's signal): it keeps that status. None when the kill ended it. On Windows a kill
/// leaves an exit code too, so there it is never taken for an end by itself.
pub(crate) fn ended_by_itself(status: Option<std::process::ExitStatus>) -> Option<std::process::ExitStatus> {
    status.filter(|s| cfg!(unix) && s.code().is_some())
}

/// A process's physical footprint in bytes, compressed memory included (macOS).
#[cfg(target_os = "macos")]
pub(crate) fn resident(pid: u32) -> Option<u64> {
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
