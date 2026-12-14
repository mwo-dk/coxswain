//! A games table's position index (docs/previews/chess-positions.md), opt-in: every position the
//! games reach in their first moves (15, 30, or the whole game), each with the games that reach
//! it and the move each played there. From it the opening tree: for the position on the board,
//! each next move with its games, White's wins, draws and Black's wins, the average Elo and the
//! best-rated player of the side making it, and the first and last year it was played; and the
//! games list cut to the games that reach the position.
//!
//! A position is its Zobrist key (`polyglot::key`: the pieces, the side to move, castling and an
//! en passant capture that can be made), so move orders that meet are one position, and the same
//! pieces with the other side to move are another. Xiangqi games (DhtmlXQ, a PGN that says so)
//! are keyed by their position the same way (the board and the side to move).
//!
//! Kept in the cache's `positions/`, one folder a database (`<path's hash>-<run>-<n>`), outside
//! the games tables' 4 GB (`table::MOST`) and never pruned: it goes when it is removed (the
//! games table's button, Disk use), and when its database is gone. A folder is whole once its
//! `done` is there, written last. Its files:
//!
//! - `postings`: every (position, game, move) once, sorted, in blocks of `BLOCK` entries, each
//!   entry a few bytes (`Writer`): a game that goes on reaching known positions costs little.
//! - `blocks`: each block's first position and its place in `postings`, read whole when the
//!   index is opened (16 bytes a block).
//! - `tree`: for each position that `HOT` entries or more reach, each move's sums (`Sums`), in
//!   fixed records sorted by position: the start position's tree is read, not counted again.
//!   A rarer position's tree is counted from its few games' rows in the games table.
//!
//! Built from the games table (`Library`), one code path for every format: one thread reads the
//! games' text in order (several, each a run of games, when any game can be read at its place:
//! SCID, ChessBase, a PGN kept in blocks), others play out their main lines; what they find is sorted in runs of
//! `RUN` entries on the disk and merged, so the memory stays the same for any database (the
//! runs, and 8 bytes a game for the sums). When the database changes, a new index is built in
//! the background while the old one is still used, marked out of date; a PGN file that only
//! grew keeps its old entries and reads only the games added.

use std::collections::HashMap;
use std::fs::File;
use std::io::{self, BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use bragd_gamefiles::chess::positions::{BLOCK, Chess, Entry, FORM, Info, Kind, Stream, TreePart, Work, Writer, Xiangqi, entry, key_of, merge_to, parts, plies, walk};
pub use bragd_gamefiles::chess::positions::{Tree, TreeMove};
use serde::{Deserialize, Serialize};

use super::games::Library;

/// Entries a thread sorts at a time before they go to the disk: 16 bytes each (few in the
/// tests, so they have many runs).
const RUN: usize = if cfg!(test) { 1 << 13 } else { 1 << 21 };
/// Runs merged at once, by each thread (few in the tests, so they merge in rounds).
const FAN: usize = if cfg!(test) { 4 } else { 96 };
/// Games read into one batch for the threads that play them out, at most.
const BATCH: usize = 256;
/// A batch is closed once its games' text is this long.
const BATCH_BYTES: usize = 8 << 20;
/// Games one reader takes at a time, when several read (`Library::reads_anywhere`): a few
/// blocks of a PGN kept in blocks, so a block is unpacked about once.
const CHUNK: u64 = if cfg!(test) { 512 } else { 16 * BATCH as u64 };
/// About this many bytes a position entry takes on the disk, with the trees: for the estimate
/// (8.9 on a database of 12 million games at 30 moves).
const BYTES_PER_ENTRY: u64 = 9;
/// Entries one thread plays out and sorts a second, about: for the estimate (the whole build,
/// merging too, on a 16-core machine).
const ENTRIES_PER_SECOND: u64 = 400_000;

/// The cache's `positions/`.
pub fn folder() -> Option<PathBuf> {
    Some(crate::helper::folder()?.join("positions"))
}

/// The depth `[chess] position_depth` names, in moves: `15`, `30` (the default), `all` (0, the
/// whole game).
pub fn depth_of(setting: &str) -> u32 {
    match setting.trim() {
        "all" => 0,
        s => s.parse::<u32>().ok().filter(|&d| d > 0).unwrap_or(30),
    }
}

/// A run on the disk: its sorted entries, and each block's first position and place.
struct Run {
    path: PathBuf,
    blocks: Vec<(u64, u64)>,
}

/// A part of a file, read in pieces, the file opened for each: the many merged at once on
/// several threads hold no file open (a Mac lets a program have 256).
struct Span {
    path: PathBuf,
    at: u64,
    end: u64,
    buf: Vec<u8>,
    pos: usize,
}

impl Read for Span {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if self.pos == self.buf.len() {
            if self.at >= self.end {
                return Ok(0);
            }
            let mut f = File::open(&self.path)?;
            f.seek(SeekFrom::Start(self.at))?;
            self.buf.clear();
            f.take((self.end - self.at).min(64 << 10)).read_to_end(&mut self.buf)?;
            self.pos = 0;
            if self.buf.is_empty() {
                self.end = self.at;
                return Ok(0);
            }
            self.at += self.buf.len() as u64;
        }
        let n = out.len().min(self.buf.len() - self.pos);
        out[..n].copy_from_slice(&self.buf[self.pos..self.pos + n]);
        self.pos += n;
        Ok(n)
    }
}

/// Threads that play the games out, and merge their runs.
fn workers() -> usize {
    std::thread::available_parallelism().map_or(2, |n| n.get()).div_ceil(2).clamp(1, 8)
}

/// Marks a file sparse before it is sized, so a range written far into it does not make NTFS
/// write zeros over the gap first (#1091). Best effort: a file system without it needs no help.
#[cfg(windows)]
fn mark_sparse(f: &File) {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::System::IO::DeviceIoControl;
    use windows_sys::Win32::System::Ioctl::FSCTL_SET_SPARSE;
    let mut returned = 0u32;
    // SAFETY: the handle is open for the call; no buffers are passed or read.
    unsafe { DeviceIoControl(f.as_raw_handle(), FSCTL_SET_SPARSE, std::ptr::null(), 0, std::ptr::null_mut(), 0, &mut returned, std::ptr::null_mut()) };
}

#[cfg(not(windows))]
fn mark_sparse(_: &File) {}

/// The runs, and the one file `path` they are merged into (`merge_to`).
struct Files<'a> {
    runs: &'a [Run],
    path: &'a Path,
}

impl bragd_gamefiles::chess::positions::Files for Files<'_> {
    type R = Span;
    type W = BufWriter<File>;

    fn run(&self, run: usize, at: u64, end: u64) -> io::Result<Span> {
        Ok(Span { path: self.runs[run].path.clone(), at, end, buf: vec![], pos: 0 })
    }

    fn size(&self, size: u64) -> io::Result<()> {
        let f = File::create(self.path)?;
        mark_sparse(&f);
        f.set_len(size)
    }

    fn at(&self, at: u64) -> io::Result<BufWriter<File>> {
        let mut f = File::options().write(true).open(self.path)?;
        f.seek(SeekFrom::Start(at))?;
        Ok(BufWriter::with_capacity(1 << 20, f))
    }
}

/// The runs merged into the one file `path` (`merge_to`), in up to `ranges` ranges of
/// positions on `workers()` threads; `side` and `see` as `merge_to` takes them.
#[allow(clippy::type_complexity)]
fn merge_into<S: Send>(runs: &[Run], ranges: usize, job: &Job, path: &Path, side: impl Fn(usize) -> io::Result<S> + Sync, see: impl Fn(&mut S, Entry) -> io::Result<()> + Sync) -> io::Result<(Vec<S>, Vec<(u64, u64)>, u64)> {
    let blocks: Vec<Vec<(u64, u64)>> = runs.iter().map(|r| r.blocks.clone()).collect();
    merge_to(&blocks, ranges, workers(), &Files { runs, path }, &job.work, side, see)
}

fn stopped() -> io::Error {
    io::Error::new(io::ErrorKind::Interrupted, "stopped")
}

// ---------------------------------------------------------------- an index on the disk

/// What `done` says: the index is whole, of the database as it was then.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Done {
    form: u32,
    /// Kept whole when it is not UTF-8, so its index is found again.
    #[serde(with = "crate::spill::path_json")]
    source: PathBuf,
    /// The games table's stamp of the database (`table::stamp`).
    stamp: String,
    /// In moves; 0 the whole game.
    depth: u32,
    games: u32,
    entries: u64,
    /// The database's size when its table was read, and a hash of its last bytes before that: a
    /// PGN file that only grew has the same bytes there. Empty when the file had changed since
    /// its table was read: the next build reads every game.
    size: u64,
    tail: String,
    /// The games table's form it was built from: a table read anew in another form may cut the
    /// games differently, so a grown file is then read whole again.
    table_form: String,
    /// Nanoseconds since 1970 it was made: the newest of two is taken.
    made: u64,
}

/// An index open for reading.
pub struct Index {
    dir: PathBuf,
    done: Done,
    look: bragd_gamefiles::chess::positions::Index,
}

impl Index {
    fn open(dir: &Path) -> io::Result<Index> {
        let done: Done = serde_json::from_slice(&std::fs::read(dir.join("done"))?).map_err(io::Error::other)?;
        if done.form != FORM {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "another form"));
        }
        let look = bragd_gamefiles::chess::positions::Index::open(&std::fs::read(dir.join("blocks"))?, Box::new(File::open(dir.join("postings"))?), Box::new(File::open(dir.join("tree"))?))?;
        Ok(Index { dir: dir.to_path_buf(), done, look })
    }

    /// The bytes it takes.
    pub fn bytes(&self) -> u64 {
        crate::fs::dir_size(&self.dir).0
    }

    /// In moves; 0 the whole game.
    pub fn depth(&self) -> u32 {
        self.done.depth
    }

    pub fn games(&self) -> u32 {
        self.done.games
    }

    fn reaching(&self, key: u64) -> io::Result<Vec<u32>> {
        self.look.reaching(key)
    }
}

fn tree_of<K: Kind>(k: &K, idx: &Index, lib: &Library, fen: &str) -> io::Result<Tree> {
    // The games' rows are read only when they are the index's games: of the same table, or of
    // a file that only grew. Else a stale index gives what it keeps, without the rows'.
    let rows = fresh(idx, lib) || grown(idx, &lib.path);
    bragd_gamefiles::chess::positions::tree(k, &idx.look, fen, idx.depth(), &|g| if rows { lib.rec(g) } else { None }, &|id| lib.name(id))
}

// ---------------------------------------------------------------- building

/// How far a build has come.
#[derive(Default)]
struct Job {
    /// 0 reading the games, 1 sorting, 2 done, 3 failed.
    phase: AtomicU8,
    done: AtomicU64,
    of: AtomicU64,
    /// The merges' stop, and their work counted (`merge_to`).
    work: Work,
    error: Mutex<Option<String>>,
    /// The database's stamp it builds for.
    stamp: Mutex<String>,
    /// Games played out: the work, counted.
    walked: AtomicU64,
    /// Threads that read the games' text.
    readers: AtomicU64,
    /// The most text one batch of games held: the memory, counted.
    most: AtomicU64,
    /// Entries sorted into runs, for the merge's progress.
    entries: AtomicU64,
    /// The runs' bytes when the merging began, and the most the folder held after a merge
    /// before its runs went: the disk, counted.
    runs_held: AtomicU64,
    most_held: AtomicU64,
    /// The index was removed while this ran: its folders go once it has let them go.
    removed: AtomicBool,
    /// The folders Remove could not move aside while this ran (held open, Windows): only
    /// these go when it ends, never a folder another build made meanwhile.
    held: Mutex<Vec<PathBuf>>,
}

/// The hash of `size`'s last 64 KB of the file at `path` (empty when it cannot be read).
fn tail(path: &Path, size: u64) -> String {
    let Ok(mut f) = File::open(path) else { return String::new() };
    let from = size.saturating_sub(64 << 10);
    let mut b = vec![0u8; (size - from) as usize];
    if f.seek(SeekFrom::Start(from)).and_then(|_| f.read_exact(&mut b)).is_err() {
        return String::new();
    }
    blake3::hash(&b).to_hex()[..32].to_string()
}

/// The size of the file at `path` and its tail (`tail`), while its stamp is `stamp` (the file
/// its table read); else an empty tail, so it is never taken for one that only grew.
fn sized(path: &Path, stamp: &str) -> (u64, String) {
    let same = || super::table::stamp(path) == stamp;
    if !grows(path) || !same() {
        return (0, String::new());
    }
    let size = std::fs::metadata(path).map_or(0, |m| m.len());
    let t = tail(path, size);
    // Changed while its tail was read: none.
    if same() { (size, t) } else { (0, String::new()) }
}

/// The file at `path` only grew since `idx` was made of it: its games before the last one are
/// the same, by the same numbers.
fn grown(idx: &Index, path: &Path) -> bool {
    let size = std::fs::metadata(path).map_or(0, |m| m.len());
    idx.done.table_form == super::table::FORM && grows(path) && size > idx.done.size && !idx.done.tail.is_empty() && tail(path, idx.done.size) == idx.done.tail
}

/// A plain PGN file, read where it is: one that grew can keep its old entries.
fn grows(path: &Path) -> bool {
    path.extension().is_some_and(|e| e.eq_ignore_ascii_case("pgn")) && path.is_file()
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos() as u64)
}

/// The games' entries, from game `from` on, played out and sorted in runs in `runs/`; `stop`
/// asked between games. The runs' files.
fn runs<K: Kind + Sync>(k: &K, lib: &Library, from: u32, count: u32, plies: usize, dir: &Path, job: &Job) -> io::Result<Vec<Run>> {
    let threads = workers();
    let made: Mutex<Vec<Run>> = Mutex::new(vec![]);
    let failed: Mutex<Option<io::Error>> = Mutex::new(None);
    let n = AtomicU64::new(0);
    let (tx, rx) = std::sync::mpsc::sync_channel::<Vec<(u32, String)>>(threads * 2);
    let rx = Mutex::new(rx);
    // The next game a reader takes.
    let next = AtomicU64::new(from as u64);
    let write_run = |buf: &mut Vec<Entry>| -> io::Result<()> {
        if buf.is_empty() {
            return Ok(());
        }
        buf.sort_unstable();
        let p = dir.join(format!("run-{}", n.fetch_add(1, Ordering::Relaxed)));
        let mut w = Writer::new(BufWriter::with_capacity(1 << 20, File::create(&p)?));
        for &e in buf.iter() {
            w.push(e)?;
        }
        let (_, blocks, entries) = w.finish()?;
        job.entries.fetch_add(entries, Ordering::Relaxed);
        made.lock().unwrap_or_else(|e| e.into_inner()).push(Run { path: p, blocks });
        buf.clear();
        Ok(())
    };
    std::thread::scope(|s| {
        for _ in 0..threads {
            s.spawn(|| {
                let mut buf: Vec<Entry> = Vec::with_capacity(RUN);
                let fail = |e: io::Error| {
                    failed.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert(e);
                    job.work.stop.store(true, Ordering::Relaxed);
                };
                loop {
                    let batch = rx.lock().unwrap_or_else(|e| e.into_inner()).recv();
                    let Ok(batch) = batch else { break };
                    let games = batch.len() as u64;
                    for (g, text) in batch {
                        walk(k, &text, plies, |key, code| buf.push(entry(key, g, code)));
                        job.walked.fetch_add(1, Ordering::Relaxed);
                        if buf.len() >= RUN - 1024
                            && let Err(e) = write_run(&mut buf)
                        {
                            fail(e);
                            // Taken and dropped, so no reader waits on a full channel for ever.
                            while rx.lock().unwrap_or_else(|e| e.into_inner()).recv().is_ok() {}
                            return;
                        }
                    }
                    job.done.fetch_add(games, Ordering::Relaxed);
                }
                if let Err(e) = write_run(&mut buf) {
                    fail(e);
                }
            });
        }
        // The games read in order, one thread: a packed file is unpacked once, front to back.
        // A database that reads any game at its place (`reads_anywhere`) is read by as many
        // threads as play them out, each taking `CHUNK` games after another. A batch holds
        // `BATCH` games or `BATCH_BYTES` of text, whichever comes first, so heavily annotated
        // games waiting in the channel hold little memory.
        let readers = if lib.reads_anywhere() { threads } else { 1 };
        for _ in 0..readers {
            job.readers.fetch_add(1, Ordering::Relaxed);
            let (tx, next) = (tx.clone(), &next);
            s.spawn(move || {
                let mut batch = Vec::with_capacity(BATCH);
                let mut bytes = 0;
                let send = |batch: Vec<(u32, String)>, bytes: usize| {
                    job.most.fetch_max(bytes as u64, Ordering::Relaxed);
                    tx.send(batch).is_ok()
                };
                'chunks: loop {
                    let first = next.fetch_add(CHUNK, Ordering::Relaxed);
                    if first >= count as u64 {
                        break;
                    }
                    for g in first as u32..(first + CHUNK).min(count as u64) as u32 {
                        if job.work.stop.load(Ordering::Relaxed) {
                            break 'chunks;
                        }
                        match lib.text(g) {
                            Ok(t) => {
                                bytes += t.len();
                                batch.push((g, t));
                            }
                            // A game that cannot be read has no positions; the others go on.
                            Err(_) => {}
                        }
                        if (batch.len() == BATCH || bytes >= BATCH_BYTES) && !send(std::mem::replace(&mut batch, Vec::with_capacity(BATCH)), std::mem::take(&mut bytes)) {
                            break 'chunks;
                        }
                    }
                }
                send(batch, bytes);
            });
        }
        drop(tx);
    });
    if let Some(e) = failed.into_inner().unwrap_or_else(|e| e.into_inner()) {
        return Err(e);
    }
    if job.work.stop.load(Ordering::Relaxed) {
        return Err(stopped());
    }
    Ok(made.into_inner().unwrap_or_else(|e| e.into_inner()))
}

/// The bytes of the files in `dir` and its `runs/`.
fn held(dir: &Path) -> u64 {
    [dir.to_path_buf(), dir.join("runs")].iter().filter_map(|d| std::fs::read_dir(d).ok()).flatten().flatten().filter_map(|e| e.metadata().ok()).filter(|m| m.is_file()).map(|m| m.len()).sum()
}

/// Builds the index of `lib` (its table whole) into `dir`: from scratch, or keeping the entries
/// of `old` for its games before `keep`.
/// `ranges`: the ranges of positions merged apart, on several threads (`in_parts`).
fn build_in(lib: &Library, depth: u32, dir: &Path, old: Option<(&Index, u32)>, job: &Job, stamp: &str, ranges: usize) -> io::Result<Done> {
    // The file's size and tail now, while it is still the file the table read: taken at the
    // end, a file replaced meanwhile and then grown would keep this table's entries.
    let (size, tail) = sized(&lib.path, stamp);
    let count = lib.progress().games as u32;
    let from = old.map_or(0, |(_, keep)| keep).min(count);
    job.of.store((count - from) as u64, Ordering::Relaxed);
    let runs_dir = dir.join("runs");
    std::fs::create_dir_all(&runs_dir)?;
    let plies = plies(depth);
    let mut runs = match lib.format {
        super::Format::Xiangqi => runs(&Xiangqi, lib, from, count, plies, &runs_dir, job)?,
        _ => runs(&Chess, lib, from, count, plies, &runs_dir, job)?,
    };
    job.phase.store(1, Ordering::Relaxed);
    job.runs_held.store(held(dir), Ordering::Relaxed);
    // The rows' Elos, years and results, 8 bytes a game, for the sums.
    let mut info = vec![Info::default(); count as usize];
    lib.each_rec(count, |i, r| info[i as usize] = Info::of(r))?;
    // Merged in rounds of `FAN` until few are left, each round in ranges of positions on
    // several threads.
    let mut n = 0usize;
    while runs.len() > FAN {
        let rest = runs.split_off(FAN);
        let p = runs_dir.join(format!("merged-{n}"));
        n += 1;
        let (_, blocks, _) = merge_into(&runs, ranges, job, &p, |_| Ok(()), |_, _| Ok(()))?;
        job.most_held.fetch_max(held(dir), Ordering::Relaxed);
        for r in &runs {
            let _ = std::fs::remove_file(&r.path);
        }
        runs = rest;
        runs.push(Run { path: p, blocks });
    }
    let mut total = 0u64;
    if let Some((old, keep)) = old {
        // The old entries of the games kept: a run of its own, without the rest.
        let p = runs_dir.join("old");
        let mut w = Writer::new(BufWriter::with_capacity(1 << 20, File::create(&p)?));
        let mut s = Stream::new(BufReader::with_capacity(64 << 10, File::open(old.dir.join("postings"))?));
        while let Some(e) = s.next_entry()? {
            if parts(e).1 < keep {
                w.push(e)?;
            }
        }
        let (_, blocks, _) = w.finish()?;
        runs.push(Run { path: p, blocks });
        total += old.done.entries;
    }
    total += job.entries.load(Ordering::Relaxed);
    job.done.store(0, Ordering::Relaxed);
    job.work.written.store(0, Ordering::Relaxed);
    // Each entry counted when it is merged, and again when it is written.
    job.of.store(2 * total.max(1), Ordering::Relaxed);
    let at = |g: u32| info.get(g as usize).copied();
    // Each range of positions merged straight into the postings, and into a tree of its own, on
    // several threads; a position is in one range, so the trees are joined in order.
    let (made, blocks, entries) = merge_into(
        &runs,
        ranges,
        job,
        &dir.join("postings"),
        |i| {
            let path = runs_dir.join(format!("tree-{i}"));
            Ok((TreePart::new(BufWriter::with_capacity(1 << 20, File::create(&path)?)), path))
        },
        |(p, _), e| {
            p.push(e, &at)?;
            if p.pushed.is_multiple_of(BLOCK as u64) {
                job.done.fetch_add(BLOCK as u64, Ordering::Relaxed);
            }
            Ok(())
        },
    )?;
    job.most_held.fetch_max(held(dir), Ordering::Relaxed);
    // The runs are all in the postings now.
    for r in &runs {
        let _ = std::fs::remove_file(&r.path);
    }
    File::options().write(true).open(dir.join("postings"))?.sync_all()?;
    let mut tree = BufWriter::with_capacity(1 << 20, File::create(dir.join("tree"))?);
    for (p, path) in made {
        let pushed = p.pushed;
        drop(p.finish()?);
        job.done.fetch_add(pushed % BLOCK as u64, Ordering::Relaxed);
        io::copy(&mut File::open(&path)?, &mut tree)?;
        let _ = std::fs::remove_file(&path);
    }
    tree.into_inner().map_err(|e| e.into_error())?.sync_all()?;
    let mut b = Vec::with_capacity(blocks.len() * 16);
    for (k, at) in blocks {
        b.extend_from_slice(&k.to_le_bytes());
        b.extend_from_slice(&at.to_le_bytes());
    }
    let mut f = File::create(dir.join("blocks"))?;
    f.write_all(&b)?;
    f.sync_all()?;
    let _ = std::fs::remove_dir_all(&runs_dir);
    let done = Done { form: FORM, source: lib.path.clone(), stamp: stamp.to_string(), depth, games: count, entries, size, tail, table_form: super::table::FORM.to_string(), made: now() };
    let part = dir.join("done.part");
    let mut f = File::create(&part)?;
    f.write_all(&serde_json::to_vec(&done).map_err(io::Error::other)?)?;
    f.sync_all()?;
    std::fs::rename(&part, dir.join("done"))?;
    Ok(done)
}

// ---------------------------------------------------------------- the indexes of this run

/// The indexes open, by their database; the builds under way.
static OPEN: Mutex<Option<HashMap<PathBuf, Arc<Index>>>> = Mutex::new(None);
static JOBS: Mutex<Option<HashMap<PathBuf, Arc<Job>>>> = Mutex::new(None);

fn key_name(path: &Path) -> String {
    let mut h = blake3::Hasher::new();
    h.update(path.as_os_str().as_encoded_bytes());
    h.finalize().to_hex()[..16].to_string()
}

fn read_done(dir: &Path) -> Option<Done> {
    serde_json::from_slice(&std::fs::read(dir.join("done")).ok()?).ok()
}

/// The run that names an index folder (`<hash>-<run>-<n>`).
fn run_of(dir: &Path) -> Option<String> {
    let name = dir.file_name()?.to_string_lossy().into_owned();
    name.split_once('-').and_then(|(_, r)| r.rsplit_once('-')).map(|(r, _)| r.to_string())
}

/// A half-made index folder whose run is known to have ended. One whose run keeps no list may
/// still be building, however old the folder: it stays.
fn ended(dir: &Path) -> bool {
    run_of(dir).as_deref().and_then(crate::spill::alive) == Some(false)
}

/// The half-made index folders in `root` `gone` when `drop(dir)` says so; whole ones stay.
fn sweep_in(root: &Path, drop: impl Fn(&Path) -> bool) {
    for e in std::fs::read_dir(root).into_iter().flatten().flatten() {
        let dir = e.path();
        if !dir.join("done").exists() && drop(&dir) {
            crate::spill::gone(&dir);
        }
    }
}

/// At start, while the lists of runs that ended are still there to tell them (`spill::at_start`):
/// what their builds left half made goes.
pub(crate) fn sweep_ended() {
    if let Some(root) = folder() {
        sweep_in(&root, ended);
        sweep_aside(&root);
    }
}

/// The index folders a Remove moved aside (`hide`) and a quit left before they were deleted:
/// only our own `.gone-` folders in the positions folder, nothing else.
fn sweep_aside(root: &Path) {
    for e in std::fs::read_dir(root).into_iter().flatten().flatten() {
        if e.file_name().to_string_lossy().starts_with(".gone-") && e.file_type().is_ok_and(|t| t.is_dir()) {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
}

fn own(dir: &Path) -> bool {
    run_of(dir).as_deref() == Some(crate::spill::run())
}

/// At a clean exit, before this run's list goes (`spill::at_exit`): its own half-made folders
/// go, as afterwards nothing could tell it ended. Its builds are stopped first, so none writes
/// on (or, on Windows, holds a file open) while its folder goes.
pub(crate) fn sweep_own() {
    let jobs: Vec<Arc<Job>> = JOBS.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map(|j| j.values().cloned().collect()).unwrap_or_default();
    jobs.iter().for_each(|j| j.work.stop.store(true, Ordering::Relaxed));
    // shortcut: a build that does not see its stop within 2 s may leave its folder (Windows), as
    // the program is ending; a stop seen sooner in every phase would close that.
    let until = std::time::Instant::now() + std::time::Duration::from_secs(2);
    while jobs.iter().any(|j| j.phase.load(Ordering::Relaxed) < 2) && std::time::Instant::now() < until {
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    if let Some(root) = folder() {
        sweep_in(&root, own);
    }
}

/// The whole index folders of `path`, the newest first; each one a run that ended left half
/// made goes.
fn folders(path: &Path) -> Vec<(PathBuf, Done)> {
    let Some(root) = folder() else { return vec![] };
    let prefix = format!("{}-", key_name(path));
    let mut out = vec![];
    for e in std::fs::read_dir(&root).into_iter().flatten().flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if !name.starts_with(&prefix) {
            continue;
        }
        match read_done(&e.path()) {
            Some(d) if d.source == path && d.form == FORM => out.push((e.path(), d)),
            // An older version's goes; a newer one's is left to it.
            Some(d) if d.form < FORM => crate::spill::gone(&e.path()),
            Some(_) => {}
            None if ended(&e.path()) => crate::spill::gone(&e.path()),
            None => {}
        }
    }
    out.sort_by_key(|(_, d)| std::cmp::Reverse(d.made));
    out
}

/// The index of `path` this run uses: the newest whole one; older ones go.
fn opened(path: &Path) -> Option<Arc<Index>> {
    let mut open = OPEN.lock().unwrap_or_else(|e| e.into_inner());
    let open = open.get_or_insert_with(HashMap::new);
    if let Some(i) = open.get(path) {
        return Some(i.clone());
    }
    let mut found = folders(path).into_iter();
    let (dir, _) = found.next()?;
    for (older, _) in found {
        crate::spill::gone(&older);
    }
    let i = Arc::new(Index::open(&dir).ok()?);
    open.insert(path.to_path_buf(), i.clone());
    Some(i)
}

/// The database's stamp (`table::stamp`). The apps ask where the index stands each second: a file
/// inside an archive, stamped by its archive, is asked again at most every few seconds.
fn stamp(path: &Path) -> String {
    // A file of its own: a few metadata calls, asked each time.
    if path.exists() {
        return super::table::stamp(path);
    }
    static KNOWN: Mutex<Option<HashMap<PathBuf, (std::time::Instant, String)>>> = Mutex::new(None);
    let mut known = KNOWN.lock().unwrap_or_else(|e| e.into_inner());
    let known = known.get_or_insert_with(HashMap::new);
    if let Some((at, s)) = known.get(path)
        && at.elapsed() < std::time::Duration::from_secs(3)
    {
        return s.clone();
    }
    let s = super::table::stamp(path);
    known.insert(path.to_path_buf(), (std::time::Instant::now(), s.clone()));
    s
}

/// Goes up each time an index is made or removed: a list cut to a position, kept by an app, is
/// asked again when it changes.
static GENERATION: AtomicU64 = AtomicU64::new(0);

pub fn generation() -> u64 {
    GENERATION.load(Ordering::Relaxed)
}

/// Databases whose index was removed by hand, with their stamp then: Settings' every games
/// table does not build it again until the database changes.
static REMOVED: Mutex<Option<HashMap<PathBuf, String>>> = Mutex::new(None);

fn job(path: &Path) -> Option<Arc<Job>> {
    JOBS.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashMap::new).get(path).cloned()
}

/// Where a games table's index stands, for its button and its tree.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Status {
    /// Its games can have one: chess and xiangqi.
    pub can: bool,
    /// An index is there (`stale`: of the database before it changed).
    pub ready: bool,
    pub stale: bool,
    /// The index's depth in moves (0 the whole game), its bytes, its games.
    pub depth: u32,
    pub bytes: u64,
    pub games: u32,
    /// Being built: how far, 0 to 1.
    pub building: Option<f32>,
    /// The last build failed: why.
    pub error: Option<String>,
    /// What a build at the depth asked would take, about: bytes and seconds.
    pub estimate_bytes: u64,
    pub estimate_seconds: u64,
}

fn can(lib: &Library) -> bool {
    matches!(lib.format, super::Format::Pgn | super::Format::Xiangqi)
}

/// About what a build of `lib` at `depth` takes: bytes and seconds, from a sample of its rows.
pub fn estimate(lib: &Library, depth: u32) -> (u64, u64) {
    let count = lib.progress().games as u32;
    if count == 0 {
        return (0, 0);
    }
    let limit = plies(depth);
    let step = (count / 4096).max(1);
    let (mut seen, mut sum) = (0u64, 0u64);
    let mut g = 0;
    while g < count {
        if let Some(r) = lib.rec(g) {
            sum += (r.plies as usize).min(limit) as u64 + 1;
            seen += 1;
        }
        g += step;
    }
    let entries = sum * count as u64 / seen.max(1);
    let threads = workers() as u64;
    (entries * BYTES_PER_ENTRY, (entries / (ENTRIES_PER_SECOND * threads)).max(1))
}

/// Where `lib`'s index stands; with `depth`, the estimate of a build at that depth.
pub fn status(lib: &Library, depth: u32) -> Status {
    if !can(lib) {
        return Status::default();
    }
    let path = &lib.path;
    let mut s = Status { can: true, ..Status::default() };
    if let Some(i) = opened(path) {
        (s.ready, s.depth, s.bytes, s.games) = (true, i.depth(), i.bytes(), i.games());
        s.stale = !fresh(&i, lib);
    }
    if let Some(j) = job(path) {
        match j.phase.load(Ordering::Relaxed) {
            0 | 1 => {
                // Entries merged into the trees, and written by the merges.
                let (d, of) = (j.done.load(Ordering::Relaxed) + j.work.written.load(Ordering::Relaxed), j.of.load(Ordering::Relaxed).max(1));
                let part = (d as f32 / of as f32).min(1.0);
                s.building = Some(if j.phase.load(Ordering::Relaxed) == 0 { part * 0.8 } else { 0.8 + part * 0.2 });
            }
            3 => s.error = j.error.lock().unwrap_or_else(|e| e.into_inner()).clone(),
            _ => {}
        }
    }
    if lib.progress().done {
        // Worked out once for the table as it is: it reads a few thousand rows.
        static KNOWN: Mutex<Option<HashMap<(PathBuf, usize, u32), (u64, u64)>>> = Mutex::new(None);
        let k = (path.clone(), lib.progress().games, depth);
        let known = KNOWN.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashMap::new).get(&k).copied();
        (s.estimate_bytes, s.estimate_seconds) = known.unwrap_or_else(|| {
            let e = estimate(lib, depth);
            KNOWN.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashMap::new).insert(k, e);
            e
        });
    }
    s
}

/// Builds `lib`'s index at `depth` in the background (its table read whole first), unless one
/// is being built: the old index, if any, is used until the new one is whole. A PGN file that
/// only grew since the old one keeps its entries and reads the games added.
pub fn build(lib: Arc<Library>, depth: u32) {
    if !can(&lib) {
        return;
    }
    // One there keeps its depth when built again; Settings' depth is for a new one.
    let depth = opened(&lib.path).map_or(depth, |i| i.depth());
    let path = lib.path.clone();
    REMOVED.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashMap::new).remove(&path);
    let j = Arc::new(Job::default());
    {
        let mut jobs = JOBS.lock().unwrap_or_else(|e| e.into_inner());
        let jobs = jobs.get_or_insert_with(HashMap::new);
        if jobs.get(&path).is_some_and(|j| j.phase.load(Ordering::Relaxed) < 2) {
            return;
        }
        jobs.insert(path.clone(), j.clone());
    }
    let job = j.clone();
    let run = move || {
        while !lib.progress().done {
            if j.work.stop.load(Ordering::Relaxed) {
                return Err(stopped());
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        if let Some(e) = lib.progress().error {
            return Err(io::Error::other(e));
        }
        // The stamp of the table the games are read from, not of the file now: a table read
        // before the file changed would give another file's game numbers.
        let stamp = lib.stamp().to_string();
        *j.stamp.lock().unwrap_or_else(|e| e.into_inner()) = stamp.clone();
        let root = folder().ok_or_else(|| io::Error::other("no cache folder"))?;
        static N: AtomicU64 = AtomicU64::new(0);
        let dir = root.join(format!("{}-{}-{}", key_name(&path), crate::spill::run(), N.fetch_add(1, Ordering::Relaxed)));
        std::fs::create_dir_all(&dir)?;
        let old = opened(&path);
        // Kept: the old games but the last (a game cut short at the end may have grown).
        let keep = old.as_ref().filter(|o| o.done.depth == depth && grown(o, &path)).map(|o| o.done.games.saturating_sub(1));
        let made = build_in(&lib, depth, &dir, old.as_deref().zip(keep), &j, &stamp, workers() * 4);
        if made.is_err() {
            let _ = std::fs::remove_dir_all(&dir);
        }
        made?;
        let new = Arc::new(Index::open(&dir)?);
        // Put in place under the lock `remove` takes: removed meanwhile, it is not put in.
        let before = {
            let mut open = OPEN.lock().unwrap_or_else(|e| e.into_inner());
            if j.work.stop.load(Ordering::Relaxed) {
                drop(open);
                drop(new);
                let _ = std::fs::remove_dir_all(&dir);
                return Err(stopped());
            }
            open.get_or_insert_with(HashMap::new).insert(path.clone(), new)
        };
        GENERATION.fetch_add(1, Ordering::Relaxed);
        drop(old);
        // The old one goes once no one reads it; else the next open takes it out.
        if let Some(b) = before
            && let Some(b) = Arc::into_inner(b)
        {
            let dir = b.dir.clone();
            drop(b);
            crate::spill::gone(&dir);
        }
        Ok(())
    };
    let ended = job.clone();
    let spawned = std::thread::Builder::new().name("chess-positions".into()).spawn(move || {
        // A panic is a failed build, not one that never ends.
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(run)).unwrap_or_else(|_| Err(io::Error::other("the build failed")));
        // Removed while it ran: what it held open is let go now, so the folders Remove could not
        // move then go. Only those: a build started since keeps its own.
        if job.removed.load(Ordering::Relaxed) {
            let held = std::mem::take(&mut *job.held.lock().unwrap_or_else(|e| e.into_inner()));
            for dir in held {
                gone(&dir);
            }
        }
        match r {
            Ok(()) => job.phase.store(2, Ordering::Relaxed),
            Err(e) => {
                if e.kind() != io::ErrorKind::Interrupted {
                    *job.error.lock().unwrap_or_else(|e| e.into_inner()) = Some(e.to_string());
                }
                job.phase.store(3, Ordering::Relaxed);
            }
        }
    });
    if let Err(e) = spawned {
        *ended.error.lock().unwrap_or_else(|e| e.into_inner()) = Some(e.to_string());
        ended.phase.store(3, Ordering::Relaxed);
    }
}

/// What the games table does when it is shown: builds the index when Settings says every games
/// table gets one, and builds an out-of-date one again (both in the background, once a run).
pub fn keep_up(lib: &Arc<Library>, cfg: &crate::config::ChessConfig) {
    if !can(lib) || !lib.progress().done {
        return;
    }
    let path = &lib.path;
    // A table of the file before it changed: the app reads it again first (`outdated`).
    if outdated(lib) {
        return;
    }
    if let Some(j) = job(path) {
        // Under way, or tried for the database as it is now.
        let stamp = j.stamp.lock().unwrap_or_else(|e| e.into_inner()).clone();
        if j.phase.load(Ordering::Relaxed) < 2 {
            // Of a table read before the file changed (the app has read it again): stopped, not
            // left to finish out of date; built again from this table once it has ended. An
            // empty stamp: still waiting for its table.
            if !stamp.is_empty() && stamp != lib.stamp() {
                stop(path);
            }
            return;
        }
        if stamp == self::stamp(path) {
            return;
        }
    }
    match opened(path) {
        Some(i) if !fresh(&i, lib) => build(lib.clone(), i.depth()),
        Some(_) => {}
        None if cfg.position_index => {
            let removed = REMOVED.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashMap::new).get(path).cloned();
            if removed.is_none_or(|s| s != stamp(path)) {
                build(lib.clone(), depth_of(&cfg.position_depth));
            }
        }
        None => {}
    }
}

/// Stops the build of `path`'s index, if one is under way.
pub fn stop(path: &Path) {
    if let Some(j) = job(path) {
        j.work.stop.store(true, Ordering::Relaxed);
    }
}

/// `path`'s index stopped and removed, every folder of it. The bytes freed.
pub fn remove(path: &Path) -> u64 {
    remove_now(path).delete()
}

/// An index's folders moved aside by [`remove_now`], to be deleted ([`Hidden::delete`]).
#[must_use]
pub struct Hidden(Vec<(PathBuf, bool)>);

impl Hidden {
    /// Deletes what was moved aside: the slow part, gigabytes maybe, for a thread of its own.
    /// The bytes freed.
    pub fn delete(self) -> u64 {
        let mut freed = 0;
        for (dir, moved) in self.0 {
            freed += crate::fs::dir_size(&dir).0;
            if moved {
                let _ = std::fs::remove_dir_all(&dir);
            }
        }
        freed
    }
}

/// `path`'s index stopped and taken out of use at once: its build stopped, marked removed, out
/// of the open indexes, its folders renamed aside (no index any more). Quick: renames only, so
/// a status asked or a Build pressed right after sees it gone. The bytes go with
/// [`Hidden::delete`].
pub fn remove_now(path: &Path) -> Hidden {
    let running = job(path).filter(|j| j.phase.load(Ordering::Relaxed) < 2);
    if let Some(j) = &running {
        j.removed.store(true, Ordering::Relaxed);
    }
    let open = OPEN.lock().unwrap_or_else(|e| e.into_inner());
    stop(path);
    REMOVED.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashMap::new).insert(path.to_path_buf(), super::table::stamp(path));
    GENERATION.fetch_add(1, Ordering::Relaxed);
    JOBS.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashMap::new).remove(path);
    let mut open = open;
    drop(open.get_or_insert_with(HashMap::new).remove(path));
    // Out of sight while the lock is held: a status asked meanwhile on another thread would
    // open it again (`opened`) and keep it.
    let aside: Vec<(PathBuf, bool)> = folders(path).into_iter().map(|(dir, _)| hide(&dir)).collect();
    drop(open);
    // One the running build holds cannot move: it goes when that build ends.
    if let Some(j) = &running {
        j.held.lock().unwrap_or_else(|e| e.into_inner()).extend(aside.iter().filter(|(_, moved)| !moved).map(|(d, _)| d.clone()));
    }
    Hidden(aside)
}

/// An index folder moved aside, as `spill::gone` does, to be removed: where it is now and true.
/// One still held open (Windows) cannot be moved: its `done` goes, so it is no index any more,
/// and the folder goes once its run ended (false).
fn hide(dir: &Path) -> (PathBuf, bool) {
    let name = dir.file_name().unwrap_or_default().to_string_lossy();
    let aside = dir.with_file_name(format!(".gone-{name}-{}", std::process::id()));
    if std::fs::rename(dir, &aside).is_ok() {
        return (aside, true);
    }
    let _ = std::fs::remove_file(dir.join("done"));
    (dir.to_path_buf(), false)
}

/// An index folder removed. One still held open (Windows: a look in flight) cannot be moved
/// away: its `done` goes, so it is no index any more, and the folder goes once its run ended.
fn gone(dir: &Path) {
    crate::spill::gone(dir);
    if dir.exists() {
        let _ = std::fs::remove_file(dir.join("done"));
    }
}

/// The opening tree of the position `fen` in `lib`'s games; none without an index.
pub fn tree(lib: &Library, fen: &str) -> Option<Tree> {
    if !can(lib) {
        return None;
    }
    let idx = opened(&lib.path)?;
    let mut t = match lib.format {
        super::Format::Xiangqi => tree_of(&Xiangqi, &idx, lib, fen),
        _ => tree_of(&Chess, &idx, lib, fen),
    }
    .ok()?;
    t.stale = !fresh(&idx, lib);
    t.opens = !t.stale;
    Some(t)
}

/// The tree's move `uci` (`TreeMove::uci`) played on the position `fen` of a `format` game, as
/// a move on its board is: chess by its rules, xiangqi in ICCS (`h2e2`). `last` is the move that
/// led to `fen` (White's or Red's, its number), as a xiangqi FEN keeps no move number. None when
/// it is no move there.
pub fn play_tree_move(format: super::Format, fen: &str, uci: &str, last: Option<(bool, u32)>) -> Option<super::play::Played> {
    if format != super::Format::Xiangqi {
        return super::play::play(fen, uci);
    }
    // An ICCS move (`h2e2`) as the index codes it: cells `x + 9y`, rows from Black's side.
    let cell = |s: &[u8]| -> Option<u16> {
        let (x, r) = (s.first()?.to_ascii_lowercase().checked_sub(b'a')?, s.get(1)?.checked_sub(b'0')?);
        (x < 9 && r <= 9).then(|| x as u16 + 9 * (9 - r as u16))
    };
    let u = uci.as_bytes();
    let (from, to) = (cell(u.get(..2)?)?, cell(u.get(2..4)?)?);
    let b = Xiangqi.start(Some(fen))?;
    let red = !Xiangqi.black(&b);
    let (_, _, after) = Xiangqi.shown(&b, from | to << 7)?;
    let (from, to) = (from as u8, to as u8);
    let number = match last {
        Some((true, n)) => n,
        Some((false, n)) => n + 1,
        None => 1,
    };
    Some(super::play::Played { san: uci.to_string(), uci: uci.to_string(), fen: after, from, to, white: red, number, promotion: None })
}

/// The index is of the database as it is now. A stale one still gives its counts, but never its
/// game numbers: they are of the database before it changed, and would open other games.
fn fresh(idx: &Index, lib: &Library) -> bool {
    idx.done.stamp == lib.stamp() && idx.done.stamp == stamp(&lib.path)
}

/// `lib`'s table is of its file before it changed: an app reads it again (`Library::open`),
/// and the index is built again from that.
pub fn outdated(lib: &Library) -> bool {
    lib.stamp() != stamp(&lib.path)
}

/// The games of `lib`'s index may be listed and opened: it is there and not stale. A list cut
/// to a position, kept by an app, is made again when this changes.
pub fn opens(lib: &Library) -> bool {
    opened(&lib.path).is_some_and(|i| fresh(&i, lib))
}

/// The games of `lib` that reach the position `fen`, in the file's order; none without an
/// index, or while it is stale (`fresh`).
pub fn games_at(lib: &Library, fen: &str) -> Option<Vec<u32>> {
    let idx = opened(&lib.path).filter(|i| fresh(i, lib))?;
    idx.reaching(key_of(lib.format, fen)?).ok()
}

/// The index in `dir` removed (Disk use's *Remove*): every index of its database.
pub fn remove_folder(dir: &Path) {
    match read_done(dir) {
        Some(d) => {
            remove(&d.source);
        }
        None => crate::spill::gone(dir),
    }
}

/// One kept index, for Disk use: its folder, its database, its bytes.
pub struct Kept {
    pub dir: PathBuf,
    pub source: PathBuf,
    pub bytes: u64,
}

/// Every whole index kept; one whose database is gone (from a folder that is there) goes, and so
/// does one a build that ended (a quit, a crash) left half made.
pub fn kept() -> Vec<Kept> {
    let mut out = vec![];
    let Some(root) = folder() else { return out };
    for e in std::fs::read_dir(&root).into_iter().flatten().flatten() {
        let dir = e.path();
        if e.file_name().to_string_lossy().starts_with(".gone-") {
            let _ = std::fs::remove_dir_all(&dir);
            continue;
        }
        let Some(d) = read_done(&dir) else {
            if ended(&dir) {
                crate::spill::gone(&dir);
            }
            continue;
        };
        let src = if d.source.exists() { d.source.clone() } else { crate::archive::split(&d.source).map_or(d.source.clone(), |(a, _)| a) };
        if !src.exists() && src.parent().is_some_and(|p| p.exists()) {
            crate::spill::gone(&dir);
            continue;
        }
        out.push(Kept { bytes: crate::fs::dir_size(&dir).0, dir, source: d.source });
    }
    out.sort_by(|a, b| a.source.cmp(&b.source));
    out
}

#[cfg(test)]
mod tests;
