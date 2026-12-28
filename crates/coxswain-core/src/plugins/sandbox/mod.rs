//! The system's sandbox for a separate program (#1204): what lets a program the user has not
//! trusted run at all. Inside it a program reads its own folder and the system's libraries, and
//! nothing else of the disk; it makes no network connection and starts no other program. It
//! reads the files it is shown through Coxswain, over its stdin (`program`), as before.
//!
//! | System | The sandbox |
//! |---|---|
//! | FreeBSD | Capsicum: capability mode, the program started by `ld-elf.so.1 -f` with its libraries' folders as handles (`LD_LIBRARY_PATH_FDS`) |
//! | Linux | Landlock (the disk) and a seccomp filter (sockets, new processes, other processes' signals and memory) |
//! | macOS | The system's sandbox profile language, through `/usr/bin/sandbox-exec`, started by a helper with an empty environment |
//! | Windows | An AppContainer of its own with no capabilities, in a job that allows one process |
//! | OpenBSD | `unveil` (the disk) and `pledge` (everything else), both kept across the exec |
//! | NetBSD, illumos, Android | None: programs do not run there, trusted or not (#1703) |
//!
//! Every sandbox fails closed: when it cannot be set up, the program does not start, and only
//! the user's trust runs it, unsandboxed.

#[cfg(target_os = "freebsd")]
mod freebsd;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "openbsd")]
mod openbsd;
#[cfg(windows)]
pub(super) mod windows;

#[cfg(target_os = "freebsd")]
pub(super) use freebsd::Prepared;
#[cfg(target_os = "linux")]
pub(super) use linux::Prepared;
#[cfg(target_os = "macos")]
pub(super) use macos::{Child, command, footprint, used};

#[cfg(target_os = "openbsd")]
pub(super) use openbsd::Prepared;

/// Whether this system has a sandbox for programs at all. Where it has none, no program runs
/// (`Program::new`).
pub const HAS: bool = cfg!(any(target_os = "freebsd", target_os = "linux", target_os = "macos", target_os = "openbsd", windows));

/// Whether an untrusted program can run in the sandbox here: why not, when it cannot (a kernel
/// without Landlock, a system without the sandbox). Asked once.
pub fn ready() -> Result<(), String> {
    static READY: std::sync::OnceLock<Result<(), String>> = std::sync::OnceLock::new();
    READY.get_or_init(check).clone()
}

fn check() -> Result<(), String> {
    #[cfg(target_os = "freebsd")]
    return freebsd::ready();
    #[cfg(target_os = "linux")]
    return linux::ready();
    #[cfg(target_os = "macos")]
    return macos::ready();
    // On OpenBSD every kernel has both calls.
    #[cfg(any(target_os = "openbsd", windows))]
    return Ok(());
    #[allow(unreachable_code)]
    Err("this system has no sandbox for programs".into())
}
