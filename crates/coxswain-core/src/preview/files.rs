//! The files a session is handed, by number: 0 is the file previewed, then its companions, then
//! any file the user picked for the session. A session never sees how a file is stored; it asks
//! for a reader by number, as a plugin asks `host.read`.

use std::io::{self, Read, Seek, SeekFrom};
use std::path::PathBuf;
use std::sync::{Arc, RwLock};

use crate::work::{Counted, Work};

/// Where one file comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    /// A file on disk.
    Path(PathBuf),
    /// Bytes held in memory: a command's output.
    Memory(Arc<[u8]>),
}

/// The files handed to a session. A clone shares the list: the host keeps one to reopen a
/// session it stopped, and a file the user picks ([`Files::add`]) is seen by both.
#[derive(Debug, Clone, Default)]
pub struct Files {
    sources: Arc<RwLock<Vec<Source>>>,
    /// Every byte read through these files, and the items a session makes from them: the
    /// speed gate's counts (`docs/plugins/interactive.md`, "Counting the work").
    work: Work,
    /// How many times the app asked for a search at work to end.
    interrupts: Arc<std::sync::atomic::AtomicU64>,
}

impl Files {
    pub fn new(sources: impl Into<Vec<Source>>) -> Files {
        Files {
            sources: Arc::new(RwLock::new(sources.into())),
            work: Work::default(),
            interrupts: Arc::default(),
        }
    }

    /// One file on disk, as file 0.
    pub fn path(path: impl Into<PathBuf>) -> Files {
        Files::new([Source::Path(path.into())])
    }

    /// Ends the host's search at work on another thread (`find`): a new query, or the preview
    /// closed.
    pub fn interrupt(&self) {
        self.interrupts.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }

    pub(super) fn interrupts(&self) -> u64 {
        self.interrupts.load(std::sync::atomic::Ordering::Relaxed)
    }

    fn list(&self) -> std::sync::RwLockReadGuard<'_, Vec<Source>> {
        self.sources.read().unwrap_or_else(|e| e.into_inner())
    }

    pub fn len(&self) -> u32 {
        self.list().len() as u32
    }

    pub fn is_empty(&self) -> bool {
        self.list().is_empty()
    }

    /// Where file `n` comes from; none when the session was handed no such file.
    pub fn source(&self, n: u32) -> Option<Source> {
        self.list().get(n as usize).cloned()
    }

    /// Adds a file the user picked for the session; its number.
    pub fn add(&self, source: Source) -> u32 {
        let mut list = self.sources.write().unwrap_or_else(|e| e.into_inner());
        list.push(source);
        list.len() as u32 - 1
    }

    /// A file the user typed for the session to pick, as both apps read it: `~` is the home
    /// folder, a relative path is beside file 0; none when that is no file (a folder, nothing).
    pub fn typed(&self, value: &str) -> Option<PathBuf> {
        let home = crate::dirs::home_dir();
        let path = match (value, value.strip_prefix("~/").or_else(|| value.strip_prefix("~\\")), home) {
            ("~", _, Some(h)) => h,
            (_, Some(rest), Some(h)) => h.join(rest),
            _ => match self.source(0) {
                Some(Source::Path(p)) => p.parent().map_or_else(|| value.into(), |b| b.join(value)),
                _ => value.into(),
            },
        };
        path.is_file().then_some(path)
    }

    /// The counts of the work done on these files; clones of `Files` share them.
    pub fn work(&self) -> &Work {
        &self.work
    }

    /// A reader of file `n`, from its start; its bytes are counted in [`Files::work`]. File 0
    /// is the file shown, a link followed; every other (a companion, a file picked) is opened
    /// without following a link and must be a plain file: a file swapped for a link after it was
    /// handed in is refused, the same for the app's renderers as for a plugin, which reads its
    /// files through this too.
    pub fn open(&self, n: u32) -> io::Result<Reader> {
        match self.source(n) {
            Some(Source::Path(p)) if n == 0 => Ok(Reader::File(self.work.counted(open_shown(&p)?))),
            Some(Source::Path(p)) => Ok(Reader::File(self.work.counted(open_plain(&p)?))),
            Some(Source::Memory(b)) => Ok(Reader::Memory(self.work.counted(io::Cursor::new(b)))),
            None => Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!("no file {n}"),
            )),
        }
    }

    /// The size of file `n` in bytes, as [`Files::open`] would open it.
    pub fn size(&self, n: u32) -> io::Result<u64> {
        match self.source(n) {
            Some(Source::Path(p)) if n == 0 => Ok(std::fs::metadata(p)?.len()),
            Some(Source::Path(p)) => Ok(open_plain(&p)?.metadata()?.len()),
            Some(Source::Memory(b)) => Ok(b.len() as u64),
            None => Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!("no file {n}"),
            )),
        }
    }
}

/// File 0, a link followed, without waiting on a pipe a file was swapped for.
fn open_shown(p: &std::path::Path) -> io::Result<std::fs::File> {
    let mut o = std::fs::OpenOptions::new();
    o.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.custom_flags(libc::O_NONBLOCK);
    }
    o.open(p)
}

/// A file opened without following a link and without waiting on a pipe or a device, then
/// refused unless it is a plain file.
fn open_plain(p: &std::path::Path) -> io::Result<std::fs::File> {
    let mut o = std::fs::OpenOptions::new();
    o.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // A link (a reparse point) is opened as itself, and refused below.
        o.custom_flags(0x0020_0000);
    }
    let f = o.open(p)?;
    let m = f.metadata()?;
    if !m.is_file() || m.file_type().is_symlink() {
        return Err(io::Error::other("not a plain file"));
    }
    Ok(f)
}

/// A reader of one file handed in, counted.
pub enum Reader {
    File(Counted<std::fs::File>),
    Memory(Counted<io::Cursor<Arc<[u8]>>>),
}

impl Reader {
    /// The file's metadata, from the handle.
    pub fn metadata(&self) -> io::Result<std::fs::Metadata> {
        match self {
            Reader::File(f) => f.get_ref().metadata(),
            Reader::Memory(_) => Err(io::Error::new(io::ErrorKind::Unsupported, "bytes in memory, no file")),
        }
    }
}

impl Read for Reader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            Reader::File(f) => f.read(buf),
            Reader::Memory(m) => m.read(buf),
        }
    }
}

impl Seek for Reader {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        match self {
            Reader::File(f) => f.seek(pos),
            Reader::Memory(m) => m.seek(pos),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_are_counted_on_the_handle_and_its_clones() {
        let dir = std::env::temp_dir().join(format!("coxswain-files-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("a.txt");
        std::fs::write(&f, b"0123456789").unwrap();
        let files = Files::path(&f);
        let clone = files.clone();
        let mut buf = [0; 4];
        let mut r = clone.open(0).unwrap();
        r.read_exact(&mut buf).unwrap();
        r.seek(SeekFrom::Start(8)).unwrap();
        let mut rest = Vec::new();
        r.read_to_end(&mut rest).unwrap();
        assert_eq!(files.work().bytes(), 6);
        let n = files.add(Source::Path(f.clone()));
        assert_eq!((n, clone.len()), (1, 2), "a picked file is seen by every clone");
        assert!(files.open(2).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A typed file is read as both apps read it (#1464): `~`, beside file 0, absolute; a
    /// folder or nothing is none.
    #[test]
    fn a_typed_file_is_found_from_home_and_beside_the_file() {
        let dir = std::env::temp_dir().join(format!("coxswain-files-typed-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        let (shown, other) = (dir.join("a.txt"), dir.join("sub").join("b.txt"));
        std::fs::write(&shown, b"a").unwrap();
        std::fs::write(&other, b"b").unwrap();
        let files = Files::path(&shown);
        assert_eq!(files.typed("sub/b.txt"), Some(dir.join("sub/b.txt")), "beside file 0");
        assert_eq!(files.typed(other.to_str().unwrap()), Some(other.clone()), "absolute");
        assert_eq!(files.typed("sub"), None, "a folder");
        assert_eq!(files.typed("nothing.txt"), None);
        let home = crate::dirs::home_dir().unwrap();
        std::fs::write(home.join("typed-1464.txt"), b"h").unwrap();
        assert_eq!(files.typed("~/typed-1464.txt"), Some(home.join("typed-1464.txt")), "the home folder");
        assert_eq!(files.typed("~"), None, "home is a folder");
        std::fs::remove_file(home.join("typed-1464.txt")).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A companion or a picked file swapped for a link is refused, by size and by reader alike.
    #[cfg(unix)]
    #[test]
    fn a_file_after_the_first_is_never_read_through_a_link() {
        let dir = std::env::temp_dir().join(format!("coxswain-files-link-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (shown, secret, link) = (dir.join("a.txt"), dir.join("secret"), dir.join("a.idx"));
        std::fs::write(&shown, b"shown").unwrap();
        std::fs::write(&secret, b"secret").unwrap();
        std::os::unix::fs::symlink(&secret, &link).unwrap();
        let files = Files::path(&shown);
        let n = files.add(Source::Path(link.clone()));
        assert!(files.open(n).is_err() && files.size(n).is_err(), "a link after file 0");
        let n = files.add(Source::Path(dir.clone()));
        assert!(files.open(n).is_err(), "a folder");
        let n = files.add(Source::Path(secret.clone()));
        assert_eq!(files.size(n).unwrap(), 6, "a plain file");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
