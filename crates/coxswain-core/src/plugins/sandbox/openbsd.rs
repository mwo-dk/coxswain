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

/// The oldest OpenBSD whose kernel was read and keeps what was unveiled over an exec made with
/// promises for it. One that dropped it there would leave the whole disk open to be read.
const OLDEST: (u32, u32) = (7, 8);

pub(super) fn ready() -> Result<(), String> {
    let mut buf = [0u8; 32];
    let mut len = buf.len();
    let name = [libc::CTL_KERN, libc::KERN_OSRELEASE];
    // SAFETY: a name and a buffer of our own, with their lengths.
    let r = unsafe { libc::sysctl(name.as_ptr(), 2, buf.as_mut_ptr().cast(), &mut len, std::ptr::null_mut(), 0) };
    let release = if r == 0 { String::from_utf8_lossy(&buf[..len.min(buf.len())]).trim_end_matches('\0').to_string() } else { String::new() };
    if fits(&release) { Ok(()) } else { Err(format!("it needs OpenBSD {}.{} or newer, and this is {release}", OLDEST.0, OLDEST.1)) }
}

/// Whether `release` ("7.9") is `OLDEST` or newer; one that cannot be read is not.
fn fits(release: &str) -> bool {
    release.split_once('.').and_then(|(a, b)| Some((a.parse().ok()?, b.parse().ok()?))).is_some_and(|r: (u32, u32)| r >= OLDEST)
}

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

#[cfg(test)]
mod tests {
    #[test]
    fn an_older_release_or_none_does_not_fit() {
        assert_eq!(["7.8", "7.9", "8.0", "10.0", "7.7", "6.9", "", "x.y"].map(super::fits), [true, true, true, true, false, false, false, false]);
    }
}
