//! The files a session is handed, by number: 0 is the file previewed, then its companions, then
//! any file the user picked for the session. A session never sees how a file is stored; it asks
//! for a reader by number, as a plugin asks `host.read`.

use std::io::{self, Read, Seek, SeekFrom};
use std::path::PathBuf;
use std::sync::{Arc, RwLock};

/// Where one file comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    /// A file on disk.
    Path(PathBuf),
}

/// The files handed to a session. A clone shares the list: the host keeps one to reopen a
/// session it stopped, and a file the user picks ([`Files::add`]) is seen by both.
#[derive(Debug, Clone, Default)]
pub struct Files {
    sources: Arc<RwLock<Vec<Source>>>,
}

impl Files {
    pub fn new(sources: impl Into<Vec<Source>>) -> Files {
        Files {
            sources: Arc::new(RwLock::new(sources.into())),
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

    /// A reader of file `n`, from its start.
    pub fn open(&self, n: u32) -> io::Result<Reader> {
        match self.source(n) {
            Some(Source::Path(p)) => Ok(Reader::File(std::fs::File::open(p)?)),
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
            None => Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!("no file {n}"),
            )),
        }
    }
}

/// A reader of one file handed in.
#[derive(Debug)]
pub enum Reader {
    File(std::fs::File),
}

impl Read for Reader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            Reader::File(f) => f.read(buf),
        }
    }
}

impl Seek for Reader {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        match self {
            Reader::File(f) => f.seek(pos),
        }
    }
}
