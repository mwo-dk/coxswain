//! OpenBSD: `unveil` and `pledge`. The child unveils the program's folder and the system's
//! library folders, for reading, and the program itself, for running, and locks that; then it
//! names the promises the program is held to from its exec on. A program started with such
//! promises keeps the unveiled paths too (`execve` drops them only without). So it may read there
//! and use its handles, threads and memory; it has no promise to write, connect, make a socket
//! but a pair of its own, start a process or run a program, nor to send a handle to another.
//! `stdio` lets it signal its own process group (`kill(0, …)`), so it gets a group of its own first:
//! else that would be Coxswain's. Coxswain stops it by its PID, never by its group.

use std::ffi::{CStr, CString};
use std::io;
use std::os::unix::ffi::OsStrExt as _;
use std::path::Path;

/// `error`: a call outside them fails (`ENOSYS`), as in the other systems' sandboxes, rather than
/// ends the program. Not `prot_exec`: the runtime linker may map code without it, until the
/// program itself begins.
const PROMISES: &CStr = c"stdio rpath error";
/// Where the runtime linker, its hints and the system's libraries are.
const READ: &[&CStr] = &[c"/usr/lib", c"/usr/local/lib", c"/usr/libexec/ld.so", c"/var/run/ld.so.hints"];
/// The processor seconds a program may take in all: OpenBSD does not stop it when Coxswain ends,
/// so one that does not end with its input ends here at last.
const CPU: libc::rlim_t = 3600;

/// A sandbox made, to be entered by one child.
pub(crate) struct Prepared {
    dir: CString,
    entry: CString,
}

impl Prepared {
    /// The sandbox for the program `entry` in `dir`.
    pub(crate) fn new(dir: &Path, entry: &Path) -> io::Result<Prepared> {
        let c = |p: &Path| CString::new(p.as_os_str().as_bytes()).map_err(io::Error::other);
        Ok(Prepared { dir: c(dir)?, entry: c(entry)? })
    }

    /// In the child, between fork and exec: the sandbox, then the program. Returns only when that
    /// fails. Only system calls, no allocation.
    pub(crate) fn exec(&self, arg0: &CStr) -> io::Error {
        // SAFETY: setpgid, setrlimit, unveil, pledge and execve take numbers, and strings and
        // structs that live until exec.
        unsafe {
            // Without `proc` it can join no other group afterwards.
            if libc::setpgid(0, 0) != 0 {
                return io::Error::last_os_error();
            }
            let cpu = libc::rlimit { rlim_cur: CPU, rlim_max: CPU };
            if libc::setrlimit(libc::RLIMIT_CPU, &cpu) != 0 {
                return io::Error::last_os_error();
            }
            let own = [(&*self.dir, c"r"), (&*self.entry, c"rx")];
            for (path, may) in READ.iter().map(|p| (*p, c"r")).chain(own) {
                if libc::unveil(path.as_ptr(), may.as_ptr()) != 0 {
                    let e = io::Error::last_os_error();
                    // `/usr/local/lib` or the hints may be missing.
                    if e.raw_os_error() != Some(libc::ENOENT) {
                        return e;
                    }
                }
            }
            if libc::unveil(std::ptr::null(), std::ptr::null()) != 0 || libc::pledge(std::ptr::null(), PROMISES.as_ptr()) != 0 {
                return io::Error::last_os_error();
            }
            let argv = [arg0.as_ptr(), std::ptr::null()];
            let envp: [*const libc::c_char; 1] = [std::ptr::null()];
            libc::execve(self.entry.as_ptr(), argv.as_ptr(), envp.as_ptr());
        }
        io::Error::last_os_error()
    }
}
