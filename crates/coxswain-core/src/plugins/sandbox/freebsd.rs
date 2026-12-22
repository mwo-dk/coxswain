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
        let fd = CString::new(fd.to_string()).map_err(io::Error::other)?;
        Ok(Prepared { rtld, libs, env, fd })
    }

    /// In the child, between fork and exec: capability mode, then the program through the
    /// runtime linker. Returns only when that fails. Only system calls, no allocation.
    pub(crate) fn exec(&mut self, arg0: &std::ffi::CStr) -> io::Error {
        // SAFETY: fcntl, cap_enter and fexecve take our own handles and strings that live
        // until exec.
        unsafe {
            for l in &self.libs {
                libc::fcntl(l.as_raw_fd(), libc::F_SETFD, 0);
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
