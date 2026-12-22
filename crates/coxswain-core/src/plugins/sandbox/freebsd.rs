//! FreeBSD: Capsicum. The child enters capability mode, where no path can be opened, no socket
//! connected or bound and no program started, and then runs the runtime linker on the program's
//! open file (`ld-elf.so.1 -f`), which loads its libraries from the folders it is handed as
//! handles (`LD_LIBRARY_PATH_FDS`): the program's own folder and the system's library folders.

use std::ffi::CString;
use std::io;
use std::os::fd::{AsRawFd as _, OwnedFd, RawFd};
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::Path;

const RTLD: &str = "/libexec/ld-elf.so.1";
const LIBS: &[&str] = &["/lib", "/usr/lib", "/usr/local/lib"];

pub(super) fn ready() -> Result<(), String> {
    // Root may start processes past any limit, and capability mode allows fork.
    // SAFETY: a plain call.
    if unsafe { libc::geteuid() } == 0 {
        return Err("Coxswain runs as root, whose programs FreeBSD's sandbox cannot keep from starting processes".into());
    }
    let mut on: libc::c_int = 0;
    let mut len = std::mem::size_of::<libc::c_int>();
    // SAFETY: a known name, and a buffer of the size given.
    let r = unsafe { libc::sysctlbyname(c"kern.features.security_capability_mode".as_ptr(), (&raw mut on).cast(), &mut len, std::ptr::null(), 0) };
    if r != 0 || on == 0 {
        return Err("this FreeBSD kernel has no Capsicum".into());
    }
    if !Path::new(RTLD).is_file() {
        return Err(format!("{RTLD} is missing"));
    }
    Ok(())
}

/// A sandbox made, to be entered by one child.
pub(crate) struct Prepared {
    rtld: OwnedFd,
    /// The program's folder and the library folders, handed to the runtime linker.
    libs: Vec<OwnedFd>,
    env: CString,
    fd: CString,
    entry: RawFd,
    /// What the folders may do in capability mode: look up and read, never change.
    read_dir: libc::cap_rights_t,
    /// The same for the program and the runtime linker, which may also be run.
    run: libc::cap_rights_t,
}

/// `rights` as one set (`cap_rights_init`, a macro in C).
fn rights(rights: &[u64]) -> libc::cap_rights_t {
    // SAFETY: an all-zero set is what `__cap_rights_init` fills in; the list ends in 0.
    unsafe {
        let mut r: libc::cap_rights_t = std::mem::zeroed();
        libc::__cap_rights_init(libc::CAP_RIGHTS_VERSION, &mut r, 0u64);
        for &one in rights {
            libc::__cap_rights_set(&mut r, one, 0u64);
        }
        r
    }
}

impl Prepared {
    /// The sandbox for a program in `dir`, started from the open file `fd`.
    pub(crate) fn new(dir: &Path, fd: RawFd) -> io::Result<Prepared> {
        let open = |p: &Path, dir: bool| {
            let mut o = std::fs::File::options();
            o.read(true).custom_flags(libc::O_CLOEXEC | if dir { libc::O_DIRECTORY } else { 0 });
            o.open(p).map(OwnedFd::from)
        };
        let rtld = open(Path::new(RTLD), false)?;
        let mut libs = vec![open(dir, true)?];
        for l in LIBS {
            match open(Path::new(l), true) {
                Ok(f) => libs.push(f),
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => return Err(e),
            }
        }
        let fds: Vec<String> = libs.iter().map(|f| f.as_raw_fd().to_string()).collect();
        let env = CString::new(format!("LD_LIBRARY_PATH_FDS={}", fds.join(":"))).map_err(io::Error::other)?;
        use libc::{CAP_FCNTL, CAP_FEXECVE, CAP_FSTAT, CAP_FSTATAT, CAP_FSTATFS, CAP_LOOKUP, CAP_MMAP_RX, CAP_READ, CAP_SEEK};
        let read = [CAP_LOOKUP, CAP_READ, CAP_FSTAT, CAP_FSTATAT, CAP_FSTATFS, CAP_MMAP_RX, CAP_FCNTL, CAP_SEEK];
        let (read_dir, run) = (rights(&read), rights(&[&read[..], &[CAP_FEXECVE]].concat()));
        Ok(Prepared { rtld, libs, env, fd: CString::new(fd.to_string()).map_err(io::Error::other)?, entry: fd, read_dir, run })
    }

    /// In the child, between fork and exec: capability mode, then the program through the
    /// runtime linker. Returns only when that fails. Only system calls, no allocation.
    pub(crate) fn exec(&mut self, arg0: &std::ffi::CStr) -> io::Error {
        // SAFETY: fcntl, cap_rights_limit, cap_enter and fexecve take our own handles, rights
        // and strings that live until exec.
        unsafe {
            // Every handle the program keeps, held to reading before capability mode: in it a
            // handle with its full rights could still create, write, rename or remove files.
            for l in &self.libs {
                libc::fcntl(l.as_raw_fd(), libc::F_SETFD, 0);
                if libc::cap_rights_limit(l.as_raw_fd(), &self.read_dir) != 0 {
                    return io::Error::last_os_error();
                }
            }
            // Capability mode allows fork: no process of its own (its user has some already,
            // and root is refused in `ready`), so none can outlive the one Coxswain stops; and
            // should one be made, the program is its reaper, so Coxswain stops it too
            // (`kill_under`).
            if libc::procctl(libc::P_PID, 0, libc::PROC_REAP_ACQUIRE, std::ptr::null_mut()) != 0 {
                return io::Error::last_os_error();
            }
            let none = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
            if libc::setrlimit(libc::RLIMIT_NPROC, &none) != 0 {
                return io::Error::last_os_error();
            }
            for f in [self.entry, self.rtld.as_raw_fd()] {
                if libc::cap_rights_limit(f, &self.run) != 0 {
                    return io::Error::last_os_error();
                }
            }
            if libc::cap_enter() != 0 {
                return io::Error::last_os_error();
            }
            let argv = [c"ld-elf.so.1".as_ptr(), c"-f".as_ptr(), self.fd.as_ptr(), c"--".as_ptr(), arg0.as_ptr(), std::ptr::null()];
            let envp = [self.env.as_ptr(), std::ptr::null()];
            libc::fexecve(self.rtld.as_raw_fd(), argv.as_ptr(), envp.as_ptr());
        }
        io::Error::last_os_error()
    }
}

/// `procctl`'s `PROC_REAP_KILL` argument (`sys/procctl.h`).
#[repr(C)]
struct ReaperKill {
    sig: libc::c_int,
    flags: libc::c_uint,
    subtree: libc::pid_t,
    killed: libc::c_uint,
    first_failed: libc::pid_t,
    pad: [libc::c_uint; 15],
}

/// `procctl`'s `PROC_REAP_STATUS` answer.
#[repr(C)]
struct ReaperStatus {
    flags: libc::c_uint,
    children: libc::c_uint,
    descendants: libc::c_uint,
    reaper: libc::pid_t,
    pid: libc::pid_t,
    pad: [libc::c_uint; 15],
}

/// Every process under `pid`, a running sandboxed program that is their reaper, killed: only
/// when `pid` is a reaper itself. Asked of any other process, the kernel would take the reaper
/// above it (init, for a trusted program), and kill every process of the user.
pub(crate) fn kill_under(pid: u32) {
    const OWNED: libc::c_uint = 1;
    let mut st = ReaperStatus { flags: 0, children: 0, descendants: 0, reaper: 0, pid: 0, pad: [0; 15] };
    // SAFETY: arguments of the kernel's layout, ours for each call.
    unsafe {
        if libc::procctl(libc::P_PID, pid as libc::id_t, libc::PROC_REAP_STATUS, (&raw mut st).cast()) != 0 {
            return;
        }
        if st.flags & OWNED == 0 || st.reaper != pid as libc::pid_t {
            return;
        }
        let mut k = ReaperKill { sig: libc::SIGKILL, flags: 0, subtree: 0, killed: 0, first_failed: 0, pad: [0; 15] };
        libc::procctl(libc::P_PID, pid as libc::id_t, libc::PROC_REAP_KILL, (&raw mut k).cast());
    }
}
