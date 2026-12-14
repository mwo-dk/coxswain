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
}

impl Files {
    pub fn new(sources: impl Into<Vec<Source>>) -> Files {
        Files {
            sources: Arc::new(RwLock::new(sources.into())),
            work: Work::default(),
        }
    }

    /// One file on disk, as file 0.
    pub fn path(path: impl Into<PathBuf>) -> Files {
        Files::new([Source::Path(path.into())])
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

    /// The counts of the work done on these files; clones of `Files` share them.
    pub fn work(&self) -> &Work {
        &self.work
    }

    /// A reader of file `n`, from its start; its bytes are counted in [`Files::work`].
    pub fn open(&self, n: u32) -> io::Result<Reader> {
        match self.source(n) {
            Some(Source::Path(p)) => Ok(Reader::File(self.work.counted(std::fs::File::open(p)?))),
            Some(Source::Memory(b)) => Ok(Reader::Memory(self.work.counted(io::Cursor::new(b)))),
            None => Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!("no file {n}"),
            )),
        }
    }

    /// The size of file `n` in bytes.
    pub fn size(&self, n: u32) -> io::Result<u64> {
        match self.source(n) {
            Some(Source::Path(p)) => Ok(std::fs::metadata(p)?.len()),
            Some(Source::Memory(b)) => Ok(b.len() as u64),
            None => Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!("no file {n}"),
            )),
        }
    }
}

/// A reader of one file handed in, counted.
pub enum Reader {
    File(Counted<std::fs::File>),
    Memory(Counted<io::Cursor<Arc<[u8]>>>),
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
}
