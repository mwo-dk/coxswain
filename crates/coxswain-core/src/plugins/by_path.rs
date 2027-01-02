//! A program run by its path, where the system cannot run an open file (macOS, OpenBSD, NetBSD):
//! that its path still names the very file, unchanged, that was opened and hashed (#1932).
//!
//! It is looked at in the child, just before the exec, and once more when the exec is done (in macOS's sandbox,
//! when its helper runs, which starts it): a
//! file put in its place and taken away again has changed the change time of the one that was
//! hashed, as a rename and a write both do and no program can undo. What neither look sees is a
//! folder above it swapped for that moment and back.

use std::ffi::CString;
use std::io;
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::MetadataExt as _;
use std::path::Path;

/// A file as it was when it was opened, and the path it was opened by.
#[derive(Debug, Clone)]
pub(super) struct Opened {
    path: CString,
    /// Its device and inode, and its change time in seconds and nanoseconds.
    was: (u64, u64, i64, i64),
}

impl Opened {
    /// `file`, opened by `path`, before it is hashed.
    pub(super) fn new(path: &Path, file: &std::fs::File) -> io::Result<Opened> {
        let m = file.metadata()?;
        Ok(Opened { path: CString::new(path.as_os_str().as_bytes()).map_err(io::Error::other)?, was: (m.dev(), m.ino(), m.ctime(), m.ctime_nsec()) })
    }

    /// Whether its path names it still, and it did not change. One system call, no allocation:
    /// it runs between fork and exec too.
    // Each system has these numbers in types of its own.
    #[allow(clippy::unnecessary_cast)]
    pub(super) fn still(&self) -> io::Result<()> {
        // SAFETY: lstat fills the struct it is given, for a path that ends with a NUL.
        let mut s: libc::stat = unsafe { std::mem::zeroed() };
        if unsafe { libc::lstat(self.path.as_ptr(), &mut s) } != 0 {
            return Err(io::Error::last_os_error());
        }
        #[cfg(target_os = "netbsd")]
        let nsec = s.st_ctimensec as i64;
        #[cfg(not(target_os = "netbsd"))]
        let nsec = s.st_ctime_nsec as i64;
        // A number: the text of an error does not reach the parent (`said`).
        if (s.st_dev as u64, s.st_ino as u64, s.st_ctime as i64, nsec) == self.was {
            Ok(())
        } else {
            Err(io::Error::from_raw_os_error(libc::ESTALE))
        }
    }
}

/// A start that failed as `still` says, in words.
pub(super) fn said(e: io::Error) -> io::Error {
    if e.raw_os_error() == Some(libc::ESTALE) { io::Error::other("its file changed since it was checked") } else { e }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every way another program could come to stand at the path, or the file be another than
    /// the one hashed: each is seen, and one taken back too.
    #[test]
    fn a_file_swapped_or_written_after_it_was_opened_is_seen() {
        let dir = std::env::temp_dir().join(format!("coxswain-by-path-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (at, other, aside) = (dir.join("entry"), dir.join("other"), dir.join("aside"));
        let opened = || {
            std::fs::write(&at, "one").unwrap();
            let o = Opened::new(&at, &std::fs::File::open(&at).unwrap()).unwrap();
            o.still().unwrap();
            // Past the file system's own clock tick, so a change has another time.
            std::thread::sleep(std::time::Duration::from_millis(50));
            o
        };
        let swapped = |o: &Opened| assert_eq!(o.still().unwrap_err().raw_os_error(), Some(libc::ESTALE));
        // Another file put in its place.
        let o = opened();
        std::fs::write(&other, "two").unwrap();
        std::fs::rename(&other, &at).unwrap();
        swapped(&o);
        // Written in place, its length the same.
        let o = opened();
        std::fs::write(&at, "two").unwrap();
        swapped(&o);
        // A link to the very file.
        let o = opened();
        std::fs::rename(&at, &aside).unwrap();
        std::os::unix::fs::symlink(&aside, &at).unwrap();
        swapped(&o);
        // Moved aside and back.
        std::fs::remove_file(&at).unwrap();
        let o = opened();
        std::fs::rename(&at, &aside).unwrap();
        std::fs::rename(&aside, &at).unwrap();
        swapped(&o);
        // Gone.
        std::fs::remove_file(&at).unwrap();
        assert_eq!(o.still().unwrap_err().raw_os_error(), Some(libc::ENOENT));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
