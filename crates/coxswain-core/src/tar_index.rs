//! What a compressed tar holds, and where each entry starts in it unpacked, kept between runs
//! in the cache (`archive-index/`), by the file's identity: its path, size, modified time and,
//! on Unix, its device and inode. A tar.gz, .bz2, .xz or .zst has no list of its contents: it
//! is unpacked from its start to be listed. With this it is unpacked once; the next listing,
//! in this run or a later one, is read from the cache.
//!
//! An `.xz` made in blocks (xz 5.6 and later make them by default, and `xz -T`) has an index
//! of them at its end: an entry is read from the start of the block it is in, not from the
//! start of the file. A gzip is unpacked once from its start; on the way, every 4 MB, the
//! place a deflate block starts and the 32 KB before it are kept beside the list
//! (`<name>.seek`): an entry is then unpacked from the last such place before it. A zstd of
//! several frames (`pzstd`, `zstd --adapt` in parts) keeps where each frame starts; a bzip2
//! where a block starts, every 4 MB (`Bz`). A zstd of a single frame is still unpacked from its
//! start up to the entry.

use serde::{Deserialize, Serialize};
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

/// An entry as kept: what `archive` lists, and `at`, where it starts in the unpacked tar.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub(crate) struct Listed {
    pub name: String,
    pub size: u64,
    pub dir: bool,
    /// A file, not a folder, a link or a device. A list kept without it is not read, so it is
    /// made again once.
    pub file: bool,
    pub modified: u64,
    pub at: u64,
}

/// Lists kept at most; the oldest go past this.
const KEPT: usize = 256;
/// Bytes of names a kept list holds at most: an archive of a few megabytes can name 50,000
/// entries of 64 KB each, gigabytes to keep. Such a list is not kept; the archive is listed again.
pub(crate) const KEPT_NAMES: usize = 64 << 20;
/// What is kept changes form: an older form is never read. 3: a gzip of many members could be
/// listed short before (#1812), so what was kept before is listed again.
const FORM: &str = "3";

fn folder() -> Option<PathBuf> {
    Some(crate::helper::folder()?.join("archive-index"))
}

/// The file the list of `archive`, as it is now, is kept in.
fn file_for(archive: &Path) -> Option<PathBuf> {
    kept_file(archive, "")
}

/// Whether `archive`'s list, as it is now, is kept: nothing read of it.
pub(crate) fn is_kept(archive: &Path) -> bool {
    file_for(archive).is_some_and(|f| f.is_file())
}

/// The file what is kept of `archive` as it is now goes in, `part` naming which (empty: its
/// list; a container image's tree or one of its layers: `container_image`).
pub(crate) fn kept_file(archive: &Path, part: &str) -> Option<PathBuf> {
    let m = std::fs::metadata(archive).ok()?;
    #[cfg(unix)]
    let (dev, ino) = {
        use std::os::unix::fs::MetadataExt;
        (m.dev(), m.ino())
    };
    #[cfg(not(unix))]
    let (dev, ino) = (0u64, 0u64);
    let when = m
        .modified()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_nanos();
    let mut h = blake3::Hasher::new();
    h.update(FORM.as_bytes());
    h.update(archive.as_os_str().as_encoded_bytes());
    for n in [m.len(), dev, ino] {
        h.update(&n.to_le_bytes());
    }
    h.update(&when.to_le_bytes());
    // Nothing for a list, so a list kept before keeps its name.
    h.update(part.as_bytes());
    Some(folder()?.join(format!("{}.json", &h.finalize().to_hex()[..32])))
}

/// The last kept file read (a list, or points), by its path, size and modified time, and what
/// it held: one file out of a compressed tar after another parsed the whole list (up to
/// `KEPT_NAMES`) and inflated every window of its points for each (#1821).
struct Last<T> {
    at: Option<(PathBuf, u64, std::time::SystemTime)>,
    held: Option<std::sync::Arc<T>>,
}

#[cfg(not(test))]
static LAST_LIST: std::sync::Mutex<Last<Vec<Listed>>> = std::sync::Mutex::new(Last { at: None, held: None });
#[cfg(not(test))]
static LAST_POINTS: std::sync::Mutex<Last<Vec<Point>>> = std::sync::Mutex::new(Last { at: None, held: None });

// A test's own, so tests on other threads never take its place.
#[cfg(test)]
thread_local! {
    static LAST_LIST: std::sync::Mutex<Last<Vec<Listed>>> = const { std::sync::Mutex::new(Last { at: None, held: None }) };
    static LAST_POINTS: std::sync::Mutex<Last<Vec<Point>>> = const { std::sync::Mutex::new(Last { at: None, held: None }) };
}

/// `held` in the slot `last` names.
#[cfg(not(test))]
fn in_slot<S, R>(last: &'static S, f: impl FnOnce(&S) -> R) -> R {
    f(last)
}

#[cfg(test)]
fn in_slot<S: 'static, R>(last: &'static std::thread::LocalKey<S>, f: impl FnOnce(&S) -> R) -> R {
    last.with(f)
}

/// Bytes of a kept list held in memory at most (its file's size; a huge list is read each time,
/// as before, rather than held for the rest of the run).
const HELD_LIST: u64 = 16 << 20;
/// Bytes of a points file held at most: its windows are kept packed, and unpacked when read.
const HELD_POINTS: u64 = 4 << 20;

/// What the kept file `file` holds, read by `read` unless it is the last one read and has not
/// changed since; `read`'s bytes counted in `work`. Held only when the file has `most` bytes
/// or fewer.
fn held<T>(last: &std::sync::Mutex<Last<T>>, file: &Path, most: u64, work: &crate::work::Work, read: impl FnOnce(&Path) -> Option<T>) -> Option<std::sync::Arc<T>> {
    let m = std::fs::metadata(file).ok()?;
    let at = (file.to_path_buf(), m.len(), m.modified().ok()?);
    {
        let l = last.lock().unwrap_or_else(|e| e.into_inner());
        if l.at.as_ref() == Some(&at) {
            return l.held.clone();
        }
    }
    let all = std::sync::Arc::new(read(file)?);
    work.read(m.len());
    let mut l = last.lock().unwrap_or_else(|e| e.into_inner());
    // Too large to hold: the one held before goes too, so nothing large stays for the run.
    (l.at, l.held) = if m.len() <= most { (Some(at), Some(all.clone())) } else { (None, None) };
    Some(all)
}

/// The kept list of `archive`, if it has not changed since it was made and can be read.
/// The bytes of the kept list are counted in `work` as read, when they are read.
pub(crate) fn load(archive: &Path, work: &crate::work::Work) -> Option<std::sync::Arc<Vec<Listed>>> {
    // Only of an archive that can be read now: what a user may no longer read is not told.
    File::open(archive).ok()?;
    let file = file_for(archive)?;
    in_slot(&LAST_LIST, |l| held(l, &file, HELD_LIST, work, load_json))
}

/// What a write cut short (`.tmp`, `.seek-tmp`) left in `dir`, a day old: removed, so the count
/// of lists is all there is. A `.seek` with no `.json` is a layer's points (or those of a list
/// never kept): it counts as a list of its own and goes, the oldest first, past `KEPT`.
fn strays(dir: &Path) {
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        let stray = match p.extension().and_then(|x| x.to_str()) {
            Some("tmp" | "seek-tmp") => true,
            _ => false,
        };
        let old = || e.metadata().and_then(|m| m.modified()).is_ok_and(|t| t.elapsed().unwrap_or_default().as_secs() > 24 * 3600);
        if stray && old() {
            let _ = std::fs::remove_file(&p);
        }
    }
}

/// Keeps the whole list of `archive`, written whole or not at all; the oldest lists go past
/// `KEPT`.
pub(crate) fn save(archive: &Path, all: &[Listed]) {
    if all.iter().map(|l| l.name.len()).sum::<usize>() > KEPT_NAMES {
        return;
    }
    if let Some(to) = file_for(archive) {
        save_json(&to, all);
    }
}

/// The files kept, but those that hold the restart points of a list kept next to them.
fn kept(dir: &Path) -> Vec<(std::time::SystemTime, PathBuf)> {
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| match p.extension().and_then(|x| x.to_str()) {
            Some("json") => true,
            // A layer's points have no list of their own: they count as one.
            Some("seek") => !p.with_extension("json").exists(),
            _ => false,
        })
        .filter_map(|p| Some((std::fs::metadata(&p).ok()?.modified().ok()?, p)))
        .collect()
}

/// Makes room for one more: the oldest go past `KEPT`, a list with its points.
fn make_room(dir: &Path) {
    strays(dir);
    let mut old = kept(dir);
    if old.len() >= KEPT {
        old.sort();
        for (_, p) in &old[..=old.len() - KEPT] {
            let _ = std::fs::remove_file(p);
            let _ = std::fs::remove_file(p.with_extension("seek"));
        }
    }
}

/// Keeps `value` at `to` (a `kept_file`), written whole or not at all.
pub(crate) fn save_json<T: Serialize + ?Sized>(to: &Path, value: &T) {
    let Some(dir) = folder() else { return };
    if crate::fs::private_dir(&dir).is_err() {
        return;
    }
    make_room(&dir);
    let tmp = to.with_extension("tmp");
    let written = File::create(&tmp).and_then(|f| {
        let mut w = io::BufWriter::new(f);
        serde_json::to_writer(&mut w, value).map_err(io::Error::other)?;
        io::Write::flush(&mut w)
    });
    if written.and_then(|()| std::fs::rename(&tmp, to)).is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
}

/// What `save_json` kept at `to`, if it can be read.
pub(crate) fn load_json<T: serde::de::DeserializeOwned>(to: &Path) -> Option<T> {
    serde_json::from_reader(io::BufReader::new(File::open(to).ok()?)).ok()
}

// ---------------------------------------------------------------- xz in blocks

/// A block of an xz file: where it starts in the file, its size there (unpadded), and how
/// much it unpacks to.
#[derive(Clone, Copy, Debug)]
struct Block {
    start: u64,
    unpadded: u64,
    unpacked: u64,
}

/// An xz number: seven bits a byte, the lowest first, nine bytes at most.
fn number(b: &[u8], i: &mut usize) -> Option<u64> {
    let mut n = 0u64;
    for k in 0..9 {
        let byte = *b.get(*i)?;
        *i += 1;
        n |= u64::from(byte & 0x7f) << (7 * k);
        if byte & 0x80 == 0 {
            return Some(n);
        }
    }
    None
}

fn put_number(out: &mut Vec<u8>, mut n: u64) {
    while n >= 0x80 {
        out.push((n as u8) | 0x80);
        n >>= 7;
    }
    out.push(n as u8);
}

fn crc32(b: &[u8]) -> u32 {
    let mut c = flate2::Crc::new();
    c.update(b);
    c.sum()
}

/// The most bytes of an xz index read, and the most blocks kept of it: a million blocks (24 MB
/// in memory) is a terabyte in xz's own blocks of a megabyte or more. Past either, the file is
/// read from its start, as one not in blocks.
const INDEX_MAX: u64 = 16 << 20;
const MOST_BLOCKS: u64 = 1 << 20;

/// The stream header and blocks of an xz file of one stream, and where its index starts.
/// `None` for anything else (several streams, padding after it, a damaged index): it is then
/// read from its start, as before.
fn blocks(f: &mut File) -> io::Result<Option<([u8; 12], Vec<Block>, u64)>> {
    let len = f.metadata()?.len();
    if len < 24 {
        return Ok(None);
    }
    let mut head = [0u8; 12];
    f.seek(SeekFrom::Start(0))?;
    f.read_exact(&mut head)?;
    let mut foot = [0u8; 12];
    f.seek(SeekFrom::End(-12))?;
    f.read_exact(&mut foot)?;
    if &head[..6] != b"\xfd7zXZ\0" || &foot[10..] != b"YZ" || head[6..8] != foot[8..10] {
        return Ok(None);
    }
    if crc32(&foot[4..10]) != u32::from_le_bytes(foot[..4].try_into().unwrap()) {
        return Ok(None);
    }
    let size = (u64::from(u32::from_le_bytes(foot[4..8].try_into().unwrap())) + 1) * 4;
    if size > INDEX_MAX || size + 24 > len {
        return Ok(None);
    }
    let index_start = len - 12 - size;
    let mut index = vec![0u8; size as usize];
    f.seek(SeekFrom::Start(index_start))?;
    f.read_exact(&mut index)?;
    let body = &index[..index.len() - 4];
    if index[0] != 0
        || crc32(body) != u32::from_le_bytes(index[index.len() - 4..].try_into().unwrap())
    {
        return Ok(None);
    }
    let mut i = 1;
    let Some(n) = number(body, &mut i).filter(|&n| n <= MOST_BLOCKS) else {
        return Ok(None);
    };
    let (mut out, mut start) = (vec![], 12u64);
    for _ in 0..n {
        let (Some(unpadded), Some(unpacked)) = (number(body, &mut i), number(body, &mut i)) else {
            return Ok(None);
        };
        if unpadded == 0 || start.checked_add(unpadded).is_none_or(|e| e > index_start) {
            return Ok(None);
        }
        out.push(Block {
            start,
            unpadded,
            unpacked,
        });
        start += unpadded.div_ceil(4) * 4;
    }
    // Blocks and index meet: one stream, nothing between.
    Ok((start == index_start && n > 1).then_some((head, out, index_start)))
}

/// The unpacked tar `path` (an xz file) from `at` on, when it is in blocks: an xz stream of
/// its own made of the block `at` is in and those after it (the file's header, those blocks as
/// they are in the file, and an index of them), and how many unpacked bytes of it come before
/// `at`. `None` when the file is not in blocks.
fn xz_from(path: &Path, at: u64) -> io::Result<Option<(Box<dyn Read>, u64)>> {
    let mut f = File::open(path)?;
    let Some((head, all, index_start)) = blocks(&mut f)? else {
        return Ok(None);
    };
    let mut before = 0u64;
    let Some(k) = all.iter().position(|b| {
        let here = at < before + b.unpacked;
        if !here {
            before += b.unpacked;
        }
        here
    }) else {
        return Ok(None);
    };
    let mut index = vec![0u8];
    put_number(&mut index, (all.len() - k) as u64);
    for b in &all[k..] {
        put_number(&mut index, b.unpadded);
        put_number(&mut index, b.unpacked);
    }
    while index.len() % 4 != 0 {
        index.push(0);
    }
    let c = crc32(&index);
    index.extend_from_slice(&c.to_le_bytes());
    let mut foot = vec![];
    foot.extend_from_slice(&((index.len() / 4 - 1) as u32).to_le_bytes());
    foot.extend_from_slice(&head[6..8]);
    let c = crc32(&foot);
    let mut tail = c.to_le_bytes().to_vec();
    tail.extend_from_slice(&foot);
    tail.extend_from_slice(b"YZ");
    index.extend_from_slice(&tail);
    f.seek(SeekFrom::Start(all[k].start))?;
    let blocks = io::BufReader::new(f).take(index_start - all[k].start);
    let stream = io::Cursor::new(head.to_vec())
        .chain(blocks)
        .chain(io::Cursor::new(index));
    Ok(Some((
        crate::archive::xz(stream, false),
        at - before,
    )))
}

// ---------------------------------------------------------------- gzip and zstd restart points

/// A place a compressed tar can be unpacked from besides its start: `file` bytes into the
/// file, `out` bytes into the tar. In a gzip, a boundary between deflate blocks: the `bits`
/// last bits of the byte before `file` (kept in `bit_buf`) begin the next block, and `window`
/// is what was unpacked just before it (32 KB at most), which the next blocks refer back into.
/// In a zstd, the start of a frame, which needs nothing before it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Point {
    pub(crate) file: u64,
    pub(crate) out: u64,
    bits: u8,
    bit_buf: u8,
    window: Vec<u8>,
}

/// Where the points of a pass are gathered, to be kept once the tar was listed whole.
pub(crate) type Points = std::rc::Rc<std::cell::RefCell<Vec<Point>>>;

/// Unpacked bytes between two points of a gzip, at first: at most this is unpacked to no use
/// to reach an entry.
const GZ_EVERY: u64 = 4 << 20;
/// Points of a gzip at most (with their windows, 32 MB unpacked): past it every other one goes
/// and they are twice as far apart.
const GZ_POINTS: usize = 1024;
/// Points of a zstd at most: one a frame, past it every other one goes.
const ZST_POINTS: usize = 1 << 16;

struct Record {
    points: Points,
    every: u64,
    next: u64,
    max: usize,
}

impl Record {
    fn new(points: Points, every: u64, max: usize) -> Self {
        Record { points, every, next: every, max }
    }

    fn push(&mut self, p: Point) {
        let mut all = self.points.borrow_mut();
        self.next = p.out + self.every;
        all.push(p);
        if all.len() > self.max {
            let mut keep = false;
            all.retain(|_| {
                keep = !keep;
                !keep
            });
            self.every *= 2;
        }
    }
}

const WINDOW: usize = 32 << 10;

#[derive(PartialEq)]
enum Stage {
    Header,
    Body,
    Trailer,
    End,
}

/// A gzip (of one member or more) unpacked as it is read, noting restart points when asked.
pub(crate) struct Gz<R> {
    src: R,
    /// Bytes of `src` used.
    file: u64,
    dec: Box<miniz_oxide::inflate::core::DecompressorOxide>,
    /// The last 32 KB unpacked, wrapping round at `at`.
    dict: Box<[u8]>,
    at: usize,
    /// Unpacked and not yet handed on: from, how many.
    ready: (usize, usize),
    out: u64,
    stage: Stage,
    members: u64,
    /// The check of the member, unless it was entered in its middle.
    crc: Option<flate2::Crc>,
    record: Option<Record>,
}

impl<R: io::BufRead> Gz<R> {
    pub(crate) fn new(src: R, note: Option<Points>) -> Self {
        Gz {
            src,
            file: 0,
            dec: Box::default(),
            dict: vec![0; WINDOW].into_boxed_slice(),
            at: 0,
            ready: (0, 0),
            out: 0,
            stage: Stage::Header,
            members: 0,
            crc: None,
            record: note.map(|p| Record::new(p, GZ_EVERY, GZ_POINTS)),
        }
    }

    /// Unpacked from `p` on, `src` read from `p.file` on.
    pub(crate) fn from(src: R, p: &Point) -> Self {
        use miniz_oxide::inflate::core::{BlockBoundaryState, DecompressorOxide};
        let mut g = Gz::new(src, None);
        g.dec = Box::new(DecompressorOxide::from_block_boundary_state(&BlockBoundaryState {
            num_bits: p.bits,
            bit_buf: p.bit_buf,
            ..Default::default()
        }));
        g.dict[WINDOW - p.window.len()..].copy_from_slice(&p.window);
        (g.file, g.out, g.stage, g.members) = (p.file, p.out, Stage::Body, 1);
        g
    }

    fn exact(&mut self, b: &mut [u8]) -> io::Result<()> {
        self.src.read_exact(b)?;
        self.file += b.len() as u64;
        Ok(())
    }

    fn past_zero(&mut self) -> io::Result<()> {
        loop {
            let b = self.src.fill_buf()?;
            if b.is_empty() {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            let (n, done) = match b.iter().position(|&c| c == 0) {
                Some(i) => (i + 1, true),
                None => (b.len(), false),
            };
            self.src.consume(n);
            self.file += n as u64;
            if done {
                return Ok(());
            }
        }
    }

    /// Reads a member's header; false at the end, or before what follows the last member that
    /// is no gzip (as `gzip -d` leaves it).
    fn header(&mut self) -> io::Result<bool> {
        let mut h = [0u8; 10];
        if self.members == 0 {
            self.exact(&mut h)?;
            if h[..3] != [0x1f, 0x8b, 8] {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "not a gzip file"));
            }
        } else {
            // Read, not looked at with `fill_buf`: that hands back what is left in the buffer,
            // perhaps 1 or 2 bytes of the next member, without filling it (#1812). Only the
            // end of the file stops it short.
            let mut n = 0;
            while n < 3 {
                match self.src.read(&mut h[n..3]) {
                    Ok(0) => break,
                    Ok(k) => n += k,
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                    Err(e) => return Err(e),
                }
            }
            self.file += n as u64;
            if n < 3 || h[..3] != [0x1f, 0x8b, 8] {
                return Ok(false);
            }
            self.exact(&mut h[3..])?;
        }
        let flags = h[3];
        if flags & 4 != 0 {
            let mut n = [0u8; 2];
            self.exact(&mut n)?;
            let n = u64::from(u16::from_le_bytes(n));
            if io::copy(&mut (&mut self.src).take(n), &mut io::sink())? != n {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            self.file += n;
        }
        for bit in [8, 16] {
            if flags & bit != 0 {
                self.past_zero()?;
            }
        }
        if flags & 2 != 0 {
            self.exact(&mut [0u8; 2])?;
        }
        self.members += 1;
        Ok(true)
    }

    fn inflate(&mut self) -> io::Result<()> {
        use miniz_oxide::inflate::TINFLStatus as S;
        use miniz_oxide::inflate::core::inflate_flags as f;
        let input = self.src.fill_buf()?;
        let mut flags = if input.is_empty() { 0 } else { f::TINFL_FLAG_HAS_MORE_INPUT };
        if self.record.as_ref().is_some_and(|r| self.out >= r.next) {
            flags |= f::TINFL_FLAG_STOP_ON_BLOCK_BOUNDARY;
        }
        let (status, used, made) =
            miniz_oxide::inflate::core::decompress(&mut self.dec, input, &mut self.dict, self.at, flags);
        self.src.consume(used);
        self.file += used as u64;
        if let Some(c) = &mut self.crc {
            c.update(&self.dict[self.at..self.at + made]);
        }
        self.ready = (self.at, made);
        self.at = (self.at + made) % WINDOW;
        self.out += made as u64;
        match status {
            S::Done => self.stage = Stage::Trailer,
            S::BlockBoundary => {
                if let (Some(st), Some(r)) = (self.dec.block_boundary_state(), &mut self.record) {
                    let have = self.out.min(WINDOW as u64) as usize;
                    let mut window = Vec::with_capacity(WINDOW);
                    window.extend_from_slice(&self.dict[self.at..]);
                    window.extend_from_slice(&self.dict[..self.at]);
                    window.drain(..WINDOW - have);
                    r.push(Point {
                        file: self.file,
                        out: self.out,
                        bits: st.num_bits,
                        bit_buf: st.bit_buf,
                        window,
                    });
                }
            }
            S::NeedsMoreInput | S::HasMoreOutput => {}
            S::FailedCannotMakeProgress => return Err(io::ErrorKind::UnexpectedEof.into()),
            _ => return Err(io::Error::new(io::ErrorKind::InvalidData, "damaged gzip data")),
        }
        Ok(())
    }
}

impl<R: io::BufRead> Read for Gz<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        loop {
            if self.ready.1 > 0 || buf.is_empty() {
                let n = self.ready.1.min(buf.len());
                buf[..n].copy_from_slice(&self.dict[self.ready.0..self.ready.0 + n]);
                self.ready = (self.ready.0 + n, self.ready.1 - n);
                return Ok(n);
            }
            match self.stage {
                Stage::End => return Ok(0),
                Stage::Header => {
                    if self.header()? {
                        *self.dec = Default::default();
                        self.crc = Some(flate2::Crc::new());
                        self.stage = Stage::Body;
                    } else {
                        self.stage = Stage::End;
                    }
                }
                Stage::Body => self.inflate()?,
                Stage::Trailer => {
                    let mut t = [0u8; 8];
                    self.exact(&mut t)?;
                    if let Some(c) = self.crc.take()
                        && (c.sum().to_le_bytes() != t[..4] || c.amount().to_le_bytes() != t[4..])
                    {
                        return Err(io::Error::new(io::ErrorKind::InvalidData, "gzip check failed"));
                    }
                    self.stage = Stage::Header;
                }
            }
        }
    }
}

/// A zstd of one frame or more (skippable frames passed over) unpacked as it is read, noting
/// where each frame starts when asked.
pub(crate) struct Zst<R> {
    src: crate::work::Counted<R, u64>,
    dec: ruzstd::decoding::FrameDecoder,
    open: bool,
    out: u64,
    record: Option<Record>,
}

impl<R: io::BufRead> Zst<R> {
    pub(crate) fn new(src: R, note: Option<Points>) -> Self {
        Zst {
            src: crate::work::Counted::new(src),
            dec: ruzstd::decoding::FrameDecoder::new(),
            open: false,
            out: 0,
            record: note.map(|p| Record { points: p, every: 0, next: 0, max: ZST_POINTS }),
        }
    }

    /// Unpacked from the frame at `p` on, `src` read from `p.file` on.
    pub(crate) fn from(src: R, p: &Point) -> Self {
        let mut z = Zst::new(src, None);
        (z.src.tally, z.out) = (p.file, p.out);
        z
    }
}

impl<R: io::BufRead> Read for Zst<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        use ruzstd::decoding::errors::{FrameDecoderError as E, ReadFrameHeaderError as H};
        loop {
            if self.open {
                if self.dec.can_collect() > 0 || buf.is_empty() {
                    let n = self.dec.read(buf)?;
                    self.out += n as u64;
                    return Ok(n);
                }
                if !self.dec.is_finished() {
                    self.dec
                        .decode_blocks(&mut self.src, ruzstd::decoding::BlockDecodingStrategy::UptoBlocks(1))
                        .map_err(io::Error::other)?;
                    continue;
                }
                self.open = false;
            }
            if self.src.get_mut().fill_buf()?.is_empty() {
                return Ok(0);
            }
            let (file, out) = (self.src.tally, self.out);
            match self.dec.reset(&mut self.src) {
                Ok(()) => {
                    self.open = true;
                    if let Some(r) = &mut self.record {
                        r.push(Point { file, out, bits: 0, bit_buf: 0, window: vec![] });
                    }
                }
                Err(E::ReadFrameHeaderError(H::SkipFrame { length, .. })) => {
                    let n = u64::from(length);
                    if io::copy(&mut (&mut self.src).take(n), &mut io::sink())? != n {
                        return Err(io::ErrorKind::UnexpectedEof.into());
                    }
                }
                Err(e) => return Err(io::Error::other(e)),
            }
        }
    }
}

// ---------------------------------------------------------------- bzip2 restart points

/// The 48 bits a bzip2 block starts with, and those its stream ends with.
const BZ_BLOCK: u64 = 0x3141_5926_5359;
const BZ_END: u64 = 0x1772_4538_5090;
const BZ_MASK: u64 = (1 << 48) - 1;

/// `n` bits (at most 57) of `b`, whose first byte is byte `base` of the file, from bit `at` of
/// the file on, the highest first, as bzip2 writes them; none when they are not all in `b`.
fn bz_bits(b: &[u8], base: u64, at: u64, n: u32) -> Option<u64> {
    let first = usize::try_from((at / 8).checked_sub(base)?).ok()?;
    let bytes = b.get(first..first + (at % 8 + u64::from(n)).div_ceil(8) as usize)?;
    let v = bytes.iter().fold(0u128, |v, &x| (v << 8) | u128::from(x));
    let spare = bytes.len() as u32 * 8 - (at % 8) as u32 - n;
    Some(((v >> spare) & ((1u128 << n) - 1)) as u64)
}

/// A place in a bzip2 stream a block starts, found while it is unpacked, kept until the end of
/// its stream says which check it ends with from there.
struct BzStart {
    bit: u64,
    out: u64,
    /// The stream's check of the blocks before it, and its number in the stream (from 1).
    before: u32,
    nth: u32,
}

/// A bzip2 (of one stream or more, as `pbzip2` makes them) unpacked as it is read, noting
/// where blocks start when asked. Its blocks are not byte-aligned, nor is where they start
/// written anywhere: the 48 bits a block starts with are looked for in the packed bytes, and
/// the decoder is given bytes only up to each such place; where it has unpacked everything
/// before and stops for want of more, a block starts, its output so far the block's place in
/// the tar. The same 48 bits by chance inside a block stop it with no new output: passed over.
/// The stream's own check, the blocks' checks combined, says at its end whether every block
/// was found; if not, none of that stream is kept.
pub(crate) struct Bz<R> {
    src: R,
    eof: bool,
    /// Packed bytes from `base` in the file on; those before `pos` were given to the decoder
    /// (a few kept, for the end of a stream).
    buf: Vec<u8>,
    base: u64,
    pos: usize,
    /// The last 64 bits looked through for block starts, and where block starts are ahead.
    reg: u64,
    ahead: std::collections::VecDeque<u64>,
    dec: Option<bzip2::Decompress>,
    /// The stream being unpacked: where it starts, its block size (`1`–`9`), its blocks so far
    /// and their check combined, the output where the decoder last stopped at a block start.
    start: u64,
    level: u8,
    blocks: u32,
    check: u32,
    stopped: Option<u64>,
    /// The check before the last block start, and the output there.
    last: (u32, u64),
    streams: u64,
    out: u64,
    record: Option<Record>,
    every: u64,
    next: u64,
    starts: Vec<BzStart>,
    /// A test's: a block start looked for every this many bits too, to show those by chance
    /// are passed over.
    #[cfg(test)]
    false_every: u64,
}

impl<R: Read> Bz<R> {
    pub(crate) fn new(src: R, note: Option<Points>) -> Self {
        Bz {
            src,
            eof: false,
            buf: vec![],
            base: 0,
            pos: 0,
            reg: 0,
            ahead: Default::default(),
            dec: None,
            start: 0,
            level: 0,
            blocks: 0,
            check: 0,
            stopped: None,
            last: (0, 0),
            streams: 0,
            out: 0,
            record: note.map(|p| Record::new(p, GZ_EVERY, GZ_POINTS)),
            every: GZ_EVERY,
            next: 0,
            starts: vec![],
            #[cfg(test)]
            false_every: 0,
        }
    }

    /// More packed bytes (false at the end), looked through for block starts as they come.
    fn more(&mut self) -> io::Result<bool> {
        if self.eof {
            return Ok(false);
        }
        // What the decoder has, but the last 16 bytes (the end of a stream is read from them).
        let gone = self.pos.saturating_sub(16);
        if gone > (1 << 20) {
            self.buf.drain(..gone);
            self.base += gone as u64;
            self.pos -= gone;
        }
        let had = self.buf.len();
        self.buf.resize(had + (256 << 10), 0);
        let n = loop {
            match self.src.read(&mut self.buf[had..]) {
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                r => break r,
            }
        };
        let n = n.inspect_err(|_| self.buf.truncate(had))?;
        self.buf.truncate(had + n);
        if n == 0 {
            self.eof = true;
            return Ok(false);
        }
        for i in had..had + n {
            self.reg = (self.reg << 8) | u64::from(self.buf[i]);
            let end = (self.base + i as u64 + 1) * 8;
            // Each of the eight places the 48 bits can end in this byte, the earliest first.
            for k in (0..8).rev() {
                if end >= 48 + k && (self.reg >> k) & BZ_MASK == BZ_BLOCK {
                    self.ahead.push_back(end - k - 48);
                }
            }
            #[cfg(test)]
            if self.false_every > 0 && (end / 8).is_multiple_of(self.false_every) {
                self.ahead.push_back(end - 13);
                self.ahead.make_contiguous().sort_unstable();
            }
        }
        Ok(true)
    }

    /// Bytes up to `end` in the file at hand (false: the file ends before).
    fn have(&mut self, end: u64) -> io::Result<bool> {
        while self.base + (self.buf.len() as u64) < end {
            if !self.more()? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// The decoder stopped at a block start `bit`, all before it unpacked.
    fn block_at(&mut self, bit: u64) -> io::Result<()> {
        // The same output as the last stop: the 48 bits by chance, inside the block.
        if self.stopped == Some(self.out) {
            return Ok(());
        }
        self.stopped = Some(self.out);
        if !self.have((bit + 80).div_ceil(8))? {
            return Ok(());
        }
        let Some(crc) = bz_bits(&self.buf, self.base, bit + 48, 32) else { return Ok(()) };
        self.blocks += 1;
        self.last = (self.check, self.out);
        if self.record.is_some() && self.out >= self.next {
            self.next = self.out + self.every;
            self.starts.push(BzStart { bit, out: self.out, before: self.check, nth: self.blocks });
        }
        self.check = self.check.rotate_left(1) ^ crc as u32;
        Ok(())
    }

    /// The stream ended at byte `end`: its points are kept when its own check is what the
    /// blocks found make.
    fn stream_end(&mut self, end: u64) {
        let mut starts = std::mem::take(&mut self.starts);
        // A block start with nothing after it was the 48 bits by chance in the stream's end.
        if self.blocks > 0 && self.last.1 == self.out {
            (self.blocks, self.check) = (self.blocks - 1, self.last.0);
            starts.retain(|s| s.out < self.out);
        }
        let Some(r) = &mut self.record else { return };
        // Its end: the 48 bits, the check, and up to 7 bits to fill the last byte.
        let found = (0..8).map(|pad| end * 8 - 80 - pad).find(|&at| {
            bz_bits(&self.buf, self.base, at, 48) == Some(BZ_END)
                && bz_bits(&self.buf, self.base, at + 48, 32) == Some(u64::from(self.check))
        });
        let Some(eos) = found else { return };
        let spacing = r.every;
        for s in starts {
            // The check of the blocks from this one to the end, as a stream of them alone ends.
            let from_here = self.check ^ s.before.rotate_left((self.blocks - s.nth + 1) % 32);
            let mut window = vec![self.level];
            window.extend_from_slice(&eos.to_le_bytes());
            window.extend_from_slice(&from_here.to_le_bytes());
            r.push(Point { file: s.bit / 8, out: s.out, bits: (s.bit % 8) as u8, bit_buf: 0, window });
        }
        // Too many: every other one went, and they are twice as far apart from here on.
        self.every *= r.every / spacing;
    }
}

impl<R: Read> Read for Bz<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        loop {
            if self.dec.is_none() {
                let at = self.base + self.pos as u64;
                self.have(at + 4)?;
                let h = &self.buf[self.pos..];
                if h.len() < 4 || &h[..3] != b"BZh" || !(b'1'..=b'9').contains(&h[3]) {
                    // What follows the last stream that is no bzip2 is left, as bzip2 -d does.
                    if self.streams == 0 {
                        return Err(io::Error::new(io::ErrorKind::InvalidData, "not a bzip2 file"));
                    }
                    return Ok(0);
                }
                (self.start, self.level, self.blocks, self.check, self.stopped) = (at, h[3], 0, 0, None);
                self.streams += 1;
                self.dec = Some(bzip2::Decompress::new(false));
                self.ahead.retain(|&b| b >= (at + 4) * 8);
            }
            let at = self.base + self.pos as u64;
            let have = self.base + self.buf.len() as u64;
            // One the decoder is already past (never, but for a stream it misreads): its
            // stream's check then tells, and nothing of it is kept.
            while self.ahead.front().is_some_and(|b| b.div_ceil(8) < at) {
                self.ahead.pop_front();
            }
            // Up to the next block start, else all but the last bytes (where one may begin).
            let (limit, stop) = match self.ahead.front() {
                Some(&b) if b.div_ceil(8) <= have => (b.div_ceil(8), Some(b)),
                _ if self.eof => (have, None),
                _ => (have.saturating_sub(8).max(at), None),
            };
            let dec = self.dec.as_mut().expect("a stream is open");
            let (was_in, was_out) = (dec.total_in(), dec.total_out());
            let status = dec
                .decompress(&self.buf[self.pos..(limit - self.base) as usize], buf)
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
            let (used, made) = ((dec.total_in() - was_in) as usize, (dec.total_out() - was_out) as usize);
            self.pos += used;
            self.out += made as u64;
            if status == bzip2::Status::StreamEnd {
                let end = self.start + dec.total_in();
                self.dec = None;
                self.stream_end(end);
                self.ahead.retain(|&b| b >= end * 8);
            } else if made == 0 && used == 0 {
                match stop {
                    Some(b) if at == limit => {
                        self.ahead.pop_front();
                        self.block_at(b)?;
                    }
                    // The last bytes were held back until the file's end was known.
                    _ if at == limit => {
                        if !self.more()? && at == have {
                            return Err(io::ErrorKind::UnexpectedEof.into());
                        }
                    }
                    _ => return Err(io::Error::new(io::ErrorKind::InvalidData, "damaged bzip2 data")),
                }
            }
            if made > 0 {
                return Ok(made);
            }
        }
    }
}

/// The packed bytes of a bzip2 from a block start on, made a stream of their own: a header of
/// the stream's block size, the bits from the block to the stream's end shifted to whole bytes,
/// the check of those blocks alone, then the file as it is from the next stream on.
struct BzFrom<R> {
    src: R,
    /// Bits to drop of the first byte, bits of the stream's blocks still to take.
    skip: u32,
    left: u64,
    /// Bytes of the file to pass over between the stream's end and the next one.
    gap: u64,
    tail: Option<u32>,
    acc: u64,
    n: u32,
    ready: Vec<u8>,
    at: usize,
}

impl<R: Read> BzFrom<R> {
    /// `src` read from byte `p.file` on.
    fn new(src: R, p: &Point) -> Option<Self> {
        let w = &p.window;
        if w.len() != 13 || !(b'1'..=b'9').contains(&w[0]) {
            return None;
        }
        let eos = u64::from_le_bytes(w[1..9].try_into().ok()?);
        let check = u32::from_le_bytes(w[9..13].try_into().ok()?);
        let bit = p.file * 8 + u64::from(p.bits);
        let left = (eos + 48).checked_sub(bit)?;
        let gap = (eos + 80).div_ceil(8) - (bit + left).div_ceil(8);
        Some(BzFrom { src, skip: u32::from(p.bits), left, gap, tail: Some(check), acc: 0, n: 0, ready: vec![b'B', b'Z', b'h', w[0]], at: 0 })
    }

    fn put(&mut self, v: u64, n: u32) {
        self.acc = (self.acc << n) | v;
        self.n += n;
        while self.n >= 8 {
            self.n -= 8;
            self.ready.push((self.acc >> self.n) as u8);
        }
        self.acc &= (1 << self.n) - 1;
    }
}

impl<R: Read> Read for BzFrom<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        loop {
            if self.at < self.ready.len() {
                let n = (self.ready.len() - self.at).min(buf.len());
                buf[..n].copy_from_slice(&self.ready[self.at..self.at + n]);
                self.at += n;
                return Ok(n);
            }
            self.ready.clear();
            self.at = 0;
            if self.left > 0 {
                let mut chunk = vec![0u8; ((u64::from(self.skip) + self.left).div_ceil(8)).min(64 << 10) as usize];
                let k = self.src.read(&mut chunk)?;
                if k == 0 {
                    return Err(io::ErrorKind::UnexpectedEof.into());
                }
                for &b in &chunk[..k] {
                    let take = (8 - self.skip).min(self.left as u32);
                    self.put(u64::from(b >> (8 - self.skip - take)) & ((1 << take) - 1), take);
                    (self.skip, self.left) = (0, self.left - u64::from(take));
                }
            } else if let Some(check) = self.tail.take() {
                self.put(u64::from(check), 32);
                if self.n > 0 {
                    self.put(0, 8 - self.n);
                }
            } else if self.gap > 0 {
                let n = io::copy(&mut (&mut self.src).take(self.gap), &mut io::sink())?;
                if n == 0 {
                    return Err(io::ErrorKind::UnexpectedEof.into());
                }
                self.gap -= n;
            } else {
                return self.src.read(buf);
            }
        }
    }
}

/// The file the restart points of `archive`'s kept list are kept in, next to it.
fn points_file(archive: &Path) -> Option<PathBuf> {
    Some(file_for(archive)?.with_extension("seek"))
}

const POINTS_MAGIC: &[u8; 8] = b"CXSEEK1\n";

/// Keeps the restart points of `archive`, if there is more than one: one at its start is no use.
pub(crate) fn save_points(archive: &Path, all: &[Point]) {
    if let Some(to) = points_file(archive) {
        save_points_to(&to, all);
    }
}

/// Keeps `all` at `to` (a `.seek` file), unless none is past the start.
pub(crate) fn save_points_to(to: &Path, all: &[Point]) {
    let to = to.to_path_buf();
    // Points of their own (a container image's layer) count as one kept: room is made first.
    if let Some(dir) = folder().filter(|_| !to.with_extension("json").exists()) {
        if crate::fs::private_dir(&dir).is_err() {
            return;
        }
        make_room(&dir);
    }
    if all.iter().filter(|p| p.out > 0).count() == 0 {
        let _ = std::fs::remove_file(&to);
        return;
    }
    let mut b = POINTS_MAGIC.to_vec();
    b.extend_from_slice(&(all.len() as u32).to_le_bytes());
    for p in all {
        let w = if p.window.is_empty() {
            vec![]
        } else {
            miniz_oxide::deflate::compress_to_vec(&p.window, 1)
        };
        b.extend_from_slice(&p.file.to_le_bytes());
        b.extend_from_slice(&p.out.to_le_bytes());
        b.extend_from_slice(&[p.bits, p.bit_buf]);
        b.extend_from_slice(&(p.window.len() as u32).to_le_bytes());
        b.extend_from_slice(&(w.len() as u32).to_le_bytes());
        b.extend_from_slice(&w);
    }
    let tmp = to.with_extension("seek-tmp");
    if std::fs::write(&tmp, &b).and_then(|()| std::fs::rename(&tmp, &to)).is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
}

/// The kept restart points of `archive`, in order, if they can be read whole.
fn load_points(archive: &Path) -> Option<std::sync::Arc<Vec<Point>>> {
    let file = points_file(archive)?;
    in_slot(&LAST_POINTS, |l| held(l, &file, HELD_POINTS, &crate::work::Work::default(), load_points_from))
}

/// The restart points kept at `from` (a `.seek` file), in order, if they can be read whole.
pub(crate) fn load_points_from(from: &Path) -> Option<Vec<Point>> {
    let b = std::fs::read(from).ok()?;
    let mut b = b.strip_prefix(POINTS_MAGIC.as_slice())?;
    let mut take = |n: usize| -> Option<&[u8]> {
        let (h, t) = b.split_at_checked(n)?;
        b = t;
        Some(h)
    };
    let n = u32::from_le_bytes(take(4)?.try_into().ok()?);
    let mut all: Vec<Point> = vec![];
    for _ in 0..n {
        let file = u64::from_le_bytes(take(8)?.try_into().ok()?);
        let out = u64::from_le_bytes(take(8)?.try_into().ok()?);
        let (bits, bit_buf) = (take(1)?[0], take(1)?[0]);
        let len = u32::from_le_bytes(take(4)?.try_into().ok()?) as usize;
        let packed = u32::from_le_bytes(take(4)?.try_into().ok()?) as usize;
        let w = take(packed)?;
        let window = if len == 0 {
            vec![]
        } else {
            miniz_oxide::inflate::decompress_to_vec_with_limit(w, WINDOW).ok()?
        };
        if window.len() != len || bits > 7 || all.last().is_some_and(|l| l.out > out || l.file > file) {
            return None;
        }
        all.push(Point { file, out, bits, bit_buf, window });
    }
    Some(all)
}

/// The unpacked tar `path` (a gzip or zstd) from a kept restart point at or before `at` on, and
/// how many unpacked bytes of it come before `at`. `None` when none is kept before `at`.
fn kept_from(path: &Path, pack: crate::archive::Pack, at: u64) -> io::Result<Option<(Box<dyn Read>, u64)>> {
    let Some(p) = load_points(path).and_then(|all| all.iter().rev().find(|p| p.out <= at && p.out > 0).cloned()) else {
        return Ok(None);
    };
    let mut f = File::open(path)?;
    f.seek(SeekFrom::Start(p.file))?;
    let src = io::BufReader::new(crate::stop::Reader(f));
    Ok(resume(pack, src, &p).map(|r| (r, at - p.out)))
}

/// `src`, read from `p.file` on, unpacked from the restart point `p` on: the one way back into
/// each kind of stream (`Pack::unpack` starts them). `None` for an xz, whose blocks are found
/// otherwise (`xz_from`), or a bzip2 block `p` does not start.
pub(crate) fn resume<'a, R: io::BufRead + 'a>(pack: crate::archive::Pack, src: R, p: &Point) -> Option<Box<dyn Read + 'a>> {
    use crate::archive::Pack;
    Some(match pack {
        Pack::None => Box::new(src),
        Pack::Gz => Box::new(Gz::from(src, p)),
        Pack::Bz2 => Box::new(bzip2::read::MultiBzDecoder::new(BzFrom::new(src, p)?)),
        Pack::Xz => return None,
        Pack::Zst => Box::new(Zst::from(src, p)),
    })
}

/// The restart points kept of `path` as it is now (`save_points`), read once by a reader that
/// goes to many places in it (a game file's games).
pub(crate) fn points_of(path: &Path) -> Option<Vec<Point>> {
    load_points(path).map(|all| all.to_vec())
}

/// `path` (a gzip or a zstd) unpacked from `p` on, one of `points_of`'s.
pub(crate) fn from_point(path: &Path, gz: bool, p: &Point) -> io::Result<Box<dyn Read>> {
    let mut f = File::open(path)?;
    f.seek(SeekFrom::Start(p.file))?;
    let src = io::BufReader::new(f);
    Ok(if gz { Box::new(Gz::from(src, p)) } else { Box::new(Zst::from(src, p)) })
}

/// The unpacked tar `path` from a place at or before `at` on that is not its start, when
/// there is one (an xz in blocks, a gzip or zstd listed whole before), and how many unpacked
/// bytes of it come before `at`.
pub(crate) fn from(path: &Path, pack: crate::archive::Pack, at: u64) -> io::Result<Option<(Box<dyn Read>, u64)>> {
    match pack {
        crate::archive::Pack::Xz => xz_from(path, at),
        crate::archive::Pack::Gz | crate::archive::Pack::Bz2 | crate::archive::Pack::Zst => kept_from(path, pack, at),
        _ => Ok(None),
    }
}

/// The file `name` of the tar `archive` from byte `offset` of its own on, and how many bytes
/// were unpacked to get there: from a kept place before it (an xz in blocks, a gzip, bzip2 or
/// zstd listed whole before), or by seeking in a plain tar. `None` when there is no such place
/// (the caller unpacks the entry from its start). Two reads: the header, for where the data
/// starts, and the data from the place before `offset`.
pub(crate) fn entry_from(archive: &Path, pack: crate::archive::Pack, name: &str, offset: u64) -> io::Result<Option<(Box<dyn Read>, u64)>> {
    let plain = pack == crate::archive::Pack::None;
    // Where the entry's header starts (a compressed tar: kept in its list) and, for a plain
    // tar, where its data does, found by seeking from header to header.
    let (at, size, mut data) = if plain {
        let r = crate::archive::PaxSized::new(File::open(archive)?);
        let (mut found, spot) = (None, r.spot());
        let mut tar = tar::Archive::new(r);
        // A name given twice (as the list says): the later file, the one that comes out, as tar
        // gives it; else the first, and nothing after it is read.
        let twice = crate::archive::listed_twice(archive, &|n| n == name)?;
        crate::archive::tar_named(tar.entries_with_seek()?, &crate::work::Work::default(), |n, _, e| {
            if n == name && e.header().entry_type().is_file() {
                found = Some((e.size(), spot.data(e.raw_file_position())));
            }
            Ok(twice || found.is_none())
        })?;
        // A sparse file's data is not stored as it is read: from the start.
        let Some((size, Some(data))) = found else { return Ok(None) };
        (0, size, Some(data))
    } else {
        let Some(l) = load(archive, &crate::work::Work::default()).and_then(|all| all.iter().rfind(|l| l.name == name && l.file).cloned()) else { return Ok(None) };
        (l.at, l.size, None)
    };
    if offset == 0 || offset >= size {
        return Ok(None);
    }
    // The tar unpacked from `from` on, and the bytes unpacked to reach it; `start` when no
    // place is kept before (only for the header: the data is not then restarted at).
    let open = |place: u64, start: bool| -> io::Result<Option<(Box<dyn Read>, u64)>> {
        let found = if plain {
            let mut f = File::open(archive)?;
            f.seek(SeekFrom::Start(place))?;
            Some((Box::new(io::BufReader::new(crate::stop::Reader(f))) as Box<dyn Read>, 0))
        } else {
            match (from(archive, pack, place)?, start) {
                (None, true) => Some((crate::archive::unpacked(archive, pack, None, &crate::work::Work::default())?, place)),
                (found, _) => found,
            }
        };
        let Some((mut r, skip)) = found else { return Ok(None) };
        if io::copy(&mut (&mut r).take(skip), &mut io::sink())? != skip {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        Ok(Some((r, skip)))
    };
    // No place kept before the wanted byte: nothing to restart from, so the header is not read
    // either (that would unpack the tar up to it for nothing).
    if !plain && from(archive, pack, at + offset)?.is_none() {
        return Ok(None);
    }
    let mut head = 0;
    if data.is_none() {
        let Some((r, n)) = open(at, true)? else { return Ok(None) };
        let r = crate::archive::PaxSized::new(r);
        let spot = r.spot();
        let mut tar = tar::Archive::new(r);
        let mut entries = tar.entries()?;
        let e = entries.next().ok_or(io::ErrorKind::UnexpectedEof)??;
        // A sparse file or anything else whose bytes are not the listed ones: from the start.
        let Some(start) = spot.data(e.raw_file_position()).filter(|_| e.size() == size && e.header().entry_type().is_file()) else {
            return Ok(None);
        };
        (head, data) = (n, Some(at + start));
    }
    let Some((r, body)) = open(data.unwrap_or(0) + offset, false)? else { return Ok(None) };
    Ok(Some((Box::new(r.take(size - offset)), head + body)))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What a cut write or a list never kept left goes after a day; a list and its points stay.
    #[test]
    fn strays_of_the_archive_index_go_after_a_day() {
        let d = std::env::temp_dir().join(format!("coxswain-tar-strays-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(2 * 86400);
        for n in ["a.json", "a.seek", "b.seek", "c.tmp", "d.seek-tmp", "e.tmp-new"] {
            std::fs::write(d.join(n), "x").unwrap();
            std::fs::File::options().write(true).open(d.join(n)).unwrap().set_modified(old).unwrap();
        }
        std::fs::write(d.join("f.tmp"), "now").unwrap();
        strays(&d);
        for n in ["a.json", "a.seek", "b.seek", "e.tmp-new", "f.tmp"] {
            assert!(d.join(n).exists(), "{n}");
        }
        for n in ["c.tmp", "d.seek-tmp"] {
            assert!(!d.join(n).exists(), "{n}");
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn an_xz_in_blocks_is_read_from_the_block_an_offset_is_in() {
        let d = crate::pictures::tests::folder("xz-blocks");
        let data: Vec<u8> = (0..3_000_000u32)
            .flat_map(|i| (i % 251).to_le_bytes())
            .collect();
        let xz = d.join("data.xz");
        // Blocks of 1 MB, as xz -T makes them (of its own size).
        let mut opts = lzma_rust2::XzOptions::with_preset(1);
        opts.set_block_size(Some(std::num::NonZeroU64::new(1 << 20).unwrap()));
        let mut w = lzma_rust2::XzWriter::new(File::create(&xz).unwrap(), opts).unwrap();
        io::Write::write_all(&mut w, &data).unwrap();
        w.finish().unwrap();
        for at in [
            0u64,
            1,
            (1 << 20) - 1,
            1 << 20,
            5_000_000,
            data.len() as u64 - 1,
        ] {
            let (mut r, skip) = xz_from(&xz, at).unwrap().expect("in blocks");
            io::copy(&mut (&mut r).take(skip), &mut io::sink()).unwrap();
            let mut got = vec![];
            r.read_to_end(&mut got).unwrap();
            assert_eq!(got, &data[at as usize..], "from {at}");
        }
        assert!(
            xz_from(&xz, data.len() as u64).unwrap().is_none(),
            "past the end"
        );
        // One block, or no xz at all: read from the start, as before.
        let one = d.join("one.xz");
        let mut w = lzma_rust2::XzWriter::new(
            File::create(&one).unwrap(),
            lzma_rust2::XzOptions::with_preset(1),
        )
        .unwrap();
        io::Write::write_all(&mut w, &data[..1000]).unwrap();
        w.finish().unwrap();
        assert!(xz_from(&one, 10).unwrap().is_none());
        std::fs::write(d.join("not.xz"), b"not an xz file, not at all, no").unwrap();
        assert!(xz_from(&d.join("not.xz"), 0).unwrap().is_none());
        // A damaged index is never followed.
        let mut bad = std::fs::read(&xz).unwrap();
        let n = bad.len();
        bad[n - 20] ^= 0xff;
        std::fs::write(d.join("bad.xz"), &bad).unwrap();
        assert!(xz_from(&d.join("bad.xz"), 0).unwrap().is_none());
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn a_compressed_tar_is_listed_once_and_its_files_read_from_their_block() {
        let d = crate::pictures::tests::folder("tar-index");
        // Files of 400 KB of numbers, a long name among them, in an xz of 256 KB blocks.
        let mut b = tar::Builder::new(vec![]);
        let body = |i: u32| -> Vec<u8> {
            (0..100_000u32)
                .flat_map(|n| (n ^ i).to_le_bytes())
                .collect()
        };
        let long = format!("{}/last.bin", "deep".repeat(40));
        let names: Vec<String> = (0..6)
            .map(|i| format!("part{i}.bin"))
            .chain([long.clone()])
            .collect();
        for (i, name) in names.iter().enumerate() {
            let data = body(i as u32);
            let mut h = tar::Header::new_gnu();
            h.set_size(data.len() as u64);
            h.set_mode(0o644);
            b.append_data(&mut h, name, &data[..]).unwrap();
        }
        let plain = b.into_inner().unwrap();
        let xz = d.join("parts.tar.xz");
        let mut opts = lzma_rust2::XzOptions::with_preset(1);
        opts.set_block_size(Some(std::num::NonZeroU64::new(256 << 10).unwrap()));
        let mut w = lzma_rust2::XzWriter::new(File::create(&xz).unwrap(), opts).unwrap();
        io::Write::write_all(&mut w, &plain).unwrap();
        w.finish().unwrap();
        assert!(load(&xz, &crate::work::Work::default()).is_none());
        let (listed, more) = crate::archive::list(&xz, 1000).unwrap();
        assert!(!more && listed.len() == names.len());
        let kept = load(&xz, &crate::work::Work::default()).expect("kept after a whole listing");
        assert_eq!(
            kept.iter().map(|l| l.name.clone()).collect::<Vec<_>>(),
            names
        );
        // Each one comes out whole, from its block.
        for (i, name) in names.iter().enumerate() {
            let out = d.join(format!("out{i}"));
            std::fs::create_dir_all(&out).unwrap();
            let got = crate::archive::copy_out(&xz, name, &out, None, false).unwrap();
            assert_eq!(std::fs::read(got).unwrap(), body(i as u32), "{name}");
        }
        // Changed: listed again, never from the old list.
        std::fs::write(&xz, b"no longer an archive").unwrap();
        assert!(load(&xz, &crate::work::Work::default()).is_none());
        // A list of names too long to keep is not kept.
        save(&xz, &[Listed { name: "n".repeat(KEPT_NAMES + 1), size: 0, dir: false, file: true, modified: 0, at: 0 }]);
        assert!(load(&xz, &crate::work::Work::default()).is_none());
        std::fs::remove_dir_all(d).unwrap();
    }

    /// Data that compresses as real files do, neither all alike nor all noise.
    fn sample(n: usize, seed: u32) -> Vec<u8> {
        let mut x = seed.wrapping_mul(2_654_435_761) | 1;
        (0..n)
            .map(|i| {
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                if i % 7 < 4 { b"the quick brown fox "[i % 20] } else { (x % 40) as u8 + b'0' }
            })
            .collect()
    }

    fn tar_of(files: &[(String, Vec<u8>)]) -> Vec<u8> {
        let mut b = tar::Builder::new(vec![]);
        for (name, data) in files {
            let mut h = tar::Header::new_gnu();
            h.set_size(data.len() as u64);
            h.set_mode(0o644);
            b.append_data(&mut h, name, &data[..]).unwrap();
        }
        b.into_inner().unwrap()
    }

    fn gzip(data: &[u8]) -> Vec<u8> {
        let mut w = flate2::write::GzEncoder::new(vec![], flate2::Compression::default());
        io::Write::write_all(&mut w, data).unwrap();
        w.finish().unwrap()
    }

    #[test]
    fn a_gzip_is_unpacked_from_its_start_and_from_each_point_alike() {
        let data = sample(13 << 20, 1);
        // Two members, as `cat a.gz b.gz` makes, the second with a name in its header.
        let mut gz = gzip(&data[..9 << 20]);
        let mut second = flate2::GzBuilder::new().filename("b").write(vec![], flate2::Compression::default());
        io::Write::write_all(&mut second, &data[9 << 20..]).unwrap();
        gz.extend(second.finish().unwrap());
        let points = Points::default();
        let mut got = vec![];
        Gz::new(&gz[..], Some(points.clone())).read_to_end(&mut got).unwrap();
        assert!(got == data, "unpacked whole");
        let all = points.borrow().clone();
        assert!(all.len() >= 2, "a point every 4 MB: {}", all.len());
        for p in &all {
            let mut r = Gz::from(&gz[p.file as usize..], p);
            let mut got = vec![];
            r.read_to_end(&mut got).unwrap();
            assert!(got == data[p.out as usize..], "from {}", p.out);
        }
        // A damaged check is told, never passed over.
        let mut bad = gz.clone();
        let n = bad.len();
        bad[n - 6] ^= 1;
        assert!(Gz::new(&bad[..], None).read_to_end(&mut vec![]).is_err());
        assert!(Gz::new(&b"not gzip at all"[..], None).read_to_end(&mut vec![]).is_err());
        // What follows the last member that is no gzip is left, as gzip -d leaves it.
        let mut tail = gzip(b"hello");
        tail.extend_from_slice(&[0; 100]);
        let mut got = vec![];
        Gz::new(&tail[..], None).read_to_end(&mut got).unwrap();
        assert_eq!(got, b"hello");
    }

    #[test]
    fn a_member_starting_one_or_two_bytes_before_the_buffer_ends_is_read() {
        // `fill_buf` hands back what is left in the buffer without filling it: a member that
        // starts 1 or 2 bytes before its end was once taken for what follows the last member.
        let first = gzip(b"the first member");
        for left in [1, 2, 3] {
            let mut gz = first.clone();
            gz.extend(gzip(b"and the second"));
            gz.extend(gzip(b"and the third"));
            let mut got = vec![];
            Gz::new(io::BufReader::with_capacity(first.len() + left, &gz[..]), None).read_to_end(&mut got).unwrap();
            assert_eq!(got, b"the first memberand the secondand the third", "{left} left");
        }
        // What follows the last member that is no gzip is still left, cut by the buffer too.
        let mut tail = gzip(b"hello");
        let n = tail.len();
        tail.extend_from_slice(&[0x1f, 0x8b, 0]);
        for cap in [n + 1, n + 2] {
            let mut got = vec![];
            Gz::new(io::BufReader::with_capacity(cap, &tail[..]), None).read_to_end(&mut got).unwrap();
            assert_eq!(got, b"hello");
        }
    }

    #[test]
    fn a_zstd_of_frames_is_unpacked_from_each_frame() {
        let data = sample(3 << 20, 2);
        let mut zst = vec![];
        for (i, part) in data.chunks(1 << 20).enumerate() {
            if i == 1 {
                // A skippable frame between them.
                zst.extend_from_slice(&0x184D_2A50u32.to_le_bytes());
                zst.extend_from_slice(&3u32.to_le_bytes());
                zst.extend_from_slice(b"abc");
            }
            zst.extend(ruzstd::encoding::compress_to_vec(part, ruzstd::encoding::CompressionLevel::Fastest));
        }
        let points = Points::default();
        let mut got = vec![];
        Zst::new(&zst[..], Some(points.clone())).read_to_end(&mut got).unwrap();
        assert!(got == data, "every frame unpacked");
        let all = points.borrow().clone();
        assert_eq!(all.iter().map(|p| p.out).collect::<Vec<_>>(), [0, 1 << 20, 2 << 20]);
        for p in &all {
            let mut got = vec![];
            Zst::from(&zst[p.file as usize..], p).read_to_end(&mut got).unwrap();
            assert!(got == data[p.out as usize..], "from {}", p.out);
        }
    }

    fn bzip2(data: &[u8], level: u32) -> Vec<u8> {
        let mut w = bzip2::write::BzEncoder::new(vec![], bzip2::Compression::new(level));
        io::Write::write_all(&mut w, data).unwrap();
        w.finish().unwrap()
    }

    /// Unpacked by `Bz`, noting a block start every `every` bytes, and the points noted.
    fn bz_whole(bz: &[u8], every: u64, false_every: u64) -> io::Result<(Vec<u8>, Vec<Point>)> {
        let points = Points::default();
        let mut r = Bz::new(bz, Some(points.clone()));
        (r.every, r.false_every) = (every, false_every);
        let mut got = vec![];
        r.read_to_end(&mut got)?;
        let all = points.borrow().clone();
        Ok((got, all))
    }

    #[test]
    fn a_bzip2_is_unpacked_from_its_start_and_from_each_block_alike() {
        let data = sample(1_500_000, 3);
        // Blocks of 100 KB; two streams, as `cat a.bz2 b.bz2` and pbzip2 make.
        let mut bz = bzip2(&data[..1_000_000], 1);
        bz.extend(bzip2(&data[1_000_000..], 2));
        let (got, all) = bz_whole(&bz, 150_000, 0).unwrap();
        assert!(got == data, "unpacked whole");
        let mut whole = vec![];
        bzip2::read::MultiBzDecoder::new(&bz[..]).read_to_end(&mut whole).unwrap();
        assert!(whole == data);
        let out: Vec<u64> = all.iter().map(|p| p.out).collect();
        assert!(out.len() >= 8 && out.windows(2).all(|w| w[1] >= w[0] + 150_000), "{out:?}");
        let (_, every_block) = bz_whole(&bz, 1, 0).unwrap();
        assert_eq!(every_block.len(), 11 + 3, "every block of both streams");
        assert!(every_block.iter().any(|p| p.out == 1_000_000), "the second stream's start");
        for p in &all {
            let mut got = vec![];
            bzip2::read::MultiBzDecoder::new(BzFrom::new(&bz[p.file as usize..], p).unwrap()).read_to_end(&mut got).unwrap();
            assert!(got == data[p.out as usize..], "from {} (bit {})", p.out, p.bits);
        }
        // The 48 bits by chance inside a block (made here every 37 bytes) are passed over.
        let (got, again) = bz_whole(&bz, 150_000, 37).unwrap();
        assert!(got == data);
        assert_eq!(again, all);
        // A damaged block is told, never passed over.
        let mut bad = bz.clone();
        bad[200_000] ^= 0x10;
        assert!(bz_whole(&bad, 150_000, 0).is_err());
        assert!(bz_whole(b"not bzip2 at all", 150_000, 0).is_err());
        // What follows the last stream that is no bzip2 is left, as bzip2 -d leaves it.
        let mut tail = bzip2(b"hello", 9);
        tail.extend_from_slice(&[0; 100]);
        assert_eq!(bz_whole(&tail, 1, 0).unwrap().0, b"hello");
    }

    /// Times for docs/reference/performance.md: `COXSWAIN_BENCH_TAR=<a .tar.bz2>` with a
    /// stand-in cache (`XDG_CACHE_HOME`), in release, `-- --ignored --nocapture`.
    #[test]
    #[ignore = "a measurement, on a large .tar.bz2 named by COXSWAIN_BENCH_TAR"]
    fn bench_tar_bz2() {
        let Some(tar) = std::env::var_os("COXSWAIN_BENCH_TAR").map(PathBuf::from) else { return };
        let t = std::time::Instant::now();
        let mut whole = 0;
        let _ = std::fs::remove_file(file_for(&tar).unwrap());
        io::copy(&mut bzip2::read::MultiBzDecoder::new(io::BufReader::new(File::open(&tar).unwrap())), &mut io::sink())
            .map(|n| whole = n)
            .unwrap();
        eprintln!("unpacked whole by MultiBzDecoder: {whole} bytes in {:?}", t.elapsed());
        let t = std::time::Instant::now();
        let (listed, _) = crate::archive::list(&tar, 1_000_000).unwrap();
        eprintln!("listed ({} entries) with points noted: {:?}", listed.len(), t.elapsed());
        let points = load_points(&tar).expect("points kept");
        let size = std::fs::metadata(points_file(&tar).unwrap()).unwrap().len();
        eprintln!("{} points, {size} bytes kept", points.len());
        let all = load(&tar, &crate::work::Work::default()).unwrap();
        let files: Vec<&Listed> = all.iter().filter(|l| !l.dir && l.size > 0).collect();
        let out = std::env::temp_dir().join(format!("bench-bz2-{}", std::process::id()));
        for (what, l) in [("middle", files[files.len() / 2]), ("last", files[files.len() - 1])] {
            std::fs::create_dir_all(&out).unwrap();
            let t = std::time::Instant::now();
            crate::archive::copy_out(&tar, &l.name, &out, None, false).unwrap();
            let from_point = t.elapsed();
            std::fs::remove_dir_all(&out).unwrap();
            let t = std::time::Instant::now();
            let mut r = bzip2::read::MultiBzDecoder::new(io::BufReader::new(File::open(&tar).unwrap()));
            io::copy(&mut (&mut r).take(l.at + 512 + l.size), &mut io::sink()).unwrap();
            eprintln!("{what} file out: {from_point:?} from a point, {:?} from the start", t.elapsed());
        }
    }

    #[test]
    fn a_tar_gz_and_a_tar_zst_are_listed_once_and_their_files_read_from_a_point() {
        let d = crate::pictures::tests::folder("tar-gz-zst-index");
        let files: Vec<(String, Vec<u8>)> =
            (0..14).map(|i| (format!("dir/part{i}.txt"), sample(700_000 + i * 977, i as u32))).collect();
        let plain = tar_of(&files);
        let gz = d.join("parts.tar.gz");
        std::fs::write(&gz, gzip(&plain)).unwrap();
        let zst = d.join("parts.tar.zst");
        let mut frames = vec![];
        for part in plain.chunks(1 << 20) {
            frames.extend(ruzstd::encoding::compress_to_vec(part, ruzstd::encoding::CompressionLevel::Fastest));
        }
        std::fs::write(&zst, frames).unwrap();
        let bz2 = d.join("parts.tar.bz2");
        std::fs::write(&bz2, bzip2(&plain, 9)).unwrap();
        let pack = |a: &Path| match a.extension().unwrap().to_str() {
            Some("gz") => crate::archive::Pack::Gz,
            Some("bz2") => crate::archive::Pack::Bz2,
            _ => crate::archive::Pack::Zst,
        };
        for archive in [&gz, &zst, &bz2] {
            let (listed, more) = crate::archive::list(archive, 1000).unwrap();
            assert!(!more && listed.len() == files.len());
            // Read once, then held while it is as it was: a file out after another parses the
            // list no more (#1821).
            LAST_LIST.with(|l| l.lock().unwrap().at = None);
            let (first, again) = (crate::work::Work::new(), crate::work::Work::new());
            assert!(load(archive, &first).is_some() && load(archive, &again).is_some());
            assert!(first.bytes() > 0 && again.bytes() == 0, "{}: {} then {} bytes", archive.display(), first.bytes(), again.bytes());
            let points = load_points(archive).expect("points kept");
            assert!(points.iter().filter(|p| p.out > 0).count() >= 2, "{}", archive.display());
            for (i, (name, body)) in files.iter().enumerate() {
                let at = load(archive, &crate::work::Work::default()).unwrap().iter().find(|l| &l.name == name).unwrap().at;
                assert_eq!(
                    kept_from(archive, pack(archive), at)
                        .unwrap()
                        .is_some(),
                    points.iter().any(|p| p.out > 0 && p.out <= at),
                );
                let out = d.join(format!("out-{i}-{}", archive.extension().unwrap().to_string_lossy()));
                std::fs::create_dir_all(&out).unwrap();
                let got = crate::archive::copy_out(archive, name, &out, None, false).unwrap();
                assert!(std::fs::read(got).unwrap() == *body, "{name}");
            }
        }
        // Damaged points are not followed: the file is unpacked from its start.
        std::fs::write(points_file(&gz).unwrap(), b"CXSEEK1\nrubbish").unwrap();
        assert!(load_points(&gz).is_none());
        let out = d.join("after-damage");
        std::fs::create_dir_all(&out).unwrap();
        let got = crate::archive::copy_out(&gz, &files[13].0, &out, None, false).unwrap();
        assert!(std::fs::read(got).unwrap() == files[13].1);
        std::fs::remove_dir_all(d).unwrap();
    }

}
