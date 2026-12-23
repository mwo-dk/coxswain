//! The files handed to a plugin's instance, by number: the contract's `host` interface, the same
//! in both engines (`wasm`, `interp`).

use crate::preview::Files;
use std::io::{Read, Seek, SeekFrom};

pub(super) struct Handed {
    files: Files,
    /// Each opened at its first `size` or `read`, and its size then is the most ever read of it.
    open: Vec<Option<(crate::preview::Reader, u64)>>,
    /// Each read waits this long first, for a test of a slow disk.
    #[cfg(test)]
    pub(super) read_delay: std::time::Duration,
    /// The reads made so far.
    #[cfg(test)]
    pub(super) reads: u32,
}

impl Handed {
    pub(super) fn new(files: Files) -> Handed {
        Handed {
            files,
            open: Vec::new(),
            #[cfg(test)]
            read_delay: std::time::Duration::ZERO,
            #[cfg(test)]
            reads: 0,
        }
    }

    /// File `n`, opened at its first use as the apps open it (`Files::open`: file 0 as shown,
    /// the others without following a link), a plain file only. None when there is no such file
    /// or it cannot be read.
    fn file(&mut self, n: u32) -> Option<&mut (crate::preview::Reader, u64)> {
        let i = n as usize;
        if i >= self.open.len() {
            if n >= self.files.len() {
                return None;
            }
            self.open.resize_with(i + 1, || None);
        }
        if self.open[i].is_none() {
            let f = self.files.open(n).ok()?;
            let meta = f.metadata().ok().filter(|m| m.is_file())?;
            self.open[i] = Some((f, meta.len()));
        }
        self.open[i].as_mut()
    }

    /// `host.size`.
    pub(super) fn size(&mut self, n: u32) -> Option<u64> {
        self.file(n).map(|f| f.1)
    }

    /// `host.read`: never past the size the plugin was told, even when the file grows meanwhile.
    pub(super) fn read(&mut self, n: u32, offset: u64, length: u32) -> std::io::Result<Option<Vec<u8>>> {
        #[cfg(test)]
        {
            self.reads += 1;
            std::thread::sleep(self.read_delay);
        }
        let Some((f, size)) = self.file(n) else {
            return Ok(None);
        };
        if offset > *size {
            return Ok(None);
        }
        let take = u64::from(length).min(*size - offset);
        let mut buf = Vec::new();
        f.seek(SeekFrom::Start(offset))?;
        f.take(take).read_to_end(&mut buf)?;
        Ok(Some(buf))
    }
}
