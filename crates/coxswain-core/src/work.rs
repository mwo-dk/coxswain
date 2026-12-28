//! The work a preview does, counted: bytes read and items made (rows, entries, games parsed,
//! lines indexed, pages read, blocks unpacked). The speed gate (`tests/preview_speed.rs`,
//! `docs/plugins/interactive.md`, *The speed gate*) proves with these counts, never a clock, that
//! a preview costs no more than the one it replaces.
//!
//! A `Work` belongs to one handle (a preview's `Files`) and is shared with its reader threads, so
//! parallel tests and the search helper never add to another's count. The number of read calls
//! is not counted: it follows buffer sizes, so a baseline of it breaks on any tuning.

use std::io::{self, BufRead, Read, Seek, SeekFrom};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

/// Counts of one handle's work; clones share them.
#[derive(Clone, Debug, Default)]
pub struct Work(Arc<Counts>);

#[derive(Debug, Default)]
struct Counts {
    bytes: AtomicU64,
    items: AtomicU64,
}

impl Work {
    pub fn new() -> Self {
        Self::default()
    }

    /// `n` more bytes read from a file or an archive member.
    pub fn read(&self, n: u64) {
        self.0.bytes.fetch_add(n, Ordering::Relaxed);
    }

    /// `n` more items made.
    pub fn made(&self, n: u64) {
        self.0.items.fetch_add(n, Ordering::Relaxed);
    }

    pub fn bytes(&self) -> u64 {
        self.0.bytes.load(Ordering::Relaxed)
    }

    pub fn items(&self) -> u64 {
        self.0.items.load(Ordering::Relaxed)
    }

    /// `inner`, with every byte read through it counted here.
    pub fn counted<R>(&self, inner: R) -> Counted<R> {
        Counted { inner, tally: self.clone() }
    }
}

/// Where a `Counted` reader adds what it reads: a `Work` shared with other threads, or a
/// plain count of the reader's own.
pub trait Tally {
    fn add(&mut self, n: u64);
}

impl Tally for Work {
    fn add(&mut self, n: u64) {
        self.read(n);
    }
}

impl Tally for u64 {
    fn add(&mut self, n: u64) {
        *self += n;
    }
}

/// A reader whose bytes read are counted in its tally: in a `Work` (`Work::counted`), what its
/// caller took. Over a buffered reader that is less than the system read ahead
/// (`process_bytes_read`), so a baseline is only ever compared with the same kind of count.
pub struct Counted<R, T = Work> {
    inner: R,
    pub(crate) tally: T,
}

impl<R> Counted<R, u64> {
    /// `inner`, with what is read through it counted from 0 in `tally`.
    pub(crate) fn new(inner: R) -> Self {
        Counted { inner, tally: 0 }
    }
}

impl<R, T> Counted<R, T> {
    pub fn into_inner(self) -> R {
        self.inner
    }
    /// What it reads from, to ask it something that reads nothing (a file's metadata).
    pub fn get_ref(&self) -> &R {
        &self.inner
    }
    /// What it reads from, to look ahead in without counting (`BufRead::fill_buf`).
    pub(crate) fn get_mut(&mut self) -> &mut R {
        &mut self.inner
    }
}

impl<R: Read, T: Tally> Read for Counted<R, T> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.tally.add(n as u64);
        Ok(n)
    }
}

impl<R: BufRead, T: Tally> BufRead for Counted<R, T> {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        self.inner.fill_buf()
    }

    // Counted as taken, not as buffered: what the caller read.
    fn consume(&mut self, n: usize) {
        self.tally.add(n as u64);
        self.inner.consume(n);
    }
}

impl<R: Seek, T> Seek for Counted<R, T> {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        self.inner.seek(to)
    }
}

/// Bytes this process has read through the system so far, on every thread (Linux's
/// `/proc/self/io` `rchar`; `None` elsewhere): the gate's count of bytes read for code that has
/// no `Work` of its own, today's previews. A test binary of one test reads it, so the count is
/// that test's alone; reading it costs the same few bytes each time.
#[doc(hidden)]
pub fn process_bytes_read() -> Option<u64> {
    let s = std::fs::read_to_string("/proc/self/io").ok()?;
    s.lines().find_map(|l| l.strip_prefix("rchar:"))?.trim().parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_bytes_read_and_items_made_on_every_thread_and_clone() {
        let work = Work::new();
        let mut r = work.counted(io::Cursor::new(vec![7u8; 10_000]));
        let mut buf = [0u8; 4096];
        assert_eq!(r.read(&mut buf).unwrap(), 4096);
        r.seek(SeekFrom::Start(9_000)).unwrap();
        let mut rest = vec![];
        r.read_to_end(&mut rest).unwrap();
        assert_eq!((work.bytes(), rest.len()), (4096 + 1000, 1000));
        let other = work.clone();
        std::thread::spawn(move || other.made(3)).join().unwrap();
        work.made(2);
        assert_eq!(work.items(), 5);
        // Another handle's count is its own.
        assert_eq!((Work::new().bytes(), Work::new().items()), (0, 0));
    }

    #[test]
    fn a_buffered_reader_counts_what_was_taken() {
        let work = Work::new();
        let mut r = work.counted(io::BufReader::with_capacity(64, io::Cursor::new(b"one\ntwo\nthree\n".to_vec())));
        let mut line = String::new();
        r.read_line(&mut line).unwrap();
        assert_eq!((line.as_str(), work.bytes()), ("one\n", 4));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_process_count_grows_by_what_is_read() {
        let before = process_bytes_read().unwrap();
        let exe = std::fs::read(std::env::current_exe().unwrap()).unwrap();
        assert!(process_bytes_read().unwrap() - before >= exe.len() as u64);
    }
}
