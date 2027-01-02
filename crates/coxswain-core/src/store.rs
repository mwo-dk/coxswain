//! The search store: what is known about the files in the user's folders, and the text of
//! those that have text, in one SQLite file in the cache folder. Only the helper writes it.
//!
//! It also knows every file's size, and the total of each folder it leaves out, so a folder's
//! size is a sum; and the content hash of files that share a size, for the duplicate finder.
//!
//! It is a cache: a store from an older version is thrown away and filled again; one from a
//! newer version is left alone.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, UNIX_EPOCH};

use rusqlite::{Connection, params};

use crate::config::SearchConfig;
use crate::index::{Hit, Results};
use crate::sizes::Size;

/// Seconds since the Unix epoch the file was modified.
fn secs(meta: &std::fs::Metadata) -> i64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs() as i64)
}

/// `path` as the walk writes it: on Windows `C:\a/b` is stored as `C:\a\b`.
fn key(path: &Path) -> Option<String> {
    Some(path.components().collect::<PathBuf>().to_str()?.to_string())
}

/// A row's path as the apps go to it: a commit's is the history folder of that commit.
fn shown(path: String) -> PathBuf {
    crate::history::from_key(&path).unwrap_or_else(|| PathBuf::from(path))
}

/// The range of paths below `dir`: every path that starts with it and a separator.
fn below(dir: &str) -> (String, String) {
    let sep = std::path::MAIN_SEPARATOR;
    let dir = dir.trim_end_matches(sep);
    (
        format!("{dir}{sep}"),
        format!("{dir}{}", char::from(sep as u8 + 1)),
    )
}

/// The paths below the folder `dir` as a walk writes them (`dir` joined with a name), as the
/// range between two strings, both out: what `join` puts before the name (a root set as `C:/x/`
/// has `C:/x/y`, one set as `C:/x` has `C:/x\y`, a drive alone `C:` has `C:y`), and that with
/// its last character one up.
fn under(dir: &str) -> (String, String) {
    let joined = Path::new(dir).join("x");
    let from = match joined.to_str() {
        Some(j) if j.len() > 1 => j[..j.len() - 1].to_string(),
        _ => format!("{dir}{}", std::path::MAIN_SEPARATOR),
    };
    let mut to = from.clone();
    let last = to.pop().unwrap_or(std::path::MAIN_SEPARATOR);
    to.push(char::from_u32(last as u32 + 1).unwrap_or(char::MAX));
    (from, to)
}

/// The value kept in the meta table under `key`, if any.
fn meta_value(db: &Connection, key: &str) -> Option<String> {
    db.query_row("SELECT value FROM meta WHERE key = ?1", [key], |r| r.get(0)).ok()
}

/// Every archive on disk the store knows is listed again by the next walk: dated as no file on
/// disk is, the walk takes it as changed.
fn list_archives_again(db: &Connection) -> rusqlite::Result<()> {
    let paths: Vec<String> = db
        .prepare("SELECT path FROM files WHERE inside IS NULL")?
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    for path in paths.into_iter().filter(|p| crate::archive::is_archive(Path::new(p))) {
        db.execute("UPDATE files SET modified = -1 WHERE path = ?1", [path])?;
    }
    Ok(())
}

/// Whether a pass whose tag in the meta table is `before` is done for `tag`: at it already, or
/// at a newer one (a newer Coxswain did it; an older one leaves it be).
fn tag_done(before: &str, tag: &str) -> bool {
    before == tag || matches!((before.parse::<u32>(), tag.parse::<u32>()), (Ok(a), Ok(b)) if a > b)
}

/// The files of the disks that are not plugged in that the names index would hold, read once
/// from their rows while the same disks stay away (#1175): the rows of a disk that is away do
/// not change, so Find by name matches them in memory, off the store's lock, instead of reading
/// every row of the disk in SQL per query.
struct AwayNames {
    /// The disks' ranges, and the names index's roots and exclusions, they were read for.
    of: (Vec<(String, String)>, Vec<PathBuf>, Vec<String>),
    /// Folders, and each file in path order: its folder and the end of its name in `names`.
    dirs: Vec<Box<str>>,
    names: String,
    files: Vec<(u32, u32)>,
}

/// The ranges `Store::hidden` gave, and the ids of the files in them.
type HiddenIds = (Vec<(String, String)>, Arc<HashSet<i64>>);

/// Where the rows of a disk that is not plugged in are, and what tells that disk apart.
#[derive(Clone, Debug)]
struct Offline {
    at: String,
    /// Its UUID or volume serial, and where `at` is on it: `None` for a disk known by its path
    /// only (a network share, a disk mounted inside a folder read, the BSDs).
    disk: Option<(String, PathBuf)>,
    /// Its disk is mounted, the folder is not there: deleted or renamed, not away. Its rows
    /// stay, out of Find and Ask, as before 2.38 (nothing read again if it comes back).
    gone: bool,
    /// Where its disk was mounted when it was last there (`machine::mount_point`), which names
    /// it: else the name is told from `disk`'s place.
    mount: Option<PathBuf>,
}

impl Offline {
    fn path(at: &str) -> Offline {
        Offline { at: at.to_string(), disk: None, gone: false, mount: None }
    }
}

/// A hit on a disk that is not plugged in: the disk's name, and how to find the file once the
/// disk is mounted again, wherever.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Away {
    /// The name of the folder the disk was mounted on: BACKUP1, `E:\`.
    pub label: String,
    /// The disk's UUID or volume serial, and the file's place on it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disk: Option<(String, PathBuf)>,
}

impl Away {
    /// Where the file at `path` (as it was found) is now: there, when its disk is back in its
    /// place; on its disk mounted elsewhere; else what to say: "Plug in BACKUP1 to open this file".
    pub fn open(&self, path: &Path) -> Result<PathBuf, String> {
        // A file inside an archive is there when its archive is.
        let there = |p: &Path| p.exists() || p.ancestors().skip(1).any(Path::is_file);
        if there(path) {
            return Ok(path.to_path_buf());
        }
        self.disk
            .as_ref()
            .and_then(|(id, inside)| crate::machine::locate(id, inside))
            .filter(|p| there(p))
            .ok_or_else(|| crate::t!("find.plug_in", "disk" => &self.label))
    }

    /// The mark of its hits and sources: "on BACKUP1 — not plugged in".
    pub fn mark(&self) -> String {
        crate::t!("find.away_mark", "disk" => &self.label)
    }
}

/// Bumped when the tables change, and when the readers learn formats: files the store has
/// marked as without text are only read again when they change.
const VERSION: i32 = 6;
/// The version of a store whose vectors were made by a model the user named from Hugging Face.
/// It reads like `VERSION`, but an older Coxswain refuses it, so one that knows no such model
/// never takes it for the default one and throws the vectors away.
const NAMED: i32 = 7;
/// A snippet marks the words it found with these; the apps turn them into a highlight.
pub const MARK: (char, char) = ('\u{1}', '\u{2}');
/// Seconds a file stays unchanged before it gets its vectors: one an app keeps saving
/// (`~/.claude.json`, a browser's session) is found by its words at once, and counted as
/// changing, not as to go, until it has been quiet this long. A date in the future is
/// changing until it is this far past.
pub const QUIET: u64 = 300;

thread_local! {
    /// This thread reads what the watcher saw (`Store::follow`): that waits for a pause by hand alone.
    static FOLLOWS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

pub struct Store {
    db: Mutex<Connection>,
    /// Files still to be read in the scan under way.
    pub pending: AtomicUsize,
    /// Commits whose changes are being read now (`commit_changes`), 0 when none.
    pub changes_left: AtomicUsize,
    /// Set by `clear`: the scan under way stops, and a new one begins.
    cleared: AtomicBool,
    /// The roots of the last walk, and when it began (seconds since the Unix epoch): sizes are
    /// known once one has finished.
    walked: Mutex<Option<(Vec<PathBuf>, u64)>>,
    /// The disks that are not plugged in: their rows are kept, and found marked as away.
    offline: Mutex<Vec<Offline>>,
    /// Their names, for Find (`away_names`); read again after rows went (`apply`, `clear`).
    away_kept: Mutex<Option<Arc<AwayNames>>>,
    /// The file ids of the rows meaning search leaves out (`hidden`), with the ranges they were
    /// read for: kept, and let go, as `away_kept` is.
    hidden_ids: Mutex<Option<HiddenIds>>,
    /// Reading waits for the mains.
    pub paused: AtomicBool,
    /// The turns, a second each, of a wait for the mains or an idle machine under way; 0 when
    /// what waits is to be asked now (`backlog`).
    wait_turns: AtomicU32,
    /// Whether the backlog gives way to the machine's other programs (`gentle`); a store no
    /// helper keeps never does.
    pub gate: Arc<crate::gentle::Gate>,
    /// Something waits because the machine is not idle, for Settings.
    pub idle_wait: AtomicBool,
    /// What the watcher saw is being read (`follow`), by one thread at a time.
    following: AtomicBool,
    /// When the server was last asked for the weights behind the model's name, and what it said
    /// (`Err`: nothing); `None` until then, and with another engine.
    weights: Mutex<Option<(Instant, Result<Option<String>, ()>)>>,
    /// Whether the vectors are held changed (`watch_weights`): what the backlog is, is asked anew.
    look_again: AtomicBool,
    /// One at a time says whose the vectors are (`settle_as`, `read_again`).
    settling: Mutex<()>,
    /// The watcher's changes, while `keep_current` runs.
    changes: Mutex<Option<Arc<Changes>>>,
    /// Files wait to be read that `follow` left to the backlog.
    left_unread: AtomicBool,
    /// A scan is wanted at once (a folder read that went, a reader that came).
    pub rescan: AtomicBool,
    /// When the last scan began.
    scan_began: Mutex<Option<Instant>>,
    /// A scan ended before its walk was done, for the machine was no longer idle.
    interrupted: AtomicBool,
    /// Since when the backlog waits for an idle machine (`waits`); 0 when it does not, the most
    /// before that was looked up.
    pub(crate) waits_since: AtomicU64,
    /// The roots of the settings, as the last scan had them.
    configured: Mutex<Vec<PathBuf>>,
    /// Search by meaning is on (and the model is downloaded).
    pub meaning: AtomicBool,
    /// Where the vectors come from, when search by meaning is on: the built-in model or a server.
    engine: Mutex<Option<Arc<crate::meaning::Engine>>>,
    /// Why the last vectors could not be had (a server that did not answer), for Settings.
    pub meaning_error: Mutex<Option<String>>,
    /// When a question last had the weights asked for again (`server_is_back`).
    back: Mutex<Option<Instant>>,
    /// Why the last scan failed, for Settings and the terminal app: until one succeeds, no
    /// file further on is read and none gets its vectors.
    pub error: Mutex<Option<String>>,
    /// The signs of every passage's vector, read from `chunks` for the first search by meaning
    /// and kept up to date after.
    signs: Mutex<Option<Signs>>,
    /// Changes to the signs that came while they were held (being read, or a search going
    /// through them): a write never waits for them while it holds the store.
    later: Mutex<Vec<SignsChange>>,
    /// What is still to be looked through for files to hash (`unhashed`).
    look: Mutex<Look>,
    /// Where the store is: the signs are read on a connection of their own.
    path: PathBuf,
    /// Files whose vectors were dropped for a new way of making passages, while they get new
    /// ones; and how long a passage takes, in milliseconds, as measured, for the time left.
    pub renewing: AtomicUsize,
    pub ms_per_passage: AtomicUsize,
    /// The renewal is `one_model`'s (another model's vectors may be among them), not a new way
    /// of cutting passages: the notice says so.
    pub renew_model: AtomicBool,
    /// `embed` has left out the kept vectors of another width (`one_model`), once per process.
    widths_checked: AtomicBool,
    /// `QUIET`, which the tests and evaluations set to 0 for files they have just written.
    pub quiet: AtomicU64,
    /// The clouds the walks came upon (files only in the cloud): (name, folder).
    clouds: Mutex<Vec<(String, PathBuf)>>,
    /// How many files' text a search by meaning read, for the tests: per store, so tests that
    /// run at the same time do not count each other's.
    #[cfg(test)]
    bodies_read: AtomicUsize,
    /// How many rows Find by name read from SQL for a disk that is not plugged in, for the tests.
    #[cfg(test)]
    names_read: AtomicUsize,
    /// How many rows the scan's comparison, the backlog's probes and the Long files cost read
    /// from SQL, for the tests.
    #[cfg(test)]
    rows_read: AtomicUsize,
}

/// What to look through for files to hash. Every size is looked through once (`full`); after
/// that only those of files added or changed since, which triggers leave in the temporary table
/// `look` (`Look::begin`), whichever write it was. `prune_hashes` takes only hashes that did not
/// count any more.
/// `apply` and `clear` take hashes only of files that go or are left in the cloud: a trigger for
/// them would make a large folder's delete three times as slow, with a copy in the temp folder.
#[derive(Default)]
struct Look {
    /// `PRAGMA data_version` when the last look at every size began: another number later says
    /// another connection wrote to the store, whose changes no trigger here saw.
    version: Option<i64>,
    /// The look at every size under way: those past this one are still to come.
    full: Option<i64>,
    /// The sizes next, each with the id of its last file looked at.
    sizes: std::collections::BTreeMap<i64, i64>,
    /// Sizes with a file that got no hash (not readable, or just written).
    again: HashSet<i64>,
    /// When the last look at every size ended, or `again` was tried.
    done: Option<Instant>,
}

/// The least time from one look at every size to the next, and till a file that got no hash is
/// tried again (a scan tries that at once).
const HASH_AGAIN: Duration = Duration::from_secs(600);
/// Files looked at in one step, while the store is held.
const LOOK_ROUND: usize = if cfg!(test) { 100 } else { 2000 };
/// Files hashed at a time.
const HASH_ROUND: usize = 50;

/// Another number than before when another connection wrote to the store.
fn data_version(db: &Connection) -> rusqlite::Result<i64> {
    db.pragma_query_value(None, "data_version", |r| r.get(0))
}

impl Look {
    /// Look through every size, from the smallest.
    fn begin(&mut self, db: &Connection) -> rusqlite::Result<()> {
        // Before the sizes are read: a write in between is seen as one after.
        let version = data_version(db)?;
        // The triggers come with the first look, so a first scan of a big disk goes on without
        // them. Temporary: this connection's own, and nothing of them is in the store's file.
        // Not `INSERT OR IGNORE`: the write that sets a trigger off has its own say on conflicts.
        db.execute_batch(
            "CREATE TEMP TABLE IF NOT EXISTS look(size INTEGER PRIMARY KEY);
             DELETE FROM look;
             CREATE TEMP TRIGGER IF NOT EXISTS look_added AFTER INSERT ON main.files WHEN NEW.size > 0 AND NEW.inside IS NULL AND NEW.cloud IS NULL AND NEW.path NOT GLOB 'git:*'
             BEGIN INSERT INTO look SELECT NEW.size WHERE NEW.size NOT IN look; END;
             CREATE TEMP TRIGGER IF NOT EXISTS look_changed AFTER UPDATE OF path, size, modified, inside, cloud ON main.files WHEN NEW.size > 0 AND NEW.inside IS NULL AND NEW.cloud IS NULL AND NEW.path NOT GLOB 'git:*'
             BEGIN INSERT INTO look SELECT NEW.size WHERE NEW.size NOT IN look; END;",
        )?;
        (self.version, self.full) = (Some(version), Some(0));
        Ok(())
    }

    /// The next sizes into `sizes`: those the triggers left, then those of the look at every
    /// size. How many there were, `None` when there are no more.
    fn more(&mut self, db: &Connection) -> rusqlite::Result<Option<usize>> {
        let new: Vec<i64> = db
            .prepare_cached("DELETE FROM look WHERE size IN (SELECT size FROM look LIMIT ?1) RETURNING size")?
            .query_map([LOOK_ROUND as i64], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        if !new.is_empty() {
            let n = new.len();
            self.sizes.extend(new.into_iter().map(|size| (size, 0)));
            return Ok(Some(n));
        }
        let Some(from) = self.full else { return Ok(None) };
        // From `files_size` alone; which files count is looked at in `unhashed`. The smallest
        // sizes have the most files: some 20 ms for 400,000 of them in one step.
        let sizes: Vec<(i64, i64)> = db
            .prepare_cached("SELECT size, count(*) FROM files WHERE size > ?1 GROUP BY size ORDER BY size LIMIT ?2")?
            .query_map([from, LOOK_ROUND as i64], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        self.full = sizes.last().map(|s| s.0);
        if self.full.is_none() {
            self.done = Some(Instant::now());
            return Ok(None);
        }
        self.sizes.extend(sizes.iter().filter(|s| s.1 > 1).map(|s| (s.0, 0)));
        Ok(Some(sizes.len()))
    }
}

/// A file to hash.
struct Unhashed {
    id: i64,
    path: PathBuf,
    size: i64,
    modified: u64,
}

/// A file as the store knows it: size, date, and whether it was left in the cloud.
type Known = (u64, i64, bool);
/// A file that changed: path, size, date, left in the cloud.
type Changed = (String, u64, i64, bool);
/// A file inside an archive: its path as a key, size, modified.
type Member = (String, u64, u64);
/// What a write did to the signs: all to be read again, these files' passages gone, or a file's
/// passages (anew: it had some before) with their packed vectors.
enum SignsChange {
    Reset,
    Drop(HashSet<i64>),
    Put(i64, Vec<Vec<u8>>, bool),
}

impl SignsChange {
    /// On `signs`, if they are read. `queued`: it waited, so the signs may have it already
    /// (read meanwhile), and a file's passages are put in their place, never twice.
    fn on(self, signs: &mut Option<Signs>, queued: bool) {
        match (self, signs.as_mut()) {
            (SignsChange::Reset, _) => *signs = None,
            (SignsChange::Drop(files), Some(s)) if !files.is_empty() => {
                s.retain(|f| !files.contains(&f))
            }
            (SignsChange::Put(file, vectors, had), Some(s)) => {
                // A file that changed lost its passages already: no pass over them all for it.
                if had || queued {
                    s.retain(|f| f != file);
                }
                for (n, v) in vectors.iter().enumerate() {
                    s.push(file, n as u32, v);
                }
            }
            _ => {}
        }
    }
}

/// The signs of passages' vectors, one after the other, `width` words each, with the file and
/// number of each: 9 bytes and the signs (48 bytes for 384 numbers, 128 for 1024) a passage.
#[derive(Default)]
struct Signs {
    files: Vec<i64>,
    /// The passage's number: past 255 for a file kept whole (`long_files`).
    ns: Vec<u32>,
    bits: Vec<u64>,
    width: usize,
}

impl Signs {
    /// A passage's packed vector; one of another length (a broken row) is left out.
    fn push(&mut self, file: i64, n: u32, packed: &[u8]) {
        let s = crate::meaning::signs(packed);
        if self.width == 0 {
            self.width = s.len();
        }
        if s.len() == self.width && self.width > 0 {
            self.files.push(file);
            self.ns.push(n);
            self.bits.extend_from_slice(&s);
        }
    }

    /// Keep the passages of the files `keep` takes, in place.
    fn retain(&mut self, keep: impl Fn(i64) -> bool) {
        let mut to = 0;
        for i in 0..self.files.len() {
            if keep(self.files[i]) {
                self.files[to] = self.files[i];
                self.ns[to] = self.ns[i];
                self.bits
                    .copy_within(i * self.width..(i + 1) * self.width, to * self.width);
                to += 1;
            }
        }
        self.files.truncate(to);
        self.ns.truncate(to);
        self.bits.truncate(to * self.width);
    }

    /// The `keep` passages whose signs are most like `wanted`'s, of files not in `skip`: (file,
    /// number). Parts of 65,536 passages each are gone through on all cores, each keeping its best.
    fn closest(&self, wanted: &[u64], keep: usize, skip: &HashSet<i64>) -> Vec<(i64, u32)> {
        use rayon::prelude::*;
        use std::cmp::Reverse;
        use std::collections::BinaryHeap;
        const PART: usize = 1 << 16;
        if self.width == 0 || wanted.len() != self.width || keep == 0 {
            return vec![];
        }
        let mut best: Vec<(u32, usize)> = self
            .bits
            .par_chunks(PART * self.width)
            .enumerate()
            .flat_map_iter(|(p, part)| {
                // The least of the best so far on top: most passages are not let in at all.
                let mut best: BinaryHeap<Reverse<(u32, usize)>> =
                    BinaryHeap::with_capacity(keep + 1);
                for (i, s) in part.chunks_exact(self.width).enumerate() {
                    if !skip.is_empty() && skip.contains(&self.files[p * PART + i]) {
                        continue;
                    }
                    let a = crate::meaning::alike(wanted, s);
                    if best.len() < keep {
                        best.push(Reverse((a, p * PART + i)));
                    } else if best.peek().is_some_and(|Reverse((low, _))| a > *low) {
                        best.pop();
                        best.push(Reverse((a, p * PART + i)));
                    }
                }
                best.into_iter().map(|Reverse(x)| x)
            })
            .collect();
        if best.len() > keep {
            best.select_nth_unstable_by(keep, |a, b| b.0.cmp(&a.0));
            best.truncate(keep);
        }
        best.into_iter()
            .map(|(_, i)| (self.files[i], self.ns[i]))
            .collect()
    }
}

impl Store {
    pub fn path() -> Option<PathBuf> {
        Some(crate::helper::folder()?.join("search.db"))
    }

    pub fn open(path: &Path) -> rusqlite::Result<Store> {
        let db = Connection::open(path)?;
        // A new store gives back the room of what is taken out of it (`reclaim`).
        db.pragma_update(None, "auto_vacuum", "INCREMENTAL")?;
        #[cfg(unix)]
        let _ = std::fs::set_permissions(path, std::os::unix::fs::PermissionsExt::from_mode(0o600));
        // A new store gives back the room of what it drops bit by bit (`compact`); one from
        // before gets it at its first compaction.
        db.pragma_update(None, "auto_vacuum", "INCREMENTAL")?;
        db.pragma_update(None, "journal_mode", "WAL")?;
        db.pragma_update(None, "synchronous", "NORMAL")?;
        let version = db.pragma_query_value(None, "user_version", |r| r.get::<_, i32>(0))?;
        // A newer Coxswain made this store: an older one never throws it away, it leaves it
        // alone, so going back to the newer version finds everything it had read.
        if version > NAMED {
            return Err(rusqlite::Error::SqliteFailure(
                rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_CANTOPEN),
                Some(format!("made by a newer Coxswain (store version {version}, this one reads {NAMED}): kept as it is; update Coxswain to search inside files")),
            ));
        }
        if version != VERSION && version != NAMED {
            db.execute_batch("DROP TABLE IF EXISTS files; DROP TABLE IF EXISTS text; DROP TABLE IF EXISTS skipped; DROP TABLE IF EXISTS hashes; DROP TABLE IF EXISTS roots; DROP TABLE IF EXISTS meta; DROP TABLE IF EXISTS chunks; DROP TABLE IF EXISTS errors; DROP TABLE IF EXISTS positions; DROP TABLE IF EXISTS slow;")?;
            db.pragma_update(None, "user_version", VERSION)?;
        }
        // The duplicate finder writes hashes from the app while the helper scans.
        db.busy_timeout(Duration::from_secs(10))?;
        // `has_text` is NULL until the file has been read. `files_path_size` answers a folder's
        // total from the index alone: twenty times faster over a million files. `roots` knows each root's disk and
        // where on it the root is, and where its rows are (`at`): a disk mounted elsewhere
        // keeps its rows. `skipped` holds the folders left
        // out of the walk with their bytes and files; `hashes`, files' BLAKE3 as they were;
        // `mounts`, the folders below a root where another disk was mounted (2.38).
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS files(id INTEGER PRIMARY KEY, path TEXT NOT NULL UNIQUE, size INTEGER NOT NULL, modified INTEGER NOT NULL, has_text INTEGER);
             CREATE INDEX IF NOT EXISTS files_size ON files(size);
             CREATE VIRTUAL TABLE IF NOT EXISTS text USING fts5(body, tokenize = 'unicode61 remove_diacritics 2');
             CREATE TABLE IF NOT EXISTS skipped(path TEXT PRIMARY KEY, bytes INTEGER NOT NULL, files INTEGER NOT NULL);
             CREATE TABLE IF NOT EXISTS hashes(path TEXT PRIMARY KEY, size INTEGER NOT NULL, modified INTEGER NOT NULL, hash TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS roots(path TEXT PRIMARY KEY, volume TEXT, inside TEXT, at TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS mounts(path TEXT PRIMARY KEY);
             CREATE TABLE IF NOT EXISTS meta(key TEXT PRIMARY KEY, value TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS chunks(file INTEGER NOT NULL, n INTEGER NOT NULL, vector BLOB NOT NULL, PRIMARY KEY(file, n));
             CREATE TABLE IF NOT EXISTS errors(at INTEGER NOT NULL, path TEXT, what TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS transcripts(path TEXT PRIMARY KEY, size INTEGER NOT NULL, modified INTEGER NOT NULL, length INTEGER, done INTEGER NOT NULL DEFAULT 0, text TEXT NOT NULL DEFAULT '', finished INTEGER NOT NULL DEFAULT 0, asked INTEGER NOT NULL);
             CREATE TABLE IF NOT EXISTS positions(hash INTEGER NOT NULL, file INTEGER NOT NULL, game INTEGER NOT NULL, PRIMARY KEY(hash, file, game)) WITHOUT ROWID;
             CREATE INDEX IF NOT EXISTS positions_file ON positions(file);
             CREATE TABLE IF NOT EXISTS slow(path TEXT PRIMARY KEY, size INTEGER NOT NULL, modified INTEGER NOT NULL);
             CREATE TABLE IF NOT EXISTS plugin_files(file INTEGER PRIMARY KEY, part TEXT NOT NULL);",
        )?;
        // Search by meaning came later: a store from before gets the column, and keeps its text.
        // `embedded` is NULL until the file's passages have their vectors in `chunks`, 1 when
        // they have, 0 when the server refused the file (tried again at the next scan), 2 when
        // a file kept whole could not be read to its end as it is (tried again when it changes;
        // 2.34, an older version leaves it be), 3 when such a file has the vectors of the part
        // read before its reader's time ran out, and is read once more a day later (`partial`).
        if db.prepare("SELECT embedded FROM files LIMIT 0").is_err() {
            db.execute_batch("ALTER TABLE files ADD COLUMN embedded INTEGER")?;
        }
        // The passages of a file whose text is longer than what is kept of it (2.33) are made
        // from the whole file, and kept with their vectors: they cannot be cut again from the
        // text kept. NULL for every other file, whose passages are cut from its text.
        // Each on its own: a store left with one of them (stopped between the two) gets the other.
        for column in ["passage", "heading"] {
            if db.prepare(&format!("SELECT {column} FROM chunks LIMIT 0")).is_err() {
                db.execute_batch(&format!("ALTER TABLE chunks ADD COLUMN {column} TEXT"))?;
            }
        }
        // *Everything* came later still (2.34, `long_files`): a file kept whole has `whole` set
        // to the date it had when it was, so a file another version read again since (and
        // cut) counts as sampled; its passages' `starts` say which start a section, so going
        // back to *Sample* keeps the passages `meaning::passages` would. An older version
        // leaves both be.
        if db.prepare("SELECT whole FROM files LIMIT 0").is_err() {
            db.execute_batch("ALTER TABLE files ADD COLUMN whole INTEGER")?;
        }
        if db.prepare("SELECT starts FROM chunks LIMIT 0").is_err() {
            db.execute_batch("ALTER TABLE chunks ADD COLUMN starts INTEGER")?;
        }
        // Files inside archives came later too: `inside` is 1 for them. They have text, and no
        // part in sizes, hashes or the walk; the index of sizes leaves them out.
        if db.prepare("SELECT inside FROM files LIMIT 0").is_err() {
            db.execute_batch("ALTER TABLE files ADD COLUMN inside INTEGER; DROP INDEX IF EXISTS files_path_size;")?;
        }
        db.execute_batch("CREATE INDEX IF NOT EXISTS files_path_size ON files(path, size, inside) WHERE inside IS NULL")?;
        // Files left in the cloud came later still: `cloud` is 1 for a file only in the cloud
        // that the settings do not read. It has no text, vectors or hash.
        if db.prepare("SELECT cloud FROM files LIMIT 0").is_err() {
            db.execute_batch("ALTER TABLE files ADD COLUMN cloud INTEGER")?;
        }
        // A file dated in the future came later: `settled` is the date it had when a scan found
        // it unchanged since the one before, so it counts as quiet while that date stays.
        if db.prepare("SELECT settled FROM files LIMIT 0").is_err() {
            db.execute_batch("ALTER TABLE files ADD COLUMN settled INTEGER")?;
        }
        // Vectors of a part came later (2.34): `partial` is when a file kept whole whose reader
        // ran out of time was given the vectors of the part it read; NULL when its vectors are
        // of all of it; -1 when they are old ones kept while the file is away (`drop_old`).
        if db.prepare("SELECT partial FROM files LIMIT 0").is_err() {
            db.execute_batch("ALTER TABLE files ADD COLUMN partial INTEGER")?;
        }
        // The files still to get their vectors, newest first, without a look at the rest.
        db.execute_batch("CREATE INDEX IF NOT EXISTS files_unembedded ON files(modified) WHERE has_text = 1 AND embedded IS NULL")?;
        // The files still to be read, so that a burst of changes does not scan every row.
        db.execute_batch(
            "CREATE INDEX IF NOT EXISTS files_unread ON files(id) WHERE has_text IS NULL",
        )?;
        one_model(&db)?;
        let renewing = passages_are(&db, crate::meaning::SCHEME)?;
        let renew_model = db.query_row("SELECT 1 FROM meta WHERE key = 'renew_model'", [], |_| Ok(())).is_ok();
        // What a passage took last time, kept: the cost of *Everything* is said before any
        // vector is made in this run.
        let measured: usize = db
            .query_row("SELECT value FROM meta WHERE key = 'ms_per_passage'", [], |r| r.get::<_, String>(0))
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(0);
        Ok(Store {
            db: Mutex::new(db),
            pending: AtomicUsize::new(0),
            changes_left: AtomicUsize::new(0),
            cleared: AtomicBool::new(false),
            walked: Mutex::default(),
            offline: Mutex::default(),
            away_kept: Mutex::default(),
            hidden_ids: Mutex::default(),
            paused: AtomicBool::new(false),
            wait_turns: AtomicU32::new(0),
            gate: Arc::default(),
            idle_wait: AtomicBool::new(false),
            following: AtomicBool::new(false),
            scan_began: Mutex::default(),
            changes: Mutex::new(None),
            left_unread: AtomicBool::new(false),
            rescan: AtomicBool::new(false),
            interrupted: AtomicBool::new(false),
            weights: Mutex::default(),
            look_again: AtomicBool::new(false),
            settling: Mutex::default(),
            waits_since: AtomicU64::new(u64::MAX),
            configured: Mutex::default(),
            meaning: AtomicBool::new(false),
            engine: Mutex::default(),
            meaning_error: Mutex::default(),
            back: Mutex::default(),
            error: Mutex::default(),
            signs: Mutex::default(),
            later: Mutex::default(),
            look: Mutex::default(),
            path: path.to_path_buf(),
            renewing: AtomicUsize::new(renewing),
            renew_model: AtomicBool::new(renew_model),
            widths_checked: AtomicBool::new(false),
            ms_per_passage: AtomicUsize::new(measured),
            quiet: AtomicU64::new(if cfg!(test) { 0 } else { QUIET }),
            clouds: Mutex::default(),
            #[cfg(test)]
            bodies_read: AtomicUsize::new(0),
            #[cfg(test)]
            names_read: AtomicUsize::new(0),
            #[cfg(test)]
            rows_read: AtomicUsize::new(0),
        })
    }

    /// Bytes and files below `dir`, and when the walk they come from began. `None` until a
    /// walk has finished, and for folders outside it.
    pub fn size(&self, dir: &Path) -> Option<(Size, u64)> {
        let dir = &PathBuf::from(key(dir)?);
        let (roots, at) = self.walked.lock().unwrap().clone()?;
        let root = roots.iter().find(|r| dir.starts_with(r))?;
        let db = self.db.lock().unwrap();
        let skipped = |p: &Path| {
            db.query_row(
                "SELECT bytes, files FROM skipped WHERE path = ?1",
                [p.to_str()?],
                |r| Ok((r.get::<_, i64>(0)? as u64, r.get::<_, i64>(1)? as u64)),
            )
            .ok()
        };
        if let Some(size) = skipped(dir) {
            return Some((size, at));
        }
        // Inside a folder that was left out: only its total is known.
        if dir
            .ancestors()
            .take_while(|a| a.starts_with(root))
            .any(|a| skipped(a).is_some())
        {
            return None;
        }
        let (from, to) = below(dir.to_str()?);
        let sum = |table: &str, bytes: &str, files: &str| {
            db.query_row(&format!("SELECT coalesce(sum({bytes}), 0), coalesce(sum({files}), 0) FROM {table} WHERE path > ?1 AND path < ?2{}", if table == "files" { " AND inside IS NULL" } else { "" }), [&from, &to], |r| {
                Ok((r.get::<_, i64>(0)? as u64, r.get::<_, i64>(1)? as u64))
            })
        };
        let (a, b) = (
            sum("files", "size", "1").ok()?,
            sum("skipped", "bytes", "files").ok()?,
        );
        Some(((a.0 + b.0, a.1 + b.1), at))
    }

    /// The hash of `path` when it had this size and date.
    pub fn hash(&self, path: &Path, size: u64, modified: u64) -> Option<String> {
        let db = self.db.lock().unwrap();
        db.query_row(
            "SELECT hash FROM hashes WHERE path = ?1 AND size = ?2 AND modified = ?3",
            params![key(path)?, size as i64, modified as i64],
            |r| r.get(0),
        )
        .ok()
    }

    /// Hashes as (path, size, modified, hash), in one transaction.
    pub fn put_hashes(&self, rows: &[(PathBuf, u64, u64, String)]) -> rusqlite::Result<()> {
        let mut db = self.db.lock().unwrap();
        let tx = db.transaction()?;
        for (path, size, modified, hash) in rows {
            let Some(path) = key(path) else { continue };
            tx.execute(
                "INSERT OR REPLACE INTO hashes(path, size, modified, hash) VALUES (?1, ?2, ?3, ?4)",
                params![path, *size as i64, *modified as i64, hash],
            )?;
        }
        tx.commit()
    }

    /// Forget everything; the store fills again from the start.
    /// Transcripts stay: they are made only on request, and each comes back as its file's text
    /// when the file is read again.
    pub fn clear(&self) -> rusqlite::Result<()> {
        *self.walked.lock().unwrap() = None;
        self.cleared.store(true, Ordering::SeqCst);
        self.gate.bell.ring();
        let db = self.db.lock().unwrap();
        // The vacuum goes to the write-ahead log first: written back and emptied, the room is free.
        // The commits each repository had read go too, or a HEAD that has not moved would bring
        // none of them back (#1818).
        let done = db.execute_batch("DELETE FROM text; DELETE FROM files; DELETE FROM skipped; DELETE FROM hashes; DELETE FROM chunks; DELETE FROM positions; DELETE FROM plugin_files; DELETE FROM errors; DELETE FROM slow; DELETE FROM meta WHERE key GLOB 'history:*' OR key GLOB 'history_names:*' OR key GLOB 'changes:*'; VACUUM; PRAGMA wal_checkpoint(TRUNCATE);");
        // After the rows went and the store is let go (`away_files` takes the two the other way).
        drop(db);
        self.forget_away();
        // Read again whatever came of it: each statement commits on its own, so a vacuum that
        // fails still leaves the rows gone.
        self.commit_signs(|| Ok(()), SignsChange::Reset)?;
        done
    }

    /// What went wrong, with the file it was about, kept for the store's preview: the latest 50,
    /// the same one again not twice in a row.
    pub(crate) fn note_error(&self, path: Option<&str>, what: &str) {
        let db = self.db.lock().unwrap();
        let last: Option<(Option<String>, String)> = db
            .query_row(
                "SELECT path, what FROM errors ORDER BY rowid DESC LIMIT 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .ok();
        if last
            .as_ref()
            .is_some_and(|(p, w)| p.as_deref() == path && w == what)
        {
            return;
        }
        let _ = db.execute(
            "INSERT INTO errors(at, path, what) VALUES (?1, ?2, ?3)",
            params![now() as i64, path, what],
        );
        let _ = db.execute(
            "DELETE FROM errors WHERE rowid <= (SELECT max(rowid) - 50 FROM errors)",
            [],
        );
    }

    /// Bytes the store takes on disk.
    pub fn bytes(&self) -> u64 {
        let db = self.db.lock().unwrap();
        db.query_row(
            "SELECT page_count * page_size FROM pragma_page_count(), pragma_page_size()",
            [],
            |r| r.get::<_, i64>(0),
        )
        .unwrap_or(0) as u64
    }

    /// Rest as long as the work since `start` took, unless in a hurry; on battery, until the
    /// mains is back.
    fn rest(&self, start: Instant, stop: &AtomicBool) {
        self.rest_after(start.elapsed(), stop, None);
        self.take_turn(&|| stop.load(Ordering::Relaxed));
    }

    /// Whether to wait: the machine is not idle, and neither is *Read now* on nor what the watcher
    /// saw being read; or a pause by hand, which holds for those too.
    pub(crate) fn held(&self) -> bool {
        if FOLLOWS.get() { self.gate.by_hand() } else { self.gate.waits() }
    }

    /// Whether what waits now is to be left for a scan: one was asked for, or the last began a
    /// day ago.
    fn scan_due(&self) -> bool {
        self.held()
            && !self.gate.by_hand()
            && (self.rescan.load(Ordering::Relaxed) || self.scan_began.lock().unwrap().is_some_and(|t| t.elapsed() >= SCAN_ANYWAY))
    }

    /// Keeps since when the backlog waits for an idle machine, or that it is done: over the
    /// helper's restarts, for the one notice about it.
    fn waits(&self, on: bool) -> rusqlite::Result<()> {
        let known = self.waits_since.load(Ordering::Relaxed);
        if known != u64::MAX && on == (known > 0) {
            return Ok(());
        }
        let db = self.db.lock().unwrap();
        let since = if on {
            db.execute("INSERT OR IGNORE INTO meta(key, value) VALUES ('waits_since', ?1)", [now().to_string()])?;
            db.query_row("SELECT value FROM meta WHERE key = 'waits_since'", [], |r| r.get::<_, String>(0))?.parse().unwrap_or(0)
        } else {
            db.execute("DELETE FROM meta WHERE key = 'waits_since'", [])?;
            0
        };
        self.waits_since.store(since, Ordering::Relaxed);
        Ok(())
    }

    /// Holds on for as long as it is paused by hand.
    fn while_by_hand(&self, stop: &AtomicBool) {
        loop {
            let heard = self.gate.bell.heard();
            if !self.gate.by_hand() || stop.load(Ordering::Relaxed) {
                return;
            }
            self.gate.bell.wait(heard, NAP);
        }
    }

    /// Between two pieces of the backlog: waits while the machine is not idle, and for as long as
    /// it is looked at without the helper's own work. What the watcher saw is read meanwhile.
    /// Never with the store's lock held.
    fn take_turn(&self, stop: &dyn Fn() -> bool) {
        let still = || self.gate.holds_still() && !FOLLOWS.get();
        let mut heard = self.gate.bell.heard();
        self.follow(stop);
        while (self.held() || still()) && !stop() && !self.cleared.load(Ordering::Relaxed) {
            self.idle_wait.store(self.held(), Ordering::Relaxed);
            if self.held() && !self.gate.by_hand() {
                report(self, self.waits(true));
            }
            self.gate.bell.wait(heard, NAP);
            heard = self.gate.bell.heard();
            self.follow(stop);
        }
        if !FOLLOWS.get() {
            self.idle_wait.store(false, Ordering::Relaxed);
        }
    }

    /// Reads what the watcher saw change, every few seconds, each half minute while the machine is
    /// not idle: the files that changed, and nothing of the backlog. Returns whether it did.
    fn follow(&self, stop: &dyn Fn() -> bool) {
        if self.gate.by_hand() || stop() {
            return;
        }
        let Some(c) = self.changes.lock().unwrap().clone() else { return };
        if self.following.swap(true, Ordering::Relaxed) {
            return;
        }
        struct Done<'a>(&'a AtomicBool);
        impl Drop for Done<'_> {
            fn drop(&mut self) {
                FOLLOWS.set(false);
                self.0.store(false, Ordering::Relaxed);
            }
        }
        let _done = Done(&self.following);
        FOLLOWS.set(true);
        let mut seen = c.seen.lock().unwrap();
        let Seen { now, later, refreshed, measured } = &mut *seen;
        // All that came meanwhile, at once.
        now.extend(std::mem::take(&mut *c.waiting.lock().unwrap()));
        let busy = self.gate.waits();
        if !now.is_empty() && refreshed.elapsed() > Duration::from_secs(if busy && !cfg!(test) { 30 } else { 2 }) {
            report(self, refresh(self, &c.cfg, now, later, &c.stop));
            *refreshed = Instant::now();
        }
        // Measuring a folder reads all of it: not while the machine is busy.
        if !busy && !later.is_empty() && measured.elapsed() > Duration::from_secs(60) {
            report(self, measure(self, &c.cfg, later, &c.stop));
            *measured = Instant::now();
        }
    }

    /// The rest after `work`, never on battery unless *Index now*; on battery no longer than
    /// `until`, when given.
    fn rest_after(&self, work: Duration, stop: &AtomicBool, until: Option<Instant>) {
        if self.gate.hurry.load(Ordering::Relaxed) {
            return;
        }
        if !self.gate.full() {
            std::thread::sleep(work.min(Duration::from_secs(2)));
        }
        while !self.gate.hurry.load(Ordering::Relaxed)
            && !stop.load(Ordering::Relaxed)
            && until.is_none_or(|u| Instant::now() < u)
            && crate::machine::on_battery()
        {
            self.paused.store(true, Ordering::Relaxed);
            std::thread::sleep(Duration::from_secs(1));
        }
        self.paused.store(false, Ordering::Relaxed);
    }

    /// Files found without text are read again when an installed program can now read their
    /// kind (`exts`, e.g. tesseract for pictures), or no longer can. A kind that a program can
    /// read now and could not before is read again whole, text and vectors, as another reader
    /// now reads it (Ghostscript a PostScript file that was read as plain text); only the files
    /// of that kind, the first time. A kind no program reads any more keeps what was read of it:
    /// the program may only be missing from `PATH` for a while, and when it is back only that
    /// kind's files without text are read again.
    ///
    /// `known` are the kinds this app can read with a program at all. The list is kept under
    /// `tools.2`, which apps before 2.32.2 leave alone (they write a shorter `tools`): a kind
    /// missing only because an older or newer app wrote the list, not because its program was
    /// missing, is not read again, so going back and forth between versions reads nothing again.
    fn tools_changed(&self, exts: &[&str], known: &[&str]) -> rusqlite::Result<()> {
        let now = exts.join(",");
        let db = self.db.lock().unwrap();
        let meta = |key: &str| meta_value(&db, key);
        // Written by this app or a later one; else the list of an app from before (`tools`).
        let ours = meta("tools.2");
        let before = ours.clone().or_else(|| meta("tools")).unwrap_or_default();
        let knew = ours.and(meta("tools.known")).unwrap_or_default();
        let now_known = known.join(",");
        if before == now && knew == now_known {
            return Ok(());
        }
        let knew: Vec<&str> = knew.split(',').filter(|e| !e.is_empty()).collect();
        // The kinds a program has read here before (`tools.had`, since 2.33; before that the
        // list itself): one that comes back (a container runtime that started late, a program
        // back on `PATH`) is not read again whole, only its files without text.
        // ponytail: a file of such a kind read another way while its program was away (a
        // PostScript file as plain text) keeps that text until it changes.
        let had_list = meta("tools.had").unwrap_or_else(|| before.clone());
        let had: Vec<&str> = had_list.split(',').filter(|e| !e.is_empty()).collect();
        let kinds: Vec<&str> = before
            .split(',')
            .chain(now.split(','))
            .filter(|e| !e.is_empty())
            .collect();
        let (was, is): (Vec<&str>, Vec<&str>) = (before.split(',').collect(), now.split(',').collect());
        for ext in kinds {
            let pattern = format!("%.{ext}");
            // New to the list: its program came, or the app that wrote the list did not know
            // the kind (then a reader's own version in `reader_changed` says what to read).
            let came = (knew.is_empty() || knew.contains(&ext)) && !had.contains(&ext);
            if is.contains(&ext) && !was.contains(&ext) && came {
                db.execute(
                    "UPDATE files SET has_text = NULL, embedded = NULL WHERE lower(path) LIKE ?1",
                    [&pattern],
                )?;
            } else {
                db.execute(
                    "UPDATE files SET has_text = NULL WHERE has_text = 0 AND lower(path) LIKE ?1",
                    [&pattern],
                )?;
            }
        }
        let mut had_now = had.clone();
        had_now.extend(is.iter().filter(|e| !e.is_empty() && !had.contains(e)));
        let had_now = had_now.join(",");
        // `tools` too, for the apps from before.
        for (key, value) in [("tools", &now), ("tools.2", &now), ("tools.known", &now_known), ("tools.had", &had_now)] {
            db.execute("INSERT OR REPLACE INTO meta(key, value) VALUES (?1, ?2)", [key, value])?;
        }
        Ok(())
    }

    /// A reader learnt to get more of some kinds of files: those files are read again, once,
    /// and the rest of the store stays. `(tag, ends)`: the tag names what changed, the ends
    /// are those of the files' names (`.md`, `/Makefile`).
    fn readers_changed<S: AsRef<str>>(&self, tag: &str, ends: &[S]) -> rusqlite::Result<()> {
        self.reader_changed("readers", tag, ends)
    }

    /// Files whose text was cut at `extract::MAX_TEXT` (no more than `margin` below it) and of
    /// a `kind` get their passages and vectors made again, once (under `key`, at `tag`; an
    /// older app leaves a newer tag be): they are now made from the whole file. Their text
    /// stays. `kind` is told whether the file's text is that long; it gives `None` for a file
    /// it must open that is not there (a disk not plugged in): that one is kept under
    /// `key.away` and looked at in a later scan that finds it, alone (the pass is done but for
    /// those, `key.after`); one gone from the store or changed since is not looked for any more.
    /// Gone through `PART` files at a time, the store's lock let go between them: a search
    /// waits for one part, not for the whole store's text to be measured.
    fn long_passages(&self, key: &str, tag: &str, margin: usize, kind: fn(&Path, bool) -> Option<bool>) -> rusqlite::Result<()> {
        const PART: i64 = 2000;
        if self.tag_reached(key, tag) {
            return Ok(());
        }
        let (at, away_at, mut after, away) = self.resume_at(key);
        const PICK: &str = "SELECT f.id, f.path, length(CAST(t.body AS BLOB)) + ?1 >= ?2 FROM files f JOIN text t ON t.rowid = f.id WHERE f.embedded = 1";
        let pick = |sql: &str, n: i64| -> rusqlite::Result<Vec<(i64, String, bool)>> {
            self.db
                .lock()
                .unwrap()
                .prepare_cached(sql)?
                .query_map(rusqlite::params![margin as i64, crate::extract::MAX_TEXT as i64, n, PART], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
                .collect()
        };
        // Those to make again; those not there to look at go to `still`. `kind` may open the
        // file: not while searches wait for the lock.
        let look = |part: Vec<(i64, String, bool)>, still: &mut Vec<i64>| -> rusqlite::Result<()> {
            let mut redo = vec![];
            for (id, path, long) in part {
                match kind(Path::new(&path), long) {
                    Some(true) => redo.push(id),
                    Some(false) => {}
                    None => still.push(id),
                }
            }
            let mut db = self.db.lock().unwrap();
            let tx = db.transaction()?;
            for id in redo {
                tx.execute("UPDATE files SET embedded = NULL WHERE id = ?1 AND embedded = 1", [id])?;
            }
            tx.commit()
        };
        let mut still = vec![];
        // `after` is i64::MAX once every file has had its turn.
        while after < i64::MAX {
            let part = pick(&format!("{PICK} AND f.id > ?3 ORDER BY f.id LIMIT ?4"), after)?;
            let Some(last) = part.last().map(|p| p.0) else { break };
            after = last;
            look(part, &mut still)?;
        }
        // Those that were away: looked at once they are back.
        for id in away {
            look(pick(&format!("{PICK} AND f.id = ?3 LIMIT ?4"), id)?, &mut still)?;
        }
        // `.away` first: stopped between the two, the pass starts again from the first file.
        if !still.is_empty() {
            self.set_tag(&away_at, &still.iter().map(i64::to_string).collect::<Vec<_>>().join(" "))?;
            return self.set_tag(&at, &i64::MAX.to_string());
        }
        self.pass_done(key, tag)
    }

    /// Whether `key` is at `tag` already, or at a newer one (an older app leaves it be).
    fn tag_reached(&self, key: &str, tag: &str) -> bool {
        tag_done(&meta_value(&self.db.lock().unwrap(), key).unwrap_or_default(), tag)
    }

    /// Where a pass under `key` that goes on from scan to scan got to: its keys for that
    /// (`key.after`, `key.away`), the last file id it looked at, and the files that were away.
    fn resume_at(&self, key: &str) -> (String, String, i64, Vec<i64>) {
        let (at, away_at) = (format!("{key}.after"), format!("{key}.away"));
        let db = self.db.lock().unwrap();
        let after = meta_value(&db, &at).and_then(|v| v.parse().ok()).unwrap_or(0);
        let away = meta_value(&db, &away_at).unwrap_or_default().split_whitespace().filter_map(|v| v.parse().ok()).collect();
        (at, away_at, after, away)
    }

    /// A pass under `key` that went on from scan to scan is done at `tag`: where it got to
    /// goes. (A new `tag` for `key` must clear these two, or it starts where this one ended.)
    fn pass_done(&self, key: &str, tag: &str) -> rusqlite::Result<()> {
        self.db.lock().unwrap().execute("DELETE FROM meta WHERE key IN (?1, ?2)", [format!("{key}.after"), format!("{key}.away")])?;
        self.set_tag(key, tag)
    }

    fn set_tag(&self, key: &str, tag: &str) -> rusqlite::Result<()> {
        self.db.lock().unwrap().execute("INSERT OR REPLACE INTO meta(key, value) VALUES (?1, ?2)", [key, tag])?;
        Ok(())
    }

    /// Word and OpenDocument texts, books and web pages kept whole (*Everything*) that coxswain
    /// 2.33.0 gave fewer passages than their text has (#452: the reader's clock counted the
    /// model's time, stopped part way, and the file was taken as done) get their vectors made
    /// again, once (under `key`, at `tag`). A file streamed to its end has at least as many
    /// passages as its text kept gives, for that text is the start of what was streamed: only
    /// the files with fewer are touched. Nothing is read for search by words; the vectors they
    /// have stay until the new ones are in (`embed_streamed`).
    ///
    /// `past_kept` (#564): instead the Word and OpenDocument texts with at least as many
    /// passages as their text kept gives, which cannot be told from one streamed to its end:
    /// every one of those gets its vectors again, once.
    fn whole_cut_short(&self, key: &str, tag: &str, past_kept: bool) -> rusqlite::Result<()> {
        if self.tag_reached(key, tag) {
            return Ok(());
        }
        let kinds: &[&str] = if past_kept { &["docx", "docm", "dotx", "odt", "ott"] } else { &["docx", "docm", "dotx", "odt", "ott", "epub", "html", "htm", "xhtml"] };
        let kind = |p: &str| Path::new(p).extension().and_then(|e| e.to_str()).is_some_and(|e| kinds.iter().any(|k| e.eq_ignore_ascii_case(k)));
        let rows: Vec<(i64, String, i64)> = self
            .db
            .lock()
            .unwrap()
            .prepare("SELECT f.id, f.path, (SELECT count(*) FROM chunks c WHERE c.file = f.id) FROM files f WHERE f.embedded = 1 AND f.partial IS NULL AND f.whole = f.modified AND f.inside IS NULL")?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<rusqlite::Result<_>>()?;
        for (id, path, had) in rows.into_iter().filter(|r| kind(&r.1)) {
            let body: String = self
                .db
                .lock()
                .unwrap()
                .query_row("SELECT body FROM text WHERE rowid = ?1", [id], |r| r.get(0))
                .unwrap_or_default();
            let kept = || crate::meaning::every_passage(&body, &path).len();
            if long_text(&path, &body) && (if past_kept { had as usize >= kept() } else { kept() > had as usize }) {
                self.db.lock().unwrap().execute("UPDATE files SET embedded = NULL WHERE id = ?1 AND embedded = 1", [id])?;
            }
        }
        self.set_tag(key, tag)
    }

    /// PGN files whose stored positions (Find this position) were numbered by the splitter
    /// before coxswain 2.34.0 (#458), which ran an unclosed comment into the games after it and
    /// folded a lone `[Event]` game into the next: their positions are made again, once (under
    /// `key`, at `tag`), from the games as the table cuts them. Found from the store: such a
    /// file's last numbered game comes before its last line of text (a line per game, the lines
    /// between them its line breaks), as does that of a file whose last game has no moves or
    /// with more games than positions are kept for: those are made again too, once. A file
    /// whose numbers reach past its text (more games than its text keeps) is left be. Their
    /// text and vectors stay; the other PGN files are not read. Where the pass got to is kept
    /// under `key.after`, so a run that is stopped goes on from there, and a file on a disk
    /// that is not plugged in under `key.away`, looked at in a later scan that finds it, alone.
    /// Game files larger than `extract::MAX_TEXT` that the store read before their games
    /// tables were kept (`chess::table`, 2.36): each is read once more, to make its table, so
    /// Find looks through all its games (`chess::games::find`). Nothing the store holds of them
    /// changes: no text is read again, no vector made again. Until `until`, then on at the next
    /// scan (a table made stays made); `stop` ends it between files and inside one. A file read
    /// whole takes as long as it takes (the pass runs after the read, so
    /// new files are indexed first). A stop mid-file starts that file again at the next scan. A
    /// file in the cloud, on a disk not plugged in or left out is skipped for good: its table is made when it is next opened or changes.
    #[cfg(feature = "games")]
    fn games_tables_made(&self, key: &str, tag: &str, left_out: &dyn Fn(&str) -> bool, stop: &dyn Fn() -> bool, until: Instant) -> rusqlite::Result<()> {
        if self.tag_reached(key, tag) {
            return Ok(());
        }
        let paths: Vec<String> = self
            .db
            .lock()
            .unwrap()
            .prepare("SELECT path FROM files WHERE has_text = 1 AND inside IS NULL AND size > ?1")?
            .query_map([crate::extract::MAX_TEXT as i64], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        for path in paths {
            let p = Path::new(&path);
            let games = matches!(crate::chess::format(p), Some(crate::chess::Format::Pgn | crate::chess::Format::Pdn | crate::chess::Format::Kif | crate::chess::Format::Csa | crate::chess::Format::Pbn));
            if !games {
                continue;
            }
            if left_out(&path) || crate::cloud::keep_out(p) || !p.is_file() {
                continue;
            }
            if stop() || Instant::now() > until {
                return Ok(());
            }
            // Its table, kept from before or made now; dropped while it is made, it stops.
            if let Ok(lib) = crate::chess::Library::open(p) {
                while !lib.progress().done {
                    if stop() {
                        return Ok(());
                    }
                    std::thread::sleep(Duration::from_millis(50));
                }
            }
        }
        self.set_tag(key, tag)
    }

    #[cfg(feature = "games")]
    fn pgn_positions_renumbered(&self, key: &str, tag: &str, stop: &(dyn Fn() -> bool + Sync)) -> rusqlite::Result<()> {
        if self.tag_reached(key, tag) {
            return Ok(());
        }
        let (at, away_at, mut after, mut away) = self.resume_at(key);
        let save = |after: i64, away: &[i64]| -> rusqlite::Result<()> {
            self.set_tag(&at, &after.to_string())?;
            self.set_tag(&away_at, &away.iter().map(i64::to_string).collect::<Vec<_>>().join(" "))
        };
        const PICK: &str = "SELECT f.id, f.path FROM files f JOIN text t ON t.rowid = f.id
             WHERE f.has_text = 1 AND f.inside IS NULL AND (f.path LIKE '%.pgn' OR f.path LIKE '%.pgn.gz' OR f.path LIKE '%.pgn.zst')
             AND coalesce((SELECT max(game) FROM positions p WHERE p.file = f.id), -1) < (length(t.body) - length(replace(t.body, char(10), '')))";
        let pick = |sql: &str, n: i64| -> rusqlite::Result<Vec<(i64, String)>> {
            self.db.lock().unwrap().prepare_cached(sql)?.query_map([n], |r| Ok((r.get(0)?, r.get(1)?)))?.collect()
        };
        // Made again (or passed over): whether the file was there to read.
        let look = |(id, path): &(i64, String)| -> rusqlite::Result<bool> {
            let p = Path::new(path);
            if crate::chess::format(p) != Some(crate::chess::Format::Pgn) || crate::cloud::keep_out(p) {
                return Ok(true);
            }
            if !p.is_file() {
                return Ok(false);
            }
            self.put_positions(*id, p, stop)?;
            Ok(true)
        };
        // `after` is i64::MAX once every file has had its turn.
        while after < i64::MAX {
            let part = pick(&format!("{PICK} AND f.id > ?1 ORDER BY f.id LIMIT 100"), after)?;
            if part.is_empty() {
                after = i64::MAX;
                break;
            }
            for f in &part {
                if stop() {
                    return save(after, &away);
                }
                if !look(f)? && !away.contains(&f.0) {
                    away.push(f.0);
                }
                // A file at a time: one stopped part way is read again whole (`put_positions`).
                after = f.0;
                save(after, &away)?;
            }
        }
        // Those that were away: made again once they are back.
        let mut still = vec![];
        for (i, id) in away.iter().enumerate() {
            if stop() {
                still.extend_from_slice(&away[i..]);
                return save(after, &still);
            }
            if let Some(f) = pick(&format!("{PICK} AND f.id = ?1"), *id)?.first()
                && !look(f)?
            {
                still.push(*id);
            }
        }
        if !still.is_empty() {
            return save(after, &still);
        }
        self.pass_done(key, tag)
    }

    /// PDFs of `min_size` bytes or more that the reader before coxswain 2.34.0 (#463) got less
    /// of than the page-at-a-time one: those its 3 seconds ran out on part way, and long ones
    /// with text taken for scans (read by OCR, or without text when no OCR is installed). Each
    /// is looked at once with the PDF reader alone, never OCR (under `key`, at `tag`; where it
    /// got to under `key.after`, so a long run goes on at the next scan after `until`): one
    /// whose own text is now longer than the text kept is read again and gets its vectors again.
    /// Real scans, and PDFs whose text is the same, keep what they have. Smaller PDFs whose
    /// stored text is empty are read again, once, OCR and all; no other small one. A PDF on a disk that
    /// is not plugged in is kept under `key.away` and looked at in a later scan that finds it,
    /// alone (the pass is done but for those); one gone from the store, changed or left out
    /// since is not looked for any more.
    #[allow(clippy::too_many_arguments)]
    fn pdf_layers(
        &self,
        key: &str,
        tag: &str,
        min_size: u64,
        max: u64,
        left_out: &dyn Fn(&str) -> bool,
        stop: &dyn Fn() -> bool,
        until: Instant,
    ) -> rusqlite::Result<()> {
        if self.tag_reached(key, tag) {
            return Ok(());
        }
        let (at, away_at, mut after, mut away) = self.resume_at(key);
        let save = |after: i64, away: &[i64]| -> rusqlite::Result<()> {
            self.set_tag(&at, &after.to_string())?;
            self.set_tag(&away_at, &away.iter().map(i64::to_string).collect::<Vec<_>>().join(" "))
        };
        // Smaller ones only when their stored text is empty (#563).
        const PICK: &str = "SELECT id, path, size, modified FROM files WHERE has_text IS NOT NULL AND inside IS NULL AND cloud IS NULL AND size <= ?3 AND path LIKE '%.pdf' AND (size >= ?2 OR coalesce((SELECT length(CAST(body AS BLOB)) FROM text WHERE rowid = files.id), 0) = 0)";
        // id, path, size, modified, length of the text kept.
        type Pdf = (i64, String, i64, i64, usize);
        let pick = |sql: &str, n: i64| -> rusqlite::Result<Vec<Pdf>> {
            let db = self.db.lock().unwrap();
            let rows: Vec<(i64, String, i64, i64)> = db
                .prepare_cached(sql)?
                .query_map(params![n, min_size as i64, max.min(i64::MAX as u64) as i64], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
                .collect::<rusqlite::Result<_>>()?;
            Ok(rows.into_iter().map(|(id, p, s, m)| (id, p, s, m, text_len(&db, id))).collect())
        };
        // Looked at: whether it was there to look at.
        let look = |(id, path, size, modified, had): &Pdf| -> rusqlite::Result<bool> {
            if !Path::new(path).is_file() {
                return Ok(false);
            }
            // A small one with no text is read again as any PDF is, by OCR where it needs it.
            let again = (*size as u64) < min_size || crate::extract::pdf_layer(Path::new(path), *size as u64, max).map_or(0, |t| t.len()) > *had;
            if again {
                self.db.lock().unwrap().execute(
                    "UPDATE files SET has_text = NULL, embedded = NULL WHERE id = ?1 AND size = ?2 AND modified = ?3",
                    params![id, size, modified],
                )?;
            }
            Ok(true)
        };
        // `after` is i64::MAX once every PDF has had its turn.
        while after < i64::MAX {
            let part = pick(&format!("{PICK} AND id > ?1 ORDER BY id LIMIT 100"), after)?;
            let Some(last) = part.last().map(|p| p.0) else {
                after = i64::MAX;
                break;
            };
            for f in &part {
                if stop() || Instant::now() >= until {
                    return save(after, &away);
                }
                if !left_out(&f.1) && !look(f)? && !away.contains(&f.0) {
                    away.push(f.0);
                }
            }
            after = last;
            save(after, &away)?;
        }
        // Those that were away: looked at once they are back.
        let mut still = vec![];
        for (i, id) in away.iter().enumerate() {
            if stop() || Instant::now() >= until {
                still.extend_from_slice(&away[i..]);
                return save(after, &still);
            }
            if let Some(f) = pick(&format!("{PICK} AND id = ?1"), *id)?.first()
                && !left_out(&f.1)
                && !look(f)?
            {
                still.push(*id);
            }
        }
        if !still.is_empty() {
            return save(after, &still);
        }
        self.pass_done(key, tag)
    }

    /// What search keeps of long files follows `rule` (`long_files`), once after each change
    /// of it (the rule is kept in `meta`). Files kept whole that are no longer go back to
    /// *Sample* (`to_sample`, nothing read again) and the store gives the room back. Files to
    /// be kept whole are marked; the long ones among them are read again (those whose text was
    /// cut at `extract::MAX_TEXT`) or get their vectors again (those with more passages than
    /// `meaning::PASSAGES`). A short file is the same either way, and only marked.
    fn long_files_changed(&self, rule: &crate::long_files::Rule) -> rusqlite::Result<()> {
        let sig = serde_json::to_string(rule).unwrap_or_default();
        let before: Option<String> = self
            .db
            .lock()
            .unwrap()
            .query_row("SELECT value FROM meta WHERE key = 'long_files'", [], |r| r.get(0))
            .ok();
        if before.as_deref() == Some(sig.as_str()) {
            return Ok(());
        }
        // Nothing kept whole, before or now: nothing to do but note the rule.
        let none_whole = || -> rusqlite::Result<bool> {
            Ok(self.db.lock().unwrap().query_row("SELECT count(*) FROM files WHERE whole IS NOT NULL", [], |r| r.get::<_, i64>(0))? == 0)
        };
        let rows = if !rule.any() && none_whole()? { vec![] } else { self.long_rows()? };
        let capped = if rule.any() { self.capped()? } else { HashMap::new() };
        let mut back = vec![];
        {
            let mut db = self.db.lock().unwrap();
            let tx = db.transaction()?;
            for r in &rows {
                if !rule.whole(Path::new(&r.path)) {
                    if r.whole.is_some() {
                        back.push((r.id, r.path.clone()));
                    }
                    continue;
                }
                if r.whole == Some(r.modified) {
                    continue;
                }
                tx.execute("UPDATE files SET whole = modified WHERE id = ?1", [r.id])?;
                if r.has_text && r.may_be_cut() && text_len(&tx, r.id) + LONG_MARGIN >= crate::extract::MAX_TEXT {
                    tx.execute("UPDATE files SET has_text = NULL, embedded = NULL WHERE id = ?1", [r.id])?;
                } else if capped.contains_key(&r.id) {
                    tx.execute("UPDATE files SET embedded = NULL WHERE id = ?1", [r.id])?;
                }
            }
            tx.execute("INSERT OR REPLACE INTO meta(key, value) VALUES ('long_files', ?1)", [&sig])?;
            tx.commit()?;
        }
        if !back.is_empty() {
            self.to_sample(&back)?;
            self.compact()?;
        }
        Ok(())
    }

    /// The files on disk and inside archives (not commits) as `long_files_changed` and
    /// `long_files_cost` go through them.
    fn long_rows(&self) -> rusqlite::Result<Vec<LongRow>> {
        let db = self.db.lock().unwrap();
        let mut q = db.prepare("SELECT id, path, modified, whole, size, coalesce(has_text, 0) FROM files WHERE path NOT LIKE 'git:%'")?;
        q.query_map([], |r| {
            Ok(LongRow {
                id: r.get(0)?,
                path: r.get(1)?,
                modified: r.get(2)?,
                whole: r.get(3)?,
                size: r.get::<_, i64>(4)? as u64,
                has_text: r.get(5)?,
            })
        })?
        .collect()
    }

    /// The files with as many passages as `meaning::PASSAGES` keeps or more, and how many.
    fn capped(&self) -> rusqlite::Result<HashMap<i64, usize>> {
        let db = self.db.lock().unwrap();
        let mut q = db.prepare("SELECT file, count(*) FROM chunks WHERE file > 0 GROUP BY file HAVING count(*) >= ?1")?;
        q.query_map([crate::meaning::PASSAGES as i64], |r| Ok((r.get(0)?, r.get::<_, i64>(1)? as usize)))?
            .collect()
    }

    /// Files kept whole (`ids`, with their paths) back to *Sample*, without reading anything:
    /// of their passages those `meaning::passages` keeps (`meaning::chosen`, by where sections
    /// start), numbered anew, the rest gone with their vectors; their text cut back to what is
    /// kept of a file (`extract::cut_back`).
    fn to_sample(&self, ids: &[(i64, String)]) -> rusqlite::Result<()> {
        for (id, path) in ids {
            let mut db = self.db.lock().unwrap();
            let tx = db.transaction()?;
            let rows: Vec<(i64, bool)> = tx
                .prepare("SELECT n, coalesce(starts, 0) FROM chunks WHERE file = ?1 ORDER BY n")?
                .query_map([id], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<_>>()?;
            let heads: Vec<usize> = (0..rows.len()).filter(|&i| rows[i].1).collect();
            let mut change = None;
            if let Some(keep) = crate::meaning::chosen(rows.len(), &heads) {
                // Upwards: the number a kept passage takes is free by the time it is reached.
                let mut k = 0i64;
                for (i, (n, _)) in rows.iter().enumerate() {
                    if !keep[i] {
                        tx.execute("DELETE FROM chunks WHERE file = ?1 AND n = ?2", [*id, *n])?;
                        continue;
                    }
                    if *n != k {
                        tx.execute("UPDATE chunks SET n = ?3 WHERE file = ?1 AND n = ?2", [*id, *n, k])?;
                    }
                    k += 1;
                }
                let vectors: Vec<Vec<u8>> = tx
                    .prepare("SELECT vector FROM chunks WHERE file = ?1 ORDER BY n")?
                    .query_map([id], |r| r.get(0))?
                    .collect::<rusqlite::Result<_>>()?;
                change = Some(SignsChange::Put(*id, vectors, true));
            }
            let body: Option<String> = tx.query_row("SELECT body FROM text WHERE rowid = ?1", [id], |r| r.get(0)).ok();
            if let Some(cut) = body.and_then(|b| crate::extract::cut_back(&b, crate::code::is_code(path))) {
                tx.execute("DELETE FROM text WHERE rowid = ?1", [id])?;
                tx.execute("INSERT INTO text(rowid, body) VALUES (?1, ?2)", params![id, cut])?;
            }
            tx.execute("UPDATE files SET whole = NULL WHERE id = ?1", [id])?;
            match change {
                Some(change) => self.commit_signs(|| tx.commit(), change)?,
                None => tx.commit()?,
            }
        }
        Ok(())
    }

    /// The room of what was dropped given back to the disk: bit by bit once the store vacuums
    /// incrementally; a store from before is vacuumed whole once, to that.
    fn compact(&self) -> rusqlite::Result<()> {
        let db = self.db.lock().unwrap();
        if db.pragma_query_value(None, "auto_vacuum", |r| r.get::<_, i32>(0))? == 2 {
            // Each step frees a page: stepped to its end.
            let mut q = db.prepare("PRAGMA incremental_vacuum")?;
            let mut rows = q.query([])?;
            while rows.next()?.is_some() {}
        } else {
            db.execute_batch("PRAGMA auto_vacuum = INCREMENTAL; VACUUM;")?;
        }
        db.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")
    }

    /// What following `rule` would cost (`long_files::Cost`): of the long files, those to be
    /// kept whole that are not, with the passages they would get besides theirs (about one
    /// per `PASSAGE_BYTES` of text), the bytes that adds (their text twice over, text and
    /// index, and each passage's vector and text) and the bytes read again; and those kept
    /// whole that would not be, with the bytes that frees. Only the files below `under` when
    /// given (a folder's choice touches no other), read as they come, never all held at once;
    /// a file's passages are counted only when it is one the rule changes.
    pub fn long_files_cost(&self, rule: &crate::long_files::Rule, under: Option<&Path>) -> rusqlite::Result<crate::long_files::Cost> {
        let meaning = self.meaning.load(Ordering::Relaxed);
        let db = self.db.lock().unwrap();
        let dims: u64 = db
            .query_row("SELECT length(vector) FROM chunks LIMIT 1", [], |r| r.get::<_, i64>(0))
            .map_or(384, |n| n as u64);
        let per_passage = dims + PASSAGE_ROW;
        // As `capped` counts them: as many as `meaning::PASSAGES` keeps or more, else none.
        let mut passages = db.prepare_cached("SELECT count(*) FROM chunks WHERE file = ?1")?;
        let mut count = |id: i64| -> rusqlite::Result<usize> {
            let n = passages.query_row([id], |r| r.get::<_, i64>(0))? as usize;
            Ok(if n >= crate::meaning::PASSAGES { n } else { 0 })
        };
        // A folder's files are one range of paths, commits outside it.
        let range = match under {
            Some(dir) => match key(dir) {
                Some(dir) => Some(below(&dir)),
                None => return Ok(crate::long_files::Cost::default()),
            },
            None => None,
        };
        const ROW: &str = "SELECT id, path, modified, whole, size, coalesce(has_text, 0) FROM files WHERE";
        let mut q = db.prepare(&match range {
            Some(_) => format!("{ROW} path > ?1 AND path < ?2"),
            None => format!("{ROW} path NOT LIKE 'git:%'"),
        })?;
        let mut rows = match &range {
            Some((from, to)) => q.query([from, to])?,
            None => q.query([])?,
        };
        let mut c = crate::long_files::Cost::default();
        while let Some(row) = rows.next()? {
            #[cfg(test)]
            self.rows_read.fetch_add(1, Ordering::Relaxed);
            let r = LongRow {
                id: row.get(0)?,
                path: row.get(1)?,
                modified: row.get(2)?,
                whole: row.get(3)?,
                size: row.get::<_, i64>(4)? as u64,
                has_text: row.get(5)?,
            };
            let now = r.whole == Some(r.modified);
            let whole = rule.whole(Path::new(&r.path));
            if whole && !now {
                let count = count(r.id)?;
                if count == 0 && !r.may_be_cut() {
                    continue;
                }
                let len = text_len(&db, r.id);
                let cut = r.has_text && r.may_be_cut() && len + LONG_MARGIN >= crate::extract::MAX_TEXT;
                if !cut && count == 0 {
                    continue;
                }
                c.files += 1;
                let all = if cut { r.size as usize } else { len } / PASSAGE_BYTES;
                if cut {
                    c.read += r.size;
                    c.bytes += 2 * ((r.size as usize).min(crate::extract::EVERYTHING_TEXT).saturating_sub(len)) as u64;
                }
                if meaning {
                    let more = all.saturating_sub(count);
                    c.passages += more;
                    c.bytes += more as u64 * per_passage;
                }
            } else if !whole && r.whole.is_some() {
                let count = count(r.id)?;
                let len = text_len(&db, r.id);
                let fewer = count.saturating_sub(crate::meaning::PASSAGES) as u64;
                let less = if crate::extract::streams(Path::new(&r.path)) { len.saturating_sub(crate::extract::MAX_TEXT) as u64 } else { 0 };
                if fewer + less == 0 {
                    continue;
                }
                c.back += 1;
                c.freed += fewer * per_passage + 2 * less;
            }
        }
        Ok(c)
    }

    /// Files left without text and larger than `max` are read again, once (under `key`, at
    /// `tag`, as `reader_changed`): a reader now reads files of any size of some kinds.
    fn large_unread(&self, key: &str, tag: &str, max: u64) -> rusqlite::Result<()> {
        let db = self.db.lock().unwrap();
        if tag_done(&meta_value(&db, key).unwrap_or_default(), tag) {
            return Ok(());
        }
        db.execute(
            "UPDATE files SET has_text = NULL WHERE has_text = 0 AND size > ?1",
            [max as i64],
        )?;
        db.execute("INSERT OR REPLACE INTO meta(key, value) VALUES (?1, ?2)", rusqlite::params![key, tag])?;
        Ok(())
    }

    /// `readers_changed` for one reader, under its own `key` in the store, so a change to it
    /// reads only its own files again. Apps that know no such key leave it alone, and their
    /// own `readers` tag stays as they wrote it.
    fn reader_changed<S: AsRef<str>>(&self, key: &str, tag: &str, ends: &[S]) -> rusqlite::Result<()> {
        self.reader_changed_to(key, tag, ends, false)
    }

    /// `reader_changed` for a reader that now leaves out what it read before (hidden text):
    /// the files' old text and the vectors of their passages go at once, so nothing of it is
    /// found, by words or by meaning, nor given to Ask, while the files wait to be read again.
    fn reader_dropped<S: AsRef<str>>(&self, key: &str, tag: &str, ends: &[S]) -> rusqlite::Result<()> {
        self.reader_changed_to(key, tag, ends, true)
    }

    fn reader_changed_to<S: AsRef<str>>(
        &self,
        key: &str,
        tag: &str,
        ends: &[S],
        forget: bool,
    ) -> rusqlite::Result<()> {
        let mut db = self.db.lock().unwrap();
        // A newer Coxswain read these files with a newer reader: an older one leaves them be.
        if tag_done(&meta_value(&db, key).unwrap_or_default(), tag) {
            return Ok(());
        }
        let tx = db.transaction()?;
        for end in ends {
            let like = format!("%{}", end.as_ref());
            if forget {
                tx.execute("DELETE FROM text WHERE rowid IN (SELECT id FROM files WHERE path LIKE ?1)", [&like])?;
                tx.execute("DELETE FROM chunks WHERE file IN (SELECT id FROM files WHERE path LIKE ?1)", [&like])?;
            }
            tx.execute(
                "UPDATE files SET has_text = NULL, embedded = NULL WHERE path LIKE ?1",
                [like],
            )?;
        }
        tx.execute(
            "INSERT OR REPLACE INTO meta(key, value) VALUES (?1, ?2)",
            [key, tag],
        )?;
        if forget {
            self.commit_signs(|| tx.commit(), SignsChange::Reset)
        } else {
            tx.commit()
        }
    }

    /// The folders below the roots where another disk was mounted, as the last scan saw them.
    fn mounts(&self) -> HashSet<String> {
        let db = self.db.lock().unwrap();
        let Ok(mut q) = db.prepare("SELECT path FROM mounts") else {
            return HashSet::new();
        };
        q.query_map([], |r| r.get(0))
            .map(|rows| rows.flatten().collect())
            .unwrap_or_default()
    }

    /// The folders where another disk is mounted are now `mounts`.
    fn mounts_are(&self, mounts: &HashSet<String>) -> rusqlite::Result<()> {
        let mut db = self.db.lock().unwrap();
        let tx = db.transaction()?;
        tx.execute("DELETE FROM mounts", [])?;
        for m in mounts {
            tx.prepare_cached("INSERT INTO mounts(path) VALUES (?1)")?
                .execute([m])?;
        }
        tx.commit()
    }

    /// The folders `dirs` are no longer left out: their totals go, their rows stay.
    fn drop_totals(&self, dirs: &[String]) -> rusqlite::Result<()> {
        let db = self.db.lock().unwrap();
        for dir in dirs {
            db.prepare_cached("DELETE FROM skipped WHERE path = ?1")?
                .execute([dir])?;
        }
        Ok(())
    }

    /// Where each root's rows are, as the store last saw it: path -> (disk, place on it, rows at).
    fn roots(&self) -> rusqlite::Result<HashMap<String, (Option<String>, Option<String>, String)>> {
        let db = self.db.lock().unwrap();
        let mut q = db.prepare("SELECT path, volume, inside, at FROM roots")?;
        let rows = q.query_map([], |r| Ok((r.get(0)?, (r.get(1)?, r.get(2)?, r.get(3)?))))?;
        rows.collect()
    }

    /// The root at `path` now has its rows at `at`, on this disk. Rows kept at `moved` (the
    /// disk's earlier place) are moved there first.
    fn place(
        &self,
        path: &str,
        volume: Option<(String, PathBuf)>,
        at: &str,
        moved: Option<&str>,
    ) -> rusqlite::Result<()> {
        let mut db = self.db.lock().unwrap();
        let tx = db.transaction()?;
        if let Some(old) = moved.filter(|old| *old != at) {
            let (from, to) = below(old);
            for table in ["files", "hashes", "skipped"] {
                tx.execute(&format!("UPDATE {table} SET path = ?4 || substr(path, length(?1) + 1) WHERE path = ?1 OR (path > ?2 AND path < ?3)"), [old, &from, &to, at])?;
            }
        }
        let (volume, inside) = volume.map_or((None, None), |(v, i)| {
            (Some(v), i.to_str().map(str::to_string))
        });
        tx.execute(
            "INSERT OR REPLACE INTO roots(path, volume, inside, at) VALUES (?1, ?2, ?3, ?4)",
            params![path, volume, inside, at],
        )?;
        tx.commit()
    }

    /// Each root: where it is now (`None` while its disk is not plugged in), and its bytes and
    /// files in the store.
    pub fn root_sizes(&self) -> Vec<(PathBuf, Option<PathBuf>, Size)> {
        let placed = self.roots().unwrap_or_default();
        let configured = self.configured.lock().unwrap().clone();
        let db = self.db.lock().unwrap();
        configured
            .into_iter()
            .map(|root| {
                let text = key(&root).unwrap_or_default();
                let at = placed.get(&text).map_or(text.clone(), |p| p.2.clone());
                let (from, to) = below(&at);
                let size = db
                    .query_row("SELECT coalesce(sum(size), 0), count(*) FROM files WHERE path > ?1 AND path < ?2 AND inside IS NULL", [&from, &to], |r| Ok((r.get::<_, i64>(0)? as u64, r.get::<_, i64>(1)? as u64)))
                    .unwrap_or_default();
                // A folder gone from a disk that is here is not away: shown with its size only.
                let online = match self.offline.lock().unwrap().iter().find(|o| o.at == at) {
                    Some(o) => o.gone,
                    None => Path::new(&at).is_dir(),
                };
                (root, online.then(|| PathBuf::from(at)), size)
            })
            .collect()
    }

    /// The folders read that are gone from a disk that is here (deleted or renamed): their
    /// rows stay, their files are left out of Find and Ask.
    pub fn gone_roots(&self) -> Vec<PathBuf> {
        let placed = self.roots().unwrap_or_default();
        let offline = self.offline.lock().unwrap();
        self.configured
            .lock()
            .unwrap()
            .iter()
            .filter(|root| {
                key(root).is_some_and(|text| {
                    let at = placed.get(&text).map_or(text.clone(), |p| p.2.clone());
                    offline.iter().any(|o| o.gone && o.at == at)
                })
            })
            .cloned()
            .collect()
    }

    /// The ranges of paths left out of Find and Ask: folders gone from a disk that is here, and
    /// with `!away` those of disks that are not plugged in too; the commits of the repositories
    /// in them (`git:` paths) with them.
    fn hidden(&self, away: bool) -> Vec<(String, String)> {
        self.offline
            .lock()
            .unwrap()
            .iter()
            .filter(|o| o.gone || !away)
            .flat_map(|o| {
                let (from, to) = below(&o.at);
                [(format!("git:{from}"), format!("git:{to}")), (from, to)]
            })
            .collect()
    }

    /// The disk `path` is on, when that disk is not plugged in (the store keeps its rows).
    pub fn away(&self, path: &Path) -> Option<Away> {
        self.away_at(&key(path)?)
    }

    /// The names of the disks that are not plugged in, for Find's line that shows their hits.
    pub fn away_labels(&self) -> Vec<String> {
        let ats: Vec<String> = self.offline.lock().unwrap().iter().map(|o| o.at.clone()).collect();
        let mut labels: Vec<String> = vec![];
        for at in ats {
            if let Some(a) = self.away_at(&format!("{at}{}x", std::path::MAIN_SEPARATOR))
                && !labels.contains(&a.label)
            {
                labels.push(a.label);
            }
        }
        labels
    }

    /// `away`, for a path as the store keeps it.
    fn away_at(&self, path: &str) -> Option<Away> {
        let offline = self.offline.lock().unwrap();
        let o = offline.iter().filter(|o| !o.gone).find(|o| {
            let (from, to) = below(&o.at);
            path > from.as_str() && path < to.as_str()
        })?;
        let rest = Path::new(path).strip_prefix(&o.at).ok()?;
        // The disk's name is that of the folder it was mounted on: the place of the folder
        // read on the disk, taken off its end (`/media/me/BACKUP1/papers`, `/papers`: BACKUP1).
        // Only the trailing parts both share: `inside` starts at the file system's top, which may
        // be a btrfs subvolume (`/@backup/papers`) or a bind mount's folder.
        let depth = o.disk.as_ref().map_or(0, |(_, inside)| {
            let normal = |p: &Path| -> Vec<std::ffi::OsString> {
                p.components()
                    .filter_map(|c| match c {
                        std::path::Component::Normal(n) => Some(n.to_os_string()),
                        _ => None,
                    })
                    .collect()
            };
            let (a, b) = (normal(Path::new(&o.at)), normal(inside));
            a.iter().rev().zip(b.iter().rev()).take_while(|(x, y)| x == y).count()
        });
        // A folder of the system's own disk that went is named by itself, not as `/`. Where
        // the disk was mounted, when known, names it: a btrfs subvolume named as the folder it
        // is mounted on (`/data` at `/mnt/data`) would else be named by the folder above.
        let at = Path::new(&o.at);
        let mount = o
            .mount
            .as_deref()
            .filter(|m| at.starts_with(m))
            .or_else(|| at.ancestors().nth(depth))
            .filter(|m| *m != Path::new("/"))
            .unwrap_or(at);
        let label = mount
            .file_name()
            .map_or_else(|| mount.display().to_string(), |n| n.to_string_lossy().into_owned());
        Some(Away {
            label,
            disk: o.disk.as_ref().map(|(id, inside)| (id.clone(), inside.join(rest))),
        })
    }

    /// The files on disks that are not plugged in whose names match `query`, as Find matches
    /// names (`index::matcher`): the names index lost them with the disk, the store keeps them.
    /// Only those the names index would hold, below its `roots` and not left out by its
    /// `exclude` (`Service::cover`): plugged in, the rest are found under In files alone (#1183).
    /// Below `scope` when given; `max` of them, and how many there are.
    pub fn away_names(
        &self,
        query: &str,
        scope: Option<&Path>,
        max: usize,
        (roots, exclude): (&[PathBuf], &[String]),
    ) -> (Vec<Hit>, usize) {
        let ranges: Vec<(String, String)> =
            self.offline.lock().unwrap().iter().filter(|o| !o.gone).map(|o| below(&o.at)).collect();
        let Some(takes) = crate::index::matcher(query).filter(|_| !ranges.is_empty()) else {
            return (vec![], 0);
        };
        let away = self.away_files(ranges, roots, exclude);
        let scope = scope.and_then(key).map(|s| below(&s));
        let (mut paths, mut total, mut path, mut start) = (vec![], 0, String::new(), 0);
        for &(dir, end) in &away.files {
            let name = &away.names[start..end as usize];
            start = end as usize;
            path.clear();
            path.push_str(&away.dirs[dir as usize]);
            path.push(std::path::MAIN_SEPARATOR);
            path.push_str(name);
            if scope.as_ref().is_some_and(|(a, b)| path.as_str() <= a.as_str() || path.as_str() >= b.as_str()) {
                continue;
            }
            if takes(Path::new(&path)) {
                total += 1;
                if paths.len() < max {
                    paths.push(path.clone());
                }
            }
        }
        let hits = paths
            .into_iter()
            .map(|p| Hit {
                away: self.away_at(&p),
                path: shown(p),
                ..Hit::default()
            })
            .collect();
        (hits, total)
    }

    /// Lets go of what is kept of the rows of disks that are away and folders gone (`away_kept`,
    /// `hidden_ids`): rows went or came. After the store is let go: those are taken first.
    fn forget_away(&self) {
        *self.away_kept.lock().unwrap() = None;
        *self.hidden_ids.lock().unwrap() = None;
    }

    /// The ids of the files in `hidden`'s ranges, read from their rows when not kept for them.
    fn hidden_ids(&self, hidden: Vec<(String, String)>) -> Arc<HashSet<i64>> {
        let mut kept = self.hidden_ids.lock().unwrap();
        if let Some((_, ids)) = kept.as_ref().filter(|(of, _)| *of == hidden) {
            return ids.clone();
        }
        let db = self.db.lock().unwrap();
        let Ok(mut q) = db.prepare_cached("SELECT id FROM files WHERE path > ?1 AND path < ?2") else {
            return Arc::default();
        };
        let ids: Arc<HashSet<i64>> = Arc::new(
            hidden
                .iter()
                .flat_map(|(from, to)| {
                    q.query_map([from, to], |r| r.get::<_, i64>(0))
                        .map(|rows| rows.flatten().collect::<Vec<_>>())
                        .unwrap_or_default()
                })
                .collect(),
        );
        *kept = Some((hidden, ids.clone()));
        ids
    }

    /// `AwayNames` for the disks of `ranges`, read from their rows when it is not kept for them.
    fn away_files(&self, ranges: Vec<(String, String)>, roots: &[PathBuf], exclude: &[String]) -> Arc<AwayNames> {
        let mut kept = self.away_kept.lock().unwrap();
        let of = (ranges, roots.to_vec(), exclude.to_vec());
        if let Some(a) = kept.as_ref().filter(|a| a.of == of) {
            return a.clone();
        }
        let mut a = AwayNames { of, dirs: vec![], names: String::new(), files: vec![] };
        // Each folder once: whether the names index reaches it, and its number.
        let mut seen: HashMap<String, Option<u32>> = HashMap::new();
        let db = self.db.lock().unwrap();
        if let Ok(mut q) = db.prepare_cached(
            "SELECT path FROM files WHERE path > ?1 AND path < ?2 AND inside IS NULL ORDER BY path",
        ) {
            for (from, to) in &a.of.0 {
                let Ok(rows) = q.query_map(params![from, to], |r| r.get::<_, String>(0)) else { continue };
                for p in rows.flatten() {
                    #[cfg(test)]
                    self.names_read.fetch_add(1, Ordering::Relaxed);
                    let Some((dir, name)) = p.rsplit_once(std::path::MAIN_SEPARATOR) else { continue };
                    // The folder as a path from the file's own (`C:\` of `C:\x`, not `C:`).
                    let parent = Path::new(&p).parent().unwrap_or(Path::new(dir));
                    let id = *seen.entry(dir.to_string()).or_insert_with(|| {
                        crate::index::walk_reaches(roots, exclude, parent).then(|| {
                            a.dirs.push(dir.into());
                            (a.dirs.len() - 1) as u32
                        })
                    });
                    // The walk leaves out folders, never a file by its name.
                    if let Some(id) = id {
                        a.names.push_str(name);
                        // Past 4 GB of names (some 200 million files) the rest are left out.
                        let Ok(end) = u32::try_from(a.names.len()) else { break };
                        a.files.push((id, end));
                    }
                }
            }
        }
        drop(db);
        let a = Arc::new(a);
        *kept = Some(a.clone());
        a
    }

    /// Rows written so far (all writes go through this one connection): what was counted
    /// from the store holds while this stays the same.
    pub fn writes(&self) -> u64 {
        self.db.lock().unwrap().total_changes()
    }

    /// How many files have their text in the store.
    pub fn texts(&self) -> usize {
        self.db
            .lock()
            .unwrap()
            .query_row("SELECT count(*) FROM files WHERE has_text", [], |r| {
                r.get::<_, i64>(0)
            })
            .unwrap_or(0) as usize
    }

    /// What the store knows directly in the folder `dir` (as a walk has its path): its files,
    /// path -> (size, date, left in the cloud), and the folders in it that have files below
    /// them. One range of paths, in their order, the rows below each folder in it passed over
    /// with one step: a walk compares folder by folder, never holding every file at once.
    ///
    /// Rows spelled another way below it (`C:/x/sub/f` where a walk writes `C:/x/sub\f`,
    /// `/r//f`), written by a root set so, are no file of it: their ranges come back in
    /// `foreign`, for `gone_after` to judge against the roots.
    fn children(&self, dir: &str, foreign: &mut Vec<(String, String)>) -> rusqlite::Result<(HashMap<String, Known>, HashSet<String>)> {
        let (from, to) = under(dir);
        let db = self.db.lock().unwrap();
        let mut q = db.prepare_cached(
            "SELECT path, size, modified, cloud IS NOT NULL FROM files WHERE inside IS NULL AND path >= ?1 AND path < ?2 ORDER BY path",
        )?;
        let (mut files, mut dirs) = (HashMap::new(), HashSet::new());
        let mut lower = from.clone();
        'range: loop {
            let mut rows = q.query([&lower, &to])?;
            while let Some(r) = rows.next()? {
                #[cfg(test)]
                self.rows_read.fetch_add(1, Ordering::Relaxed);
                let path: String = r.get(0)?;
                // Every path in the range starts with `from`: the folder and its separator.
                let rest = path.get(from.len()..).unwrap_or_default();
                // Any separator: a row another root wrote (`C:/x/y/f` beside `C:/x\y\f`) is
                // below a folder too, never a file of this one.
                if let Some((i, sep)) = rest.char_indices().find(|(_, c)| std::path::is_separator(*c)) {
                    let next = |head: &str| format!("{head}{}", char::from_u32(sep as u32 + 1).unwrap_or(char::MAX));
                    if i == 0 {
                        // A path with an empty part (`/r//f`, from a root set so): no folder
                        // of this listing; passed over with all that share it.
                        foreign.push((format!("{from}{sep}"), next(&from)));
                        lower = next(&from);
                        continue 'range;
                    }
                    // A folder's rows: the next row looked at is the first after them.
                    let sub = format!("{from}{}", &rest[..i]);
                    if under(&sub).0 != format!("{sub}{sep}") {
                        foreign.push((format!("{sub}{sep}"), next(&sub)));
                    }
                    lower = next(&sub);
                    dirs.insert(sub);
                    continue 'range;
                }
                let k = (r.get::<_, i64>(1)? as u64, r.get(2)?, r.get(3)?);
                files.insert(path, k);
            }
            break;
        }
        Ok((files, dirs))
    }

    /// The files the store knows whose rows a walk of every root (`found`) did not meet: those
    /// left in the folders it listed, those below the folders of the store it no longer walks
    /// into (gone, left out, a file now), and those outside `roots`; never those `kept` holds,
    /// nor commits. The rows are read range by range, only those that go are held.
    fn gone_after(&self, found: &Walk, roots: &[PathBuf], kept: &[(String, String)]) -> rusqlite::Result<Vec<String>> {
        let mut gone: Vec<String> = found.gone.clone();
        // As the walk has them: its rows are written as it found them.
        let roots: Vec<&str> = roots.iter().filter_map(|r| r.to_str()).collect();
        let db = self.db.lock().unwrap();
        // Rows from `lo` to `hi` (both in), or to the last when `hi` is `None`, but those `skip` says.
        let mut rows_in = |lo: &str, hi: Option<&str>, skip: &dyn Fn(&str) -> bool| -> rusqlite::Result<()> {
            let mut q = db.prepare_cached(match hi {
                Some(_) => "SELECT path FROM files WHERE inside IS NULL AND path >= ?1 AND path <= ?2",
                None => "SELECT path FROM files WHERE inside IS NULL AND path >= ?1",
            })?;
            let mut rows = match hi {
                Some(hi) => q.query([lo, hi])?,
                None => q.query([lo])?,
            };
            while let Some(r) = rows.next()? {
                #[cfg(test)]
                self.rows_read.fetch_add(1, Ordering::Relaxed);
                let p: String = r.get(0)?;
                if !skip(&p) {
                    gone.push(p);
                }
            }
            Ok(())
        };
        // Below a folder no longer walked into: all but what a root inside it walked (a root
        // that is the folder itself among them: one that went since `place` keeps its rows
        // till the next scan, which finds it gone).
        for dir in &found.gone_dirs {
            let (from, to) = under(dir);
            let inner: Vec<(String, String)> = roots
                .iter()
                .filter(|r| Path::new(r).starts_with(dir))
                .map(|r| under(r))
                .collect();
            let walked = |p: &str| inner.iter().any(|(f, t)| p > f.as_str() && p < t.as_str());
            rows_in(&from, Some(&to), &|p| p == from || p == to || walked(p) || held(kept, p))?;
        }
        // Spelled another way below a folder listed: gone unless a root spelled so (which wrote
        // them: its rows start with the same spelling) or `kept` holds them.
        let in_root: Vec<(String, String)> = roots.iter().map(|r| under(r)).collect();
        let mut foreign = found.foreign.clone();
        foreign.sort();
        foreign.dedup();
        for (from, to) in &foreign {
            let wrote: Vec<&(String, String)> = in_root.iter().filter(|(f, _)| f.starts_with(from.as_str())).collect();
            rows_in(from, Some(to), &|p| p == from || p == to || wrote.iter().any(|(f, t)| p > f.as_str() && p < t.as_str()) || held(kept, p))?;
        }
        // Outside every root: the ranges between them (a root's rows are those strictly
        // between its `under`), from the first path to the last; commits and what `kept` holds
        // are left out of the ranges too, never read.
        let mut ranges: Vec<(String, String)> = roots.iter().map(|r| under(r)).collect();
        ranges.push(("git:".into(), "git;".into()));
        ranges.extend(kept.iter().cloned());
        ranges.sort();
        let mut merged: Vec<(String, String)> = vec![];
        for (from, to) in ranges {
            match merged.last_mut() {
                Some(last) if from < last.1 => last.1 = last.1.clone().max(to),
                _ => merged.push((from, to)),
            }
        }
        let mut lo = String::new();
        for (from, to) in merged {
            rows_in(&lo, Some(&from), &|_| false)?;
            lo = to;
        }
        rows_in(&lo, None, &|_| false)?;
        // A row at exactly a range's ends (a kept folder's own path) is judged here.
        gone.retain(|p| !p.starts_with("git:") && !held(kept, p));
        gone.sort();
        gone.dedup();
        Ok(gone)
    }

    /// The clouds the walks came upon: (name, folder).
    pub fn clouds(&self) -> Vec<(String, PathBuf)> {
        self.clouds.lock().unwrap().clone()
    }

    /// A file only in the cloud was seen at `path`: its cloud is remembered, for Settings.
    fn saw_cloud(&self, path: &Path) {
        let mut all = self.clouds.lock().unwrap();
        if all.len() < 20 && !all.iter().any(|(_, root)| path.starts_with(root)) {
            all.push(crate::cloud::place(path));
        }
    }

    /// What a walk found, in one transaction: rows at and below each of `gone` go, with their
    /// text and hashes; new or changed files wait to be read again, and with `archives` (the
    /// folders read, when archives are looked into) the files inside a changed archive out of
    /// caches are those it has now, the members that kept their size and time keeping their
    /// text and vectors; the folders left out get their totals. `all` is a walk of every root,
    /// which knows every folder left out.
    fn apply(
        &self,
        gone: &[String],
        changed: &[Changed],
        skipped: &[(String, Size)],
        all: bool,
        archives: Option<&[PathBuf]>,
    ) -> rusqlite::Result<()> {
        // Archives are listed before the store is locked: searches go on meanwhile.
        let mut waiting = vec![];
        let inside: Vec<(&str, Vec<Member>)> = changed
            .iter()
            .filter(|(path, ..)| crate::archive::is_archive(Path::new(path)))
            .map(|(path, size, ..)| {
                let entries = if archives.is_some_and(|roots| !in_cache(Path::new(path), roots)) {
                    // Too large to unpack for a listing: listed once it was opened (`waiting`).
                    if crate::archive::waits_to_be_opened(Path::new(path), *size) {
                        waiting.push(path.as_str());
                    }
                    crate::archive::search_entries(Path::new(path), *size).unwrap_or_default()
                } else {
                    vec![]
                };
                (
                    path.as_str(),
                    entries
                        .into_iter()
                        .filter(|e| !e.is_dir)
                        .filter_map(|e| {
                            Some((key(&Path::new(path).join(&e.name))?, e.size, e.modified))
                        })
                        .collect(),
                )
            })
            .collect();
        let mut db = self.db.lock().unwrap();
        let tx = db.transaction()?;
        if all {
            tx.execute("DELETE FROM skipped", [])?;
        }
        // The files whose passages lose their vectors, for the signs kept in memory.
        let mut stale: HashSet<i64> = HashSet::new();
        let at = "(path = ?1 OR (path > ?2 AND path < ?3))";
        let ids = format!("SELECT id FROM files WHERE {at}");
        let deletes = [
            format!("DELETE FROM text WHERE rowid IN ({ids})"),
            format!("DELETE FROM chunks WHERE file IN ({ids})"),
            // With the rows of a file kept whole still being written (`embed_streamed`).
            format!("DELETE FROM chunks WHERE file IN (SELECT -id FROM files WHERE {at})"),
            format!("DELETE FROM positions WHERE file IN ({ids})"),
            format!("DELETE FROM plugin_files WHERE file IN ({ids})"),
            format!("DELETE FROM files WHERE {at}"),
            format!("DELETE FROM hashes WHERE {at}"),
            format!("DELETE FROM skipped WHERE {at}"),
        ];
        for path in gone {
            let (from, to) = below(path);
            stale.extend(
                tx.prepare_cached(&ids)?
                    .query_map([path, &from, &to], |r| r.get::<_, i64>(0))?
                    .flatten(),
            );
            for sql in &deletes {
                tx.prepare_cached(sql)?.execute([path, &from, &to])?;
            }
        }
        // One row goes, with its text and vectors.
        let mut drop_row = |id: i64, whole: bool| -> rusqlite::Result<()> {
            stale.insert(id);
            tx.prepare_cached("DELETE FROM text WHERE rowid = ?1")?
                .execute([id])?;
            tx.prepare_cached("DELETE FROM chunks WHERE file = ?1")?
                .execute([id])?;
            tx.prepare_cached("DELETE FROM positions WHERE file = ?1")?
                .execute([id])?;
            tx.prepare_cached("DELETE FROM plugin_files WHERE file = ?1")?
                .execute([id])?;
            if whole {
                tx.prepare_cached("DELETE FROM chunks WHERE file = ?1")?
                    .execute([-id])?;
                tx.prepare_cached("DELETE FROM files WHERE id = ?1")?
                    .execute([id])?;
            }
            Ok(())
        };
        for (path, size, modified, cloud) in changed {
            if let Ok(id) = tx
                .prepare_cached("SELECT id FROM files WHERE path = ?1")?
                .query_row([path], |r| r.get::<_, i64>(0))
            {
                drop_row(id, false)?;
            }
            // Gone back to the cloud: its hash goes with its text.
            if *cloud {
                tx.prepare_cached("DELETE FROM hashes WHERE path = ?1")?
                    .execute([path])?;
            }
            tx.prepare_cached(
                "INSERT INTO files(path, size, modified, has_text, cloud) VALUES (?1, ?2, ?3, NULL, ?4)
                 ON CONFLICT(path) DO UPDATE SET size = excluded.size, modified = excluded.modified, has_text = NULL, embedded = NULL, partial = CASE partial WHEN -1 THEN -1 END, cloud = excluded.cloud, settled = NULL",
            )?
            .execute(params![path, *size as i64, modified, cloud.then_some(1)])?;
        }
        for (archive, entries) in &inside {
            let (from, to) = below(archive);
            // The members as the store has them: those with the same size and time stay as they are.
            let mut had: HashMap<String, (i64, i64, i64)> = tx
                .prepare_cached(
                    "SELECT path, id, size, modified FROM files WHERE path > ?1 AND path < ?2",
                )?
                .query_map([&from, &to], |r| {
                    Ok((r.get(0)?, (r.get(1)?, r.get(2)?, r.get(3)?)))
                })?
                .collect::<rusqlite::Result<_>>()?;
            for (path, size, modified) in entries {
                match had.remove(path) {
                    Some((_, s, m)) if s == *size as i64 && m == *modified as i64 => continue,
                    Some((id, ..)) => drop_row(id, false)?,
                    None => {}
                }
                tx.prepare_cached(
                    "INSERT INTO files(path, size, modified, has_text, inside) VALUES (?1, ?2, ?3, NULL, 1)
                     ON CONFLICT(path) DO UPDATE SET size = excluded.size, modified = excluded.modified, has_text = NULL, embedded = NULL, partial = CASE partial WHEN -1 THEN -1 END, inside = 1",
                )?
                .execute(params![path, *size as i64, *modified as i64])?;
            }
            for (id, ..) in had.into_values() {
                drop_row(id, true)?;
            }
        }
        for (path, (bytes, files)) in skipped {
            tx.execute(
                "INSERT OR REPLACE INTO skipped(path, bytes, files) VALUES (?1, ?2, ?3)",
                params![path, *bytes as i64, *files as i64],
            )?;
        }
        // What was listed waits no more, unless it still must be opened first.
        for (path, _) in &inside {
            tx.prepare_cached("DELETE FROM meta WHERE key = ?1")?.execute([format!("waiting:{path}")])?;
        }
        for path in waiting {
            tx.execute("INSERT OR REPLACE INTO meta(key, value) VALUES (?1, 'opened')", [format!("waiting:{path}")])?;
        }
        self.commit_signs(|| tx.commit(), SignsChange::Drop(stale))?;
        // Rows went (a folder forgotten): the names of the disks that are away are read again.
        // After the store is let go: `away_files` takes the two the other way round.
        drop(db);
        if !gone.is_empty() {
            self.forget_away();
        }
        Ok(())
    }

    /// The size and date the store has for this file, and whether it was left in the cloud.
    fn row(&self, path: &str) -> Option<(u64, i64, bool)> {
        self.db
            .lock()
            .unwrap()
            .query_row(
                "SELECT size, modified, cloud IS NOT NULL FROM files WHERE path = ?1",
                [path],
                |r| Ok((r.get::<_, i64>(0)? as u64, r.get(1)?, r.get(2)?)),
            )
            .ok()
    }

    /// Whether the store has anything below this folder, or has it as a folder left out.
    fn has(&self, dir: &str) -> bool {
        let (from, to) = below(dir);
        let db = self.db.lock().unwrap();
        db.query_row(
            "SELECT 1 FROM files WHERE path > ?1 AND path < ?2 LIMIT 1",
            [&from, &to],
            |_| Ok(()),
        )
        .is_ok()
            || db
                .query_row(
                    "SELECT 1 FROM skipped WHERE path = ?1 OR (path > ?2 AND path < ?3) LIMIT 1",
                    [dir, &from, &to],
                    |_| Ok(()),
                )
                .is_ok()
    }

    /// How many files are still to be read.
    #[cfg(test)]
    fn unread_count(&self) -> rusqlite::Result<usize> {
        self.unread_count_here(&[])
    }

    /// `unread_count`, leaving out the files in `away` (as `unread_here` takes them).
    fn unread_count_here(&self, away: &[(String, String)]) -> rusqlite::Result<usize> {
        let outside: String = (0..away.len())
            .map(|i| format!(" AND NOT (path > ?{} AND path < ?{})", 1 + 2 * i, 2 + 2 * i))
            .collect();
        let args: Vec<&dyn rusqlite::ToSql> = away.iter().flat_map(|(f, t)| [f as &dyn rusqlite::ToSql, t]).collect();
        self.db.lock().unwrap().query_row(
            &format!("SELECT count(*) FROM files WHERE has_text IS NULL{outside}"),
            &args[..],
            |r| Ok(r.get::<_, i64>(0)? as usize),
        )
    }

    /// Up to `n` files on disk still to be read after the id `after`: (id, path, size).
    fn unread_disk(&self, after: i64, n: usize) -> rusqlite::Result<Vec<(i64, String, u64)>> {
        self.unread_here(after, n, &[])
    }

    /// `unread_disk`, leaving out the files in `away` (ranges of paths, as `below` gives them:
    /// the disks not plugged in), in SQL: the rows of a disk that is away are not paged
    /// through each time the watcher's changes are read.
    fn unread_here(&self, after: i64, n: usize, away: &[(String, String)]) -> rusqlite::Result<Vec<(i64, String, u64)>> {
        let db = self.db.lock().unwrap();
        let outside: String = (0..away.len())
            .map(|i| format!(" AND NOT (path > ?{} AND path < ?{})", 3 + 2 * i, 4 + 2 * i))
            .collect();
        let mut q = db.prepare_cached(&format!(
            "SELECT id, path, size FROM files WHERE has_text IS NULL AND inside IS NULL AND id > ?1{outside} ORDER BY id LIMIT ?2",
        ))?;
        let mut args: Vec<&dyn rusqlite::ToSql> = vec![&after];
        let n = n as i64;
        args.push(&n);
        for (from, to) in away {
            args.push(from);
            args.push(to);
        }
        let rows = q.query_map(&args[..], |r| Ok((r.get(0)?, r.get(1)?, r.get::<_, i64>(2)? as u64)))?;
        rows.collect()
    }

    /// The files on disk among `paths` still to be read, as `unread_here` gives them.
    fn unread_of(&self, paths: &HashSet<String>) -> rusqlite::Result<Vec<(i64, String, u64)>> {
        let db = self.db.lock().unwrap();
        let mut q = db.prepare_cached("SELECT id, path, size FROM files WHERE path = ?1 AND has_text IS NULL AND inside IS NULL")?;
        let mut rows = vec![];
        for p in paths {
            for r in q.query_map([p], |r| Ok((r.get(0)?, r.get(1)?, r.get::<_, i64>(2)? as u64)))? {
                rows.push(r?);
            }
        }
        rows.sort();
        Ok(rows)
    }

    /// Of `files` (id, path inside their archive), those still to be read.
    fn keep_unread(&self, files: &mut Vec<(i64, String)>) -> rusqlite::Result<()> {
        let db = self.db.lock().unwrap();
        let mut q = db.prepare_cached("SELECT path FROM files WHERE id = ?1 AND has_text IS NULL AND inside IS NOT NULL")?;
        let mut failed = Ok(());
        files.retain(|(id, inner)| {
            match q.query_row([id], |r| r.get::<_, String>(0)) {
                Ok(path) => Path::new(&path).file_name().is_some_and(|n| n.to_str() == inner.rsplit('/').next()),
                Err(rusqlite::Error::QueryReturnedNoRows) => false,
                Err(e) => {
                    failed = Err(e);
                    true
                }
            }
        });
        failed
    }

    /// The files inside archives still to be read: (id, path), all of them, so that each
    /// archive is read in one pass.
    fn unread_inside(&self) -> rusqlite::Result<Vec<(i64, String)>> {
        let db = self.db.lock().unwrap();
        let mut q =
            db.prepare("SELECT id, path FROM files WHERE has_text IS NULL AND inside IS NOT NULL")?;
        let rows = q.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        rows.collect()
    }

    /// Search inside archives was turned on or off, or which archives changed: the files
    /// inside go, and when it is on, every archive is listed again.
    fn archives_changed(&self, on: bool) -> rusqlite::Result<()> {
        let mut db = self.db.lock().unwrap();
        // "2": archives in caches are left out.
        let now = if on { "2" } else { "0" };
        let before: String = db
            .query_row("SELECT value FROM meta WHERE key = 'archives'", [], |r| {
                r.get(0)
            })
            .unwrap_or_default();
        if before == now {
            return Ok(());
        }
        let tx = db.transaction()?;
        tx.execute_batch(
            "DELETE FROM text WHERE rowid IN (SELECT id FROM files WHERE inside IS NOT NULL);
             DELETE FROM chunks WHERE file IN (SELECT id FROM files WHERE inside IS NOT NULL);
             DELETE FROM files WHERE inside IS NOT NULL;",
        )?;
        if on {
            list_archives_again(&tx)?;
        }
        tx.execute(
            "INSERT OR REPLACE INTO meta(key, value) VALUES ('archives', ?1)",
            [now],
        )?;
        self.commit_signs(|| tx.commit(), SignsChange::Reset)
    }

    /// The container image reader changed (`key` at `tag`; an older app leaves a newer tag be):
    /// every image tar (and OCI layout's `index.json`) the store knows is listed again, so the files of its merged layers are
    /// known and read, once. Nothing else is redone. With search inside archives off there is
    /// nothing inside them: only the tag is kept. The tars are looked at with the store let go.
    fn image_reader_changed(&self, key: &str, tag: &str, on: bool) -> rusqlite::Result<()> {
        let tars: Vec<String> = {
            let db = self.db.lock().unwrap();
            if tag_done(&meta_value(&db, key).unwrap_or_default(), tag) {
                return Ok(());
            }
            if on {
                // Image tars, and OCI layouts by their `index.json`.
                db.prepare("SELECT path FROM files WHERE inside IS NULL AND (path LIKE '%.tar' OR path LIKE '%index.json')")?
                    .query_map([], |r| r.get(0))?
                    .collect::<rusqlite::Result<_>>()?
            } else {
                vec![]
            }
        };
        // A tar that cannot be reached now (its disk unplugged) waits to be looked at
        // (`waiting_ready`), so the tag can be written.
        let (images, away): (Vec<String>, Vec<String>) = tars
            .into_iter()
            .filter(|p| std::fs::metadata(p).is_err() || crate::archive::is_image(Path::new(p)))
            .partition(|p| std::fs::metadata(p).is_ok());
        let mut db = self.db.lock().unwrap();
        let tx = db.transaction()?;
        for path in images {
            // Not what is on disk: the next walk lists it again.
            tx.execute("UPDATE files SET modified = -1 WHERE path = ?1", [path])?;
        }
        for path in away {
            tx.execute("INSERT OR REPLACE INTO meta(key, value) VALUES (?1, 'image')", [format!("waiting:{path}")])?;
        }
        tx.execute("INSERT OR REPLACE INTO meta(key, value) VALUES (?1, ?2)", [key, tag])?;
        tx.commit()
    }

    /// Archives that wait (`waiting:<path>` in the meta table) and can now be listed are taken
    /// as changed, so the next walk lists them: one too large to unpack for a listing
    /// (`opened`) once its list or tree is kept, an image tar the image reader's redo could not
    /// reach (`image`) once it is there again, if it is an image. One the store no longer has
    /// stops waiting; one that is still away or not opened waits on. Looked at with the store
    /// let go; nothing with search inside archives off.
    fn waiting_ready(&self, on: bool) -> rusqlite::Result<()> {
        if !on {
            return Ok(());
        }
        let waiting: Vec<(String, String, Option<i64>)> = {
            let db = self.db.lock().unwrap();
            db.prepare(
                "SELECT substr(m.key, 9), m.value, f.size FROM meta m
                 LEFT JOIN files f ON f.path = substr(m.key, 9) AND f.inside IS NULL
                 WHERE m.key LIKE 'waiting:%'",
            )?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<rusqlite::Result<_>>()?
        };
        let mut done = vec![];
        for (path, why, size) in waiting {
            let p = Path::new(&path);
            let ready = match size {
                None => Some(false),
                Some(_) if std::fs::metadata(p).is_err() => None,
                Some(_) if why == "image" => Some(crate::archive::is_image(p)),
                Some(size) => (!crate::archive::waits_to_be_opened(p, size as u64)).then_some(true),
            };
            if let Some(ready) = ready {
                done.push((path, ready));
            }
        }
        if done.is_empty() {
            return Ok(());
        }
        let mut db = self.db.lock().unwrap();
        let tx = db.transaction()?;
        for (path, ready) in done {
            if ready {
                // Not what is on disk: the next walk lists it again.
                tx.execute("UPDATE files SET modified = -1 WHERE path = ?1", [&path])?;
            }
            tx.execute("DELETE FROM meta WHERE key = ?1", [format!("waiting:{path}")])?;
        }
        tx.commit()
    }

    /// The archive reader changed (`key` at `tag`; an older app leaves a newer tag be): every
    /// file inside an archive is read again and gets its vectors again, once, its old text
    /// found meanwhile, and every archive is listed again (the archives inside it are new to
    /// its list). Nothing else in the store is redone. With search inside archives off there is
    /// nothing inside them: only the tag is kept.
    fn archive_reader_changed(&self, key: &str, tag: &str, on: bool) -> rusqlite::Result<()> {
        let mut db = self.db.lock().unwrap();
        if tag_done(&meta_value(&db, key).unwrap_or_default(), tag) {
            return Ok(());
        }
        let tx = db.transaction()?;
        if on {
            tx.execute("UPDATE files SET has_text = NULL, embedded = NULL WHERE inside IS NOT NULL", [])?;
            list_archives_again(&tx)?;
        }
        tx.execute("INSERT OR REPLACE INTO meta(key, value) VALUES (?1, ?2)", [key, tag])?;
        tx.commit()
    }

    /// The reading of a `.tar.gz` changed (`tag` in the meta table at `key`): each is listed again
    /// by the next walk, its members of the same size and time kept as they are.
    fn gzip_tars_changed(&self, key: &str, tag: &str, on: bool) -> rusqlite::Result<()> {
        let mut db = self.db.lock().unwrap();
        if tag_done(&meta_value(&db, key).unwrap_or_default(), tag) {
            return Ok(());
        }
        let tx = db.transaction()?;
        if on {
            // Not what is on disk: the next walk lists it again.
            tx.execute(
                "UPDATE files SET modified = -1 WHERE inside IS NULL AND (path LIKE '%.tar.gz' OR path LIKE '%.tgz')",
                [],
            )?;
        }
        tx.execute("INSERT OR REPLACE INTO meta(key, value) VALUES (?1, ?2)", [key, tag])?;
        tx.commit()
    }

    /// `text_exclude` changed: files a new pattern leaves out lose their text and vectors, and
    /// files a pattern no longer leaves out are read again. Folders follow from the walk.
    fn exclude_changed(&self, now: &[String]) -> rusqlite::Result<()> {
        let mut db = self.db.lock().unwrap();
        let before: String = db
            .query_row("SELECT value FROM meta WHERE key = 'exclude'", [], |r| {
                r.get(0)
            })
            .unwrap_or_default();
        let joined = now.join("\n");
        if before == joined {
            return Ok(());
        }
        let tx = db.transaction()?;
        // SQLite's GLOB finds the candidates; it takes more than `text_exclude` does
        // (`index::glob`, on the name only): its `*` and `?` cross folders and `[` starts a class.
        let named = "(path GLOB '*/' || ?1 OR path GLOB '*\\' || ?1)";
        // Read again: all that GLOB takes, with `[` as itself and as a class, so what an older
        // version dropped by a class (#1818) comes back too; the walk leaves out again whatever
        // another pattern still covers.
        for gone in before
            .split('\n')
            .filter(|p| for_files(p) && !now.iter().any(|n| n == p))
        {
            for gone in [gone.replace('[', "[[]"), gone.to_string()] {
                tx.execute(
                    &format!("UPDATE files SET has_text = NULL WHERE has_text = 0 AND {named}"),
                    [gone],
                )?;
            }
        }
        // Dropped: only the files whose name the pattern covers, as the walk sees it (#1818).
        for new in now
            .iter()
            .filter(|n| for_files(n) && !before.split('\n').any(|p| p == n.as_str()))
        {
            let ids: Vec<i64> = {
                let mut q = tx.prepare(&format!("SELECT id, path FROM files WHERE {named}"))?;
                let rows = q.query_map([new.replace('[', "[[]")], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?;
                rows.collect::<rusqlite::Result<Vec<_>>>()?
                    .into_iter()
                    .filter(|(_, path)| crate::history::from_key(path).is_none() && left_out_name(path, std::slice::from_ref(new)))
                    .map(|(id, _)| id)
                    .collect()
            };
            for id in ids {
                tx.execute("DELETE FROM text WHERE rowid IN (SELECT id FROM files WHERE id = ?1 AND has_text = 1)", [id])?;
                tx.execute("DELETE FROM chunks WHERE file = ?1", [id])?;
                tx.execute("DELETE FROM positions WHERE file = ?1", [id])?;
                tx.execute("DELETE FROM plugin_files WHERE file = ?1", [id])?;
                tx.execute("UPDATE files SET has_text = 0, embedded = NULL WHERE id = ?1 AND has_text = 1", [id])?;
            }
        }
        tx.execute(
            "INSERT OR REPLACE INTO meta(key, value) VALUES ('exclude', ?1)",
            [joined],
        )?;
        self.commit_signs(|| tx.commit(), SignsChange::Reset)
    }

    /// Whether each file just read (`id`, kept whole, with text) is kept whole: marked with
    /// the date it has now (`long_files_changed`), unmarked otherwise.
    fn mark_whole(&self, files: &[(i64, bool, bool)]) -> rusqlite::Result<()> {
        let mut db = self.db.lock().unwrap();
        let tx = db.transaction()?;
        for (id, whole, _) in files {
            tx.prepare_cached("UPDATE files SET whole = CASE WHEN ?2 THEN modified END WHERE id = ?1")?
                .execute(params![id, whole])?;
        }
        tx.commit()
    }

    /// Whether the file `id` ran past a program's time limit as it is now: it is not read
    /// again until it changes (`slow`, 2.33), however often its program comes and goes.
    fn too_long(&self, id: i64) -> bool {
        self.db.lock().unwrap().query_row(
            "SELECT 1 FROM files f JOIN slow s ON s.path = f.path AND s.size = f.size AND s.modified = f.modified WHERE f.id = ?1",
            [id],
            |_| Ok(()),
        ).is_ok()
    }

    /// The file `id` ran past a program's time limit: kept as it is now, for `too_long`.
    // ponytail: rows of files gone since stay; a few bytes each, cleared by Forget.
    fn mark_too_long(&self, id: i64) -> rusqlite::Result<()> {
        self.db.lock().unwrap().execute(
            "INSERT OR REPLACE INTO slow(path, size, modified) SELECT path, size, modified FROM files WHERE id = ?1",
            [id],
        )?;
        Ok(())
    }

    /// The plugins' readers as they are now (`registry::readers`), against those this store was
    /// read with (`readers.plugin.*` in `meta`, the part that read each file in
    /// `plugin_files`). What a user's machine redoes, and no more:
    ///
    /// - a reader new, or whose `content` went up: the files it can take are read again (their
    ///   vectors kept unless their text changes, `plugin_read`): of an ending taken whole (`all`,
    ///   chosen for the part or ticked for text) every file; else only its files without text
    ///   (`has_text = 0`); a part told by its first bytes, the files without text that Coxswain
    ///   shows as text (no viewer of its own, as `claim` decides);
    /// - a reader no longer there (a choice changed, a tick, a part off, the plugin removed) or
    ///   at another `content`: the files it read go back to Coxswain's own reader, their text and
    ///   vectors dropped at once (the signs too), read again.
    ///
    /// A reader at a higher `content` than the plugin now gives (a newer one read them) is left.
    /// One pass over the files' names for every new reader together, in Rust, then one update;
    /// all in one transaction.
    #[cfg(feature = "plugins")]
    pub(crate) fn plugin_readers(&self, now: &[crate::plugins::registry::Reader]) -> rusqlite::Result<()> {
        let mut db = self.db.lock().unwrap();
        let had: Vec<(String, String)> = db
            .prepare("SELECT key, value FROM meta WHERE key LIKE 'readers.plugin.%'")?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        let content = |key: &str| had.iter().find(|(k, _)| k == key).and_then(|(_, v)| v.parse::<u32>().ok());
        let new: Vec<&crate::plugins::registry::Reader> = now.iter().filter(|r| content(&r.key).is_none_or(|c| c < r.content)).collect();
        let tx = db.transaction()?;
        // Gone or changed: what they read goes back to Coxswain's readers, at once.
        let mut dropped = false;
        for (key, _) in &had {
            let r = now.iter().find(|r| r.key == *key);
            if r.is_some_and(|r| content(key).is_some_and(|c| c >= r.content)) {
                continue;
            }
            // `readers.plugin.<part>.<ending or `BY_BYTES`>.<all|bin>`
            let rest = &key["readers.plugin.".len()..];
            let mut parts = rest.rsplitn(3, '.');
            let (_, end, part) = (parts.next(), parts.next().unwrap_or(""), parts.next().unwrap_or(""));
            let like = if end == crate::plugins::registry::BY_BYTES { "%".to_string() } else { format!("%.{end}") };
            let mine = "SELECT p.file FROM plugin_files p JOIN files f ON f.id = p.file WHERE p.part = ?1 AND lower(f.path) LIKE ?2";
            tx.execute(&format!("DELETE FROM text WHERE rowid IN ({mine})"), params![part, like])?;
            dropped |= tx.execute(&format!("DELETE FROM chunks WHERE file IN ({mine})"), params![part, like])? > 0;
            tx.execute(&format!("UPDATE files SET has_text = NULL, embedded = NULL WHERE id IN ({mine})"), params![part, like])?;
            tx.execute(&format!("DELETE FROM plugin_files WHERE file IN ({mine})"), params![part, like])?;
            if r.is_none() {
                tx.execute("DELETE FROM meta WHERE key = ?1", [key])?;
            }
        }
        // New or raised: what the plugin can take is read again, in one pass over the names.
        if !new.is_empty() {
            let mut ids = vec![];
            {
                let mut q = tx.prepare("SELECT id, path, has_text FROM files WHERE has_text IS NOT NULL AND inside IS NULL")?;
                let mut rows = q.query([])?;
                while let Some(r) = rows.next()? {
                    let (path, has_text): (String, bool) = (r.get(1)?, r.get(2)?);
                    let name = path.rsplit(['/', '\\']).next().unwrap_or(&path).to_lowercase();
                    let ext = name.rsplit_once('.').map(|(_, e)| e);
                    let takes = new.iter().any(|r| match &r.end {
                        Some(e) => ext == Some(e.as_str()) && (r.all || !has_text),
                        None => !has_text && crate::viewers::kind_of(&name, false) == "text",
                    });
                    if takes {
                        ids.push(r.get::<_, i64>(0)?);
                    }
                }
            }
            let mut again = tx.prepare("UPDATE files SET has_text = NULL WHERE id = ?1")?;
            for id in ids {
                again.execute([id])?;
            }
            drop(again);
            for r in new {
                tx.execute("INSERT OR REPLACE INTO meta(key, value) VALUES (?1, ?2)", params![r.key, r.content.to_string()])?;
            }
        }
        if dropped {
            self.commit_signs(|| tx.commit(), SignsChange::Reset)
        } else {
            tx.commit()
        }
    }

    /// What the readers this store was read with may take (`readers.plugin.*` in `meta`), for a
    /// scan that does not know what plugins read now: those files are left unread until one does.
    #[cfg(feature = "plugins")]
    pub(crate) fn plugin_left(&self) -> rusqlite::Result<PluginLeft> {
        let keys: Vec<String> = self
            .db
            .lock()
            .unwrap()
            .prepare("SELECT key FROM meta WHERE key LIKE 'readers.plugin.%'")?
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        let mut left = PluginLeft::default();
        for key in keys {
            // `readers.plugin.<part>.<ending or `BY_BYTES`>.<all|bin>`
            let mut tail = key.rsplit('.');
            let (mode, end) = (tail.next().unwrap_or(""), tail.next().unwrap_or("").to_string());
            if end == crate::plugins::registry::BY_BYTES {
                if mode == "all" {
                    left.bytes_all = true;
                } else {
                    left.bytes_bin = true;
                }
            } else {
                left.ends.push(end);
            }
        }
        Ok(left)
    }

    /// Which plugin part read each file just read, or none (Coxswain's own reader): kept, so the
    /// files a removed or changed reader read can be found (`plugin_readers`). A file whose
    /// reader changed (a plugin took it over, or gave it back) gets its passages made again;
    /// one read again by the same reader keeps them.
    #[cfg(feature = "plugins")]
    fn plugin_read(&self, files: &[(i64, Option<String>)]) -> rusqlite::Result<()> {
        let mut db = self.db.lock().unwrap();
        let tx = db.transaction()?;
        let mut stale = HashSet::new();
        for (id, part) in files {
            let before: Option<String> = tx.prepare_cached("SELECT part FROM plugin_files WHERE file = ?1")?.query_row([id], |r| r.get(0)).ok();
            if before != *part {
                tx.prepare_cached("UPDATE files SET embedded = NULL WHERE id = ?1")?.execute([id])?;
                if tx.prepare_cached("DELETE FROM chunks WHERE file = ?1")?.execute([id])? > 0 {
                    stale.insert(*id);
                }
            }
            match part {
                Some(p) => tx.prepare_cached("INSERT OR REPLACE INTO plugin_files(file, part) VALUES (?1, ?2)")?.execute(params![id, p])?,
                None => tx.prepare_cached("DELETE FROM plugin_files WHERE file = ?1")?.execute([id])?,
            };
        }
        self.commit_signs(|| tx.commit(), SignsChange::Drop(stale))
    }

    /// The part that read the file `id`, if a plugin did.
    #[cfg(feature = "plugins")]
    fn plugin_part(&self, id: i64) -> Option<String> {
        self.db.lock().unwrap().query_row("SELECT part FROM plugin_files WHERE file = ?1", [id], |r| r.get(0)).ok()
    }

    /// For a test: whether the file at `path` was read and found to have text (`None`: not read
    /// yet), and the errors noted, newest first.
    #[cfg(test)]
    pub(crate) fn read_state(&self, path: &Path) -> Option<bool> {
        self.db.lock().unwrap().query_row("SELECT has_text FROM files WHERE path = ?1", [path.to_string_lossy()], |r| r.get::<_, Option<bool>>(0)).ok().flatten()
    }

    /// For a test: the file at `path`'s passages kept, a passage given to it, the part that read it.
    #[cfg(test)]
    pub(crate) fn chunks_of(&self, path: &Path) -> i64 {
        self.db.lock().unwrap().query_row("SELECT count(*) FROM chunks WHERE file = (SELECT id FROM files WHERE path = ?1)", [path.to_string_lossy()], |r| r.get(0)).unwrap()
    }

    #[cfg(test)]
    pub(crate) fn put_chunk(&self, path: &Path) {
        let db = self.db.lock().unwrap();
        db.execute("INSERT OR REPLACE INTO chunks(file, n, vector) SELECT id, 0, x'00' FROM files WHERE path = ?1", [path.to_string_lossy()]).unwrap();
        db.execute("UPDATE files SET embedded = 1 WHERE path = ?1", [path.to_string_lossy()]).unwrap();
    }

    #[cfg(all(test, feature = "plugins"))]
    pub(crate) fn part_of(&self, path: &Path) -> Option<String> {
        self.db.lock().unwrap().query_row("SELECT p.part FROM plugin_files p JOIN files f ON f.id = p.file WHERE f.path = ?1", [path.to_string_lossy()], |r| r.get(0)).ok()
    }

    #[cfg(all(test, feature = "plugins"))]
    pub(crate) fn plugin_rows(&self) -> i64 {
        self.db.lock().unwrap().query_row("SELECT count(*) FROM plugin_files", [], |r| r.get(0)).unwrap()
    }

    #[cfg(test)]
    pub(crate) fn noted(&self) -> Vec<(Option<String>, String)> {
        let db = self.db.lock().unwrap();
        let mut q = db.prepare("SELECT path, what FROM errors ORDER BY rowid DESC").unwrap();
        q.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().map(Result::unwrap).collect()
    }

    /// Files read, in one transaction. `text` is `None` for a file without text.
    fn read(&self, files: &[(i64, Option<String>)]) -> rusqlite::Result<()> {
        let mut db = self.db.lock().unwrap();
        let tx = db.transaction()?;
        for (id, text) in files {
            tx.prepare_cached("UPDATE files SET has_text = ?2 WHERE id = ?1")?
                .execute(params![id, text.is_some()])?;
            // A file read again may still have its text from before (a reader that learnt more
            // keeps it until now): the new one takes its place, or the insert fails the scan.
            tx.prepare_cached("DELETE FROM text WHERE rowid = ?1")?
                .execute([id])?;
            if let Some(text) = text {
                tx.prepare_cached("INSERT INTO text(rowid, body) VALUES (?1, ?2)")?
                    .execute(params![id, text])?;
            }
        }
        if !files.is_empty() {
            tx.execute(
                "INSERT OR REPLACE INTO meta(key, value) VALUES ('read_at', ?1)",
                [now().to_string()],
            )?;
        }
        tx.commit()
    }

    /// The positions a PGN file's games reach (`chess::games::positions`), in place of those it
    /// had: by key, with the game's index, so Find this position finds the games. The file is
    /// read game by game without the store's lock (`stop` asked between games), and the rows go
    /// in, in transactions of their own a few thousand games at a time.
    #[cfg(feature = "games")]
    fn put_positions(&self, id: i64, path: &Path, stop: &(dyn Fn() -> bool + Sync)) -> rusqlite::Result<()> {
        // The old rows a part at a time, the lock let go between parts: a database of millions
        // of games holds up no search.
        while self.db.lock().unwrap().execute(
            "DELETE FROM positions WHERE file = ?1 AND (hash, game) IN (SELECT hash, game FROM positions WHERE file = ?1 LIMIT 50000)",
            [id],
        )? > 0
        {}
        let flush = |batch: Vec<(u64, u32)>| -> rusqlite::Result<()> {
            self.take_turn(stop);
            let mut db = self.db.lock().unwrap();
            let tx = db.transaction()?;
            {
                let mut put = tx.prepare_cached("INSERT OR IGNORE INTO positions(hash, file, game) VALUES (?1, ?2, ?3)")?;
                for (k, game) in batch {
                    put.execute(params![k as i64, id, game])?;
                }
            }
            tx.commit()
        };
        let last = crate::gentle::low_parts(
            |give: &mut dyn FnMut(Vec<(u64, u32)>) -> bool| {
                let (mut batch, mut failed) = (vec![], false);
                let _ = crate::chess::games::positions(path, stop, |game, keys| {
                    batch.extend(keys.iter().map(|&k| (k, game)));
                    if batch.len() >= 100_000 && !failed {
                        failed = !give(std::mem::take(&mut batch));
                    }
                });
                batch
            },
            flush,
        )?;
        // Stopped part way (the app quits, or *Forget* cleared the store): what came in is not
        // all, so the file is read again, its positions with it; after a clear none go in.
        if stop() {
            self.db.lock().unwrap().execute("UPDATE files SET has_text = NULL WHERE id = ?1", [id])?;
            return Ok(());
        }
        flush(last)
    }

    /// The games that reach the position with the Polyglot key `hash`: (file, game index from
    /// 0), at most `max`, by their files' paths. The first `max` rows of the key's in the order
    /// they are kept (by file, as it came into the store), so a position millions of games
    /// reach (the start, 1. e4) is answered as quickly as a rare one: never all of them sorted.
    pub fn games_at(&self, hash: u64, max: usize) -> rusqlite::Result<Vec<(PathBuf, u32)>> {
        let db = self.db.lock().unwrap();
        // Not those of folders gone from a disk that is here, left out before the limit.
        let gone = self.hidden(true);
        let filter: String = (0..gone.len())
            .map(|i| format!(" AND NOT (f.path > ?{} AND f.path < ?{})", 3 + 2 * i, 4 + 2 * i))
            .collect();
        let inner = if gone.is_empty() {
            "SELECT file, game FROM positions WHERE hash = ?1 ORDER BY file, game LIMIT ?2".to_string()
        } else {
            format!("SELECT p.file, p.game FROM positions p JOIN files f ON f.id = p.file WHERE p.hash = ?1{filter} ORDER BY p.file, p.game LIMIT ?2")
        };
        let mut q = db.prepare_cached(&format!("SELECT f.path, p.game FROM ({inner}) p JOIN files f ON f.id = p.file"))?;
        let args: Vec<rusqlite::types::Value> = [rusqlite::types::Value::from(hash as i64), (max as i64).into()]
            .into_iter()
            .chain(gone.into_iter().flat_map(|(from, to)| [from.into(), to.into()]))
            .collect();
        let mut games: Vec<(PathBuf, u32)> = q.query_map(rusqlite::params_from_iter(&args), |r| Ok((PathBuf::from(r.get::<_, String>(0)?), r.get::<_, u32>(1)?)))?.collect::<rusqlite::Result<_>>()?;
        games.sort();
        Ok(games)
    }

    /// Commits of the repository at `root`, (id, time, text), as rows whose text is searched;
    /// then only its newest `max` stay.
    fn put_commits(
        &self,
        root: &Path,
        commits: &[(String, u64, String)],
        max: usize,
    ) -> rusqlite::Result<()> {
        let mut db = self.db.lock().unwrap();
        let tx = db.transaction()?;
        for (hash, time, text) in commits {
            let path = crate::history::key(root, hash);
            if tx.execute(
                "INSERT OR IGNORE INTO files(path, size, modified, has_text) VALUES (?1, 0, ?2, 1)",
                params![path, *time as i64],
            )? == 1
            {
                tx.execute(
                    "INSERT INTO text(rowid, body) VALUES (?1, ?2)",
                    params![tx.last_insert_rowid(), text],
                )?;
            }
        }
        tx.commit()?;
        let (from, to) =
            below(crate::history::key(root, "").trim_end_matches(std::path::MAIN_SEPARATOR));
        let mut q = db.prepare("SELECT path FROM files WHERE path > ?1 AND path < ?2 AND has_text = 1 ORDER BY modified DESC LIMIT -1 OFFSET ?3")?;
        let old: Vec<String> = q
            .query_map(params![from, to, max as i64], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        drop(q);
        drop(db);
        if old.is_empty() {
            Ok(())
        } else {
            self.apply(&old, &[], &[], false, None)
        }
    }

    /// What commits of the repository at `root` changed, (id, time, text), as rows found by
    /// their words (`has_text` 2: no vectors are made of them). A commit the store no longer
    /// keeps gets none.
    fn put_changes(&self, root: &Path, rows: &[(String, u64, String)]) -> rusqlite::Result<()> {
        let mut db = self.db.lock().unwrap();
        let tx = db.transaction()?;
        for (hash, time, text) in rows {
            if tx.query_row("SELECT 1 FROM files WHERE path = ?1", [crate::history::key(root, hash)], |_| Ok(())).is_err() {
                continue;
            }
            if tx.execute(
                "INSERT OR IGNORE INTO files(path, size, modified, has_text) VALUES (?1, ?2, ?3, 2)",
                params![crate::history::changes_key(root, hash), text.len() as i64, *time as i64],
            )? == 1
            {
                tx.execute("INSERT INTO text(rowid, body) VALUES (?1, ?2)", params![tx.last_insert_rowid(), text])?;
            }
        }
        tx.commit()
    }

    /// What taking out the changes of commits freed last time, and when.
    pub fn changes_freed(&self) -> Option<(u64, u64)> {
        let v: String = self.db.lock().unwrap().query_row("SELECT value FROM meta WHERE key = 'changes_freed'", [], |r| r.get(0)).ok()?;
        let (a, b) = v.split_once(' ')?;
        Some((a.parse().ok()?, b.parse().ok()?))
    }

    /// The room of rows taken out given back to the disk: the text index merged, then the
    /// free pages handed back (`compact`).
    fn reclaim(&self) -> rusqlite::Result<()> {
        self.db.lock().unwrap().execute_batch("INSERT INTO text(text) VALUES ('optimize');")?;
        self.compact()
    }

    /// Up to `HASH_ROUND` files that share their size with another and have no current hash;
    /// empty when this step (`LOOK_ROUND`) found none and there is more to look through, `None`
    /// when there is nothing left. The same again until `looked` is told of them.
    /// Files left in the cloud, inside archives and commits are neither.
    // shortcut: a file that changes has all files of its size looked through again; keep the
    // files instead of the sizes in `look` when stores have very many files of one size.
    fn unhashed(&self) -> rusqlite::Result<Option<Vec<Unhashed>>> {
        let db = self.db.lock().unwrap();
        let mut look = self.look.lock().unwrap();
        if look.version.is_none() {
            look.begin(&db)?;
        }
        let mut q = db.prepare_cached(
            "SELECT f.id, f.path, f.modified, f.inside IS NULL AND f.cloud IS NULL AND f.path NOT GLOB 'git:*'
                 AND NOT EXISTS (SELECT 1 FROM hashes h WHERE h.path = f.path AND h.size = f.size AND h.modified = f.modified)
                 AND EXISTS (SELECT 1 FROM files g WHERE g.size = ?1 AND g.id <> f.id AND g.inside IS NULL AND g.cloud IS NULL AND g.path NOT GLOB 'git:*')
             FROM files f INDEXED BY files_size WHERE f.size = ?1 AND f.id > ?2 ORDER BY f.id LIMIT ?3",
        )?;
        let (mut files, mut seen, mut from) = (vec![], 0, 0);
        while seen < LOOK_ROUND && files.len() < HASH_ROUND {
            let Some((&size, &after)) = look.sizes.range(from..).next() else {
                if !files.is_empty() {
                    break;
                }
                let Some(more) = look.more(&db)? else {
                    return Ok(None);
                };
                (seen, from) = (seen + more, 0);
                continue;
            };
            let (left, had) = (LOOK_ROUND - seen, files.len());
            let (mut last, mut n) = (after, 0);
            let mut rows = q.query([size, after, left as i64])?;
            while files.len() < HASH_ROUND
                && let Some(r) = rows.next()?
            {
                (last, n) = (r.get(0)?, n + 1);
                if r.get(3)? {
                    files.push(Unhashed {
                        id: last,
                        path: PathBuf::from(r.get::<_, String>(1)?),
                        size,
                        modified: r.get::<_, i64>(2)? as u64,
                    });
                }
            }
            if files.len() == had {
                if n < left {
                    look.sizes.remove(&size);
                } else {
                    look.sizes.insert(size, last);
                }
            }
            (seen, from) = (seen + n.max(1), size + 1);
        }
        Ok(Some(files))
    }

    /// `files`, as `unhashed` gave them, were gone through: go on after them. The size of one
    /// not in `hashed` is looked through again later (`hash_again`).
    fn looked(&self, files: &[Unhashed], hashed: &HashSet<&Path>) {
        let mut look = self.look.lock().unwrap();
        for f in files {
            look.sizes.insert(f.size, f.id);
            if !hashed.contains(f.path.as_path()) {
                look.again.insert(f.size);
            }
        }
    }

    /// The rest after a step of `unhashed` that found nothing: as long as it took, and even in a
    /// hurry a moment, so a search waiting for the store gets it.
    fn rest_from_look(&self, start: Instant) {
        let hurry = self.gate.hurry.load(Ordering::Relaxed);
        let rest = if hurry { Duration::ZERO } else { start.elapsed().min(Duration::from_secs(2)) };
        std::thread::sleep(rest.max(Duration::from_millis(1)));
    }

    /// Files that got no hash are tried again: at once when `now`, else every `HASH_AGAIN`.
    /// As rarely, every size is looked through again when another connection wrote.
    fn hash_again(&self, now: bool) -> rusqlite::Result<()> {
        let db = self.db.lock().unwrap();
        let mut look = self.look.lock().unwrap();
        let due = look.full.is_none() && look.done.is_none_or(|t| t.elapsed() >= HASH_AGAIN);
        if due && look.version.is_some() && look.version != Some(data_version(&db)?) {
            look.begin(&db)?;
        }
        if now || due {
            let again = std::mem::take(&mut look.again);
            look.sizes.extend(again.into_iter().map(|size| (size, 0)));
            look.done = Some(Instant::now());
        }
        Ok(())
    }

    /// Whether a quiet file waits for its vectors (`has_backlog`), by `files_unembedded`,
    /// without its text.
    fn to_embed(&self) -> rusqlite::Result<bool> {
        let db = self.db.lock().unwrap();
        let mut q = db.prepare_cached(
            "SELECT 1 FROM files WHERE has_text = 1 AND embedded IS NULL AND (modified <= ?1 OR settled = modified) LIMIT 1",
        )?;
        let found = q.exists([self.quiet_since()])?;
        #[cfg(test)]
        self.rows_read.fetch_add(usize::from(found), Ordering::Relaxed);
        Ok(found)
    }

    /// Rows a file kept whole was given while it streamed (`embed_streamed`, under `-id`)
    /// whose file is gone: left by a stream cut off (the app closed, a crash). A file still
    /// streaming has its row in `files`, so its rows stay.
    fn drop_staged(&self) -> rusqlite::Result<()> {
        self.db
            .lock()
            .unwrap()
            .execute("DELETE FROM chunks WHERE file < 0 AND -file NOT IN (SELECT id FROM files)", [])
            .map(drop)
    }

    /// The files whose vectors are tried again at a scan at `now`: those the server refused,
    /// and those given the vectors of a part a day before (`PART_AGAIN`).
    fn again(&self, now: u64) -> rusqlite::Result<()> {
        self.db.lock().unwrap().execute(
            "UPDATE files SET embedded = NULL WHERE embedded = 0 OR (embedded = 3 AND partial <= ?1)",
            [now.saturating_sub(PART_AGAIN) as i64],
        )?;
        Ok(())
    }

    /// Hashes of files that are gone or changed, wherever they are, go. Run after a scan: a
    /// hash whose file the scan found as it was hashed is current and not looked at again; one
    /// whose file the scan found changed, or left in the cloud, goes; only those of files the
    /// store does not know (outside the folders read: Find duplicates hashes any) are looked
    /// at on the disk.
    fn prune_hashes(&self) -> rusqlite::Result<()> {
        let rows: Vec<(String, u64, u64, bool)> = {
            let db = self.db.lock().unwrap();
            let mut q = db.prepare(
                "SELECT h.path, h.size, h.modified, f.cloud IS NOT NULL FROM hashes h LEFT JOIN files f ON f.path = h.path
                 WHERE f.id IS NULL OR f.size IS NOT h.size OR f.modified IS NOT h.modified OR f.cloud IS NOT NULL",
            )?;
            let rows = q.query_map([], |r| {
                Ok((
                    r.get(0)?,
                    r.get::<_, i64>(1)? as u64,
                    r.get::<_, i64>(2)? as u64,
                    r.get(3)?,
                ))
            })?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        // Those of a disk that is not plugged in, or a folder gone from one, stay: when it is
        // back its files are not read again to be hashed.
        let kept = self.hidden(false);
        // So do those of files gone back to the cloud, which are not read again.
        let stale: Vec<String> = rows
            .into_iter()
            .filter(|(path, size, modified, in_cloud)| {
                #[cfg(test)]
                self.rows_read.fetch_add(1, Ordering::Relaxed);
                !held(&kept, path)
                    && (*in_cloud
                        || crate::cloud::keep_out(Path::new(path))
                        || Path::new(path).ancestors().any(crate::fs::protected)
                        || std::fs::metadata(path)
                            .map_or(true, |m| (m.len(), secs(&m) as u64) != (*size, *modified)))
            })
            .map(|r| r.0)
            .collect();
        let mut db = self.db.lock().unwrap();
        let tx = db.transaction()?;
        for path in stale {
            tx.execute("DELETE FROM hashes WHERE path = ?1", [path])?;
        }
        tx.commit()
    }

    /// Search by meaning with this engine, or none.
    pub fn set_engine(&self, engine: Option<crate::meaning::Engine>) {
        self.meaning.store(engine.is_some(), Ordering::Relaxed);
        *self.engine.lock().unwrap() = engine.map(Arc::new);
        *self.weights.lock().unwrap() = None;
        *self.back.lock().unwrap() = None;
        self.gate.bell.ring();
    }

    /// The server answered a query. When it did not say its weights (it started after the helper),
    /// `watch_weights` asks again now, not in ten minutes; once in that time, as a server may
    /// answer questions and always refuse this.
    fn server_is_back(&self) {
        let mut back = self.back.lock().unwrap();
        if back.is_some_and(|at| at.elapsed() < WEIGHTS_AGAIN) {
            return;
        }
        let failed = self.weights.lock().unwrap().take_if(|(_, said)| said.is_err());
        if failed.is_some() {
            *back = Some(Instant::now());
            self.gate.bell.ring();
        }
    }

    /// Which model makes the vectors, when search by meaning is on.
    pub fn engine_id(&self) -> Option<String> {
        self.engine().map(|e| e.id())
    }

    /// Where the built-in model runs, when it makes the vectors.
    pub fn engine_runs(&self) -> Option<crate::meaning::Runs> {
        self.engine()?.runs()
    }

    /// The engine, when search by meaning is on.
    fn engine(&self) -> Option<Arc<crate::meaning::Engine>> {
        self.engine
            .lock()
            .unwrap()
            .clone()
            .filter(|_| self.meaning.load(Ordering::Relaxed))
    }

    /// Whether the vectors in the store are those of the model `id`: its name, and as far as its
    /// server has said, its weights (`meaning_other`: other ones, or empty while it does not say).
    fn made_by(&self, id: &str) -> bool {
        let db = self.db.lock().unwrap();
        crate::meaning::same_model(&meta_value(&db, "meaning_model").unwrap_or_default(), id) && meta_value(&db, "meaning_other").is_none()
    }

    fn has_vectors(&self) -> bool {
        self.db.lock().unwrap().query_row("SELECT 1 FROM chunks LIMIT 1", [], |_| Ok(())).is_ok()
    }

    /// Why the vectors are kept but neither searched nor added to, until the user has every file
    /// read again (`read_again`) or the server says they are the model's after all.
    pub fn vectors_held(&self) -> Option<Held> {
        let id = self.engine_id()?;
        if self.made_by(&id) || !self.has_vectors() {
            return None;
        }
        let (model, other) = {
            let db = self.db.lock().unwrap();
            (meta_value(&db, "meaning_model").unwrap_or_default(), meta_value(&db, "meaning_other"))
        };
        match other? {
            d if d.is_empty() => Some(Held::Unsaid),
            d => crate::meaning::same_model(&model, &id).then_some(Held::Changed(d)),
        }
    }

    /// The user has every file read again with the model in use, whatever its server says of its
    /// weights. Nothing when the vectors are not `vectors_held`.
    pub fn read_again(&self) -> rusqlite::Result<()> {
        let _one = self.settling.lock().unwrap();
        let Some(id) = self.engine_id().filter(|_| self.vectors_held().is_some()) else { return Ok(()) };
        self.db.lock().unwrap().execute("DELETE FROM meta WHERE key IN ('meaning_model', 'meaning_digest', 'meaning_server')", [])?;
        self.model_is(&id, None)?;
        *self.meaning_error.lock().unwrap() = None;
        Ok(())
    }

    /// The vectors in the store were made by another model: they go, and every file gets new
    /// ones, since vectors of two models cannot be compared.
    /// The same model written another way (`bge-m3`, `bge-m3:latest`), or the same weights under
    /// another name (by `digest`), keeps them.
    fn model_is(&self, id: &str, digest: Option<&str>) -> rusqlite::Result<()> {
        let db = self.db.lock().unwrap();
        let meta = |key: &str| meta_value(&db, key).unwrap_or_default();
        let (before, weights) = (meta("meaning_model"), meta("meaning_digest"));
        if !crate::meaning::same_model(&before, id) && digest.is_none_or(|d| d != weights) {
            // Every vector goes: none of the old ones is used meanwhile (`one_model`'s notice).
            let done = db.execute_batch("DELETE FROM chunks; UPDATE files SET embedded = NULL; DELETE FROM meta WHERE key = 'renew_model';");
            self.renew_model.store(false, Ordering::Relaxed);
            // Read again whatever came of it: each statement commits on its own.
            self.commit_signs(|| Ok(()), SignsChange::Reset)?;
            done?;
        }
        db.execute("DELETE FROM meta WHERE key = 'meaning_other'", [])?;
        db.execute(
            "INSERT OR REPLACE INTO meta(key, value) VALUES ('meaning_model', ?1)",
            [id],
        )?;
        // A named model's vectors mark the store so an older Coxswain leaves it alone.
        db.pragma_update(None, "user_version", if crate::meaning::is_named_id(id) { NAMED } else { VERSION })?;
        // The digest is always the one of the model now in use: one left from a model before
        // would let a third model with that digest keep vectors that are not its own (#963).
        match digest {
            Some(d) => db.execute(
                "INSERT OR REPLACE INTO meta(key, value) VALUES ('meaning_digest', ?1)",
                [d],
            )?,
            // The same model whose server gave no digest this time (it did not answer) keeps it.
            None if !crate::meaning::same_model(&before, id) => {
                db.execute("DELETE FROM meta WHERE key = 'meaning_digest'", [])?
            }
            None => 0,
        };
        Ok(())
    }

    /// The latest `modified` of a file quiet enough for its vectors.
    fn quiet_since(&self) -> i64 {
        quiet_since(self.quiet.load(Ordering::Relaxed))
    }

    /// Files dated in the future that a walk found unchanged: quiet while they keep that date.
    fn settle(&self, files: &[(String, i64)]) -> rusqlite::Result<()> {
        if files.is_empty() {
            return Ok(());
        }
        let mut db = self.db.lock().unwrap();
        let tx = db.transaction()?;
        for (path, at) in files {
            tx.prepare_cached("UPDATE files SET settled = ?2 WHERE path = ?1 AND modified = ?2")?
                .execute(params![path, at])?;
        }
        tx.commit()
    }

    /// Files with text, quiet, whose passages have no vectors yet, and files that have them.
    pub fn meaning_counts(&self) -> (usize, usize) {
        self.meaning_counts_below(None)
    }

    /// `meaning_counts`, below `scope` when given.
    fn meaning_counts_below(&self, scope: Option<&Path>) -> (usize, usize) {
        let db = self.db.lock().unwrap();
        let quiet = self.quiet_since();
        let count = |r: rusqlite::Result<i64>| r.unwrap_or(0) as usize;
        match scope.and_then(key).map(|k| below(&k)) {
            Some((from, to)) => (
                count(db.query_row(&format!("{TO_GO} AND path > ?2 AND path < ?3"), params![quiet, from, to], |r| r.get(0))),
                count(db.query_row(&format!("{WITH_VECTORS} AND path > ?1 AND path < ?2"), [from, to], |r| r.get(0))),
            ),
            None => (count(db.query_row(TO_GO, [quiet], |r| r.get(0))), count(db.query_row(WITH_VECTORS, [], |r| r.get(0)))),
        }
    }

    /// How many files below `scope` have vectors of the model in use, of how many; `None` without
    /// a model.
    pub(crate) fn meaning_made(&self, scope: Option<&Path>) -> Option<(usize, usize)> {
        let id = self.engine_id()?;
        let (left, done) = self.meaning_counts_below(scope);
        Some((if self.made_by(&id) { done } else { 0 }, left + done))
    }

    /// Files with text still to get their vectors that changed within `quiet`.
    pub fn meaning_changing(&self) -> usize {
        self.db
            .lock()
            .unwrap()
            .query_row(CHANGING, [self.quiet_since()], |r| r.get::<_, i64>(0))
            .unwrap_or(0) as usize
    }

    /// Passages that have their vectors.
    pub fn passage_count(&self) -> usize {
        self.db
            .lock()
            .unwrap()
            .query_row(PASSAGES, [], |r| r.get::<_, i64>(0))
            .unwrap_or(0) as usize
    }

    /// Up to `n` quiet files still to get their vectors, the last changed first: (id, path, text).
    fn unembedded(&self, n: usize) -> rusqlite::Result<Vec<(i64, String, String)>> {
        Ok(self.unembedded_whole(n)?.into_iter().map(|(id, path, body, _)| (id, path, body)).collect())
    }

    /// `unembedded`, with whether each file is kept whole (*Everything*).
    fn unembedded_whole(&self, n: usize) -> rusqlite::Result<Vec<(i64, String, String, bool)>> {
        let db = self.db.lock().unwrap();
        // The files first, by `files_unembedded`, then their text: joined before the limit, the
        // text of every file still to go was read for each few (2 s a time with 300,000).
        let mut q = db.prepare(
            "SELECT f.id, f.path, coalesce(t.body, ''), f.whole IS NOT NULL AND f.whole = f.modified FROM (SELECT id, path, modified, whole FROM files WHERE has_text = 1 AND embedded IS NULL AND (modified <= ?2 OR settled = modified) ORDER BY modified DESC LIMIT ?1) f
             LEFT JOIN text t ON t.rowid = f.id ORDER BY f.modified DESC",
        )?;
        let rows = q.query_map([n as i64, self.quiet_since()], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
        })?;
        rows.collect()
    }

    /// `unembedded_whole` without the text, which is read file by file (`body`), so a round
    /// of many files does not hold all their texts at once: (id, path, kept whole).
    fn unembedded_ids(&self, n: usize) -> rusqlite::Result<Vec<(i64, String, bool)>> {
        let db = self.db.lock().unwrap();
        let mut q = db.prepare(
            "SELECT id, path, whole IS NOT NULL AND whole = modified FROM files WHERE has_text = 1 AND embedded IS NULL AND (modified <= ?2 OR settled = modified) ORDER BY modified DESC LIMIT ?1",
        )?;
        let rows = q.query_map([n as i64, self.quiet_since()], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        rows.collect()
    }

    /// The text kept of file `id`, empty when there is none.
    fn body(&self, id: i64) -> rusqlite::Result<String> {
        use rusqlite::OptionalExtension;
        let db = self.db.lock().unwrap();
        Ok(db
            .query_row("SELECT body FROM text WHERE rowid = ?1", [id], |r| r.get::<_, Option<String>>(0))
            .optional()?
            .flatten()
            .unwrap_or_default())
    }

    /// The vectors file `id` kept while `one_model`'s repair ran (or past it, being away then:
    /// `partial` -1) go: it ended without new ones (refused, unreadable), and another model's
    /// must not stay for good.
    fn drop_old(&self, id: i64) -> rusqlite::Result<()> {
        let away = self.db.lock().unwrap().query_row("SELECT 1 FROM files WHERE id = ?1 AND partial = -1", [id], |_| Ok(())).is_ok();
        if !away && !self.renew_model.load(Ordering::Relaxed) {
            return Ok(());
        }
        self.drop_vectors(id)
    }

    fn drop_vectors(&self, id: i64) -> rusqlite::Result<()> {
        let db = self.db.lock().unwrap();
        db.execute("UPDATE files SET partial = NULL WHERE id = ?1 AND partial = -1", [id])?;
        db.execute("DELETE FROM chunks WHERE file = ?1", [id])?;
        self.commit_signs(|| Ok(()), SignsChange::Drop(HashSet::from([id])))
    }

    /// A file's passages' vectors, packed.
    fn put_vectors(&self, file: i64, vectors: &[Vec<u8>]) -> rusqlite::Result<()> {
        self.put_passages(file, vectors.to_vec(), None, None)
    }

    /// `put_vectors`, with the passages themselves when they were made from the whole file
    /// (`whole_passages`), not from the text kept.
    fn put_passages(
        &self,
        file: i64,
        vectors: Vec<Vec<u8>>,
        passages: Option<&[crate::meaning::Passage]>,
        starts: Option<&[bool]>,
    ) -> rusqlite::Result<()> {
        let mut db = self.db.lock().unwrap();
        let tx = db.transaction()?;
        let had = tx.execute("DELETE FROM chunks WHERE file = ?1", [file])? > 0;
        for (n, v) in vectors.iter().enumerate() {
            let p = passages.and_then(|p| p.get(n));
            tx.execute(
                "INSERT INTO chunks(file, n, vector, passage, heading, starts) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![file, n as i64, v, p.map(|p| p.text.as_str()), p.map(|p| p.heading.as_str()), starts.and_then(|s| s.get(n))],
            )?;
        }
        tx.execute("UPDATE files SET embedded = 1, partial = NULL WHERE id = ?1", [file])?;
        self.commit_signs(
            || tx.commit(),
            SignsChange::Put(file, vectors, had),
        )
    }

    /// `commit`, made while the store is held, and `change` on the signs. When they are free
    /// it commits holding them, so signs read meanwhile have all of it or none. When they are
    /// held (read, or a search going through two million) it does not wait with the store
    /// held: the change waits in `later` for whoever holds them next.
    fn commit_signs(
        &self,
        commit: impl FnOnce() -> rusqlite::Result<()>,
        change: SignsChange,
    ) -> rusqlite::Result<()> {
        match self.signs.try_lock() {
            Ok(mut signs) => {
                commit()?;
                for c in std::mem::take(&mut *self.later.lock().unwrap()) {
                    c.on(&mut signs, true);
                }
                change.on(&mut signs, false);
            }
            Err(std::sync::TryLockError::WouldBlock) => {
                commit()?;
                self.later.lock().unwrap().push(change);
            }
            Err(std::sync::TryLockError::Poisoned(e)) => panic!("{e}"),
        }
        Ok(())
    }

    /// `f` on the signs of every passage, read first if they are not yet: on a connection of
    /// their own, so the store goes on answering meanwhile (two million passages take seconds).
    /// Writes meanwhile leave their changes in `later`, taken in here.
    fn with_signs<T>(&self, f: impl FnOnce(&Signs) -> T) -> T {
        let mut known = self.signs.lock().unwrap();
        // A change that came while they were read may be in them already or not: each is put
        // in its place again; one that wants them all read again has them read again.
        loop {
            for c in std::mem::take(&mut *self.later.lock().unwrap()) {
                c.on(&mut known, true);
            }
            if known.is_some() {
                break;
            }
            let read = || -> rusqlite::Result<Signs> {
                let db = Connection::open_with_flags(
                    &self.path,
                    rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
                )?;
                db.busy_timeout(Duration::from_secs(10))?;
                // Not the rows of a file kept whole still being written (`embed_streamed`).
                let mut q = db.prepare("SELECT file, n, vector FROM chunks WHERE file > 0")?;
                let mut rows = q.query([])?;
                let mut out = Signs::default();
                while let Some(r) = rows.next()? {
                    out.push(
                        r.get(0)?,
                        r.get::<_, i64>(1)? as u32,
                        r.get_ref(2)?.as_blob()?,
                    );
                }
                Ok(out)
            };
            *known = Some(read().unwrap_or_default());
        }
        f(known.as_ref().unwrap())
    }

    /// Read the signs ahead of the first search by meaning, when it is on.
    pub fn warm_signs(&self) {
        if self.engine().is_some() {
            self.with_signs(|_| ());
        }
    }

    /// Files whose passages mean what `query` asks, closest first, each with the start of
    /// the passage that was closest. A file's score is its best passage's, and a little more
    /// for each further passage that matches, up to four. Only files below `scope`, when given.
    /// Nothing while search by meaning is off.
    // ponytail: the sieve keeps the 1000 closest passages of every folder before the scope
    // is applied; a narrow scope can come up short. Sieve per scope if users notice.
    pub fn similar(&self, query: &str, scope: Option<&Path>, max: usize) -> Vec<Hit> {
        self.similar_with(query, scope, max, true).unwrap_or_default()
    }

    /// `similar`; without the files of disks that are not plugged in unless `away`. An error says
    /// why it could not look.
    pub fn similar_with(&self, query: &str, scope: Option<&Path>, max: usize, away: bool) -> Result<Vec<Hit>, String> {
        let close = self.closest(query, max, true, away, None, |p| scope.is_none_or(|s| p.starts_with(s)))?;
        let hits = close
            .into_iter()
            .map(|(path, s, n, all)| {
                let words: Vec<&str> = all[n].text.split_whitespace().collect();
                let snippet = if words.len() > 24 {
                    format!("{} …", words[..24].join(" "))
                } else {
                    words.join(" ")
                };
                Hit {
                    away: self.away(&path),
                    path,
                    snippet: Some(snippet),
                    similar: Some(s),
                    ..Hit::default()
                }
            })
            .collect();
        Ok(hits)
    }

    /// What Ask gives the chat model to answer from: excerpts of the files closest to what
    /// `question` asks, about `bytes` long in all, one source per file with its excerpts in the
    /// file's order. Each hit comes with the passages before and after it, so it reads as a
    /// whole, and the strongest files give more of their hits (four from the first, three from
    /// the second, …) than weak ones, which give one. Only files below `scope`, when given.
    // ponytail: per-file passage ranges by position only; a file cut to `PASSAGES` passages
    // may join two that were not next to each other (`join` then keeps both whole).
    pub fn passages(
        &self,
        question: &str,
        scope: Option<&Path>,
        bytes: usize,
    ) -> Vec<(PathBuf, String, usize)> {
        self.passages_with(question, scope, bytes, true).unwrap_or_default()
    }

    /// `passages`; without the files of disks that are not plugged in unless `away`. An error says
    /// why it could not look.
    pub fn passages_with(
        &self,
        question: &str,
        scope: Option<&Path>,
        bytes: usize,
        away: bool,
    ) -> Result<Vec<(PathBuf, String, usize)>, String> {
        let mut per_file: HashMap<PathBuf, usize> = HashMap::new();
        // Passages near the same as one already taken, of other files (copies, versions of one
        // document), fold into it: the copies take no room, and the file says how many it has.
        let mut folded: HashMap<PathBuf, HashSet<PathBuf>> = HashMap::new();
        let hits = self.closest(question, ASK_HITS, false, away, Some(&mut folded), |path| {
            if scope.is_some_and(|s| !path.starts_with(s)) || crate::ask::string_table(path) {
                return false;
            }
            // Only the files that can give an excerpt have their text read.
            if per_file.len() >= ASK_FILES && !per_file.contains_key(path) {
                return false;
            }
            let n = per_file.entry(path.to_path_buf()).or_default();
            *n += 1;
            *n <= 4
        })?;
        // The files in the order of their best hit, each with its hits, best first.
        let mut files: Vec<(
            PathBuf,
            std::rc::Rc<Vec<crate::meaning::Passage>>,
            Vec<usize>,
        )> = vec![];
        for (path, _, n, all) in hits {
            match files.iter_mut().find(|f| f.0 == path) {
                Some(f) => f.2.push(n),
                None => files.push((path, all, vec![n])),
            }
        }
        let mut left = bytes;
        let mut seen = HashSet::new();
        let mut out = vec![];
        for (rank, (path, all, hits)) in files.into_iter().enumerate() {
            let header = path.as_os_str().len() + 32;
            let mut taken: Vec<usize> = vec![];
            for &n in hits.iter().take(4usize.saturating_sub(rank).max(1)) {
                // With its neighbours if they fit, else alone.
                for window in [n.saturating_sub(1)..=(n + 1).min(all.len() - 1), n..=n] {
                    let new: Vec<usize> = window.filter(|i| !taken.contains(i)).collect();
                    let cost = new.iter().map(|&i| all[i].text.len() + 1).sum::<usize>()
                        + if taken.is_empty() { header } else { 0 };
                    if cost <= left {
                        left -= cost;
                        taken.extend(new);
                        break;
                    }
                }
            }
            taken.sort_unstable();
            // Runs of neighbouring passages read as one excerpt; the same text in two files
            // (a copy, a translation left as it was) is given once.
            let mut excerpts: Vec<String> = vec![];
            let mut i = 0;
            // An excerpt of code says the item it starts in: "› impl Store › fn passages".
            let code = crate::code::is_code(&path.to_string_lossy());
            while i < taken.len() {
                let first = &all[taken[i]];
                let mut text = if code && !first.heading.is_empty() {
                    format!("› {}\n{}", first.heading, first.text)
                } else {
                    first.text.clone()
                };
                while i + 1 < taken.len() && taken[i + 1] == taken[i] + 1 {
                    i += 1;
                    crate::meaning::join(&mut text, &all[taken[i]].text);
                }
                i += 1;
                if seen.insert(text.clone()) {
                    excerpts.push(text);
                }
            }
            if !excerpts.is_empty() {
                out.push((path, excerpts.join(crate::ask::GAP), 0));
            }
        }
        // The similar files a source stands for, but those that are sources of their own.
        let own: HashSet<PathBuf> = out.iter().map(|(p, ..)| p.clone()).collect();
        for (path, _, similar) in &mut out {
            *similar = folded.get(path).map_or(0, |f| {
                f.iter()
                    .filter(|p| !own.contains(*p) && scope.is_none_or(|s| p.starts_with(s)))
                    .count()
            });
        }
        Ok(out)
    }

    /// Up to `want` passages near what `query` means, closest first, with their file and
    /// score: those near the best one, above what unrelated text scores, and of files `accept`
    /// takes, not hidden (`hidden(away)`); with `by_file`, the best passage of each file, ranked by the file's score. Only
    /// the files that give a passage have their text read.
    fn closest(
        &self,
        query: &str,
        want: usize,
        by_file: bool,
        away: bool,
        mut folded: Option<&mut HashMap<PathBuf, HashSet<PathBuf>>>,
        mut accept: impl FnMut(&Path) -> bool,
    ) -> Result<Vec<(PathBuf, f32, usize, std::rc::Rc<Vec<crate::meaning::Passage>>)>, String> {
        use crate::meaning::{pack, score, signs};
        // Another model's vectors, until `embed` has made them anew or knows the weights are the
        // same: a question of this one says nothing about them. Why there are none, if known.
        let Some(engine) = self.engine().filter(|e| self.made_by(&e.id())) else {
            return self.meaning_error.lock().unwrap().clone().map_or(Ok(vec![]), Err);
        };
        // The server answering again takes back what a failed query said.
        let q = match engine.query(query) {
            Ok(q) => {
                *self.meaning_error.lock().unwrap() = None;
                self.server_is_back();
                q
            }
            Err(e) => {
                *self.meaning_error.lock().unwrap() = Some(e.clone());
                return Err(e);
            }
        };
        // The signs sieve out all but the thousand closest; their vectors say how close.
        // Folders gone from a disk that is here keep their rows, never given (as before 2.38),
        // nor without `away` those of disks that are not plugged in. Left out by the sieve and
        // before the best score is taken, so a hidden passage takes no place among the thousand
        // and cannot push live ones below its window.
        let hidden = self.hidden(away);
        let skip = if hidden.is_empty() { Arc::default() } else { self.hidden_ids(hidden.clone()) };
        let close = self.with_signs(|s| s.closest(&signs(&pack(&q)), 1000, &skip));
        let db = self.db.lock().unwrap();
        let Ok(mut vec) = db.prepare_cached("SELECT c.vector, f.path FROM chunks c JOIN files f ON f.id = c.file WHERE c.file = ?1 AND c.n = ?2")
        else {
            return Ok(vec![]);
        };
        // A file's path as shown, and as kept (its kind says how it is cut into passages).
        let mut paths: HashMap<i64, Option<(PathBuf, String)>> = HashMap::new();
        // With the vectors themselves when near copies are folded.
        let mut ranked: Vec<(i64, f32, u32, Vec<u8>)> = close
            .into_iter()
            .filter_map(|(file, n)| {
                let (s, v, path) = vec
                    .query_row(params![file, n as i64], |r| {
                        let blob = r.get_ref(0)?.as_blob()?;
                        let kept = if folded.is_some() { blob.to_vec() } else { vec![] };
                        Ok((score(blob, &q), kept, r.get::<_, String>(1)?))
                    })
                    .ok()?;
                paths
                    .entry(file)
                    .or_insert_with(|| {
                        (!hidden.iter().any(|(from, to)| path > *from && path < *to))
                            .then(|| (shown(path.clone()), path))
                    })
                    .is_some()
                    .then_some((file, s, n, v))
            })
            .collect();
        drop(vec);
        ranked.sort_by(|a, b| b.1.total_cmp(&a.1));
        // Near the best one, and above what unrelated text scores, by the model's scale.
        let top = ranked.first().map_or(0.0, |r| r.1);
        let floor = engine.floor().max(top - engine.window());
        ranked.retain(|r| r.1 >= floor);
        if by_file {
            ranked = by_files(ranked);
        }
        // The vectors of the passages given, with their file and where in `out` they are.
        let mut given: Vec<(i64, usize, Vec<u8>)> = vec![];
        let mut texts: HashMap<i64, Vec<crate::meaning::Passage>> = HashMap::new();
        // Files kept whole with more passages than are read at once: only the passages a hit
        // needs (it and its neighbours) are read, the rest left empty.
        let mut sparse: HashSet<i64> = HashSet::new();
        let mut out: Vec<(PathBuf, f32, usize, i64)> = vec![];
        for (file, s, n, v) in ranked {
            if out.len() >= want {
                break;
            }
            let path = &paths[&file];
            // Pairwise only with the passages given so far, `want` at most.
            if let (Some(folded), Some((shown, _))) = (folded.as_deref_mut(), path.as_ref())
                && let Some((_, at, _)) = given
                    .iter()
                    .find(|(of, _, g)| *of != file && crate::meaning::packed_cosine(g, &v) > NEAR_COPY)
            {
                let into: &PathBuf = &out[*at].0;
                folded.entry(into.clone()).or_default().insert(shown.clone());
                continue;
            }
            let Some((path, kept)) = path.clone().filter(|(p, _)| accept(p)) else {
                continue;
            };
            let passages = texts.entry(file).or_insert_with(|| {
                #[cfg(test)]
                self.bodies_read.fetch_add(1, Ordering::Relaxed);
                let stored: usize = db
                    .prepare_cached("SELECT count(*) FROM chunks WHERE file = ?1 AND passage IS NOT NULL")
                    .and_then(|mut q| q.query_row([file], |r| r.get::<_, i64>(0)))
                    .map_or(0, |c| c as usize);
                if stored > READ_WHOLE {
                    sparse.insert(file);
                    return vec![crate::meaning::Passage::default(); stored];
                }
                // Made from the whole file: kept with the vectors. Else cut from the text.
                let whole: Vec<crate::meaning::Passage> = db
                    .prepare_cached("SELECT passage, coalesce(heading, '') FROM chunks WHERE file = ?1 AND passage IS NOT NULL ORDER BY n")
                    .and_then(|mut q| {
                        q.query_map([file], |r| Ok(crate::meaning::Passage { text: r.get(0)?, heading: r.get(1)? }))?
                            .collect()
                    })
                    .unwrap_or_default();
                if whole.is_empty() {
                    db.query_row("SELECT body FROM text WHERE rowid = ?1", [file], |r| {
                        r.get::<_, String>(0)
                    })
                    .map(|b| crate::meaning::passages(&b, &kept))
                    .unwrap_or_default()
                } else {
                    whole
                }
            });
            if sparse.contains(&file) {
                let mut q = match db.prepare_cached("SELECT n, passage, coalesce(heading, '') FROM chunks WHERE file = ?1 AND n BETWEEN ?2 AND ?3 AND passage IS NOT NULL") {
                    Ok(q) => q,
                    Err(_) => continue,
                };
                let rows = q.query_map([file, i64::from(n.saturating_sub(1)), i64::from(n) + 1], |r| {
                    Ok((r.get::<_, i64>(0)? as usize, crate::meaning::Passage { text: r.get(1)?, heading: r.get(2)? }))
                });
                for (i, p) in rows.into_iter().flatten().flatten() {
                    if let Some(at) = passages.get_mut(i) {
                        *at = p;
                    }
                }
            }
            if (n as usize) < passages.len() {
                if folded.is_some() {
                    given.push((file, out.len(), v));
                }
                out.push((path, s, n as usize, file));
            }
        }
        let texts: HashMap<i64, std::rc::Rc<Vec<crate::meaning::Passage>>> =
            texts.into_iter().map(|(f, p)| (f, std::rc::Rc::new(p))).collect();
        Ok(out.into_iter().map(|(path, s, n, file)| (path, s, n, texts[&file].clone())).collect())
    }

    /// Files whose text has every word of `query`; the last word may be the start of one. When
    /// that finds fewer than `ENOUGH` files and there are two words or more, files with any of
    /// the words of four letters or more come after them, so a question typed as a question
    /// finds its file. Best matches first, each with the passage that matched; only files
    /// below `scope`, when given.
    pub fn search(&self, query: &str, scope: Option<&Path>, max: usize) -> Results {
        self.search_words(query, scope, max).0
    }

    /// `search`, and how many of the hits, at the top, have every word.
    pub fn search_words(&self, query: &str, scope: Option<&Path>, max: usize) -> (Results, usize) {
        self.search_words_with(query, scope, max, true)
    }

    /// `search_words`; without the files of disks that are not plugged in unless `away`.
    pub fn search_words_with(&self, query: &str, scope: Option<&Path>, max: usize, away: bool) -> (Results, usize) {
        /// Fewer files than this with every word: files with any of them follow.
        const ENOUGH: usize = 10;
        let start = Instant::now();
        let words: Vec<String> = query
            .split_whitespace()
            .map(|w| w.replace('"', ""))
            .filter(|w| !w.is_empty())
            .collect();
        if words.is_empty() {
            return (Results::default(), 0);
        }
        let last = words.len() - 1;
        let term = |i: usize, w: &String| format!("\"{w}\"{}", if i == last { "*" } else { "" });
        let all = words
            .iter()
            .enumerate()
            .map(|(i, w)| term(i, w))
            .collect::<Vec<_>>()
            .join(" ");
        let mut found = self.matching(&all, scope, max, away);
        let every = found.0.len();
        let any: Vec<String> = words
            .iter()
            .enumerate()
            .filter(|(_, w)| w.chars().count() > 3)
            .map(|(i, w)| term(i, w))
            .collect();
        if found.0.len() < ENOUGH && words.len() > 1 && !any.is_empty() {
            let (more, total) = self.matching(&any.join(" OR "), scope, max, away);
            // Every file with all the words has some of them: the count of these holds both.
            found.1 = found.1.max(total);
            for hit in more {
                if found.0.len() >= max {
                    break;
                }
                if !found.0.iter().any(|h| h.path == hit.path) {
                    found.0.push(hit);
                }
            }
        }
        (
            Results {
                hits: found.0,
                total: found.1,
                micros: start.elapsed().as_micros() as u64,
            },
            every,
        )
    }

    /// The files whose text matches the FTS query `ask`, best first, up to `max`, and how many
    /// there are; only below `scope`, when given.
    fn matching(&self, ask: &str, scope: Option<&Path>, max: usize, away: bool) -> (Vec<Hit>, usize) {
        let db = self.db.lock().unwrap();
        // Disks that are not plugged in keep their rows: found marked, or left out (`away`).
        // Folders gone from a disk that is here are always left out.
        let offline = self.hidden(away);
        let mut filter: String = (0..offline.len())
            .map(|i| format!(" AND NOT (f.path > ?{} AND f.path < ?{})", 2 + 2 * i, 3 + 2 * i))
            .collect();
        let mut args: Vec<rusqlite::types::Value> = std::iter::once(ask.to_string())
            .chain(offline.into_iter().flat_map(|(from, to)| [from, to]))
            .map(Into::into)
            .collect();
        // A scope: the files below it, and the commits of the repositories below it.
        if let Some((from, to)) = scope.and_then(key).map(|k| below(&k)) {
            let n = args.len();
            filter += &format!(
                " AND ((f.path > ?{a} AND f.path < ?{b}) OR (f.path > ?{c} AND f.path < ?{d}))",
                a = n + 1,
                b = n + 2,
                c = n + 3,
                d = n + 4
            );
            args.extend(
                [
                    from.clone(),
                    to.clone(),
                    format!("git:{from}"),
                    format!("git:{to}"),
                ]
                .map(Into::into),
            );
        }
        let found = || -> rusqlite::Result<(Vec<Hit>, usize)> {
            let total = db.query_row(&format!("SELECT count(*) FROM text JOIN files f ON f.id = text.rowid WHERE text MATCH ?1{filter}"), rusqlite::params_from_iter(&args), |r| r.get::<_, i64>(0))? as usize;
            let mut q = db.prepare(&format!(
                "SELECT f.path, snippet(text, 0, char(1), char(2), '…', 18), CASE WHEN f.path LIKE 'git:%' THEN substr(text.body, 1, instr(text.body, char(10)) - 1) END FROM text JOIN files f ON f.id = text.rowid
                 WHERE text MATCH ?1{filter} ORDER BY rank LIMIT ?{}",
                args.len() + 1
            ))?;
            let hits = q.query_map(
                rusqlite::params_from_iter(args.iter().cloned().chain([(max as i64).into()])),
                |r| {
                    let mut snippet = r
                        .get::<_, String>(1)?
                        .split_whitespace()
                        .collect::<Vec<_>>()
                        .join(" ");
                    // A commit says which it is ("commit a1b2c3d · author · date") before what matched.
                    if let Some(head) = r
                        .get::<_, Option<String>>(2)?
                        .filter(|h| !snippet.replace([MARK.0, MARK.1], "").contains(h.as_str()))
                    {
                        snippet = format!("{head} · {snippet}");
                    }
                    // A disk that is not plugged in keeps its rows: found, marked as away.
                    let path: String = r.get(0)?;
                    Ok(Hit {
                        away: self.away_at(&path),
                        path: shown(path),
                        snippet: Some(snippet),
                        ..Hit::default()
                    })
                },
            )?;
            Ok((hits.collect::<rusqlite::Result<_>>()?, total))
        };
        found().unwrap_or_default()
    }
}

// ---------------------------------------------------------------- what it holds

/// What a search store holds, for its preview: read without writing anything.
#[derive(Debug, Default)]
pub struct Facts {
    /// Files known (with their sizes), and of them those read for their text.
    pub files: usize,
    pub read: usize,
    /// Files read, by extension ("" for none), most first; commits and files inside archives
    /// on their own.
    pub kinds: Vec<(String, usize)>,
    pub commits: usize,
    /// Commits whose changes are kept (`commit_changes`), and the bytes of their text.
    pub changes: usize,
    pub changes_bytes: u64,
    pub inside: usize,
    /// Files with no text to read, files only in the cloud (not read), files still to read.
    pub no_text: usize,
    pub cloud: usize,
    pub waiting: usize,
    /// Passages with their vectors, the files they are of, the files still to get them, and the
    /// model that made them.
    pub passages: usize,
    pub with_vectors: usize,
    pub vectors_waiting: usize,
    /// Files waiting that changed within `QUIET`: they get theirs once quiet.
    pub vectors_changing: usize,
    pub model: String,
    /// The latest errors, newest first: when, the file, what.
    pub errors: Vec<(u64, Option<String>, String)>,
    /// Bytes of each part: text, vectors, hashes, files, the rest.
    pub parts: Vec<(&'static str, u64)>,
    /// When a file was last read, in seconds since 1970.
    pub read_at: Option<u64>,
}

/// The files still to get their vectors, by `files_unembedded`: quiet since `?1` or dated in
/// the future and unchanged across two scans (to go), or changed after it (changing).
const TO_GO: &str =
    "SELECT count(*) FROM files WHERE has_text = 1 AND embedded IS NULL AND (modified <= ?1 OR settled = modified)";
const CHANGING: &str =
    "SELECT count(*) FROM files WHERE has_text = 1 AND embedded IS NULL AND modified > ?1 AND settled IS NOT modified";

/// The latest `modified` of a file unchanged for `quiet` seconds now.
fn quiet_since(quiet: u64) -> i64 {
    crate::fs::now().saturating_sub(quiet) as i64
}

/// The search store in `path`, opened read-only, and its tables: an error when it is no
/// search store.
fn open_facts(path: &Path) -> Result<(Connection, HashSet<String>), String> {
    use rusqlite::OpenFlags;
    let mut head = [0u8; 16];
    std::io::Read::read_exact(
        &mut std::fs::File::open(path).map_err(|e| e.to_string())?,
        &mut head,
    )
    .map_err(|e| e.to_string())?;
    if &head != b"SQLite format 3\0" {
        return Err("not a database".into());
    }
    let db = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|e| e.to_string())?;
    let tables: HashSet<String> = db
        .prepare("SELECT name FROM sqlite_master WHERE type = 'table'")
        .and_then(|mut q| q.query_map([], |r| r.get(0))?.collect())
        .map_err(|e| e.to_string())?;
    if ![
        "files", "text", "chunks", "meta", "hashes", "skipped", "roots",
    ]
    .iter()
    .all(|t| tables.contains(*t))
    {
        return Err("not a search store".into());
    }
    Ok((db, tables))
}

/// How many files the store in `path` knows only in the cloud (not read), for Disk use: that
/// one count, not all of `facts`.
pub fn cloud_count(path: &Path) -> Result<usize, String> {
    let (db, _) = open_facts(path)?;
    db.query_row("SELECT count(*) FROM files WHERE cloud = 1", [], |r| r.get::<_, i64>(0))
        .map(|n| n as usize)
        .map_err(|e| e.to_string())
}

/// The facts of the store in `path`, opened read-only: an error when it is no search store.
pub fn facts(path: &Path) -> Result<Facts, String> {
    let (db, tables) = open_facts(path)?;
    let count = |q: &str| db.query_row(q, [], |r| r.get::<_, i64>(0)).unwrap_or(0) as usize;
    let meta = |k: &str| meta_value(&db, k);
    let mut f = Facts {
        files: count("SELECT count(*) FROM files WHERE path NOT LIKE 'git:%' AND inside IS NULL"),
        read: count("SELECT count(*) FROM files WHERE has_text = 1"),
        commits: count("SELECT count(*) FROM files WHERE path LIKE 'git:%' AND has_text = 1"),
        changes: count("SELECT count(*) FROM files WHERE has_text = 2"),
        changes_bytes: count("SELECT coalesce(sum(size), 0) FROM files WHERE has_text = 2") as u64,
        inside: count("SELECT count(*) FROM files WHERE has_text = 1 AND inside IS NOT NULL"),
        no_text: count("SELECT count(*) FROM files WHERE has_text = 0 AND cloud IS NULL"),
        cloud: count("SELECT count(*) FROM files WHERE cloud = 1"),
        waiting: count("SELECT count(*) FROM files WHERE has_text IS NULL"),
        passages: count("SELECT count(*) FROM chunks WHERE file > 0"),
        with_vectors: count(WITH_VECTORS),
        model: meta("meaning_model").unwrap_or_default(),
        read_at: meta("read_at").and_then(|v| v.parse().ok()),
        ..Default::default()
    };
    // Vectors wait only where a model made some, or is set to.
    if !f.model.is_empty() {
        let since = quiet_since(QUIET);
        let count = |q: &str| {
            db.query_row(q, [since], |r| r.get::<_, i64>(0))
                .unwrap_or(0) as usize
        };
        (f.vectors_waiting, f.vectors_changing) = (count(TO_GO), count(CHANGING));
    }
    let mut kinds: HashMap<String, usize> = HashMap::new();
    if let Ok(mut q) =
        db.prepare("SELECT path FROM files WHERE has_text = 1 AND path NOT LIKE 'git:%'")
    {
        // Counted as the rows come: the paths are never all held at once.
        for p in q.query_map([], |r| r.get::<_, String>(0)).into_iter().flatten().flatten() {
            let ext = Path::new(&p)
                .extension()
                .map(|e| e.to_string_lossy().to_lowercase())
                .unwrap_or_default();
            *kinds.entry(ext).or_default() += 1;
        }
    }
    f.kinds = kinds.into_iter().collect();
    f.kinds.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    if tables.contains("errors") {
        f.errors = db
            .prepare("SELECT at, path, what FROM errors ORDER BY rowid DESC LIMIT 10")
            .and_then(|mut q| {
                q.query_map([], |r| {
                    Ok((r.get::<_, i64>(0)? as u64, r.get(1)?, r.get(2)?))
                })?
                .collect()
            })
            .unwrap_or_default();
    }
    // Each table and index's pages, by part: SQLite's own count of them.
    let mut parts: Vec<(&'static str, u64)> = ["text", "vectors", "hashes", "files", "rest"]
        .map(|p| (p, 0))
        .to_vec();
    if let Ok(mut q) = db.prepare("SELECT name, sum(pgsize) FROM dbstat GROUP BY name") {
        let rows = q
            .query_map([], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)? as u64))
            })
            .map(|r| r.flatten().collect::<Vec<_>>())
            .unwrap_or_default();
        for (name, bytes) in rows {
            let part = match name.trim_start_matches("sqlite_autoindex_") {
                n if n.starts_with("text") => 0,
                n if n.starts_with("chunks") => 1,
                n if n.starts_with("hashes") => 2,
                n if n.starts_with("files") => 3,
                _ => 4,
            };
            parts[part].1 += bytes;
        }
        f.parts = parts;
    }
    Ok(f)
}

// ---------------------------------------------------------------- filling it

/// The folders whose text is kept: the ones in the config, or the home folder.
pub(crate) fn roots(cfg: &SearchConfig) -> Vec<PathBuf> {
    if cfg.text_roots.is_empty() {
        crate::dirs::home_dir().into_iter().collect()
    } else {
        cfg.text_roots.clone()
    }
}

/// Files that have their vectors: done (with or without passages), and those kept with the
/// vectors they had or of a part read (`embedded` 2 or 3) that have some.
const WITH_VECTORS: &str =
    "SELECT count(*) FROM files f WHERE (embedded = 1 OR (embedded IN (2, 3) AND EXISTS (SELECT 1 FROM chunks c WHERE c.file = f.id)))";

/// Passages that have their vectors, not those of a file still being written (`embed_streamed`).
const PASSAGES: &str = "SELECT count(*) FROM chunks WHERE file > 0";

/// What a scan that does not know what plugins read leaves unread (`Store::plugin_left`): files
/// of an ending a plugin reader had; with a reader told by first bytes, the files Coxswain shows
/// as text that are not text (ticked to take text too: every one of them).
#[cfg(feature = "plugins")]
#[derive(Debug, Default)]
pub(crate) struct PluginLeft {
    ends: Vec<String>,
    bytes_bin: bool,
    bytes_all: bool,
}

#[cfg(feature = "plugins")]
impl PluginLeft {
    pub(crate) fn takes(&self, path: &str) -> bool {
        let name = path.rsplit(['/', '\\']).next().unwrap_or(path).to_lowercase();
        if name.rsplit_once('.').is_some_and(|(_, e)| self.ends.iter().any(|x| x == e)) {
            return true;
        }
        (self.bytes_all || self.bytes_bin)
            && crate::viewers::kind_of(&name, false) == "text"
            && (self.bytes_all || !crate::plugins::registry::is_text(Path::new(path)))
    }
}

/// The errors the store notes in words of its own, as they are kept (in English, so every
/// version reads them alike), with the key of the words they are shown in (`disk`).
pub(crate) const NOTED: [(&str, &str); 7] = [
    ("took too long", "disk.report.error.too_long"),
    ("could not be read to its end", "disk.report.error.unread"),
    ("read only in part: its reader's time ran out", "disk.report.error.part"),
    ("this plugin failed five times: it reads no more files until the next scan", "disk.report.error.plugin"),
    ("plugins' choices could not be read: files plugins read are left as they are", "disk.report.error.plugins_unknown"),
    ("this plugin took 30 seconds in this scan: it reads no more files until the next scan", "disk.report.error.plugin_time"),
    // Kept with why it could not be loaded after it (`: …`, in English as plugin errors are).
    ("this plugin reads no files until the next scan", "disk.report.error.plugin_load"),
];

/// A noted error as it is shown: in the user's language when it is one of the store's own, the
/// reason after one kept with a reason (`NOTED[6]`) as it came.
pub(crate) fn shown_error(what: &str) -> String {
    NOTED
        .iter()
        .enumerate()
        .find_map(|(i, (kept, key))| {
            let rest = what.strip_prefix(kept)?;
            (rest.is_empty() || i == 6 && rest.starts_with(": ")).then(|| format!("{}{rest}", crate::t!(*key)))
        })
        .unwrap_or_else(|| what.to_string())
}

pub(crate) fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Hidden folders, folders a tool made and can make again, folders marked "names only" and
/// folders holding `.nosearch`.
pub(crate) fn left_out(dir: &Path, cfg: &SearchConfig) -> bool {
    let name = dir
        .file_name()
        .map(|n| n.to_string_lossy())
        .unwrap_or_default();
    // Coxswain's own cache (the store, previews, files unpacked to be read) is never read: on
    // macOS and Windows it is not a hidden folder.
    static OWN: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();
    OWN.get_or_init(crate::helper::folder).as_deref() == Some(dir)
        || name.starts_with('.')
        || excluded(&name, cfg)
        || cfg.names_only.iter().any(|p| p == dir)
        || dir.join(".nosearch").exists()
        || cache_tagged(dir)
}

/// A folder a program marked as its cache, as backup tools know it (Cargo's `target`, whatever
/// its name, and other build and cache folders): a `CACHEDIR.TAG` that starts with the
/// signature of the Cache Directory Tagging Specification.
fn cache_tagged(dir: &Path) -> bool {
    const SIGNATURE: &[u8] = b"Signature: 8a477f597d28d172789f06886806bc55";
    let mut start = [0; SIGNATURE.len()];
    std::fs::File::open(dir.join("CACHEDIR.TAG"))
        .and_then(|mut f| std::io::Read::read_exact(&mut f, &mut start))
        .is_ok_and(|_| start == SIGNATURE)
}

/// Folders of caches, package stores, build output and programs' data: the archives in them
/// are a program's, not the user's, and are not looked into (unless `archives_everywhere`, for
/// their names), wherever the folders read are.
pub(crate) fn cache_folder(dir: &Path) -> bool {
    const NAMES: &[&str] = &[
        ".cache",
        ".cargo",
        ".npm",
        ".m2",
        ".gradle",
        ".rustup",
        ".pnpm-store",
        "node_modules",
        "target",
    ];
    static AT: std::sync::OnceLock<Vec<PathBuf>> = std::sync::OnceLock::new();
    let at = AT.get_or_init(|| {
        let home = crate::dirs::home_dir().unwrap_or_default();
        let mut v: Vec<PathBuf> = [crate::dirs::cache_dir(), crate::dirs::data_dir(), crate::dirs::data_local_dir()]
            .into_iter()
            .flatten()
            .collect();
        v.extend([".local/share", "Library/Caches", "AppData/Local"].map(|p| home.join(p)));
        v.extend(["/var/cache", "/var/lib"].map(PathBuf::from));
        v
    });
    dir.file_name()
        .is_some_and(|n| NAMES.iter().any(|x| n == *x))
        || at.iter().any(|p| p == dir)
}

/// Whether the archive at `path` is in a cache folder at or below one of `roots`.
pub(crate) fn in_cache(path: &Path, roots: &[PathBuf]) -> bool {
    path.ancestors()
        .skip(1)
        .take_while(|a| roots.iter().any(|r| a.starts_with(r)))
        .any(cache_folder)
}

/// Whether a folder or file of this name is left out by `text_exclude`: a name (`node_modules`)
/// or a pattern with `*` and `?` (`*.log`, `secret*`).
pub(crate) fn excluded(name: &str, cfg: &SearchConfig) -> bool {
    let name: Vec<char> = name.chars().collect();
    cfg.text_exclude
        .iter()
        .any(|x| crate::index::glob(&x.chars().collect::<Vec<_>>(), &name))
}

/// Whether a `text_exclude` entry is about files too: one with `*`, `?` or a dot (`*.log`,
/// `notes.txt`). A plain name (`build`) leaves out folders only.
fn for_files(entry: &str) -> bool {
    entry.contains(['*', '?', '.'])
}

/// A file whose name `text_exclude` leaves out: found by name and counted, never read.
fn left_out_file(path: &str, cfg: &SearchConfig) -> bool {
    left_out_name(path, &cfg.text_exclude)
}

/// `left_out_file` by the `text_exclude` list itself: a plugin's companion obeys it too (#1300).
pub(crate) fn left_out_name(path: &str, text_exclude: &[String]) -> bool {
    let name: Vec<char> = path
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(path)
        .chars()
        .collect();
    text_exclude
        .iter()
        .filter(|x| for_files(x))
        .any(|x| crate::index::glob(&x.chars().collect::<Vec<_>>(), &name))
}

/// What a walk of some folders found.
#[derive(Default)]
struct Walk {
    /// Files that differ from what the store knew.
    changed: Vec<Changed>,
    /// Folders left out, with their totals.
    skipped: Vec<(String, Size)>,
    /// Folders that are git work trees (they hold a `.git`).
    repos: Vec<PathBuf>,
    /// Files dated in the future and unchanged since the last walk: (path, date).
    settled: Vec<(String, i64)>,
    /// Folders (and entries) that could not be listed or looked at, for another reason than
    /// not being there: a mount that dropped, a refusal, an I/O error. What the store has at
    /// and below them stays, as a disk that is not plugged in keeps its rows (#965).
    unlisted: Vec<String>,
    /// Folders where another disk than their parent's is mounted.
    mounts: Vec<String>,
    /// Folders where a disk was mounted, now empty and on their parent's disk: the disk is not
    /// plugged in (or not unlocked), and the rows below them stay, found marked as away (#983).
    away: Vec<String>,
    /// With `compare`: the files the store knew in the folders listed that were not met, and
    /// the folders of the store below which the walk no longer went (`Store::gone_after`).
    gone: Vec<String>,
    gone_dirs: Vec<String>,
    /// With `compare`: ranges of rows spelled another way than the walk writes them, found
    /// below the folders listed (`Store::children`).
    foreign: Vec<(String, String)>,
}

/// Folders a test takes for ones another disk is mounted on.
#[cfg(test)]
static MOUNTED: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

/// The device (disk) the folder `path` is on, `None` where it cannot be told (Windows, whose
/// mounted folders the walk does not go into).
fn device(path: &Path) -> Option<u64> {
    #[cfg(test)]
    if MOUNTED.lock().unwrap().iter().any(|p| path.starts_with(p)) {
        return Some(u64::MAX);
    }
    // Followed: a root that is a link to another disk is on that disk, its folders too.
    let meta = std::fs::metadata(path).ok()?;
    #[cfg(unix)]
    return Some(std::os::unix::fs::MetadataExt::dev(&meta));
    #[cfg(not(unix))]
    {
        drop(meta);
        cfg!(test).then_some(0)
    }
}

/// Whether another disk than its parent's is mounted on the folder `dir`.
fn mounted(dir: &Path) -> bool {
    match (device(dir), dir.parent().and_then(device)) {
        (Some(a), Some(b)) => a != b,
        _ => false,
    }
}

/// Whether `path` is below one of `mounts` whose disk is away (`mount_away`).
fn below_away_mount(mounts: &HashSet<String>, path: &Path) -> bool {
    mounts
        .iter()
        .any(|m| path.starts_with(m) && mount_away(Path::new(m)))
}

/// Whether `dir`, where a disk was mounted, is now an empty folder on its parent's disk: the
/// disk is away. A folder emptied by hand is not told from it. Links (a locked ecryptfs
/// `~/Private` holds two) and a Finder's `.DS_Store` do not count as files in it.
fn mount_away(dir: &Path) -> bool {
    !mounted(dir)
        && crate::fs::read_dir(dir).is_ok_and(|mut d| {
            d.all(|e| {
                e.is_ok_and(|e| {
                    e.file_name() == ".DS_Store" || e.file_type().is_ok_and(|k| k.is_symlink())
                })
            })
        })
}

/// Whether `path` is at or below one of the folders `kept` (as `below` gives them).
fn held(kept: &[(String, String)], path: &str) -> bool {
    kept.iter().any(|(from, to)| {
        (path > from.as_str() && path < to.as_str())
            || from.strip_suffix(std::path::MAIN_SEPARATOR) == Some(path)
    })
}

/// Whether an error says the thing is not there: only then do its rows go.
fn not_there(e: &std::io::Error) -> bool {
    matches!(e.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory)
}

/// Folders a test takes for ones the system refuses to list.
#[cfg(test)]
static REFUSED: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

/// The entries of `dir`, as a walk lists them.
fn list(dir: &Path) -> std::io::Result<std::fs::ReadDir> {
    #[cfg(test)]
    if REFUSED.lock().unwrap().iter().any(|p| p == dir) {
        return Err(std::io::ErrorKind::PermissionDenied.into());
    }
    crate::fs::read_dir(dir)
}

/// Whether the file `meta` describes is only in the cloud and the settings leave it there: it is
/// found by name, never read. Its cloud is remembered either way.
fn left_in_cloud(store: &Store, meta: &std::fs::Metadata, path: &Path) -> bool {
    if !crate::cloud::online_meta(meta, path) {
        return false;
    }
    store.saw_cloud(path);
    crate::cloud::keep_out_meta(meta, path)
}

/// Walk `dirs` and everything below them. With `compare`, each folder listed is compared with
/// what the store knows in it (`Store::children`): the files that differ are `changed`, those
/// not met `gone`, and its folders of the store no longer walked into `gone_dirs`; without,
/// every file met is `changed`. `None` when `stop` was set meanwhile.
fn walk(
    store: &Store,
    dirs: Vec<PathBuf>,
    cfg: &SearchConfig,
    compare: bool,
    stop: &AtomicBool,
) -> Option<Walk> {
    let mut found = Walk::default();
    let had_mounts = store.mounts();
    // Folders left out are only measured, one thread, like the rest of the scan.
    let slow = rayon::ThreadPoolBuilder::new()
        .num_threads(1)
        .build()
        .expect("a thread");
    // Each folder with its parent's disk, so a folder's own is the one stat a mount takes.
    let mut stack: Vec<(PathBuf, Option<u64>)> =
        dirs.into_iter().map(|d| { let up = d.parent().and_then(device); (d, up) }).collect();
    let idle = !store.held();
    while let Some((dir, up)) = stack.pop() {
        if stop.load(Ordering::Relaxed) {
            return None;
        }
        if compare {
            // The scan is begun again later; the first after a start goes on on a busy machine.
            if store.gate.by_hand() || idle && store.held() {
                store.interrupted.store(true, Ordering::Relaxed);
                return None;
            }
        } else {
            store.while_by_hand(stop);
        }
        let here = device(&dir);
        // Kept as `below` and `held` take them: a root set as `/mnt/x/` is `/mnt/x`.
        if let Some(text) = dir.to_str().map(|t| t.trim_end_matches(std::path::MAIN_SEPARATOR)) {
            if matches!((here, up), (Some(a), Some(b)) if a != b) {
                found.mounts.push(text.to_string());
            } else if had_mounts.contains(text) && mount_away(&dir) {
                found.away.push(text.to_string());
                continue;
            }
        }
        let entries = match list(&dir) {
            Ok(entries) => entries,
            Err(e) => {
                // A folder that is still there but says it is not (a mount that failed) is
                // not gone either.
                if !not_there(&e) || dir.symlink_metadata().is_ok_and(|m| m.is_dir()) {
                    found.unlisted.extend(dir.to_str().map(String::from));
                } else if compare {
                    found.gone_dirs.extend(dir.to_str().map(String::from));
                }
                continue;
            }
        };
        // What the store knows here, taken off as it is met; a folder whose rows cannot be
        // read now keeps them, as one that cannot be listed.
        let (mut known, mut known_dirs) = match dir.to_str().filter(|_| compare).map(|d| store.children(d, &mut found.foreign)) {
            None => Default::default(),
            Some(Ok(k)) => k,
            // Nothing below it compared, changed or gone: it is held as one not listed.
            Some(Err(_)) => {
                found.unlisted.extend(dir.to_str().map(String::from));
                continue;
            }
        };
        for entry in entries {
            // A listing that breaks off may have left files out: they are not gone.
            let entry = match entry {
                Ok(entry) => entry,
                Err(_) => {
                    found.unlisted.extend(dir.to_str().map(String::from));
                    break;
                }
            };
            let path = entry.path();
            let kind = match entry.file_type() {
                Ok(kind) => kind,
                Err(e) => {
                    if !not_there(&e) {
                        found.unlisted.extend(path.to_str().map(String::from));
                    }
                    continue;
                }
            };
            // Other apps' data on a Mac: not read, not measured, not even looked at.
            if kind.is_dir() && crate::fs::protected(&path) {
                continue;
            }
            // A repository's history is searched too: git's, Mercurial's, and Jujutsu's where
            // it has no `.git` of its own (with one, it is git's).
            let name = entry.file_name();
            if name == ".git"
                || (kind.is_dir() && name == ".hg")
                || (kind.is_dir() && name == ".jj" && !dir.join(".git").exists())
            {
                found.repos.push(dir.clone());
            }
            if kind.is_dir() {
                // A cloud mount whose files are not read is not walked either: listing it may
                // be the network's work. Its names are the name index's.
                if crate::cloud::unread_mount(&path) {
                    store.saw_cloud(&path);
                } else if !left_out(&path, cfg) {
                    if let Some(text) = path.to_str() {
                        known_dirs.remove(text);
                    }
                    stack.push((path, here));
                } else if let (Some(text), Some(size)) = (
                    path.to_str(),
                    slow.install(|| crate::sizes::walk(&path, stop)),
                ) {
                    found.skipped.push((text.to_string(), size));
                }
                continue;
            }
            let (true, Some(text)) = (kind.is_file(), path.to_str()) else {
                continue;
            };
            let meta = match entry.metadata() {
                Ok(meta) => meta,
                Err(e) => {
                    if !not_there(&e) {
                        found.unlisted.extend(path.to_str().map(String::from));
                    }
                    continue;
                }
            };
            let modified = secs(&meta);
            let cloud = left_in_cloud(store, &meta, &path);
            // Roots may overlap: a folder listed twice compares the same way twice.
            match known.remove(text) {
                Some(k) if k == (meta.len(), modified, cloud) => {
                    // A date in the future never gets quiet by itself: unchanged is quiet.
                    if modified > now() as i64 {
                        found.settled.push((text.to_string(), modified));
                    }
                }
                _ => found
                    .changed
                    .push((text.to_string(), meta.len(), modified, cloud)),
            }
        }
        // Not met here: gone (unless `kept` holds them, as for a listing that broke off).
        found.gone.extend(known.into_keys());
        found.gone_dirs.extend(known_dirs);
    }
    Some(found)
}

/// Two passages whose vectors are this alike (cosine) or more are near copies: Ask gives one.
/// Measured: a copy, the same text with another date or number, or saved again as another
/// format, scores 0.98 and up; two passages of one document on the same subject 0.80 to 0.95.
const NEAR_COPY: f32 = 0.97;

/// Hits Ask looks at, four of a file at most, of `ASK_FILES` files at most.
const ASK_HITS: usize = 48;
const ASK_FILES: usize = 16;

/// Passages ranked one per file: the file's best, its score raised by 0.005 for each further
/// passage of it that matches, four at most, so a document that keeps coming back to a
/// question goes ahead of one that mentions it once.
fn by_files(ranked: Vec<(i64, f32, u32, Vec<u8>)>) -> Vec<(i64, f32, u32, Vec<u8>)> {
    let mut files: HashMap<i64, (f32, u32, usize, Vec<u8>)> = HashMap::new();
    for (file, s, n, v) in ranked {
        // Ranked best first: the first passage of a file is its best.
        files.entry(file).or_insert((s, n, 0, v)).2 += 1;
    }
    let mut out: Vec<(i64, f32, u32, Vec<u8>)> = files
        .into_iter()
        .map(|(file, (s, n, count, v))| (file, s + 0.005 * (count - 1).min(4) as f32, n, v))
        .collect();
    out.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
    out
}

/// Stores from before #963 was fixed may hold another model's vectors under an Ollama model's
/// name: those of the built-in model or an OpenAI-style server, made while the Ollama model's
/// digest was kept, and kept when that model came back. No row says which model made it, so
/// such a store (an Ollama model with its digest) gets all its vectors made again, once; the
/// text is not read again, except files kept whole and long ones (`whole_passages`). The old
/// vectors stay until a file's new ones replace them (`put_passages`): while the renewal runs,
/// search by meaning and Ask still find what they found, and at once when a stopped server
/// answers again. A digest
/// left beside a model without one is dropped, its vectors are that model's. Marked done
/// (`one_model`) for good; a version that drops this repair must still write the mark on
/// open, and passages a newer Coxswain cut are left alone, so its vectors are never thrown away.
fn one_model(db: &Connection) -> rusqlite::Result<()> {
    let meta = |key: &str| meta_value(db, key);
    if meta("one_model").is_some() {
        return Ok(());
    }
    // Taken for writing first, then looked at again: two processes opening the store at once
    // repair it once, and the second never on a snapshot from before the first's repair.
    let tx = rusqlite::Transaction::new_unchecked(db, rusqlite::TransactionBehavior::Immediate)?;
    if meta("one_model").is_some() {
        return Ok(());
    }
    let model = meta("meaning_model").unwrap_or_default();
    let newer = matches!(
        (meta("passages").unwrap_or_default().parse::<u32>(), crate::meaning::SCHEME.parse::<u32>()),
        (Ok(a), Ok(b)) if a > b
    );
    if meta("meaning_digest").is_some() && !newer {
        if model.starts_with("ollama:") {
            let had = tx.execute("UPDATE files SET embedded = NULL WHERE embedded IS NOT NULL", [])?;
            // A renewal under way counted every file with vectors then: the larger count stands.
            let renew = meta("renew").and_then(|v| v.parse::<usize>().ok()).unwrap_or(0).max(had);
            if renew > 0 {
                tx.execute(
                    "INSERT OR REPLACE INTO meta(key, value) VALUES ('renew', ?1)",
                    [renew.to_string()],
                )?;
                // Why, for the notice (`Store::renew_model`): a renewal for passages says its own.
                tx.execute("INSERT OR REPLACE INTO meta(key, value) VALUES ('renew_model', '1')", [])?;
            }
        } else {
            tx.execute("DELETE FROM meta WHERE key = 'meaning_digest'", [])?;
        }
    }
    tx.execute("INSERT OR REPLACE INTO meta(key, value) VALUES ('one_model', '1')", [])?;
    tx.commit()
}

/// Vectors of passages made another way than `scheme` go, the text stays, and the files get
/// new ones in the background. Checked when the store is opened, by whichever process opens
/// it first: how many files are being renewed, kept in the meta (`renew`) until they are done.
fn passages_are(db: &Connection, scheme: &str) -> rusqlite::Result<usize> {
    let meta = |key: &str| meta_value(db, key).unwrap_or_default();
    let stored = meta("passages");
    // A newer Coxswain cut these passages: an older one leaves its vectors alone instead of
    // throwing them away, so going back and forth between versions costs no new vectors.
    let newer = matches!((stored.parse::<u32>(), scheme.parse::<u32>()), (Ok(a), Ok(b)) if a > b);
    if stored != scheme && !newer {
        let tx = db.unchecked_transaction()?;
        let had = tx.execute(
            "UPDATE files SET embedded = NULL WHERE embedded IS NOT NULL",
            [],
        )?;
        tx.execute("DELETE FROM chunks", [])?;
        tx.execute("DELETE FROM meta WHERE key = 'renew_model'", [])?;
        tx.execute(
            "INSERT OR REPLACE INTO meta(key, value) VALUES ('passages', ?1)",
            [scheme],
        )?;
        if had > 0 {
            tx.execute(
                "INSERT OR REPLACE INTO meta(key, value) VALUES ('renew', ?1)",
                [had.to_string()],
            )?;
        }
        tx.commit()?;
    }
    Ok(meta("renew").parse().unwrap_or(0))
}

/// Bring the store up to date with the disk, once. Reads and hashes at half speed, one file
/// at a time, so the machine stays the user's. Stops early when `stop` is set.
pub fn scan(store: &Store, cfg: &SearchConfig, stop: &AtomicBool) -> rusqlite::Result<()> {
    scan_for(store, cfg, stop, None).map(|_| ())
}

/// `scan`, with hashes and vectors for no longer than `slice` (when given): `true` when there
/// are more of them to do, for `backlog`.
/// The version of the ChessBase archive reader (`readers.cbv`): 2 reads every database in a
/// `.cbv` (2.35), 1 only its first.
const CBV_READER: &str = "2";

fn scan_for(
    store: &Store,
    cfg: &SearchConfig,
    stop: &AtomicBool,
    slice: Option<Duration>,
) -> rusqlite::Result<bool> {
    let began = now();
    // What waits for the mains is asked again after the scan, which may have changed it.
    store.wait_turns.store(0, Ordering::Relaxed);
    // Every plugin gets files again in this scan, whatever failed in the last (#1288).
    #[cfg(feature = "plugins")]
    let plugin_readers = crate::plugins::run::scan_started(cfg);
    // Changes no longer kept go at once, before the walk.
    drop_changes(store, cfg)?;
    // Another model, or other weights under its name: known before the walk, also on battery, as
    // nothing is found by meaning until the one is and wrong things until the other is.
    if let Some(engine) = store.engine() {
        settle_model(store, &engine)?;
    }
    let (roots, offline) = place(store, cfg)?;
    // Known as away from a helper's start, the disks mounted inside the roots too (as the last
    // walk left them): their hits are marked from the first search, not after the walk.
    let had_mounts = store.mounts();
    let mounts_away: HashSet<&String> = had_mounts
        .iter()
        .filter(|m| roots.iter().any(|r| Path::new(m).starts_with(r)) && mount_away(Path::new(m)))
        .collect();
    {
        let mut known = store.offline.lock().unwrap();
        // A root back in its place is found unmarked at once, not after the walk; so is a disk
        // mounted inside a root again.
        known.retain(|k| {
            !roots.iter().any(|r| key(r).as_deref() == Some(k.at.as_str()))
                && !(had_mounts.contains(&k.at) && !mounts_away.contains(&k.at))
        });
        for m in &mounts_away {
            if !known.iter().any(|k| k.at == **m) {
                known.push(Offline::path(m));
            }
        }
        for o in &offline {
            match known.iter_mut().find(|k| k.at == o.at) {
                Some(k) => *k = o.clone(),
                None => known.push(o.clone()),
            }
        }
    }
    // A disk back may get files before it goes again: its names are read afresh then.
    store.forget_away();
    let tika = crate::extract::tika::extensions();
    let ebooks = crate::ebook::extensions();
    let tools: Vec<&str> = crate::extract::installed::extensions().into_iter().chain(tika.iter().copied()).chain(ebooks.iter().copied()).collect();
    let known: Vec<&str> = crate::extract::installed::kinds().into_iter().chain(crate::extract::tika::FORMATS.iter().copied()).chain(crate::ebook::FORMATS.iter().copied()).collect();
    store.tools_changed(&tools, &known)?;
    // Diagrams got a sentence per arrow; code keeps its indentation and blank lines.
    let mut ends: Vec<String> = [
        "drawio", "dio", "mmd", "mermaid", "dot", "gv", "puml", "plantuml", "pu", "iuml", "wsd",
        "md", "markdown", "mdx",
    ]
    .iter()
    .map(|e| format!(".{e}"))
    .collect();
    ends.extend(crate::code::endings());
    store.readers_changed("code-1", &ends)?;
    // PostScript has a reader of its own (Ghostscript, else plain text): read once again.
    store.reader_changed("readers.postscript", "1", &[".ps", ".eps"])?;
    // Code in more languages (2.32): only the files with the endings new then are read again.
    let added: Vec<String> = crate::code::SINCE_CODE_1.iter().map(|e| format!(".{e}")).collect();
    store.reader_changed("readers.code", "2", &added)?;
    // A build without the games module reads no game file (`extract`): its games readers' tags
    // say "off" and what a build with the module read of those files goes at once, text and
    // vectors, so a build with it reads them again. Only when the build changes; nothing else
    // is read again.
    let games = |key: &str, tag: &str, ends: &[&str]| if cfg!(feature = "games") { store.reader_changed(key, tag, ends) } else { store.reader_dropped(key, "off", ends) };
    // PGN files: a line per game (players, event, site, date, opening, result), read once
    // again; at 2, the positions of their games too (Find this position).
    games("readers.pgn", "2", &[".pgn", ".pgn.gz", ".pgn.zst"])?;
    // SCID databases (2.33): their index files are read as a line per game and its positions.
    games("readers.scid", "1", &[".si4"])?;
    // SCID 5 databases (2.34): read for the first time, as SCID 4's are; only `.si5` files.
    // At 2, a game's positions are numbered by its row (deleted games left out), so Find this
    // position opens the right game: the `.si5` files are read once again. At 3 (2.36), the
    // deleted flag read from its own bit and names after a base's description kept: once more.
    games("readers.scid5", "3", &[".si5"])?;
    // ChessBase databases (2.33): a line per game and their positions, as PGN files; read once.
    games("readers.cbh", "1", &[".cbh"])?;
    // ChessBase archives (2.34): read for the first time, as the database they hold. At 2
    // (2.35), every database an archive holds, not only its first: the `.cbv` files are read
    // once again, nothing else.
    games("readers.cbv", CBV_READER, &[".cbv"])?;
    // The other files of SCID and ChessBase databases (`.sn5`, `.cbg`, …) have no text of
    // their own (2.34): what was read of them goes at once, and they are passed over once
    // more, to stay without. Only files with those endings.
    let ends: Vec<String> = crate::extract::CHESS_COMPANIONS.iter().map(|e| format!(".{e}")).collect();
    store.reader_dropped("readers.chess-companions", "1", &ends)?;
    // SGF files: a line per game (players, ranks, event, place, date, result), read once again.
    games("readers.sgf", "1", &[".sgf"])?;
    // PDN files: a line per draughts game (players, event, place, date, result), read once again.
    games("readers.pdn", "1", &[".pdn"])?;
    // `.mat` files (3.2): a backgammon match a line per game (players, event, game, result),
    // any other `.mat` as before; every `.mat` is read once again, nothing else. An SGF file of
    // backgammon games already read keeps its text until it changes (no `.sgf` is read again).
    games("readers.mat", "1", &[".mat"])?;
    // KIF and CSA files: a line per shogi game (players, event, place, date, result), read once again.
    games("readers.shogi", "1", &[".kif", ".kifu", ".csa"])?;
    // PBN files: a line per bridge deal (the pairs, event, place, date, contract and result), read once again.
    games("readers.pbn", "1", &[".pbn"])?;
    // `.xlsb` cells after the first of a row, which Excel writes short (2.34): every `.xlsb`
    // is read again, once, and gets its vectors again.
    store.reader_changed("readers.xlsb", "1", &[".xlsb"])?;
    // Outlook messages and dBase tables have readers of their own: read once again.
    store.reader_changed("readers.msg-dbf", "1", &[".msg", ".dbf"])?;
    // Each plugin's part is a reader of its own per ending (#1288), tagged with its manifest's
    // `content` (`plugin_readers`): only what it can claim is read again.
    // Not when what plugins show is not known (config.toml did not load, the plugins folder
    // could not be listed): what they read stays as it is, rather than be dropped and redone.
    // The store says so once a scan.
    #[cfg(feature = "plugins")]
    match &plugin_readers {
        Some(now) => store.plugin_readers(now)?,
        None => store.note_error(None, NOTED[4].0),
    }
    // Apache Tika, once it is turned on and its image is there: its own version, so a change
    // to what it gets reads only its files again. Nothing while it is off.
    if !tika.is_empty() {
        let ends: Vec<String> = tika.iter().map(|e| format!(".{e}")).collect();
        store.reader_changed("readers.tika", crate::extract::tika::READER, &ends)?;
    }
    // Plain text, code, CSV and logs of any size are read line by line (2.33): those left
    // without text for being larger than `text_max_size` are read, once. Only files without
    // text and that large; a larger file of another kind is passed over again at once.
    store.large_unread("readers.large", "1", cfg.text_max_size)?;
    // Their passages and those of every text, code, CSV or log file with more text than is
    // kept are made from the whole file (2.33): only those files get their vectors again, once.
    store.long_passages("passages.whole", "1", LONG_MARGIN, |p, long| Some(long && crate::extract::streams(p)))?;
    // So are those of Word, OpenDocument, workbook and presentation files with nearly as much
    // text as is kept, or more (2.33): only those get their vectors again, once.
    store.long_passages("passages.documents", "1", DOCUMENT_MARGIN, |p, long| Some(long && crate::extract::whole_document(p)))?;
    // And those of `.xls` and `.xlsb` workbooks (2.34): only those with nearly as much text as
    // is kept, or more, get their vectors again, once.
    store.long_passages("passages.workbooks", "1", DOCUMENT_MARGIN, |p, long| {
        Some(long && p.extension().is_some_and(|e| e.eq_ignore_ascii_case("xls") || e.eq_ignore_ascii_case("xlsb")))
    })?;
    // And those of books and web pages (2.34): only those with nearly as much text as is kept,
    // or more, get their vectors again, once.
    store.long_passages("passages.books", "1", DOCUMENT_MARGIN, |p, long| {
        Some(long && p.extension().and_then(|e| e.to_str()).is_some_and(|e| ["epub", "html", "htm", "xhtml"].iter().any(|b| e.eq_ignore_ascii_case(b))))
    })?;
    // What is kept of long files, *Sample* or *Everything* (2.34): only the long files whose
    // folder's choice changed are read again, get their vectors again, or are cut back.
    store.long_files_changed(&crate::long_files::Rule::of(cfg))?;
    // PDF and Word files leave out hidden text (2.33): their old text and passages go, and
    // they are read and their passages made again, once.
    store.reader_dropped("readers.pdf", "1", &[".pdf"])?;
    store.reader_dropped("readers.word", "1", &[".docx", ".docm", ".dotx", ".odt", ".ott"])?;
    // And those of Word and OpenDocument texts with less text than that but more than 16 MB of
    // XML, where the reader for search by words stops (2.36, #746): only those get their
    // vectors again, once, made from the whole file. Their text stays.
    store.long_passages("passages.word-xml", "1", DOCUMENT_MARGIN, word_xml)?;
    // Long Word and OpenDocument texts, books and web pages kept whole that coxswain 2.33.0
    // left with only their first passages (the model's time counted as reading time): only
    // those with fewer passages than their text has get their vectors again, once (2.35).
    store.whole_cut_short("passages.whole-cut", "1", false)?;
    // And those whose model got past the text kept (4 MB) and may still have stopped: every
    // long Word and OpenDocument text kept whole with that many passages, once (2.35, #564).
    store.whole_cut_short("passages.whole-past", "1", true)?;
    // At 3, PGN files whose Find this position numbers drift from the table's rows (an
    // unclosed comment, a lone `[Event]` tag) get their positions again, once (2.35): only
    // those, and nothing but their positions.
    let halt = || stop.load(Ordering::Relaxed) || store.cleared.load(Ordering::Relaxed);
    #[cfg(feature = "games")]
    store.pgn_positions_renumbered("readers.pgn", "3", &halt)?;
    // PDFs of 1 MB or more are looked at once by the page-at-a-time reader (2.35), up to a
    // minute a scan: only those whose own text is now longer are read again, never by OCR.
    store.pdf_layers("readers.pdf-pages", "1", PDF_LOOKED_AT, cfg.text_max_size, &|p| left_out_file(p, cfg), &|| halt() || store.held(), Instant::now() + PDF_SLICE)?;
    // E-books through calibre, once they are turned on and calibre can run: a version of their
    // own, so a change to what it gets reads only these books again. Nothing while it is off.
    if !ebooks.is_empty() {
        let ends: Vec<String> = ebooks.iter().map(|e| format!(".{e}")).collect();
        store.reader_changed("readers.ebooks", crate::ebook::READER, &ends)?;
    }
    store.archives_changed(cfg.archives)?;
    // Container images (2.35): search knows the files of their merged layers. Every image tar
    // search knew before is listed again, once, so they are found; nothing else is redone.
    // 2: a gzip layer of many members (eStargz) could be listed short (#1812).
    store.image_reader_changed("readers.image", "2", cfg.archives)?;
    // Archives too large to list until opened, once opened; images that were away, once back.
    store.waiting_ready(cfg.archives)?;
    // Files inside archives (2.35): text, code, CSV and logs read as they are unpacked, whatever
    // their size, kept whole in folders kept whole, and archives inside archives looked into:
    // every file inside an archive is read again and gets its vectors again, once, and every
    // archive is listed again. Nothing else.
    store.archive_reader_changed("readers.archive", "1", cfg.archives)?;
    // A `.tar.gz` of many gzip members could be listed short (#1812): each is listed again, once,
    // and only the files it was missing are read. Nothing else.
    store.gzip_tars_changed("readers.gzip-tar", "1", cfg.archives)?;
    store.exclude_changed(&cfg.text_exclude)?;
    let Some(found) = walk(store, roots.clone(), cfg, true, stop) else {
        return Ok(false);
    };
    // Rows of a disk that is not plugged in stay, below a root or a folder it was mounted on,
    // and those of a folder that could not be listed.
    let mut offline = offline;
    offline.extend(found.away.iter().map(|at| Offline::path(at)));
    let kept: Vec<(String, String)> = offline
        .iter()
        .map(|o| &o.at)
        .chain(&found.unlisted)
        .map(|at| below(at))
        .collect();
    // The folders disks are mounted on, and those not walked now that were.
    let mounts: HashSet<String> = store
        .mounts()
        .into_iter()
        .filter(|m| held(&kept, m))
        .chain(found.mounts.iter().cloned())
        .collect();
    store.mounts_are(&mounts)?;
    // Commits are not files on disk: `history` keeps them.
    let gone = store.gone_after(&found, &roots, &kept)?;
    *store.offline.lock().unwrap() = offline;
    store.forget_away();
    store.apply(
        &gone,
        &found.changed,
        &found.skipped,
        true,
        cfg.archives.then_some(&roots[..]),
    )?;
    store.settle(&found.settled)?;
    *store.walked.lock().unwrap() = Some((roots, began));
    if read(store, cfg, stop, None)? {
        return Ok(false);
    }
    // After the read, so a multi-GB game file does not hold up the indexing of new files.
    // Game files over 4 MB get their games table (2.36), so Find looks through every game: each
    // read once; nothing in the store is read or made again.
    #[cfg(feature = "games")]
    if MAKE_GAMES_TABLES {
        store.games_tables_made("tables.games", "1", &|p| left_out_file(p, cfg), &halt, Instant::now() + PDF_SLICE)?;
    }
    // Git in a repository left in the cloud would download it.
    let repos = if cfg.history {
        found
            .repos
            .into_iter()
            .filter(|r| !crate::cloud::git_kept_out(r))
            .collect()
    } else {
        vec![]
    };
    if history(store, cfg, &repos, &kept, stop)? {
        return Ok(false);
    }

    store.prune_hashes()?;
    store.drop_staged()?;
    // Files the server refused last time get one more try per scan; one it refuses for good
    // costs one quick answer every ten minutes, and never holds up the rest. One given the
    // vectors of a part (its reader's time ran out) is read once more a day later.
    if store.engine().is_some() {
        store.again(now())?;
    }
    store.hash_again(true)?;
    backlog(store, stop, slice)
}

/// After how many turns of a wait, a second each, what waits is asked again.
const WAIT_ASKS: u32 = 60;

/// Hashes, then vectors, for no longer than `slice` when given, so what the watcher saw is
/// followed in between (a saved file found by its words within a minute, not after hours of
/// vectors). `true` when there is more to do.
fn backlog(store: &Store, stop: &AtomicBool, slice: Option<Duration>) -> rusqlite::Result<bool> {
    // On battery the work waits for the mains here, a second at a time, the watcher followed;
    // with none left the backlog is done, not paused. Whether there is any is asked when the
    // wait begins and once a minute, for it may go without the watcher (a disk taken out): in
    // between only the battery is looked at, so searches hardly ever wait on the store's lock.
    // It waits for the machine to be idle the same way.
    let battery = !store.gate.hurry.load(Ordering::Relaxed) && crate::machine::on_battery();
    if slice.is_some() && (battery || store.held()) {
        let turn = store.wait_turns.fetch_add(1, Ordering::Relaxed);
        if turn == 0 || turn % WAIT_ASKS == 0 && !store.gate.by_hand() {
            if !has_backlog(store, stop)? {
                store.wait_turns.store(0, Ordering::Relaxed);
                store.paused.store(false, Ordering::Relaxed);
                store.idle_wait.store(false, Ordering::Relaxed);
                store.waits(false)?;
                return Ok(false);
            }
            if !battery && !store.gate.by_hand() {
                store.waits(true)?;
            }
        }
        store.paused.store(battery, Ordering::Relaxed);
        store.idle_wait.store(!battery, Ordering::Relaxed);
        std::thread::sleep(Duration::from_secs(1));
        return Ok(true);
    }
    store.wait_turns.store(0, Ordering::Relaxed);
    store.paused.store(false, Ordering::Relaxed);
    store.idle_wait.store(false, Ordering::Relaxed);
    store.waits(false)?;
    let until = slice.map(|s| Instant::now() + s);
    if hash_by_turns(store, stop, until)? {
        return Ok(!stop.load(Ordering::Relaxed));
    }
    embed(store, stop, until)
}

/// `hash` as the backlog's: a file it is in the middle of holds on where it is while the machine
/// is not idle, for a large one may never get through in one go. What the watcher sees is read
/// meanwhile.
fn hash_by_turns(store: &Store, stop: &AtomicBool, until: Option<Instant>) -> rusqlite::Result<bool> {
    if !store.gate.watched() {
        return hash(store, stop, until);
    }
    /// Ends the thread beside it, however the hashing ends.
    struct Done<'a>(&'a AtomicBool, std::thread::Thread);
    impl Drop for Done<'_> {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Relaxed);
            self.1.unpark();
        }
    }
    // Told to stop, the store emptied, or a scan due: a file held on in the middle is left.
    let (over, leave) = (AtomicBool::new(false), AtomicBool::new(stop.load(Ordering::Relaxed)));
    let done = std::thread::scope(|s| {
        let beside = s.spawn(|| {
            while !over.load(Ordering::Relaxed) {
                std::thread::park_timeout(Duration::from_millis(500));
                if over.load(Ordering::Relaxed) {
                    break;
                }
                let halted = || stop.load(Ordering::Relaxed) || store.cleared.load(Ordering::Relaxed);
                leave.store(halted() || store.scan_due(), Ordering::Relaxed);
                store.idle_wait.store(store.held(), Ordering::Relaxed);
                if store.held() && !store.gate.by_hand() {
                    report(store, store.waits(true));
                }
                store.follow(&halted);
            }
        });
        let _done = Done(&over, beside.thread().clone());
        crate::gentle::backlog(&store.gate, || hash(store, &leave, until))
    });
    store.idle_wait.store(false, Ordering::Relaxed);
    done
}

/// Whether there are files to hash, or (with search by meaning on) to give their vectors, which
/// wait for the user and not for the machine while those there are `Store::vectors_held`.
/// A file that cannot be hashed now is no work waiting: dated within the last second or in the
/// future, left in the cloud since the last scan (opening it could download it), or not to be
/// opened. A scan has those tried again, also on battery.
/// Also `true` when stopped before that is known.
fn has_backlog(store: &Store, stop: &AtomicBool) -> rusqlite::Result<bool> {
    if store.engine().is_some() && store.to_embed()? && store.vectors_held().is_none() {
        return Ok(true);
    }
    while !stop.load(Ordering::Relaxed) {
        let start = Instant::now();
        let Some(files) = store.unhashed()? else {
            return Ok(false);
        };
        let can = |f: &Unhashed| crate::dupes::settled(f.modified) && !crate::cloud::keep_out(&f.path) && crate::fs::open_regular(&f.path).is_ok();
        if files.iter().any(can) {
            return Ok(true);
        }
        store.looked(&files, &HashSet::new());
        store.rest_from_look(start);
    }
    Ok(true)
}

/// Hash the files that share a size. `true` when stopped, or at `until`.
fn hash(store: &Store, stop: &AtomicBool, until: Option<Instant>) -> rusqlite::Result<bool> {
    store.hash_again(false)?;
    loop {
        let start = Instant::now();
        let Some(files) = store.unhashed()? else {
            return Ok(false);
        };
        let rows: Vec<_> = files
            .iter()
            .filter_map(|f| {
                // Hashed again later, once its date can tell a change.
                if !crate::dupes::settled(f.modified) {
                    return None;
                }
                Some((
                    f.path.clone(),
                    f.size as u64,
                    f.modified,
                    crate::dupes::hash_file(&f.path, None, stop, None)
                        .ok()?
                        .to_hex()
                        .to_string(),
                ))
            })
            .collect();
        if !files.is_empty() {
            store.put_hashes(&rows)?;
        }
        if stop.load(Ordering::Relaxed) {
            return Ok(true);
        }
        if files.is_empty() {
            store.rest_from_look(start);
        } else {
            store.looked(&files, &rows.iter().map(|r| r.0.as_path()).collect());
            store.rest_after(start.elapsed(), stop, until);
        }
        if until.is_some_and(|u| Instant::now() >= u) {
            return Ok(true);
        }
    }
}

/// The passages of a file whose text is longer than what is kept of it (`body`, cut at
/// `extract::MAX_TEXT`), made from the whole file (its first gigabyte), read twice line by
/// line: `cap`'s choice spread over all of it, not only its start. `None` for every other file (its passages are
/// cut from `body`), and for one that cannot be read now. Text, code, CSV and logs, the
/// kinds read line by line (`extract::streams`), and Word, OpenDocument, workbook and
/// presentation files, read as they are unpacked (`extract::whole_lines`).
fn whole_passages(path: &str, body: &str) -> Option<Vec<crate::meaning::Passage>> {
    // Near the limit: the next line did not fit. A text that was not cut gives the same
    // passages read whole, so a file taken for cut costs a reading, never other passages.
    if !long_text(path, body) {
        return None;
    }
    crate::meaning::passages_streamed(path, &mut |f| whole_lines(path, f))
}

/// Each line of the whole text of the file at `path`, as `whole_passages` reads it, to `f`.
/// `false` when it cannot be read now.
fn whole_lines(path: &str, f: &mut dyn FnMut(&str)) -> bool {
    whole_read(path, f) == Some(true)
}

/// `whole_lines`, saying how far it got: `Some(true)` to the end, `Some(false)` when the
/// reader's time ran out part way, `None` when the file cannot be read now.
fn whole_read(path: &str, f: &mut dyn FnMut(&str)) -> Option<bool> {
    let p = Path::new(path);
    // A file inside an archive: read out of it as it is unpacked.
    if std::fs::symlink_metadata(p).is_err() && crate::archive::split(p).is_some() {
        return crate::archive::whole_lines_inside(p, f);
    }
    if crate::extract::whole_document(p) {
        crate::extract::whole_lines(p, f)
    } else {
        crate::extract::plain::each_line(p, crate::code::is_code(path), f).map(|()| true)
    }
}

/// Whether `body`, the text kept of the file at `path`, is as long as what is kept of most files
/// or longer, and of a kind read line by line or a document read as it is unpacked
/// (`extract::whole_document`): its passages come from the file itself. A document's text is
/// cut before it is tidied, so it may end further below the limit.
fn long_text(path: &str, body: &str) -> bool {
    let p = Path::new(path);
    (body.len() + LONG_MARGIN >= crate::extract::MAX_TEXT && crate::extract::streams(p))
        || (body.len() + DOCUMENT_MARGIN >= crate::extract::MAX_TEXT && crate::extract::whole_document(p))
        || cut_at_xml(p)
}

/// Whether the file at `path` is a Word or OpenDocument text whose text kept for words stopped
/// at its reader's XML limit (`extract::word::past_xml`), with less text than that, tags taking
/// the rest: its passages come from the whole file too (#746).
fn cut_at_xml(p: &Path) -> bool {
    word_text(p) && !crate::cloud::keep_out(p) && crate::extract::word::past_xml(p)
}

fn word_text(p: &Path) -> bool {
    let ext = p.extension().and_then(|e| e.to_str()).unwrap_or_default();
    ["docx", "docm", "dotx", "odt", "ott"].iter().any(|k| ext.eq_ignore_ascii_case(k))
}

/// The `passages.word-xml` pass's kind (`Store::long_passages`): a Word or OpenDocument text
/// shorter than the text kept and cut at the XML limit; `None` when it is not there to look at.
fn word_xml(p: &Path, long: bool) -> Option<bool> {
    if long || !word_text(p) || crate::cloud::keep_out(p) {
        return Some(false);
    }
    p.is_file().then(|| crate::extract::word::past_xml(p))
}

/// How a file kept whole got its vectors (`embed_streamed`).
#[derive(Debug)]
enum Streamed {
    /// With this many passages.
    Done(usize),
    Stopped,
    Failed(crate::meaning::NoVectors),
    /// The file could not be read to its end (gone, a reader that gave up).
    Unread,
    /// The file changed or went while it was read: its vectors wait for it as it is now.
    Moved,
    /// The reader's time ran out: the file has the vectors of the part read, this many
    /// passages, or kept the vectors it had (0).
    Part(usize),
}

/// How long a file given the vectors of a part waits before it is read once more.
const PART_AGAIN: u64 = 24 * 3600;

/// Passages that go to the model at a time, for a file kept whole.
const STREAM_BATCH: usize = 64;

/// The vectors of every passage of the file at `path` (`id`), kept whole: its lines read
/// through `lines`, a batch at a time to the model, each batch written with its passages and
/// where sections start, under `-id` until the last is in; then they take the place of the
/// file's vectors before and the file is done (`embedded`). Stopped, refused or not read to
/// the end, the rows written go and the vectors before stay: a part of the file never takes
/// the place of all of it. Not read to the end while it is still there, it is not tried
/// again until it changes (`embedded` 2), for a reader that gives up gives up again; one that
/// is not there now (a disk unplugged) or is left in the cloud is tried at the next scan, and
/// keeps the vectors `one_model` kept for it until then, marked so (`partial` -1). Changed or gone while it
/// was read, nothing is written: what was read is no longer the file.
///
/// A reader whose time runs out (`lines` gives `Some(false)`) is not a reader that gave up:
/// a file with no vectors gets those of the part read, rather than none, marked `partial`
/// (`embedded` 3), and is read once more a day later (`PART_AGAIN`, at a scan). Out of time
/// again, it keeps the larger of the two parts and waits until it changes (2). A file whose
/// vectors are of all of it keeps them (2).
fn embed_streamed(
    store: &Store,
    engine: &crate::meaning::Engine,
    id: i64,
    path: &str,
    lines: &mut (dyn FnMut(&mut dyn FnMut(&str)) -> Option<bool> + Send),
    stop: &AtomicBool,
) -> rusqlite::Result<Streamed> {
    // Rows left under `-id` by a stream cut off go when the file streams again, or with the
    // file (`apply`, `drop_staged`).
    let staged = -id;
    // The file as it was when it was read: written only while it still is.
    // With the vectors it has: how many, and whether they are of a part (`partial`).
    // `old`: those `one_model` kept for it meanwhile, now or while it was away.
    let (row, had, partial, old): ((i64, i64), usize, bool, bool) = {
        let db = store.db.lock().unwrap();
        db.execute("DELETE FROM chunks WHERE file = ?1", [staged])?;
        let (size, modified, partial): (_, _, Option<i64>) = match db.query_row("SELECT size, modified, partial FROM files WHERE id = ?1 AND path = ?2", params![id, path], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))) {
            Err(rusqlite::Error::QueryReturnedNoRows) => return Ok(Streamed::Moved),
            row => row?,
        };
        // Vectors `one_model` kept for meanwhile count for nothing: they go once it ends.
        // shortcut: while the repair lasts a long file out of time is read again daily (each
        // part a first part); upgrade with a mark of the kept vectors if repairs run for days.
        let old = partial == Some(-1) || store.renew_model.load(Ordering::Relaxed);
        let had: i64 = if old { 0 } else { db.query_row("SELECT count(*) FROM chunks WHERE file = ?1", [id], |r| r.get(0))? };
        ((size, modified), had as usize, partial.is_some(), old)
    };
    // Out of time, the part read is kept unless the file has the vectors of all of it.
    let keep_part = had == 0 || partial;
    let (mut late, mut packed) = (false, vec![]);
    let made = crate::gentle::low_parts(
        |give: &mut dyn FnMut(Vec<(crate::meaning::Passage, bool)>) -> bool| {
            let (mut late, mut batch) = (false, Vec::with_capacity(STREAM_BATCH));
            let mut lines = |f: &mut dyn FnMut(&str)| match lines(f) {
                Some(true) => true,
                Some(false) => {
                    late = true;
                    false
                }
                None => false,
            };
            let read = crate::meaning::every_passage_streamed(path, &mut lines, &mut |p, starts| {
                batch.push((p, starts));
                batch.len() < STREAM_BATCH || give(std::mem::take(&mut batch))
            });
            (read.is_some(), late, batch)
        },
        |mut batch| match put_batch(store, engine, staged, path, &mut batch, &mut packed, stop) {
            Ok(None) => Ok(()),
            h => Err(h.map(|h| h.unwrap_or(Streamed::Stopped))),
        },
    );
    let mut end = match made {
        Err(halt) => halt?,
        Ok((read, l, mut batch)) => {
            late = l;
            if !read && !(late && keep_part) {
                Streamed::Unread
            } else {
                match put_batch(store, engine, staged, path, &mut batch, &mut packed, stop)? {
                    Some(h) => h,
                    None if late => Streamed::Part(packed.len()),
                    None => Streamed::Done(packed.len()),
                }
            }
        }
    };
    if late && !keep_part && matches!(end, Streamed::Unread) {
        end = Streamed::Part(0);
    }
    // Looked at, not opened: opening a file left in the cloud may bring it down.
    let (p, unread) = (Path::new(path), matches!(end, Streamed::Unread));
    let cloud = unread && crate::cloud::keep_out(p);
    let there = unread && !cloud && std::fs::metadata(p).is_ok();
    // Away (its share not mounted), not a file inside an archive that is there.
    let away = unread && !there && (cloud || crate::archive::split(p).is_none());
    let mut db = store.db.lock().unwrap();
    let tx = db.transaction()?;
    let same = "WHERE id = ?2 AND path = ?3 AND size = ?4 AND modified = ?5";
    // `embedded`, and `partial` as it is (`None`), cleared (0) or now.
    let set = |embedded: i64, part: Option<u64>| match part {
        None => tx.execute(&format!("UPDATE files SET embedded = ?1 {same}"), params![embedded, id, path, row.0, row.1]),
        Some(at) => tx.execute(
            &format!("UPDATE files SET embedded = ?1, partial = ?6 {same}"),
            params![embedded, id, path, row.0, row.1, (at > 0).then_some(at as i64)],
        ),
    };
    let done = match end {
        Streamed::Done(_) => set(1, Some(0))? == 1,
        Streamed::Unread => {
            if set(if there { 2 } else { 0 }, None)? == 0 {
                end = Streamed::Moved;
            } else if away && old {
                tx.execute("UPDATE files SET partial = -1 WHERE id = ?1", [id])?;
            }
            false
        }
        // The first part read: kept, and read once more a day later.
        Streamed::Part(n) if had == 0 => {
            let changed = set(3, Some(now()))? == 0;
            if changed {
                end = Streamed::Moved;
            }
            !changed && n > 0
        }
        // A second part, or the vectors of all of it: the larger kept, until it changes.
        Streamed::Part(n) => {
            let changed = set(2, None)? == 0;
            if changed {
                end = Streamed::Moved;
            } else if n <= had {
                end = Streamed::Part(0);
            }
            !changed && n > had
        }
        _ => false,
    };
    if !done {
        if matches!(end, Streamed::Done(_)) {
            end = Streamed::Moved;
        }
        tx.execute("DELETE FROM chunks WHERE file = ?1", [staged])?;
        tx.commit()?;
        drop(db);
        // Ended without new vectors (unread, nothing read): the ones `one_model` kept go too,
        // but not while the file is away: they are found until it is back (#1333).
        if old && !away && matches!(end, Streamed::Unread | Streamed::Part(_)) {
            store.drop_vectors(id)?;
        }
        return Ok(end);
    }
    let had = tx.execute("DELETE FROM chunks WHERE file = ?1", [id])? > 0;
    tx.execute("UPDATE chunks SET file = ?1 WHERE file = ?2", [id, staged])?;
    store.commit_signs(|| tx.commit(), SignsChange::Put(id, packed, had))?;
    Ok(end)
}

/// `batch` to the model and into `chunks` after the `packed` ones (whose vectors it joins);
/// `Some` when it stopped there.
fn put_batch(
    store: &Store,
    engine: &crate::meaning::Engine,
    id: i64,
    path: &str,
    batch: &mut Vec<(crate::meaning::Passage, bool)>,
    packed: &mut Vec<Vec<u8>>,
    stop: &AtomicBool,
) -> rusqlite::Result<Option<Streamed>> {
    if stop.load(Ordering::Relaxed) || store.cleared.load(Ordering::Relaxed) {
        return Ok(Some(Streamed::Stopped));
    }
    if batch.is_empty() {
        return Ok(None);
    }
    let texts: Vec<String> = batch.iter().map(|(p, _)| crate::meaning::shown_to_model(path, p)).collect();
    // What is done of a long file is kept while it waits for its turn: nothing of it is made twice.
    let halted = || stop.load(Ordering::Relaxed) || store.cleared.load(Ordering::Relaxed) || store.scan_due();
    let mut vectors = vec![];
    loop {
        store.take_turn(&halted);
        if halted() {
            return Ok(Some(Streamed::Stopped));
        }
        match passages_by_turns(store, engine, &texts, &mut vectors) {
            Some(Ok(())) => break,
            Some(Err(e)) => return Ok(Some(Streamed::Failed(e))),
            None => {}
        }
    }
    let mut db = store.db.lock().unwrap();
    let tx = db.transaction()?;
    for ((p, starts), v) in batch.drain(..).zip(vectors) {
        let v = crate::meaning::pack(&v);
        tx.execute(
            "INSERT INTO chunks(file, n, vector, passage, heading, starts) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![id, packed.len() as i64, v, p.text, p.heading, starts],
        )?;
        packed.push(v);
    }
    tx.commit()?;
    Ok(None)
}

/// `Engine::passages` of the `texts` not in `out` yet, about two seconds' worth at a time where
/// the backlog may have to give way in between; `None` when it does, with those done in `out`.
fn passages_by_turns(store: &Store, engine: &crate::meaning::Engine, texts: &[String], out: &mut Vec<Vec<f32>>) -> Option<Result<(), crate::meaning::NoVectors>> {
    let n = if store.gate.watched() { (2000 / store.ms_per_passage.load(Ordering::Relaxed).max(1)).clamp(1, STREAM_BATCH) } else { texts.len().max(1) };
    for part in texts[out.len().min(texts.len())..].chunks(n) {
        while store.gate.holds_still() && !store.held() {
            std::thread::sleep(Duration::from_millis(200));
        }
        if store.held() {
            return None;
        }
        match engine.passages(part) {
            Ok(v) => out.extend(v),
            Err(e) => return Some(Err(e)),
        }
    }
    Some(Ok(()))
}

/// A file on disk as `Store::long_rows` gives it.
struct LongRow {
    id: i64,
    path: String,
    modified: i64,
    whole: Option<i64>,
    size: u64,
    has_text: bool,
}

impl LongRow {
    /// Read line by line and large enough that its text may have been cut at `MAX_TEXT`.
    fn may_be_cut(&self) -> bool {
        self.size as usize + LONG_MARGIN >= crate::extract::MAX_TEXT && crate::extract::streams(Path::new(&self.path))
    }
}

/// The bytes of a file's text in the store.
fn text_len(db: &Connection, id: i64) -> usize {
    db.query_row("SELECT length(CAST(body AS BLOB)) FROM text WHERE rowid = ?1", [id], |r| r.get::<_, i64>(0))
        .map_or(0, |n| n as usize)
}

/// About how many bytes of text a passage stands for (`meaning::WORDS` words less the
/// `OVERLAP`), and what a passage's row holds besides its vector (its text, its numbers).
const PASSAGE_BYTES: usize = 600;
const PASSAGE_ROW: u64 = 800;

/// A file kept whole with more passages than this has only those a search needs read.
const READ_WHOLE: usize = 4 * crate::meaning::PASSAGES;

/// The most text `read` holds before it writes what it has.
const HELD_TEXT: usize = 64 << 20;

/// PDFs at least this large are looked at again by the page-at-a-time reader (`pdf_layers`):
/// smaller ones were read whole within the old reader's 3 seconds.
// ponytail: a size guess, not a measure; a slow machine's smaller PDFs stay as read until they change.
const PDF_LOOKED_AT: u64 = 1 << 20;
/// The most of one scan spent looking at them; the rest wait for the next.
const PDF_SLICE: Duration = Duration::from_secs(60);
/// The one-time pass that reads each game file over 4 MB already in the store once more, to
/// make its games table (`games_tables_made`). The owner decided yes (3 Nov); false would leave
/// those files' tables to be made when they next change or are opened.
#[cfg(feature = "games")]
const MAKE_GAMES_TABLES: bool = true;

/// How far below `extract::MAX_TEXT` a text may end and still be one that was cut.
const LONG_MARGIN: usize = 64 << 10;
/// The same for a document, whose text is cut before it is tidied: blank space the tidying
/// takes away is little: the line breaks between paragraphs, the spaces after cells.
const DOCUMENT_MARGIN: usize = crate::extract::MAX_TEXT / 4;

/// The vectors in the store made this engine's, or gone (`Store::model_is`); false while they are
/// `Store::vectors_held`: its server does not say whether they are its, or says the weights are others.
fn settle_model(store: &Store, engine: &crate::meaning::Engine) -> rusqlite::Result<bool> {
    let said = ask_weights(store, engine);
    settle_as(store, engine, said)
}

/// The digest of the model's weights, asked of its server and noted (`Store::weights`).
fn ask_weights(store: &Store, engine: &crate::meaning::Engine) -> Result<Option<String>, String> {
    let said = engine.digest();
    *store.weights.lock().unwrap() = Some((Instant::now(), said.clone().map_err(drop)));
    said
}

/// How often the server is asked for the weights while no scan does.
const WEIGHTS_AGAIN: Duration = Duration::from_secs(600);

/// Until `over`, the weights behind the model's name are asked for every ten minutes in which
/// nothing else did. It reads no file, so neither a pause by hand nor a busy machine holds it:
/// other weights would be searched with the wrong vectors until the next scan, a day later at
/// worst. The store is left alone while the server says what it said before, and with another
/// name, whose vectors go: that is the scan's, which a pause holds. In between it sleeps in
/// `wait`: the gate's bell, which `over` and another engine ring.
fn watch_weights(store: &Store, over: &dyn Fn() -> bool, wait: &dyn Fn(u64, Duration)) {
    // The scan that begins now asks for both.
    std::thread::sleep(Duration::from_millis(200));
    loop {
        let heard = store.gate.bell.heard();
        if over() {
            return;
        }
        let before = store.weights.lock().unwrap().clone();
        let left = before.as_ref().map_or(Duration::ZERO, |(at, _)| WEIGHTS_AGAIN.saturating_sub(at.elapsed()));
        if !left.is_zero() {
            wait(heard, left);
            continue;
        }
        let Some(engine) = store.engine() else {
            wait(heard, WEIGHTS_AGAIN);
            continue;
        };
        let said = ask_weights(store, &engine);
        if before.is_some_and(|(_, b)| b == said.clone().map_err(drop)) {
            continue;
        }
        let made_with = meta_value(&store.db.lock().unwrap(), "meaning_model").unwrap_or_default();
        if !crate::meaning::same_model(&made_with, &engine.id()) {
            continue;
        }
        let held = store.vectors_held().is_some();
        report(store, settle_as(store, &engine, said).map(drop));
        if held != store.vectors_held().is_some() {
            store.look_again.store(true, Ordering::Relaxed);
            store.gate.bell.ring();
        }
    }
}

/// `settle_model` with what the server `said`.
fn settle_as(store: &Store, engine: &crate::meaning::Engine, said: Result<Option<String>, String>) -> rusqlite::Result<bool> {
    let _one = store.settling.lock().unwrap();
    let (digest, unsaid) = match said {
        Ok(d) => (d, None),
        Err(e) => (None, Some(e)),
    };
    if store.has_vectors() {
        let meta = |key: &str| meta_value(&store.db.lock().unwrap(), key);
        let same = crate::meaning::same_model(&meta("meaning_model").unwrap_or_default(), &engine.id());
        let (made, other) = (meta("meaning_digest"), meta("meaning_other"));
        let moved = meta("meaning_server").is_some_and(|s| Some(s.as_str()) != engine.url());
        let hold = match (&digest, &unsaid) {
            // The same name with other weights (pulled again, or another server's): nothing is made
            // again unasked, and the vectors of the two are never mixed. Without a file whose
            // vectors are done, all are being made again already (`one_model`).
            (Some(d), _) if same && made.as_ref().is_some_and(|m| m != d) && store.meaning_counts().1 > 0 => Some(d.as_str()),
            // No word of the weights now: what was said before stands.
            (None, _) if same && other.as_ref().is_some_and(|o| !o.is_empty()) => other.as_deref(),
            // Another name or another server, perhaps the same weights: while it does not say, the
            // vectors neither go nor count as this model's (`similar_with`); the next scan asks again.
            (None, _) if (!same && unsaid.is_some()) || (same && made.is_some() && moved) => Some(""),
            _ => None,
        };
        if let Some(other) = hold {
            store.db.lock().unwrap().execute("INSERT OR REPLACE INTO meta(key, value) VALUES ('meaning_other', ?1)", [other])?;
            if let Some(e) = unsaid {
                store.note_error(None, &e);
                *store.meaning_error.lock().unwrap() = Some(e);
            }
            return Ok(false);
        }
    }
    if !store.made_by(&engine.id()) {
        // It may have waited above for this answer.
        *store.meaning_error.lock().unwrap() = None;
    }
    if let (Some(_), Some(url)) = (&digest, engine.url()) {
        store.db.lock().unwrap().execute("INSERT OR REPLACE INTO meta(key, value) VALUES ('meaning_server', ?1)", [url])?;
    }
    store.model_is(&engine.id(), digest.as_deref())?;
    Ok(true)
}

/// Give the passages of files with text their vectors, when search by meaning is on: a few
/// files at a time, resting as long as the work took, never on battery unless *Index now*.
/// `true` when stopped at `until` with files still to go.
// ponytail: files the watcher brings get theirs in the next slice, or at the next scan within
// ten minutes, once quiet (`QUIET`); the text is searchable by its words at once.
fn embed(store: &Store, stop: &AtomicBool, until: Option<Instant>) -> rusqlite::Result<bool> {
    let Some(engine) = store.engine() else {
        return Ok(false);
    };
    if !settle_model(store, &engine)? {
        return Ok(false);
    }
    // `one_model` kept the old vectors to be found meanwhile; those of another width (another
    // model's) would leave the signs without the model's own: they go once its width is known.
    if store.renew_model.load(Ordering::Relaxed)
        && !store.widths_checked.swap(true, Ordering::Relaxed)
    {
        match engine.query("width") {
            Ok(q) => {
                let n = crate::meaning::pack(&q).len() as i64;
                let gone = store.db.lock().unwrap().execute("DELETE FROM chunks WHERE file > 0 AND length(vector) != ?1", [n])?;
                if gone > 0 {
                    store.commit_signs(|| Ok(()), SignsChange::Reset)?;
                }
            }
            Err(_) => store.widths_checked.store(false, Ordering::Relaxed),
        }
    }
    loop {
        if store.held() {
            return Ok(true);
        }
        let files = store.unembedded_ids(EMBED_ROUND)?;
        if files.is_empty() {
            if store.renewing.swap(0, Ordering::Relaxed) > 0 {
                store
                    .db
                    .lock()
                    .unwrap()
                    .execute("DELETE FROM meta WHERE key IN ('renew', 'renew_model')", [])?;
                store.renew_model.store(false, Ordering::Relaxed);
            }
            return Ok(false);
        }
        // The files' passages are made on a thread of their own while the model works on
        // those before them, a few files ahead at most (`EMBED_AHEAD`): the queue holds the
        // rest back. The model gets the passages of several files at once (`EMBED_FILL`), so a
        // folder of short files fills its batches as one long file does.
        let (tx, rx) = std::sync::mpsc::sync_channel::<Prepared>(EMBED_AHEAD);
        let done = std::thread::scope(|s| {
            s.spawn(move || {
                for (id, path, everything) in files {
                    let Ok(body) = store.body(id) else { return };
                    if tx.send(crate::gentle::low(|| prepare(id, path, body, everything))).is_err() {
                        return;
                    }
                }
            });
            let done = embed_round(store, &engine, &rx, stop, until);
            // Stopped early: the thread stops at its next file, before the scope waits for it.
            drop(rx);
            done
        })?;
        if let Some(more) = done {
            return Ok(more);
        }
    }
}

/// Files fetched to get their vectors at a time.
const EMBED_ROUND: usize = 64;
/// Files whose passages are made ahead of the model at most.
const EMBED_AHEAD: usize = 4;
/// Passages sent to the model together at least, of as many files as it takes (the round's
/// last ones excepted): eight of the built-in model's batches on a processor, two on a GPU.
const EMBED_FILL: usize = 64;

/// A file made ready for the model: its passages, as shown to it.
struct Prepared {
    id: i64,
    path: String,
    /// Kept whole and too long to hold: read line by line again (`embed_streamed`).
    streamed: bool,
    texts: Vec<String>,
    whole: Option<Vec<crate::meaning::Passage>>,
    starts: Option<Vec<bool>>,
}

fn prepare(id: i64, path: String, body: String, everything: bool) -> Prepared {
    // Kept whole, longer than what is kept of most files: read line by line again and
    // a passage for every part of it, a batch at a time, never held whole. A file inside an
    // archive is read out of it again as it is unpacked (`archive::whole_lines_inside`).
    if everything && long_text(&path, &body) {
        return Prepared { id, path, streamed: true, texts: vec![], whole: None, starts: None };
    }
    // Kept whole: every passage, kept with the vectors when there are more than
    // `meaning::passages` keeps (they are no longer what it cuts from the text), with
    // where sections start for going back to *Sample*.
    let (whole, starts) = if everything {
        let (all, starts): (Vec<_>, Vec<_>) = crate::meaning::every_passage(&body, &path).into_iter().unzip();
        if all.len() > crate::meaning::PASSAGES {
            (Some(all), Some(starts))
        } else {
            (None, None)
        }
    } else {
        (whole_passages(&path, &body), None)
    };
    let passages = whole.clone().unwrap_or_else(|| crate::meaning::passages(&body, &path));
    let texts = passages.iter().map(|p| crate::meaning::shown_to_model(&path, p)).collect();
    Prepared { id, path, streamed: false, texts, whole, starts }
}

/// The files of `rx` given their vectors, each written whole or not at all. `Some(true)` when
/// stopped at `until`, `Some(false)` when stopped or the server is down, `None` when all are in.
fn embed_round(
    store: &Store,
    engine: &crate::meaning::Engine,
    rx: &std::sync::mpsc::Receiver<Prepared>,
    stop: &AtomicBool,
    until: Option<Instant>,
) -> rusqlite::Result<Option<bool>> {
    use crate::meaning::NoVectors;
    let halted = || stop.load(Ordering::Relaxed) || store.cleared.load(Ordering::Relaxed);
    let failed = |path: &str, e: String| {
        store.note_error(Some(path), &e);
        *store.meaning_error.lock().unwrap() = Some(e);
    };
    let refused = |id: i64| {
        store.db.lock().unwrap().execute("UPDATE files SET embedded = 0 WHERE id = ?1", [id])?;
        store.drop_old(id).map(|_| 1)
    };
    let mut next = rx.recv().ok();
    while next.is_some() {
        let (start, mut count) = (Instant::now(), 0);
        let mut group: Vec<Prepared> = vec![];
        let mut filled = 0;
        while let Some(f) = next.take() {
            if f.streamed {
                if group.is_empty() {
                    match embed_streamed(store, engine, f.id, &f.path, &mut |l| whole_read(&f.path, l), stop)? {
                        Streamed::Done(n) => count += n,
                        Streamed::Stopped => return Ok(Some(false)),
                        Streamed::Failed(NoVectors::Down(e)) => {
                            failed(&f.path, e);
                            return Ok(Some(false));
                        }
                        Streamed::Failed(NoVectors::Refused(e)) => {
                            failed(&f.path, e);
                            refused(f.id)?;
                        }
                        // Tried again when it changes, or at the next scan when it could not be
                        // opened (`embed_streamed`).
                        Streamed::Unread => store.note_error(Some(&f.path), NOTED[1].0),
                        // Read again as it is now, and then given its vectors.
                        Streamed::Moved => {}
                        Streamed::Part(n) => {
                            count += n;
                            store.note_error(Some(&f.path), NOTED[2].0);
                        }
                    }
                    *store.meaning_error.lock().unwrap() = None;
                    next = rx.recv().ok();
                } else {
                    // After the group before it.
                    next = Some(f);
                }
                break;
            }
            if f.texts.is_empty() {
                store.put_vectors(f.id, &[])?;
            } else {
                filled += f.texts.len();
                group.push(f);
            }
            next = rx.recv().ok();
            if filled >= EMBED_FILL {
                break;
            }
        }
        count += filled;
        if !group.is_empty() {
            let texts: Vec<String> = group.iter().flat_map(|f| f.texts.iter().cloned()).collect();
            // A server that does not answer: the files wait for the next scan, word search goes
            // on. One that refuses the group is asked for each file of it alone, so a file it
            // cannot take costs only itself.
            // The machine is no longer idle: the group's files wait, with nothing of them written.
            let mut made = vec![];
            let Some(all) = passages_by_turns(store, engine, &texts, &mut made) else { return Ok(Some(true)) };
            let all = match all.map(|()| made) {
                Ok(v) if v.len() == texts.len() => Some(v),
                Ok(_) | Err(NoVectors::Refused(_)) => None,
                Err(NoVectors::Down(e)) => {
                    failed(&group[0].path, e);
                    return Ok(Some(false));
                }
            };
            let mut all = all.map(Vec::into_iter);
            for f in &group {
                let vectors = match &mut all {
                    Some(all) => all.by_ref().take(f.texts.len()).collect(),
                    None => match engine.passages(&f.texts) {
                        Ok(v) => v,
                        Err(NoVectors::Down(e)) => {
                            failed(&f.path, e);
                            return Ok(Some(false));
                        }
                        Err(NoVectors::Refused(e)) => {
                            failed(&f.path, e);
                            refused(f.id)?;
                            continue;
                        }
                    },
                };
                *store.meaning_error.lock().unwrap() = None;
                store.put_passages(
                    f.id,
                    vectors.iter().map(|v| crate::meaning::pack(v)).collect(),
                    f.whole.as_deref(),
                    f.starts.as_deref(),
                )?;
                if halted() {
                    return Ok(Some(false));
                }
            }
        }
        if halted() {
            return Ok(Some(false));
        }
        // A passage's time with the rest after it (not a wait for the mains), for the time the
        // files still to go take: per passage, not per file, since the newest files go first
        // and a few long ones would set the pace for all.
        // The built-in model works on this processor and rests as long as it worked; a server
        // works on its own (most often a GPU) and the helper only waits for it, so it rests a
        // quarter of that.
        let work = start.elapsed();
        let rest = if matches!(*engine, crate::meaning::Engine::Builtin(_)) {
            work
        } else {
            work / 4
        };
        let ms = (work + rest.min(Duration::from_secs(2))).as_millis() as usize / count.max(1);
        store.rest_after(rest, stop, until);
        let before = store.ms_per_passage.load(Ordering::Relaxed);
        let ms = if before == 0 { ms } else { (before * 7 + ms) / 8 };
        store.ms_per_passage.store(ms, Ordering::Relaxed);
        store.db.lock().unwrap().execute("INSERT OR REPLACE INTO meta(key, value) VALUES ('ms_per_passage', ?1)", [ms.to_string()])?;
        if until.is_some_and(|u| Instant::now() >= u) {
            return Ok(Some(true));
        }
    }
    Ok(None)
}

/// Where the roots are now: the ones to walk, and where the rows of those whose disk is not
/// plugged in are. A disk mounted somewhere else than before has its rows moved there.
fn place(store: &Store, cfg: &SearchConfig) -> rusqlite::Result<(Vec<PathBuf>, Vec<Offline>)> {
    let placed = store.roots()?;
    *store.configured.lock().unwrap() = roots(cfg);
    let (mut online, mut offline) = (vec![], vec![]);
    // A root no longer read forgets that it was gone: added again, it is looked at afresh.
    {
        let read: HashSet<String> = roots(cfg).iter().filter_map(|r| key(r)).flat_map(|k| [format!("gone:{k}"), format!("mount:{k}")]).collect();
        let db = store.db.lock().unwrap();
        let marks: Vec<String> = db
            .prepare("SELECT key FROM meta WHERE key LIKE 'gone:%' OR key LIKE 'mount:%'")?
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        for m in marks.iter().filter(|m| !read.contains(*m)) {
            db.execute("DELETE FROM meta WHERE key = ?1", [m])?;
        }
    }
    for root in roots(cfg) {
        let Some(text) = key(&root) else { continue };
        let known = placed.get(&text);
        // The folder is there and on the disk it was on: an empty mount point, with the disk
        // not plugged in, is on another disk.
        // Looked at first: an automount mounts the share now, so the mount table read next has it.
        let here = root.is_dir();
        let volume = crate::machine::volume(&root);
        let same = match (known.and_then(|k| k.0.as_deref()), &volume) {
            (Some(was), Some((now, _))) => was == now,
            _ => true,
        };
        // Where its disk is mounted now, when it is: looked up only when the folder is not there.
        let mut located = None;
        let at = if here && same {
            Some(root.clone())
        } else {
            // Not where it was set: its disk may be mounted elsewhere. A folder with files in it
            // on another disk is taken as it is (the disk was replaced).
            located = known.and_then(|(volume, inside, _)| {
                locate_disk(volume.as_deref()?, Path::new(inside.as_deref()?))
            });
            let elsewhere = located.clone().filter(|p| p.is_dir());
            let full = || std::fs::read_dir(&root).is_ok_and(|mut d| d.next().is_some());
            elsewhere.or_else(|| full().then(|| root.clone()))
        };
        match at {
            Some(at) => {
                let Some(at_text) = key(&at) else { continue };
                let volume = if at == root {
                    volume.clone()
                } else {
                    crate::machine::volume(&at)
                };
                // Where its disk is mounted, to name the disk by while it is away.
                let mount = volume.as_ref().and_then(|_| crate::machine::mount_point(&at)).and_then(|m| m.to_str().map(str::to_string));
                store.place(&text, volume, &at_text, known.map(|k| k.2.as_str()))?;
                let db = store.db.lock().unwrap();
                db.execute("DELETE FROM meta WHERE key = ?1", [format!("gone:{text}")])?;
                match mount {
                    Some(m) => db.execute("INSERT OR REPLACE INTO meta(key, value) VALUES (?1, ?2)", [format!("mount:{text}"), m])?,
                    None => db.execute("DELETE FROM meta WHERE key = ?1", [format!("mount:{text}")])?,
                };
                drop(db);
                online.push(at);
            }
            None => {
                let Some((volume, inside, at)) = known else { continue };
                let mark = format!("gone:{text}");
                // Its disk is mounted (anywhere), the folder is not on it: deleted or renamed.
                // It stays gone if the disk is unplugged later, until the folder is back.
                // A link on the way to another disk (`~/Documents` to an external drive) records
                // the link's disk, not the target's: such a folder is taken as away. A link on
                // the same disk (`/home` to `var/home`) does not count. Only a folder that is
                // not there is gone: one that cannot be looked at now (a refusal, a hung disk) is
                // away.
                // shortcut: a disk known by its path only (the BSDs, shares off Linux) cannot be
                // told mounted, so a folder gone there counts as away; upgrade with a device id.
                let disk_of = |p: &Path| crate::machine::volume(p).map(|v| v.0);
                let linked = root.ancestors().any(|a| {
                    a.symlink_metadata().is_ok_and(|m| m.file_type().is_symlink())
                        && match (a.canonicalize(), a.parent()) {
                            (Ok(target), Some(parent)) => disk_of(&target) != disk_of(parent),
                            _ => true,
                        }
                });
                let missing = root.symlink_metadata().is_err_and(|e| not_there(&e));
                let marked = || store.db.lock().unwrap().query_row("SELECT 1 FROM meta WHERE key = ?1", [&mark], |_| Ok(())).is_ok();
                let gone = missing && !linked && (located.is_some() || marked());
                if gone {
                    store.db.lock().unwrap().execute("INSERT OR REPLACE INTO meta(key, value) VALUES (?1, '1')", [&mark])?;
                }
                let mount = store.db.lock().unwrap().query_row("SELECT value FROM meta WHERE key = ?1", [format!("mount:{text}")], |r| r.get::<_, String>(0)).ok();
                offline.push(Offline {
                    at: at.clone(),
                    disk: volume.clone().zip(inside.as_deref().map(PathBuf::from)),
                    gone,
                    mount: mount.map(PathBuf::from),
                });
            }
        }
    }
    Ok((online, offline))
}

/// Where `inside` on the disk with this id is now, when that disk is mounted (`machine::locate`).
fn locate_disk(id: &str, inside: &Path) -> Option<PathBuf> {
    #[cfg(test)]
    if let Some((_, here)) = TEST_DISKS.lock().unwrap().iter().find(|(i, _)| i == id) {
        return here.then(|| Path::new("/coxswain-test-disk").join(inside));
    }
    crate::machine::locate(id, inside)
}

/// Disk ids a test takes as mounted (`true`, the folder not on it) or not plugged in.
#[cfg(test)]
static TEST_DISKS: Mutex<Vec<(String, bool)>> = Mutex::new(Vec::new());

/// `read`, with `halt` as this thread's Stop (`stop::asked`) while it runs: a reader that waits
/// long (a game file's games table being made, `chess::games::search_text`) gives up within a
/// tenth of a second of a stop or a clear.
fn read_stoppably<T>(halt: &(dyn Fn() -> bool + Sync), read: impl FnOnce() -> T) -> T {
    #[cfg(test)]
    WATCHERS.with(|w| w.set(w.get() + 1));
    let flag = std::sync::Arc::new(AtomicBool::new(false));
    let over = AtomicBool::new(false);
    std::thread::scope(|s| {
        let watch = s.spawn(|| {
            while !over.load(Ordering::Relaxed) {
                if halt() {
                    flag.store(true, Ordering::Relaxed);
                }
                std::thread::park_timeout(Duration::from_millis(50));
            }
        });
        let out = crate::stop::during(&flag, read);
        over.store(true, Ordering::Relaxed);
        // Woken at once: the read is not made to wait out the watcher's nap.
        watch.thread().unpark();
        out
    })
}

#[cfg(test)]
thread_local! {
    /// The watchers `read_stoppably` started on this thread: what a test counts.
    pub(crate) static WATCHERS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Read the text of the files waiting for it: those on disk, then those inside archives, one
/// archive at a time and in one pass through it. `true` when stopped. With `only`, those files
/// alone; else it is the backlog, which waits its turn (`Store::take_turn`).
fn read(store: &Store, cfg: &SearchConfig, stop: &AtomicBool, only: Option<&HashSet<String>>) -> rusqlite::Result<bool> {
    let away_at: Vec<(String, String)> = store.offline.lock().unwrap().iter().map(|o| below(&o.at)).collect();
    // What waits for its disk is not counted: it is not read now.
    store
        .pending
        .store(store.unread_count_here(&away_at)?, Ordering::Relaxed);
    let done = |n: usize| {
        store.pending.fetch_sub(n, Ordering::Relaxed);
        stop.load(Ordering::Relaxed) || store.cleared.load(Ordering::Relaxed)
    };
    // In batches by id: every row read gets its `has_text`, and the cursor ends the loop even
    // if one did not. A file in a folder kept whole (`long_files`) keeps all its text.
    let rule = crate::long_files::Rule::of(cfg);
    let mut after = 0;
    // A file that is not there now (its disk unplugged, or it went since the scan) is not read
    // as one without text: it keeps what it had, and waits for its disk or for the next scan.
    let away = |p: &str| away_at.iter().any(|(from, to)| p > from.as_str() && p < to.as_str());
    // What plugins read not known this scan (`run::scan_started`): what they may take waits.
    #[cfg(feature = "plugins")]
    let plugin_left = if crate::plugins::run::scan_knows() { None } else { Some(store.plugin_left()?) };
    let halt = || stop.load(Ordering::Relaxed) || store.cleared.load(Ordering::Relaxed) || only.is_none() && store.scan_due();
    // Asked from other threads too, whose work this is not.
    let waits = || if only.is_none() { store.gate.waits() } else { store.gate.by_hand() };
    // The files changed are asked for once, and what a pause left of them again.
    let mut ask = true;
    loop {
        let batch = match only {
            Some(only) if std::mem::take(&mut ask) => store.unread_of(only)?.into_iter().filter(|f| f.0 > after).collect(),
            Some(_) => vec![],
            None => store.unread_here(after, 200, &away_at)?,
        };
        let Some(last) = batch.last() else { break };
        let before = std::mem::replace(&mut after, last.0);
        let n = batch.len();
        let batch: Vec<_> = batch
            .into_iter()
            .filter(|(_, path, _)| std::fs::symlink_metadata(path).is_ok())
            .collect();
        let start = Instant::now();
        let (mut rows, mut held, mut whole) = (vec![], 0, vec![]);
        #[cfg(feature = "plugins")]
        let mut by_plugin: Vec<(i64, Option<String>)> = vec![];
        let mut stopped = false;
        // The last file done with, when the rest of the batch has to wait its turn.
        let (mut last_done, mut gave_way) = (before, false);
        for (id, path, size) in &batch {
            if waits() || store.gate.holds_still() && only.is_none() {
                gave_way = true;
                break;
            }
            // Stopped: the files not read yet keep waiting, unread, for the next scan.
            if halt() {
                stopped = true;
                break;
            }
            let keep = rule.whole(Path::new(path));
            let cap = if keep { crate::extract::EVERYTHING_TEXT } else { crate::extract::MAX_TEXT };
            // A file that ran past a program's time limit (a LibreOffice that never ends) is
            // not given another two minutes each time its program comes back, until it changes.
            // What plugins show not known this scan: a file a plugin read, or one a plugin may
            // take, is left as it is, for a scan that knows.
            #[cfg(feature = "plugins")]
            if let Some(left) = &plugin_left
                && (store.plugin_part(*id).is_some() || left.takes(path))
            {
                continue;
            }
            let text = if left_out_file(path, cfg) {
                None
            } else if store.too_long(*id) {
                store.transcript_of(*id)
            } else {
                let read = || crate::extract::text_up_to(Path::new(path), *size, cfg.text_max_size, cap);
                // Only a game file read through its games table (`chess::games::search_text`)
                // waits long enough to need watching, and a plugin's calls (#1202).
                let games = *size > crate::extract::MAX_TEXT as u64 && crate::chess::format(Path::new(path)).is_some();
                // Only a file a plugin claims: a thread a file for every file would cost a scan
                // of many files dear.
                #[cfg(feature = "plugins")]
                let games = games || crate::plugins::run::scan_reads_some() && crate::plugins::registry::claim(Path::new(path)).is_some();
                // What the reader notes on its thread (a time limit passed, the plugin that read
                // it) is taken there.
                let left = AtomicBool::new(false);
                let low = crate::gentle::low(|| {
                    crate::tools::took_too_long();
                    crate::gentle::was_cut_short();
                    let halt = || {
                        if waits() {
                            left.store(true, Ordering::Relaxed);
                        }
                        halt() || left.load(Ordering::Relaxed)
                    };
                    let read = || if games { read_stoppably(&halt, read) } else { read() };
                    let text = crate::gentle::yielding(&store.gate, only.is_some(), read);
                    left.fetch_or(crate::gentle::was_cut_short(), Ordering::Relaxed);
                    #[cfg(feature = "plugins")]
                    let by = crate::extract::by_plugin();
                    #[cfg(not(feature = "plugins"))]
                    let by = ();
                    (text, crate::tools::took_too_long(), by)
                });
                #[cfg_attr(not(feature = "plugins"), allow(unused_variables))]
                let (text, too_long, by) = low;
                // Ended part way, for the machine is no longer idle: it stays unread.
                if left.into_inner() {
                    gave_way = true;
                    break;
                }
                // A plugin that gets no more files this scan: the file stays unread for a later
                // one, and the store says so once, naming the plugin and why.
                #[cfg(feature = "plugins")]
                {
                    if let Some((name, why)) = &by.first_left {
                        use crate::plugins::run::Why;
                        let what = match why {
                            Why::Failed => NOTED[3].0.to_string(),
                            Why::Time => NOTED[5].0.to_string(),
                            Why::Load(e) => format!("{}: {e}", NOTED[6].0),
                        };
                        store.note_error(Some(name), &what);
                    }
                    if by.left {
                        continue;
                    }
                    by_plugin.push((*id, by.part));
                }
                // Stopped inside it (a game file read for its games table): not read, not
                // marked as without text.
                if halt() {
                    stopped = true;
                    break;
                }
                if text.is_none() && too_long {
                    store.mark_too_long(*id)?;
                    store.note_error(Some(path), NOTED[0].0);
                }
                text.or_else(|| store.transcript_of(*id))
            };
            held += text.as_ref().map_or(0, String::len);
            whole.push((*id, keep, text.is_some()));
            rows.push((*id, text));
            last_done = *id;
            // Text kept whole may be large: written before more is held.
            if held > HELD_TEXT {
                store.read(&std::mem::take(&mut rows))?;
                held = 0;
            }
        }
        store.read(&rows)?;
        if only.is_none() && !rows.is_empty() {
            store.waits(false)?;
        }
        #[cfg(feature = "plugins")]
        store.plugin_read(&by_plugin)?;
        store.mark_whole(&whole)?;
        if stopped {
            store.pending.fetch_sub(n, Ordering::Relaxed);
            return Ok(true);
        }
        // PGN files the text reader read (not left out, not online-only, not empty): the
        // positions of their games too, game by game as the file is read.
        #[cfg(feature = "games")]
        for ((id, path, _), (_, _, text)) in batch.iter().zip(&whole) {
            if *text && crate::chess::format(Path::new(path)) == Some(crate::chess::Format::Pgn) {
                store.put_positions(*id, Path::new(path), &halt)?;
            }
        }
        if gave_way {
            (after, ask) = (last_done, true);
            store.pending.store(store.unread_count_here(&away_at)?, Ordering::Relaxed);
            store.take_turn(&halt);
            if halt() {
                return Ok(true);
            }
            continue;
        }
        if done(n) {
            return Ok(true);
        }
        store.rest(start, stop);
    }
    // Of the archives that changed alone, when only what changed is read.
    let changed: Option<Vec<&String>> = only.map(|o| o.iter().filter(|p| crate::archive::is_archive(Path::new(p))).collect());
    let mut inside = if changed.as_ref().is_some_and(Vec::is_empty) { vec![] } else { store.unread_inside()? };
    if let Some(changed) = &changed {
        inside.retain(|(_, p)| changed.iter().any(|a| p.strip_prefix(a.as_str()).is_some_and(|r| r.starts_with(std::path::MAIN_SEPARATOR))));
    }
    let mut archives: HashMap<PathBuf, Vec<(i64, String)>> = HashMap::new();
    let mut lost = vec![];
    // Which archive a folder inside one is in: found once per folder, not per member.
    let mut holders: HashMap<PathBuf, Option<(PathBuf, String)>> = HashMap::new();
    for (id, path) in inside.into_iter().filter(|(_, path)| !away(path)) {
        let path = Path::new(&path);
        let holder = path.parent().map(|dir| {
            holders
                .entry(dir.to_path_buf())
                .or_insert_with(|| crate::archive::split(dir))
                .clone()
        });
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned());
        match (holder.flatten(), name) {
            (Some((archive, inner)), Some(name))
                if !left_out_file(&path.to_string_lossy(), cfg) =>
            {
                let inner = if inner.is_empty() {
                    name
                } else {
                    format!("{inner}/{name}")
                };
                archives.entry(archive).or_default().push((id, inner));
            }
            _ => lost.push((id, None)),
        }
    }
    store.read(&lost)?;
    for (archive, files) in archives {
        // An archive that went since the scan: its files wait for the next one.
        if std::fs::symlink_metadata(&archive).is_err() {
            continue;
        }
        let start = Instant::now();
        let n = files.len();
        let mut files = files;
        loop {
            // The watcher's changes may have been read since: an archive that changed has other files.
            store.keep_unread(&mut files)?;
            files = read_inside(store, &archive, files, cfg.text_max_size, &rule, only.is_none())?;
            if files.is_empty() || halt() {
                break;
            }
            store.take_turn(&halt);
        }
        if done(n) {
            return Ok(true);
        }
        store.rest(start, stop);
    }
    // What waits for its disk, or went since the scan, is not being read.
    let left = if only.is_some() { store.unread_count_here(&away_at)? } else { 0 };
    store.pending.store(left, Ordering::Relaxed);
    Ok(false)
}

/// Reads the text of `files` (id, path inside) of `archive` into the store, as `text_up_to`
/// reads them from disk, each marked kept whole when it is in a folder kept whole
/// (`long_files`). Text, code, CSV and logs (`extract::streams`) are read as they are unpacked,
/// of any size, as on disk. Every other file no larger than `max`, and no more than
/// `archive::SEARCH_READ` bytes of them from the archive, is unpacked into a folder of the cache
/// only the user can read, and is gone once read: its reader needs a file. No more than
/// `HELD_TEXT` of text is held before it is written. As the `backlog`'s it gives way when the
/// machine is no longer idle: the files not read by then are given back.
fn read_inside(
    store: &Store,
    archive: &Path,
    files: Vec<(i64, String)>,
    max: u64,
    rule: &crate::long_files::Rule,
    backlog: bool,
) -> rusqlite::Result<Vec<(i64, String)>> {
    if files.is_empty() {
        return Ok(vec![]);
    }
    let want: HashMap<String, i64> = files
        .iter()
        .map(|(id, inner)| (inner.clone(), *id))
        .collect();
    let keep = |inner: &str| rule.whole(&inner.split('/').fold(archive.to_path_buf(), |p, part| p.join(part)));
    // A folder of its own for each archive read: two read at once (scans of two stores in one
    // process) would otherwise unpack into one folder, take each other's same-named files and
    // remove the folder under each other, leaving files read as having no text.
    static READS: AtomicU64 = AtomicU64::new(0);
    let n = READS.fetch_add(1, Ordering::Relaxed);
    let dir = crate::helper::folder().map(|d| d.join(format!("inside-{}-{n}", crate::spill::run())));
    let made = dir.as_ref().filter(|d| std::fs::create_dir_all(d).is_ok());
    #[cfg(unix)]
    if let Some(dir) = made {
        let _ = std::fs::set_permissions(dir, std::os::unix::fs::PermissionsExt::from_mode(0o700));
    }
    let streams = |name: &str| crate::extract::streams(Path::new(name));
    let size = std::fs::metadata(archive).map_or(0, |m| m.len());
    // The archives inside it that hold files wanted: each folder a name of them passes through.
    let nested: HashSet<&str> = want
        .keys()
        .flat_map(|k| k.match_indices('/').map(move |(i, _)| &k[..i]))
        .collect();
    // Read and not yet written: (id, text) and (id, kept whole, has text).
    type Rows = (Vec<(i64, Option<String>)>, Vec<(i64, bool, bool)>);
    let put = |(rows, whole): Rows| -> rusqlite::Result<()> {
        store.read(&rows)?;
        store.mark_whole(&whole)
    };
    let done = crate::gentle::low_parts(
        |give: &mut dyn FnMut(Rows) -> bool| {
            let left = std::cell::Cell::new(crate::archive::SEARCH_READ);
            let wanted = |name: &str, size: u64| {
                size > 0
                    && want.contains_key(name)
                    && (streams(name) || (made.is_some() && size <= max.min(left.get())))
            };
            let inside = |name: &str| nested.contains(name);
            let (mut rows, mut whole, mut held) = (vec![], vec![], 0);
            // The ids of all read.
            let mut read: HashSet<i64> = HashSet::new();
            let mut left_off = false;
            let mut each = |names: &[&str], from: &mut dyn std::io::Read| {
                left_off = if backlog { store.gate.waits() } else { store.gate.by_hand() };
                if left_off {
                    return false;
                }
                let name = names[0];
                let kept = keep(name);
                let cap = if kept { crate::extract::EVERYTHING_TEXT } else { crate::extract::MAX_TEXT };
                let text = if streams(name) {
                    crate::extract::text_from(Path::new(name), from, cap)
                } else {
                    let Some(dir) = made else { return true };
                    let limit = max.min(left.get());
                    let file = dir.join(name.rsplit('/').next().unwrap_or(name));
                    let copied = std::fs::File::create(&file).and_then(|mut to| {
                        std::io::copy(&mut std::io::Read::take(from, limit + 1), &mut to)
                    });
                    let text = copied.ok().and_then(|n| {
                        left.set(left.get().saturating_sub(n));
                        (n <= limit).then(|| crate::extract::text_inside(&file, n, max, cap)).flatten()
                    });
                    let _ = std::fs::remove_file(&file);
                    text
                };
                left_off = crate::gentle::was_cut_short();
                if left_off {
                    return false;
                }
                held += text.as_ref().map_or(0, String::len);
                // The same bytes under several names (links in an image): each gets the text.
                for n in names {
                    let Some(&id) = want.get(*n) else { continue };
                    read.insert(id);
                    whole.push((id, keep(n), text.is_some()));
                    rows.push((id, text.clone()));
                }
                if held > HELD_TEXT {
                    held = 0;
                    return give((std::mem::take(&mut rows), std::mem::take(&mut whole)));
                }
                true
            };
            let mut all = || crate::archive::search_read(archive, size, &wanted, &inside, &mut each);
            let _ = crate::gentle::yielding(&store.gate, !backlog, &mut all);
            ((rows, whole), read, left_off)
        },
        put,
    );
    if let Some(dir) = made {
        let _ = std::fs::remove_dir(dir);
    }
    let ((mut rows, mut whole), read, left_off) = done?;
    if left_off {
        put((rows, whole))?;
        return Ok(files.into_iter().filter(|(id, _)| !read.contains(id)).collect());
    }
    // Those not read have no text.
    for (id, inner) in &files {
        if !read.contains(id) {
            rows.push((*id, None));
            whole.push((*id, keep(inner), false));
        }
    }
    put((rows, whole))?;
    Ok(vec![])
}

/// Commits a repository keeps in the store at most, newest first.
pub const HISTORY_MAX: usize = 2000;

/// Whether the text of the changes of the repository at `repo`'s commits is kept
/// (`commit_changes`, or a folder of `commit_changes_in` holds it).
pub fn changes_on(cfg: &SearchConfig, repo: &Path) -> bool {
    cfg.history && (cfg.commit_changes || cfg.commit_changes_in.iter().any(|f| repo.starts_with(f)))
}

/// The repositories whose history the store at `path` keeps, read without writing anything.
pub fn repositories(path: &Path) -> Vec<PathBuf> {
    let Ok(db) = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX) else {
        return vec![];
    };
    db.prepare("SELECT substr(key, 9) FROM meta WHERE key LIKE 'history:%'")
        .and_then(|mut q| q.query_map([], |r| r.get::<_, String>(0))?.collect())
        .map(|v: Vec<String>| v.into_iter().map(PathBuf::from).collect())
        .unwrap_or_default()
}

/// Why the vectors in a store are kept and not searched (`Store::vectors_held`).
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Held {
    /// The model of that name has other weights now: their digest.
    Changed(String),
    /// Another name, or another server, which does not say whether the weights are the same.
    Unsaid,
}

/// The vectors a store keeps, for `meaning::change_notice`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Kept {
    /// Files that have them.
    pub files: usize,
    pub passages: usize,
    /// The model they were made with, as `meaning::config_id` names it.
    pub model: String,
    /// The digest of its weights, when its server gave one.
    pub digest: Option<String>,
}

/// The vectors in the store at `path`, read without writing anything and without a helper: what
/// a change of model makes again. None when the store is there and cannot be read.
pub fn vectors_kept(path: &Path) -> Option<Kept> {
    match std::fs::metadata(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Some(Kept::default()),
        Err(_) => return None,
        Ok(_) => {}
    }
    let read = || -> rusqlite::Result<Kept> {
        let db = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX)?;
        db.busy_timeout(Duration::from_secs(10))?;
        let count = |q: &str| db.query_row(q, [], |r| r.get::<_, i64>(0)).map(|n| n as usize);
        // A store just made, or from before search by meaning, has no such column.
        if count("SELECT count(*) FROM pragma_table_info('files') WHERE name = 'embedded'")? == 0 {
            return Ok(Kept::default());
        }
        // The model first: its vectors may go while they are counted, never come.
        let model = meta_value(&db, "meaning_model").unwrap_or_default();
        let digest = meta_value(&db, "meaning_digest");
        Ok(Kept { files: count(WITH_VECTORS)?, passages: count(PASSAGES)?, model, digest })
    };
    read().ok()
}

/// Bytes of the text of commits' changes the store at `path` keeps (`commit_changes`), read
/// without writing anything.
pub fn changes_bytes(path: &Path) -> u64 {
    Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX)
        .and_then(|db| db.query_row("SELECT coalesce(sum(size), 0) FROM files WHERE has_text = 2", [], |r| r.get::<_, i64>(0)))
        .unwrap_or(0) as u64
}

/// What turning on the changes of commits costs, or turning them off frees, said before it is
/// saved: `None` when neither changes.
pub fn changes_notice(old: &SearchConfig, new: &SearchConfig) -> Option<String> {
    let repos = Store::path().map(|p| repositories(&p)).unwrap_or_default();
    let (on, off): (Vec<&PathBuf>, Vec<&PathBuf>) = (
        repos.iter().filter(|r| changes_on(new, r) && !changes_on(old, r)).collect(),
        repos.iter().filter(|r| !changes_on(new, r) && changes_on(old, r)).collect(),
    );
    if !on.is_empty() {
        let started = std::time::Instant::now();
        let (commits, bytes) = on.iter().fold((0, 0), |(c, b), r| {
            let (n, m) = crate::history::changes_cost(r, HISTORY_MAX);
            (c + n, b + m)
        });
        // Reading the changes and storing them took about twice as long as counting them, on
        // this machine's own disks (7 repositories: 18.7 s to count, 36 s to read).
        let secs = (started.elapsed().as_secs_f64() * 2.0).ceil().max(1.0) as u64;
        return Some(crate::t!("changes.cost", "repos" => on.len(), "commits" => crate::settings::count(commits), "size" => crate::settings::human(bytes * 2), "secs" => secs));
    }
    if !off.is_empty() {
        return Some(crate::t!("changes.off", "repos" => off.len()));
    }
    // On with no repository read yet: the cost comes with the first scan.
    (new.commit_changes && !old.commit_changes || new.commit_changes_in.len() > old.commit_changes_in.len()).then(|| crate::t!("changes.cost_unknown"))
}

/// Take out the changes of the repositories whose changes are no longer kept, and give the
/// room back: the bytes freed, when there were some.
fn drop_changes(store: &Store, cfg: &SearchConfig) -> rusqlite::Result<Option<u64>> {
    let roots: Vec<String> = {
        let db = store.db.lock().unwrap();
        let mut q = db.prepare("SELECT substr(key, 9) FROM meta WHERE key LIKE 'changes:%'")?;
        q.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?
    };
    let gone: Vec<&String> = roots.iter().filter(|r| !changes_on(cfg, Path::new(r))).collect();
    if gone.is_empty() {
        return Ok(None);
    }
    // What the file holds, the write-ahead log written back first.
    store.db.lock().unwrap().execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")?;
    let before = store.bytes();
    for root in gone {
        let (from, to) = below(crate::history::key(Path::new(root), "").trim_end_matches(std::path::MAIN_SEPARATOR));
        let paths: Vec<String> = {
            let db = store.db.lock().unwrap();
            let mut q = db.prepare("SELECT path FROM files WHERE path > ?1 AND path < ?2 AND has_text = 2")?;
            q.query_map([&from, &to], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?
        };
        store.apply(&paths, &[], &[], false, None)?;
        store.db.lock().unwrap().execute("DELETE FROM meta WHERE key = ?1", [format!("changes:{root}")])?;
    }
    store.reclaim()?;
    let freed = before.saturating_sub(store.bytes());
    store.db.lock().unwrap().execute("INSERT OR REPLACE INTO meta(key, value) VALUES ('changes_freed', ?1)", [format!("{freed} {}", now())])?;
    Ok(Some(freed))
}

/// The history of the repositories in `repos`: commit messages, authors and changed paths,
/// searched like the files' text. A repository whose HEAD moved on gets the new commits only;
/// one whose history was rewritten is read again; one that is gone (and not on a disk that is
/// not plugged in, `kept`) loses its commits. `true` when stopped.
fn history(
    store: &Store,
    cfg: &SearchConfig,
    repos: &[PathBuf],
    kept: &[(String, String)],
    stop: &AtomicBool,
) -> rusqlite::Result<bool> {
    let meta = |k: &str| meta_value(&store.db.lock().unwrap(), k);
    let set = |k: &str, v: Option<&str>| -> rusqlite::Result<()> {
        let db = store.db.lock().unwrap();
        match v {
            Some(v) => db.execute(
                "INSERT OR REPLACE INTO meta(key, value) VALUES (?1, ?2)",
                [k, v],
            ),
            None => db.execute("DELETE FROM meta WHERE key = ?1", [k]),
        }
        .map(drop)
    };
    // Where each repository's commits are: below this key.
    let rows = |root: &Path| {
        crate::history::key(root, "")
            .trim_end_matches(std::path::MAIN_SEPARATOR)
            .to_string()
    };
    let had: Vec<String> = {
        let db = store.db.lock().unwrap();
        let mut q = db.prepare("SELECT substr(key, 9) FROM meta WHERE key LIKE 'history:%'")?;
        q.query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?
    };
    let now: HashSet<String> = repos.iter().filter_map(|r| key(r)).collect();
    for root in had
        .iter()
        .filter(|r| !now.contains(*r) && !held(kept, r))
    {
        store.apply(&[rows(Path::new(root))], &[], &[], false, None)?;
        set(&format!("history:{root}"), None)?;
    }
    for repo in repos {
        if stop.load(Ordering::Relaxed) || store.cleared.load(Ordering::Relaxed) {
            return Ok(true);
        }
        let Some(root) = key(repo) else { continue };
        // Commits kept before they had the names of the functions they changed are read
        // again, once.
        let named = meta(&format!("history_names:{root}")).is_some();
        let old = meta(&format!("history:{root}")).filter(|_| named);
        let Some((head, grew)) = crate::history::head(repo, old.as_deref()) else {
            continue;
        };
        if old.as_deref() == Some(head.as_str()) {
            changes(store, cfg, repo, &root, &head, stop)?;
            continue;
        }
        let start = Instant::now();
        // Rewritten (or new): read from the start.
        if !grew {
            store.apply(&[rows(repo)], &[], &[], false, None)?;
        }
        let Ok(commits) =
            crate::gentle::low(|| crate::history::for_search(repo, &head, old.as_deref().filter(|_| grew), HISTORY_MAX))
        else {
            continue;
        };
        store.put_commits(repo, &commits, HISTORY_MAX)?;
        // Forgotten meanwhile: not marked as read, so the next scan reads them all (#1818).
        if store.cleared.load(Ordering::SeqCst) {
            return Ok(true);
        }
        set(&format!("history:{root}"), Some(&head))?;
        set(&format!("history_names:{root}"), Some("1"))?;
        store.rest(start, stop);
        changes(store, cfg, repo, &root, &head, stop)?;
    }
    Ok(false)
}

/// The text of what the commits of `repo` changed, when it is kept: those after the ones read
/// last time, or all again when the history was rewritten. Counted in `changes_left` meanwhile.
fn changes(store: &Store, cfg: &SearchConfig, repo: &Path, root: &str, head: &str, stop: &AtomicBool) -> rusqlite::Result<()> {
    if !changes_on(cfg, repo) || stop.load(Ordering::Relaxed) {
        return Ok(());
    }
    let k = format!("changes:{root}");
    let old: Option<String> = store.db.lock().unwrap().query_row("SELECT value FROM meta WHERE key = ?1", [&k], |r| r.get(0)).ok();
    if old.as_deref() == Some(head) {
        return Ok(());
    }
    let start = Instant::now();
    let since = old.filter(|o| crate::history::head(repo, Some(o)).is_some_and(|(_, grew)| grew));
    let (from, to) = below(crate::history::key(repo, "").trim_end_matches(std::path::MAIN_SEPARATOR));
    let wanted: i64 = store.db.lock().unwrap().query_row("SELECT count(*) FROM files WHERE path > ?1 AND path < ?2 AND has_text = 1", [&from, &to], |r| r.get(0))?;
    store.changes_left.store(wanted as usize, Ordering::Relaxed);
    // Not read (no hg, git failing): nothing is written as read; tried again next scan.
    let Ok(rows) = crate::gentle::low(|| crate::history::changes_for_search(repo, head, since.as_deref(), HISTORY_MAX)) else {
        store.changes_left.store(0, Ordering::Relaxed);
        return Ok(());
    };
    store.put_changes(repo, &rows)?;
    store.changes_left.store(0, Ordering::Relaxed);
    // Forgotten meanwhile: not marked as read, so the next scan reads them all (#1818).
    if store.cleared.load(Ordering::SeqCst) {
        return Ok(());
    }
    store.db.lock().unwrap().execute("INSERT OR REPLACE INTO meta(key, value) VALUES (?1, ?2)", [&k, head])?;
    store.rest(start, stop);
    Ok(())
}

/// The store's sizes are as of now.
fn walked_now(store: &Store, began: u64) {
    if let Some((_, at)) = store.walked.lock().unwrap().as_mut() {
        *at = began;
    }
}

/// An archive written this recently (a download under way) is not listed yet: each change
/// would unpack it again. It waits in `paths` for the next round.
const SETTLE: Duration = Duration::from_secs(3);

/// Follow what the file watcher saw at `paths`: files that changed, came or went, and folders
/// that came. A change inside a folder left out only puts that folder in `later`, as measuring
/// one takes a while: `measure` does it. Nothing happens before a first scan has finished.
/// What is left in `paths` after is to be looked at again: archives still being written.
pub fn refresh(
    store: &Store,
    cfg: &SearchConfig,
    paths: &mut HashSet<PathBuf>,
    later: &mut HashSet<PathBuf>,
    stop: &AtomicBool,
) -> rusqlite::Result<()> {
    let Some((roots, _)) = store.walked.lock().unwrap().clone() else {
        return Ok(());
    };
    let began = now();
    let (mut gone, mut changed, mut new, mut again) = (vec![], vec![], vec![], HashSet::new());
    // Read once, at the first path not there.
    let mounts = std::cell::OnceCell::new();
    for path in paths.iter() {
        let Some(text) = key(path) else { continue };
        let path = PathBuf::from(&text);
        let Some(root) = roots.iter().find(|r| path.starts_with(r) && path != **r) else {
            continue;
        };
        // The folder read itself went (deleted, renamed, its disk unplugged): a scan, at once,
        // tells which, and its rows stay till then.
        if !root.is_dir() {
            store.rescan.store(true, Ordering::Relaxed);
            store.gate.bell.ring();
            continue;
        }
        // The topmost folder left out on the way down, this one included if it is a folder.
        let mut down: Vec<&Path> = path.ancestors().take_while(|a| a != root).collect();
        down.reverse();
        if down.iter().any(|a| crate::fs::protected(a)) {
            continue;
        }
        let is_dir = path.is_dir();
        if let Some(out) = down
            .iter()
            .find(|a| (**a != path || is_dir) && left_out(a, cfg))
        {
            later.insert(out.to_path_buf());
            continue;
        }
        // A `.nosearch` or `CACHEDIR.TAG` that came or went changes what its folder is.
        if path
            .file_name()
            .is_some_and(|n| n == ".nosearch" || n == "CACHEDIR.TAG")
        {
            later.extend(path.parent().map(Path::to_path_buf));
        }
        match std::fs::symlink_metadata(&path) {
            // Below a folder whose disk went: not gone, away (#983).
            Err(e) if not_there(&e) && !below_away_mount(mounts.get_or_init(|| store.mounts()), &path) => gone.push(text),
            Err(e) if not_there(&e) => {}
            // Not there to look at for now (a mount that dropped, a refusal): its rows stay.
            Err(_) => {}
            Ok(meta) if meta.is_file() => {
                let now = (meta.len(), secs(&meta), left_in_cloud(store, &meta, &path));
                if store.row(&text) != Some(now) {
                    let settling = cfg.archives
                        && crate::archive::is_archive(&path)
                        && meta
                            .modified()
                            .ok()
                            .and_then(|t| t.elapsed().ok())
                            .is_some_and(|age| age < SETTLE);
                    if settling {
                        again.insert(path);
                    } else {
                        changed.push((text, now.0, now.1, now.2));
                    }
                }
            }
            // A folder that came, or was moved in: its files have not been seen.
            Ok(meta) if meta.is_dir() && !store.has(&text) => new.push(path),
            Ok(_) => {}
        }
    }
    *paths = again;
    let Some(found) = walk(store, new, cfg, false, stop) else {
        return Ok(());
    };
    changed.extend(found.changed);
    store.apply(
        &gone,
        &changed,
        &found.skipped,
        false,
        cfg.archives.then_some(&roots[..]),
    )?;
    // What waits for the mains may have come or gone with it: asked again.
    store.wait_turns.store(0, Ordering::Relaxed);
    walked_now(store, began);
    read_changed(store, cfg, stop, changed)
}

/// Measure the folders in `later` again, and take them from it: folders left out that
/// changed, and folders that stopped or started being left out.
pub fn measure(
    store: &Store,
    cfg: &SearchConfig,
    later: &mut HashSet<PathBuf>,
    stop: &AtomicBool,
) -> rusqlite::Result<()> {
    let began = now();
    let (mut gone, mut skipped, mut again) = (vec![], vec![], vec![]);
    for dir in later.drain() {
        let Some(text) = key(&dir) else { continue };
        match std::fs::metadata(&dir) {
            Err(e) if !not_there(&e) => continue,
            Ok(meta) if meta.is_dir() => gone.push(text.clone()),
            _ => {
                gone.push(text);
                continue;
            }
        }
        if !left_out(&dir, cfg) {
            again.push(dir);
        } else if let Some(size) = crate::sizes::walk(&dir, stop) {
            skipped.push((text, size));
        }
    }
    let Some(found) = walk(store, again, cfg, false, stop) else {
        return Ok(());
    };
    // A folder with a part that could not be listed, or a disk away, keeps its rows; a folder
    // no longer left out loses its total all the same (#1039).
    let kept_part = |g: &String| {
        (found.unlisted.iter().chain(&found.away)).any(|u| below(u).0.starts_with(&below(g).0))
    };
    let totals: Vec<String> = gone.iter().filter(|g| kept_part(g)).cloned().collect();
    gone.retain(|g| !kept_part(g));
    store.drop_totals(&totals)?;
    skipped.extend(found.skipped);
    store.apply(
        &gone,
        &found.changed,
        &skipped,
        false,
        cfg.archives.then(|| roots(cfg)).as_deref(),
    )?;
    store.wait_turns.store(0, Ordering::Relaxed);
    walked_now(store, began);
    read_changed(store, cfg, stop, found.changed)
}

/// Reads the files in `changed`, no more than `FOLLOWED_MOST` of them: what else waits is the
/// backlog's. All that waits, when it is not `Store::follow` that asks.
fn read_changed(store: &Store, cfg: &SearchConfig, stop: &AtomicBool, changed: Vec<(String, u64, i64, bool)>) -> rusqlite::Result<()> {
    if !FOLLOWS.get() {
        return read(store, cfg, stop, None).map(|_| ());
    }
    if changed.is_empty() {
        return Ok(());
    }
    if changed.len() > FOLLOWED_MOST {
        store.left_unread.store(true, Ordering::Relaxed);
    }
    let some: HashSet<String> = changed.into_iter().map(|c| c.0).take(FOLLOWED_MOST).collect();
    read(store, cfg, stop, Some(&some)).map(|_| ())
}

/// Keep the store current until `stop`: a scan, then the watcher's `changes` within seconds
/// (inside folders left out within a minute, and within a `SLICE` while hashes and vectors
/// are still being made), and a scan every ten minutes for what the watcher missed.
pub fn keep_current(
    store: &Store,
    cfg: &SearchConfig,
    stop: &AtomicBool,
    changes: Option<std::sync::mpsc::Receiver<Vec<PathBuf>>>,
) {
    let kept = Arc::new(Changes {
        cfg: cfg.clone(),
        waiting: Mutex::default(),
        over: AtomicBool::new(false),
        stop: AtomicBool::new(false),
        seen: Mutex::new(Seen { now: HashSet::new(), later: HashSet::new(), refreshed: Instant::now(), measured: Instant::now() }),
    });
    *store.changes.lock().unwrap() = Some(kept.clone());
    // Set when the loop below ends, however it ends: the thread taking the changes ends with it.
    let ended = AtomicBool::new(false);
    std::thread::scope(|s| {
        if let Some(changes) = changes {
            let (kept, ended) = (&kept, &ended);
            s.spawn(move || {
                while !stop.load(Ordering::Relaxed) && !ended.load(Ordering::Relaxed) {
                    match changes.recv_timeout(NAP) {
                        Ok(mut paths) => {
                            // Only paths under the folders walked (where `refresh` looks): the
                            // name index sends those of the whole machine.
                            if let Some((roots, _)) = store.walked.lock().unwrap().as_ref() {
                                paths.retain(|p| roots.iter().any(|r| p.starts_with(r)));
                            }
                            if !paths.is_empty() {
                                wait_for(&kept.waiting, paths, &kept.over);
                                store.gate.bell.ring();
                            }
                        }
                        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                        // Nothing more comes; the stop is still to be passed on.
                        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => std::thread::sleep(NAP),
                    }
                }
                // What the watcher saw is no longer read either, once told to stop.
                kept.stop.store(stop.load(Ordering::Relaxed), Ordering::Relaxed);
            });
        }
        s.spawn(|| watch_weights(store, &|| ended.load(Ordering::Relaxed), &|heard, most| store.gate.bell.wait(heard, most)));
        // A panic in the loop shows at once, in the helper's log and as the store's error,
        // instead of when the helper stops (#1039). The store is no longer kept current; the
        // helper goes on answering, unless the panic came while it held the store.
        let run = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            keep_current_loop(store, cfg, stop, &kept)
        }));
        ended.store(true, Ordering::Relaxed);
        store.gate.bell.ring();
        *store.changes.lock().unwrap() = None;
        if let Err(panic) = run {
            let why = panic
                .downcast_ref::<&str>()
                .map(|s| s.to_string())
                .or_else(|| panic.downcast_ref::<String>().cloned())
                .unwrap_or_default();
            let e = format!("the search store stopped keeping up: {why}");
            crate::helper::note(format_args!("search store: {e}"));
            *store.error.lock().unwrap_or_else(|p| p.into_inner()) = Some(e);
            // Nothing is being read or waiting for the mains any more.
            store.pending.store(0, Ordering::Relaxed);
            store.paused.store(false, Ordering::Relaxed);
            store.idle_wait.store(false, Ordering::Relaxed);
        }
    });
}

/// Stores (by their path) whose `keep_current` loop a test makes panic.
#[cfg(test)]
static PANIC_IN_LOOP: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

/// How long the store's threads wait, with nothing to do, for what rings no bell: the stop, the
/// mains, the machine idle again.
const NAP: Duration = Duration::from_secs(2);

/// `keep_current`'s loop, with the watcher's changes in `kept`.
fn keep_current_loop(store: &Store, cfg: &SearchConfig, stop: &AtomicBool, kept: &Changes) {
    let halt = || stop.load(Ordering::Relaxed);
    while !stop.load(Ordering::Relaxed) {
        #[cfg(test)]
        if PANIC_IN_LOOP.lock().unwrap().contains(&store.path) {
            panic!("a test's panic");
        }
        store.while_by_hand(stop);
        store.cleared.store(false, Ordering::SeqCst);
        store.rescan.store(false, Ordering::Relaxed);
        store.interrupted.store(false, Ordering::Relaxed);
        store.left_unread.store(false, Ordering::Relaxed);
        let over = kept.over.swap(false, Ordering::Relaxed);
        *store.scan_began.lock().unwrap() = Some(Instant::now());
        // The scan looks at every file: what was still to be looked at with them.
        let (now, later) = {
            let mut seen = kept.seen.lock().unwrap();
            (std::mem::take(&mut seen.now), std::mem::take(&mut seen.later))
        };
        let (demand, asked) = (store.gate.demand(), store.gate.hurry.load(Ordering::Relaxed));
        let scanned = scan_for(store, cfg, stop, Some(SLICE));
        if store.interrupted.load(Ordering::Relaxed) {
            // It did not get that far.
            let mut seen = kept.seen.lock().unwrap();
            seen.now.extend(now);
            seen.later.extend(later);
            kept.over.fetch_or(over, Ordering::Relaxed);
        }
        let mut more = matches!(scanned, Ok(true));
        // Index now is done with once the backlog is, whether the scan worked or not: a
        // failing one is not run again at once, over and over. Asked for while it ran, it is.
        if asked && !more && !store.interrupted.load(Ordering::Relaxed) {
            store.gate.served(demand);
        }
        if scanned.is_ok() {
            *store.error.lock().unwrap() = None;
        }
        store.warm_signs();
        report(store, scanned.map(|_| ()));
        let mut rest = Instant::now();
        // What rang before is in the conditions below.
        let mut heard = store.gate.bell.heard();
        // Again ten minutes after the hashes and vectors are done, or at Index now; not while
        // they go on (Index now only takes the rests from them then), nor while the machine is
        // busy: it reads every folder.
        let calm = |rest: Instant| {
            (rest.elapsed() < Duration::from_secs(600) && !store.interrupted.load(Ordering::Relaxed) || store.held())
                && !store.gate.hurry.load(Ordering::Relaxed)
                && !store.rescan.load(Ordering::Relaxed)
        };
        while (more || calm(rest))
            && !store.scan_due()
            && !store.cleared.load(Ordering::Relaxed)
            && !stop.load(Ordering::Relaxed)
            && (!kept.over.load(Ordering::Relaxed) || store.held())
        {
            store.gate.bell.wait(heard, if more { Duration::from_millis(200) } else { NAP });
            heard = store.gate.bell.heard();
            store.follow(&halt);
            if store.look_again.swap(false, Ordering::Relaxed) {
                store.wait_turns.store(0, Ordering::Relaxed);
                more = true;
            }
            // What was too much to read with the watcher's changes.
            if store.left_unread.load(Ordering::Relaxed) {
                if store.held() {
                    store.idle_wait.store(true, Ordering::Relaxed);
                } else if !crate::machine::on_battery() || store.gate.hurry.load(Ordering::Relaxed) {
                    store.left_unread.store(false, Ordering::Relaxed);
                    report(store, read(store, cfg, stop, None).map(|_| ()));
                    more = true;
                }
            }
            if more {
                let r = backlog(store, stop, Some(SLICE));
                // Read now asked for meanwhile is done with after the scan it brings.
                more = matches!(r, Ok(true));
                report(store, r.map(|_| ()));
                rest = Instant::now();
            }
        }
    }
}

/// The watcher's changes and how far `Store::follow` is with them.
struct Changes {
    cfg: SearchConfig,
    /// Taken at once from the watcher, also while a scan or a read goes on.
    waiting: Mutex<HashSet<PathBuf>>,
    over: AtomicBool,
    /// `keep_current`'s stop.
    stop: AtomicBool,
    seen: Mutex<Seen>,
}

struct Seen {
    now: HashSet<PathBuf>,
    /// Folders left out that changed, to be measured again.
    later: HashSet<PathBuf>,
    refreshed: Instant,
    measured: Instant,
}

/// The most files the watcher saw change that are read at once; more (a source tree unpacked, a
/// disk's worth copied) is backlog.
const FOLLOWED_MOST: usize = 500;

/// The longest the scan for what the watcher missed waits for an idle machine.
const SCAN_ANYWAY: Duration = Duration::from_secs(24 * 3600);

/// A failure of the store's upkeep, for Settings and the log.
fn report(store: &Store, r: rusqlite::Result<()>) {
    if let Err(e) = r {
        crate::helper::note(format_args!("search store: {e}"));
        store.note_error(None, &e.to_string());
        *store.error.lock().unwrap() = Some(e.to_string());
    }
}

/// The most different paths the watcher's changes keep while they wait.
const WAITING_MAX: usize = 100_000;

/// The watcher saw `paths` change: each waits once, however often it changed (#968). Past
/// `WAITING_MAX` they go and `over` is set, for a scan at once, which looks at every file.
fn wait_for(waiting: &Mutex<HashSet<PathBuf>>, paths: Vec<PathBuf>, over: &AtomicBool) {
    let mut waiting = waiting.lock().unwrap();
    if over.load(Ordering::Relaxed) {
        return;
    }
    waiting.extend(paths);
    if waiting.len() > WAITING_MAX {
        *waiting = HashSet::new();
        over.store(true, Ordering::Relaxed);
    }
}

/// How long hashes and vectors go on before what the watcher saw is followed.
const SLICE: Duration = Duration::from_secs(60);

/// A file waiting to be transcribed: where it is, how long it plays when known, and the
/// seconds of it done.
pub(crate) struct Waiting {
    pub path: String,
    pub length: Option<u64>,
    pub done: u64,
}

/// A file's size and modification time, as the store keeps them.
pub(crate) fn meta_of(meta: &std::fs::Metadata) -> (u64, i64) {
    (meta.len(), secs(meta))
}

/// Transcripts (`transcribe`): kept by path with the size and time of the file they were made
/// of; `finished` is 0 while waiting or under way, 1 when done, 2 when given up.
impl Store {
    /// Ask for `files` to be transcribed: those not done yet, or changed since. How many.
    pub fn transcribe_ask(&self, files: &[PathBuf]) -> rusqlite::Result<usize> {
        let mut db = self.db.lock().unwrap();
        let tx = db.transaction()?;
        let mut n = 0;
        for f in files {
            let (Some(path), Ok(meta)) = (key(f), std::fs::metadata(f)) else { continue };
            let (size, modified) = meta_of(&meta);
            let kept: Option<(u64, i64, i64)> = tx
                .query_row("SELECT size, modified, finished FROM transcripts WHERE path = ?1", [&path], |r| Ok((r.get::<_, i64>(0)? as u64, r.get(1)?, r.get(2)?)))
                .ok();
            if kept.is_some_and(|(s, m, f)| s == size && m == modified && f != 2) {
                continue;
            }
            tx.execute(
                "INSERT OR REPLACE INTO transcripts(path, size, modified, asked) VALUES (?1, ?2, ?3, ?4)",
                params![path, size as i64, modified, now() as i64],
            )?;
            n += 1;
        }
        tx.commit()?;
        Ok(n)
    }

    /// The next file to work on: the one under way, else the one asked for first.
    pub(crate) fn transcript_next(&self) -> rusqlite::Result<Option<Waiting>> {
        let db = self.db.lock().unwrap();
        let r = db.query_row(
            "SELECT path, length, done FROM transcripts WHERE finished = 0 ORDER BY done = 0, asked, path LIMIT 1",
            [],
            |r| Ok(Waiting { path: r.get(0)?, length: r.get::<_, Option<i64>>(1)?.map(|l| l as u64), done: r.get::<_, i64>(2)? as u64 }),
        );
        match r {
            Ok(w) => Ok(Some(w)),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// A part of `path` transcribed, up to `done` seconds; `meta` is the file as it is now. A
    /// file that changed since its first part is begun again. Done, its text is the file's
    /// text in the store when the store reads the file, at once.
    pub(crate) fn transcript_part(&self, path: &str, meta: (u64, i64), length: Option<u64>, done: u64, text: &str, finished: bool) -> rusqlite::Result<()> {
        let db = self.db.lock().unwrap();
        let kept: Option<(u64, i64, String)> = db
            .query_row("SELECT size, modified, text FROM transcripts WHERE path = ?1 AND finished = 0", [path], |r| Ok((r.get::<_, i64>(0)? as u64, r.get(1)?, r.get(2)?)))
            .ok();
        let Some((size, modified, before)) = kept else { return Ok(()) };
        if (size, modified) != meta {
            db.execute("UPDATE transcripts SET size = ?2, modified = ?3, length = NULL, done = 0, text = '' WHERE path = ?1", params![path, meta.0 as i64, meta.1])?;
            return Ok(());
        }
        let mut all = before;
        if !all.is_empty() && !text.is_empty() {
            all.push('\n');
        }
        crate::extract::push_within(&mut all, text, crate::extract::MAX_TEXT);
        db.execute(
            "UPDATE transcripts SET length = ?2, done = ?3, text = ?4, finished = ?5 WHERE path = ?1",
            params![path, length.map(|l| l as i64), done as i64, all, finished as i64],
        )?;
        let row: Option<i64> = db
            .query_row("SELECT id FROM files WHERE path = ?1 AND size = ?2 AND modified = ?3", params![path, meta.0 as i64, meta.1], |r| r.get(0))
            .ok();
        drop(db);
        if finished && let Some(id) = row {
            let text = crate::extract::tidy(&all);
            self.read(&[(id, (!text.trim().is_empty()).then_some(text))])?;
            self.db.lock().unwrap().execute("UPDATE files SET embedded = NULL WHERE id = ?1", [id])?;
        }
        Ok(())
    }

    /// `path` could not be transcribed: given up, with why, until it is asked for again.
    pub(crate) fn transcript_failed(&self, path: &str, why: &str) -> rusqlite::Result<()> {
        self.db.lock().unwrap().execute("UPDATE transcripts SET finished = 2, text = ?2 WHERE path = ?1", params![path, why])?;
        Ok(())
    }

    /// `path` is gone from the disk.
    pub(crate) fn transcript_gone(&self, path: &str) -> rusqlite::Result<()> {
        self.db.lock().unwrap().execute("DELETE FROM transcripts WHERE path = ?1", [path])?;
        Ok(())
    }

    /// Every file waiting is let go; the transcripts done stay.
    pub fn transcribe_stop(&self) -> rusqlite::Result<()> {
        self.db.lock().unwrap().execute("DELETE FROM transcripts WHERE finished = 0", [])?;
        Ok(())
    }

    /// Files waiting, done and given up, and the seconds of sound left of those waiting whose
    /// length is known.
    pub(crate) fn transcript_counts(&self) -> rusqlite::Result<(usize, usize, usize, u64)> {
        self.db.lock().unwrap().query_row(
            "SELECT count(*) FILTER (WHERE finished = 0), count(*) FILTER (WHERE finished = 1), count(*) FILTER (WHERE finished = 2), coalesce(sum(max(length - done, 0)) FILTER (WHERE finished = 0), 0) FROM transcripts",
            [],
            |r| Ok((r.get::<_, i64>(0)? as usize, r.get::<_, i64>(1)? as usize, r.get::<_, i64>(2)? as usize, r.get::<_, i64>(3)? as u64)),
        )
    }

    /// Seconds of work a second of sound took here, last measured.
    pub(crate) fn transcribe_rate(&self) -> Option<f64> {
        self.db.lock().unwrap().query_row("SELECT value FROM meta WHERE key = 'whisper_rate'", [], |r| r.get::<_, String>(0)).ok()?.parse().ok()
    }

    /// A part took `rate` seconds of work a second of sound: kept, evened with the last.
    pub(crate) fn transcribe_measured(&self, rate: f64) -> rusqlite::Result<()> {
        let rate = self.transcribe_rate().map_or(rate, |r| (r + rate) / 2.0);
        self.db.lock().unwrap().execute("INSERT OR REPLACE INTO meta(key, value) VALUES ('whisper_rate', ?1)", [rate.to_string()])?;
        Ok(())
    }

    /// The `HF_ENDPOINT` of the app that asked for transcripts last (empty: it had none), kept so
    /// that a helper started again downloads from where its question said.
    pub(crate) fn model_endpoint(&self) -> Option<String> {
        self.db.lock().unwrap().query_row("SELECT value FROM meta WHERE key = 'model_endpoint'", [], |r| r.get(0)).ok()
    }

    pub(crate) fn set_model_endpoint(&self, endpoint: &str) -> rusqlite::Result<()> {
        self.db.lock().unwrap().execute("INSERT OR REPLACE INTO meta(key, value) VALUES ('model_endpoint', ?1)", [endpoint])?;
        Ok(())
    }

    /// The transcript of `path`, done or under way, for the preview.
    pub fn transcript(&self, path: &Path) -> Option<crate::transcribe::Transcript> {
        let path = key(path)?;
        let db = self.db.lock().unwrap();
        let (text, finished, done, length, asked): (String, i64, i64, Option<i64>, i64) = db
            .query_row("SELECT text, finished, done, length, asked FROM transcripts WHERE path = ?1", [&path], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))
            .ok()?;
        let place = (finished == 0).then(|| {
            db.query_row("SELECT count(*) FROM transcripts WHERE finished = 0 AND done = 0 AND (asked < ?1 OR (asked = ?1 AND path < ?2))", params![asked, path], |r| r.get::<_, i64>(0))
                .unwrap_or(0) as usize
                + db.query_row("SELECT count(*) FROM transcripts WHERE finished = 0 AND done > 0 AND path != ?1", [&path], |r| r.get::<_, i64>(0)).unwrap_or(0) as usize
        });
        Some(crate::transcribe::Transcript { text, finished: finished == 1, failed: finished == 2, done: done as u64, length: length.map(|l| l as u64), place: place.map(|p| if done > 0 { 0 } else { p + 1 }) })
    }

    /// The transcript of the file of row `id`, when it was made of the file as it is; a file
    /// that changed since is transcribed again (it was asked for once).
    fn transcript_of(&self, id: i64) -> Option<String> {
        let db = self.db.lock().unwrap();
        let (path, size, modified): (String, i64, i64) = db.query_row("SELECT path, size, modified FROM files WHERE id = ?1", [id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).ok()?;
        let (tsize, tmod, finished, text): (i64, i64, i64, String) = db
            .query_row("SELECT size, modified, finished, text FROM transcripts WHERE path = ?1", [&path], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
            .ok()?;
        if (tsize, tmod) != (size, modified) {
            let _ = db.execute("UPDATE transcripts SET size = ?2, modified = ?3, length = NULL, done = 0, text = '', finished = 0 WHERE path = ?1", params![path, size, modified]);
            return None;
        }
        (finished == 1 && !text.trim().is_empty()).then_some(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_backlog_is_files_to_hash() {
        let d = std::env::temp_dir().join(format!("coxswain-backlog-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let store = Store::open(&d.join("search.db")).unwrap();
        assert!(!has_backlog(&store, &AtomicBool::new(false)).unwrap(), "nothing to do: not paused");
        let files = [d.join("a"), d.join("b")];
        for f in &files {
            std::fs::write(f, "words").unwrap();
            store
                .db
                .lock()
                .unwrap()
                .execute(
                    "INSERT INTO files(path, size, modified, has_text) VALUES (?1, 5, 1, 1)",
                    [key(f).unwrap()],
                )
                .unwrap();
        }
        // Two of one size, with text: hashes to make; vectors only with search by meaning on.
        assert!(has_backlog(&store, &AtomicBool::new(false)).unwrap());
        let hashed: Vec<_> = files
            .iter()
            .map(|f| (f.clone(), 5, 1, "h".into()))
            .collect();
        store.put_hashes(&hashed).unwrap();
        assert!(!has_backlog(&store, &AtomicBool::new(false)).unwrap());
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Work that goes while it waits for the mains, or for an idle machine, is not said to wait
    /// any more: asked again after a minute's turns, no scan needed.
    #[test]
    fn a_wait_ends_when_the_backlog_is_gone() {
        let d = std::env::temp_dir().join(format!("coxswain-wait-ends-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let (store, go) = (Store::open(&d.join("search.db")).unwrap(), AtomicBool::new(false));
        for name in ["a", "b"] {
            std::fs::write(d.join(name), "words").unwrap();
            store.db.lock().unwrap().execute("INSERT INTO files(path, size, modified, has_text) VALUES (?1, 5, 1, 1)", [key(&d.join(name)).unwrap()]).unwrap();
        }
        store.gate.set(true);
        let turn = || backlog(&store, &go, Some(SLICE)).unwrap();
        assert!(turn(), "waits");
        std::fs::remove_file(d.join("a")).unwrap();
        std::fs::remove_file(d.join("b")).unwrap();
        assert!(turn(), "not asked at every turn");
        assert!(store.idle_wait.load(Ordering::Relaxed) || store.paused.load(Ordering::Relaxed));
        assert!(store.waits_since.load(Ordering::Relaxed) > 0 || store.paused.load(Ordering::Relaxed));
        store.wait_turns.store(WAIT_ASKS, Ordering::Relaxed);
        assert!(!turn(), "none left");
        assert!(!store.idle_wait.load(Ordering::Relaxed) && !store.paused.load(Ordering::Relaxed));
        assert_eq!(store.waits_since.load(Ordering::Relaxed), 0);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Pages of the store `f` looks at: work, not time.
    fn pages(store: &Store, f: impl FnOnce()) -> i64 {
        let read = || -> i64 {
            let db = store.db.lock().unwrap();
            [rusqlite::ffi::SQLITE_DBSTATUS_CACHE_HIT, rusqlite::ffi::SQLITE_DBSTATUS_CACHE_MISS]
                .into_iter()
                .map(|what| {
                    let (mut now, mut high) = (0, 0);
                    // SAFETY: the connection is open and held; both numbers outlive the call.
                    let done = unsafe { rusqlite::ffi::sqlite3_db_status(db.handle(), what, &mut now, &mut high, 0) };
                    assert_eq!(done, rusqlite::ffi::SQLITE_OK);
                    i64::from(now)
                })
                .sum()
        };
        let before = read();
        f();
        read() - before
    }

    /// A store of `n` made-up files, ten of each size, hashed or not.
    fn store_of(d: &Path, n: i64, hashed: bool) -> Store {
        let store = Store::open(&d.join(format!("{n}.db"))).unwrap();
        store.gate.hurry.store(true, Ordering::Relaxed);
        let mut db = store.db.lock().unwrap();
        let tx = db.transaction().unwrap();
        for i in 0..n {
            let row = params![format!("/nowhere/folder/file-{i}.txt"), 1 + i % (n / 10)];
            tx.execute("INSERT INTO files(path, size, modified, has_text) VALUES (?1, ?2, 1, 1)", row).unwrap();
            if hashed {
                tx.execute("INSERT INTO hashes(path, size, modified, hash) VALUES (?1, ?2, 1, 'h')", row).unwrap();
            }
        }
        tx.commit().unwrap();
        drop(db);
        store
    }

    #[test]
    fn a_round_with_nothing_to_hash_costs_the_same_however_many_files() {
        let d = std::env::temp_dir().join(format!("coxswain-hash-idle-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let round = |n: i64| {
            let store = store_of(&d, n, true);
            let stop = AtomicBool::new(false);
            assert!(!hash(&store, &stop, None).unwrap());
            // A round of vectors in between, as in the helper.
            store.put_vectors(1, &[vec![0; 48]]).unwrap();
            let nothing = pages(&store, || {
                assert!(!hash(&store, &stop, None).unwrap());
                assert!(!has_backlog(&store, &AtomicBool::new(false)).unwrap());
            });
            // One file changed: its size is looked through, not the store.
            store.apply(&[], &[("/nowhere/folder/file-3.txt".into(), 5, 2, false)], &[], false, None).unwrap();
            let one = pages(&store, || assert!(!hash(&store, &stop, None).unwrap()));
            (nothing, one)
        };
        let (few, many) = (round(500), round(4000));
        assert!(many.0 <= few.0 + 5, "nothing to hash: {few:?} pages, {many:?} with 8 times the files");
        // The trees may be a level deeper.
        assert!(many.1 <= few.1 * 2, "one changed: {few:?} pages, {many:?} with 8 times the files");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_slice_of_hashing_does_not_look_through_all_files_again() {
        let d = std::env::temp_dir().join(format!("coxswain-hash-slice-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let slice = |n: i64| {
            let store = store_of(&d, n, false);
            let stop = AtomicBool::new(false);
            let once = || assert!(hash(&store, &stop, Some(Instant::now())).unwrap(), "more to do");
            once();
            pages(&store, once)
        };
        let (few, many) = (slice(500), slice(4000));
        assert!(many <= few * 2, "{few} pages, {many} with 8 times the files");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn files_added_or_changed_after_a_round_are_hashed_whoever_wrote_them() {
        let d = std::env::temp_dir().join(format!("coxswain-hash-new-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let store = Store::open(&d.join("search.db")).unwrap();
        store.gate.hurry.store(true, Ordering::Relaxed);
        let other = Store::open(&d.join("search.db")).unwrap();
        let stop = AtomicBool::new(false);
        // A file written long ago, as a row for `apply`.
        let write = |name: &str, text: &str, at: u64| {
            let p = d.join(name);
            std::fs::write(&p, text).unwrap();
            let time = std::time::UNIX_EPOCH + Duration::from_secs(at);
            std::fs::File::options().write(true).open(&p).unwrap().set_modified(time).unwrap();
            (key(&p).unwrap(), text.len() as u64, at as i64, false)
        };
        let has = |name: &str, text: &str, at: u64| {
            store.hash(&d.join(name), text.len() as u64, at) == Some(blake3::hash(text.as_bytes()).to_hex().to_string())
        };
        let round = || {
            // As if the last look at every size were long ago: `other` has no trigger here.
            store.look.lock().unwrap().done = None;
            assert!(!hash(&store, &stop, None).unwrap());
            assert!(!has_backlog(&store, &AtomicBool::new(false)).unwrap());
        };
        round();
        for (n, by) in [&store, &other].into_iter().enumerate() {
            // Sizes of their own for each writer.
            let text = |s: &str| s.repeat(n + 1);
            let name = |s: &str| format!("{s}{n}");
            by.apply(&[], &[write(&name("a"), &text("one"), 1000)], &[], false, None).unwrap();
            round();
            assert!(!has(&name("a"), &text("one"), 1000), "alone of its size");
            by.apply(&[], &[write(&name("b"), &text("two"), 1000)], &[], false, None).unwrap();
            round();
            assert!(has(&name("a"), &text("one"), 1000) && has(&name("b"), &text("two"), 1000), "a new pair, by {n}");
            by.apply(&[], &[write(&name("b"), &text("six"), 2000)], &[], false, None).unwrap();
            round();
            assert!(has(&name("b"), &text("six"), 2000), "changed, by {n}");
            // Another file for a moment, so its hash goes; it is hashed again.
            by.apply(&[], &[write(&name("a"), &text("one"), 3000)], &[], false, None).unwrap();
            by.prune_hashes().unwrap();
            assert!(!has(&name("a"), &text("one"), 1000));
            by.apply(&[], &[write(&name("a"), &text("one"), 1000)], &[], false, None).unwrap();
            round();
            assert!(has(&name("a"), &text("one"), 1000), "its hash went, by {n}");
            // Back from the cloud, or no longer in it, is a change too.
            by.db.lock().unwrap().execute_batch("DELETE FROM hashes; UPDATE files SET cloud = 1").unwrap();
            round();
            assert!(!has(&name("a"), &text("one"), 1000), "in the cloud");
            by.db.lock().unwrap().execute_batch("UPDATE files SET cloud = NULL").unwrap();
            round();
            assert!(has(&name("a"), &text("one"), 1000), "back from the cloud, by {n}");
            // Gone: no hash is left, and the one left alone is not looked for.
            by.apply(&[key(&d.join(name("a"))).unwrap()], &[], &[], false, None).unwrap();
            round();
            assert!(!has(&name("a"), &text("one"), 1000), "gone");
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_file_that_could_not_be_hashed_is_tried_again_later() {
        let d = std::env::temp_dir().join(format!("coxswain-hash-again-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let store = Store::open(&d.join("search.db")).unwrap();
        store.gate.hurry.store(true, Ordering::Relaxed);
        let stop = AtomicBool::new(false);
        let files = [d.join("a"), d.join("b")];
        std::fs::write(&files[0], "abc").unwrap();
        let rows: Vec<Changed> = files.iter().map(|f| (key(f).unwrap(), 3, 1000, false)).collect();
        store.apply(&[], &rows, &[], false, None).unwrap();
        assert!(!hash(&store, &stop, None).unwrap());
        assert!(store.hash(&files[0], 3, 1000).is_some() && store.hash(&files[1], 3, 1000).is_none());
        assert!(!has_backlog(&store, &AtomicBool::new(false)).unwrap(), "no work waiting for the mains");
        std::fs::write(&files[1], "abd").unwrap();
        store.hash_again(true).unwrap();
        assert!(!hash(&store, &stop, None).unwrap());
        assert!(store.hash(&files[1], 3, 1000).is_some());
        // Just written, its date cannot tell a change yet: later too.
        let at = now() + 3600;
        let rows: Vec<Changed> = files.iter().map(|f| (key(f).unwrap(), 3, at as i64, false)).collect();
        store.apply(&[], &rows, &[], false, None).unwrap();
        assert!(!hash(&store, &stop, None).unwrap());
        assert!(store.look.lock().unwrap().again.contains(&3));
        let rows: Vec<Changed> = files.iter().map(|f| (key(f).unwrap(), 3, 1000, false)).collect();
        store.apply(&[], &rows, &[], false, None).unwrap();
        assert!(!hash(&store, &stop, None).unwrap());
        // A write rolled back leaves nothing to do; one after it does.
        {
            let mut db = store.db.lock().unwrap();
            let tx = db.transaction().unwrap();
            tx.execute("UPDATE files SET modified = 2000", []).unwrap();
            tx.rollback().unwrap();
        }
        assert!(!has_backlog(&store, &AtomicBool::new(false)).unwrap());
        // Stopped before it was hashed: still to do.
        let rows: Vec<Changed> = files.iter().map(|f| (key(f).unwrap(), 3, 2000, false)).collect();
        store.apply(&[], &rows, &[], false, None).unwrap();
        stop.store(true, Ordering::Relaxed);
        assert!(hash(&store, &stop, None).unwrap());
        assert!(has_backlog(&store, &AtomicBool::new(false)).unwrap());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn looks_at_every_file_go_in_steps_and_not_one_after_another() {
        let d = std::env::temp_dir().join(format!("coxswain-hash-steps-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        // The most pages a step looks at, and the steps, until nothing is left.
        let steps = |store: &Store| {
            let (mut most, mut n, mut more) = (0, 0, true);
            while more {
                most = most.max(pages(store, || more = store.unhashed().unwrap().is_some_and(|f| f.is_empty())));
                n += 1;
            }
            (most, n)
        };
        let (few, many) = (steps(&store_of(&d, 500, true)), steps(&store_of(&d, 4000, true)));
        assert!(many.0 <= few.0 * 2, "a step holds the store as long: {few:?}, {many:?} with 8 times the files");
        // Stopped halfway, the look goes on where it was, and a file changed behind it is seen.
        let store = Store::open(&d.join("4000.db")).unwrap();
        for _ in 0..20 {
            assert!(store.unhashed().unwrap().unwrap().is_empty());
        }
        store.apply(&[], &[("/nowhere/folder/file-0.txt".into(), 1, 2, false)], &[], false, None).unwrap();
        let (mut found, mut n) = (vec![], 20);
        while let Some(files) = store.unhashed().unwrap() {
            store.looked(&files, &HashSet::new());
            found.extend(files);
            n += 1;
        }
        assert_eq!(found.iter().map(|f| f.path.as_path()).collect::<Vec<_>>(), [Path::new("/nowhere/folder/file-0.txt")]);
        assert!(n <= many.1 + 5, "{n} steps, {} in one go", many.1);
        // Another connection writes: every file is looked at again, not before `HASH_AGAIN`.
        let other = Store::open(&d.join("4000.db")).unwrap();
        for i in 0..3 {
            other.put_hashes(&[(PathBuf::from("/nowhere/other"), i, 1, "h".into())]).unwrap();
            store.hash_again(true).unwrap();
            assert!(store.look.lock().unwrap().full.is_none(), "just looked through");
        }
        store.look.lock().unwrap().done = None;
        store.hash_again(false).unwrap();
        assert!(store.look.lock().unwrap().full.is_some());
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A file that cannot be hashed now (dated this second or in the future, or not to be
    /// read, tried or not) is no backlog, so the wait for the mains ends at once (#1820), after
    /// a scan too, which has the ones that failed tried again.
    #[test]
    fn only_files_that_can_be_hashed_are_a_backlog() {
        let d = std::env::temp_dir().join(format!("coxswain-probes-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let store = Store::open(&d.join("search.db")).unwrap();
        let add = |name: &str, size: i64, modified: i64| {
            store.db.lock().unwrap().execute("INSERT INTO files(path, size, modified, has_text) VALUES (?1, ?2, ?3, 1)", params![key(&d.join(name)).unwrap(), size, modified]).unwrap();
        };
        let waits = || has_backlog(&store, &AtomicBool::new(false)).unwrap();
        // On the disk, and dated in the future: hashed only once their date can tell a change.
        let later = crate::fs::now() as i64 + 3600;
        for name in ["a", "b"] {
            std::fs::write(d.join(name), "seven b").unwrap();
            add(name, 7, later);
        }
        assert!(!waits(), "not to hash yet");
        // Two that cannot be opened: not work before they are tried, nor after, nor after a scan.
        add("c", 9, 1);
        add("e", 9, 1);
        assert!(!waits(), "not tried");
        store.hash_again(true).unwrap();
        assert!(!hash(&store, &AtomicBool::new(false), None).unwrap());
        assert!(!waits(), "tried");
        store.hash_again(true).unwrap();
        assert!(!waits(), "after a scan");
        // One can be read now: a scan finds it is work.
        std::fs::write(d.join("c"), "nine byte").unwrap();
        store.hash_again(true).unwrap();
        assert!(waits());
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A scan compares the store with the disk folder by folder: each row is read about once
    /// (no map of every file), what is unchanged keeps its text, and what went goes: a deleted
    /// file, a deleted folder, a folder now left out, a file outside the folders read (#1820).
    #[test]
    fn a_scan_compares_folder_by_folder() {
        let d = std::env::temp_dir().join(format!("coxswain-store-compare-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let root = d.join("root");
        for i in 0..20 {
            let dir = root.join(format!("dir{i}/inner"));
            std::fs::create_dir_all(&dir).unwrap();
            for j in 0..10 {
                std::fs::write(dir.join(format!("f{j}.txt")), format!("comet {i} {j}\n")).unwrap();
                std::fs::write(dir.parent().unwrap().join(format!("g{j}.txt")), format!("comet {i} {j}\n")).unwrap();
            }
        }
        std::fs::create_dir_all(root.join("logs")).unwrap();
        std::fs::write(root.join("logs/a.txt"), b"nebula\n").unwrap();
        let cfg = SearchConfig { text_roots: vec![root.clone()], ..SearchConfig::default() };
        let (store, go) = (Store::open(&d.join("search.db")).unwrap(), AtomicBool::new(false));
        scan(&store, &cfg, &go).unwrap();
        let files = || store.db.lock().unwrap().query_row("SELECT count(*) FROM files", [], |r| r.get::<_, i64>(0)).unwrap();
        assert_eq!(files(), 401);
        // Outside the folders read: a row left from a folder no longer read.
        store.db.lock().unwrap().execute("INSERT INTO files(path, size, modified, has_text) VALUES (?1, 1, 1, 1)", [key(&d.join("old/x.txt")).unwrap()]).unwrap();
        // Unchanged: each row read once, and a step for each folder's folders.
        store.rows_read.store(0, Ordering::Relaxed);
        scan(&store, &cfg, &go).unwrap();
        let read = store.rows_read.load(Ordering::Relaxed);
        assert!(read <= 402 + 2 * 42, "{read} rows read for 402 files in 42 folders");
        assert_eq!(files(), 401, "the row outside went, the rest stayed");
        let unread: i64 = store.db.lock().unwrap().query_row("SELECT count(*) FROM files WHERE has_text IS NULL", [], |r| r.get(0)).unwrap();
        assert_eq!(unread, 0, "nothing to read again");
        // A file and a folder deleted, a folder left out.
        std::fs::remove_file(root.join("dir0/g0.txt")).unwrap();
        std::fs::remove_dir_all(root.join("dir1")).unwrap();
        let cfg = SearchConfig { text_exclude: vec!["logs".into()], ..cfg };
        scan(&store, &cfg, &go).unwrap();
        assert_eq!(files(), 401 - 1 - 20 - 1);
        assert_eq!(store.search("nebula", None, 10).total, 0, "left out");
        assert_eq!(store.search("comet", None, 1000).total, 379);
        drop(store);
        std::fs::remove_dir_all(d).unwrap();
    }

    /// Roots that overlap, one set with a separator at its end, one with an empty part, one
    /// inside a folder left out: a second scan reads nothing again and drops no row (#1820).
    #[test]
    fn overlapping_roots_keep_their_rows() {
        let d = std::env::temp_dir().join(format!("coxswain-store-overlap-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let root = d.join("root");
        for sub in ["a", "b", "logs"] {
            std::fs::create_dir_all(root.join(sub)).unwrap();
            std::fs::write(root.join(sub).join("f.txt"), format!("quasar {sub}\n")).unwrap();
        }
        std::fs::write(root.join("top.txt"), b"quasar top\n").unwrap();
        let text = root.to_str().unwrap();
        let sep = std::path::MAIN_SEPARATOR;
        let cfg = SearchConfig {
            text_roots: vec![root.clone(), PathBuf::from(format!("{text}{sep}a{sep}")), PathBuf::from(format!("{text}{sep}{sep}b")), root.join("logs")],
            text_exclude: vec!["logs".into()],
            ..SearchConfig::default()
        };
        let (store, go) = (Store::open(&d.join("search.db")).unwrap(), AtomicBool::new(false));
        let state = || -> (i64, i64) {
            store.db.lock().unwrap().query_row("SELECT count(*), count(*) FILTER (WHERE has_text IS NULL) FROM files", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap()
        };
        scan(&store, &cfg, &go).unwrap();
        let first = state();
        // The top, a, b and logs (by the root inside the folder left out), and b again as the
        // root with the empty part writes it.
        assert_eq!(first, (5, 0));
        for _ in 0..2 {
            scan(&store, &cfg, &go).unwrap();
            assert_eq!(state(), first, "nothing dropped, nothing read again");
        }
        assert_eq!(store.search("quasar", None, 10).total, 5, "every file, the root in a folder left out too");
        // The root with the empty part no longer read: its rows go, the rest stay.
        let cfg = SearchConfig { text_roots: cfg.text_roots.iter().filter(|r| !r.to_string_lossy().contains(&format!("{sep}{sep}"))).cloned().collect(), ..cfg };
        scan(&store, &cfg, &go).unwrap();
        assert_eq!(state(), (4, 0));
        drop(store);
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn writes_never_wait_for_signs_a_search_holds() {
        let d = std::env::temp_dir().join(format!("coxswain-signs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let store = Arc::new(Store::open(&d.join("search.db")).unwrap());
        let file = |path: &str| {
            let db = store.db.lock().unwrap();
            db.execute(
                "INSERT INTO files(path, size, modified, has_text) VALUES (?1, 1, 1, 1)",
                [path],
            )
            .unwrap();
            db.last_insert_rowid()
        };
        let (a, b) = (file("/a"), file("/b"));
        let v = crate::meaning::pack(&[0.5f32; 64]);
        store.put_vectors(a, std::slice::from_ref(&v)).unwrap();
        let count = |s: &Signs| s.files.len();
        assert_eq!(store.with_signs(count), 1);
        // A search goes through the signs while the passages of two files are written: one
        // anew, one for the first time. Neither waits for it.
        store.with_signs(|_| {
            let (done, wait) = std::sync::mpsc::channel();
            let writer = store.clone();
            let v = v.clone();
            std::thread::spawn(move || {
                writer.put_vectors(a, std::slice::from_ref(&v)).unwrap();
                writer.put_vectors(b, &[v.clone(), v]).unwrap();
                done.send(()).unwrap();
            });
            wait.recv_timeout(crate::test_limit(Duration::from_secs(10)))
                .expect("a write waited for the signs");
        });
        // The next search has both, each file's passages once.
        assert_eq!(store.with_signs(count), 3);
        // One that wants them all read again (a model changed) has them read again.
        store.with_signs(|_| {
            let writer = store.clone();
            std::thread::spawn(move || writer.model_is("another", None).unwrap())
                .join()
                .unwrap();
        });
        assert_eq!(store.with_signs(count), 0);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn store_finds_text_follows_changes_and_forgets() {
        let d = std::env::temp_dir().join(format!("coxswain-store-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        for sub in [
            "docs",
            "node_modules/pkg",
            ".hidden",
            "private",
            "mail",
            "build-x",
            "not-a-cache",
        ] {
            std::fs::create_dir_all(d.join("home").join(sub)).unwrap();
        }
        let write =
            |name: &str, text: &[u8]| std::fs::write(d.join("home").join(name), text).unwrap();
        write(
            "docs/budget.md",
            "# Rocket budget\n\nFuel is the largest cost of flight seven.\n".as_bytes(),
        );
        write(
            "docs/notes.txt",
            "Book the ferry. Renew the domain.\n".as_bytes(),
        );
        write("docs/photo.bin", b"\x89PNG\x00\x00fuel");
        write("node_modules/pkg/index.js", b"const fuel = 1;\n");
        write(".hidden/secret.txt", b"fuel\n");
        write("private/diary.txt", b"fuel\n");
        write("private/.nosearch", b"");
        write(
            "build-x/CACHEDIR.TAG",
            b"Signature: 8a477f597d28d172789f06886806bc55\n# Cargo's\n",
        );
        write("build-x/notes.md", b"fuel for the cache");
        write("not-a-cache/CACHEDIR.TAG", b"anything else");
        write("not-a-cache/plan.md", b"harbour schedule");
        write("mail/inbox.txt", b"fuel\n");

        let cfg = SearchConfig {
            text_roots: vec![d.join("home")],
            names_only: vec![d.join("home/mail")],
            ..SearchConfig::default()
        };
        let (store, go) = (
            Store::open(&d.join("search.db")).unwrap(),
            AtomicBool::new(false),
        );
        scan(&store, &cfg, &go).unwrap();

        let names = |q: &str| {
            store
                .search(q, None, 10)
                .hits
                .iter()
                .map(|h| h.path.file_name().unwrap().to_string_lossy().into_owned())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            names("fuel"),
            ["budget.md"],
            "not the binary, node_modules, the hidden folder, the .nosearch one, the names-only one or the cache-tagged one"
        );
        assert_eq!(
            names("harbour"),
            ["plan.md"],
            "a CACHEDIR.TAG without the signature leaves its folder in"
        );
        assert_eq!(
            names("rocket bud"),
            ["budget.md"],
            "every word, the last one begun"
        );
        // No file has both words: the files with either come instead.
        let mut either = names("ferry fuel");
        either.sort();
        assert_eq!(either, ["budget.md", "notes.txt"]);
        assert_eq!(
            names("ferry and fuel"),
            names("ferry fuel"),
            "short words are left out of either"
        );
        // A scope: the files below it alone.
        let docs = d.join("home/docs");
        assert_eq!(store.search("fuel", Some(&docs), 10).hits.len(), 1);
        assert_eq!(
            store.search("fuel", Some(&d.join("home/doc")), 10).total,
            0,
            "a folder whose name starts the same is not below"
        );
        assert_eq!(
            store
                .search("fuel", Some(&d.join("home/private")), 10)
                .total,
            0
        );
        assert_eq!(
            names("\"; DROP TABLE files"),
            [""; 0],
            "a query is words, never SQL"
        );
        let hit = &store.search("largest", None, 10).hits[0];
        assert_eq!(
            hit.snippet.as_deref(),
            Some(
                format!(
                    "# Rocket budget Fuel is the {}largest{} cost of flight seven.",
                    MARK.0, MARK.1
                )
                .as_str()
            )
        );
        assert_eq!(
            store.texts(),
            4,
            "budget.md, notes.txt and both files of not-a-cache"
        );

        // Sizes: the files' rows and the totals of the folders left out, as a walk counts them.
        let home = d.join("home");
        assert_eq!(
            store.size(&home).map(|s| s.0),
            Some(crate::fs::dir_size(&home))
        );
        assert_eq!(
            store.size(&home.join("node_modules")).map(|s| s.0),
            Some((16, 1)),
            "a folder left out has its total"
        );
        assert_eq!(
            store.size(&home.join("node_modules/pkg")),
            None,
            "inside one, nothing is known"
        );
        assert_eq!(store.size(&d), None, "outside the roots neither");

        // Hashes: files sharing a size get one; a file that goes loses it.
        let hash = |name: &str| {
            let meta = std::fs::metadata(home.join(name)).unwrap();
            store.hash(&home.join(name), meta.len(), secs(&meta) as u64)
        };
        assert!(hash("docs/notes.txt").is_none(), "its size is its own");
        write(
            "docs/copy.txt",
            "Book the ferry. Renew the domain.\n".as_bytes(),
        );
        aged(&home.join("docs/notes.txt"));
        aged(&home.join("docs/copy.txt"));
        scan(&store, &cfg, &go).unwrap();
        assert_eq!(
            hash("docs/notes.txt").unwrap(),
            hash("docs/copy.txt").unwrap()
        );
        std::fs::remove_file(home.join("docs/copy.txt")).unwrap();

        // A file changes, one goes, one comes.
        std::thread::sleep(Duration::from_millis(1100));
        write("docs/notes.txt", "Book the train instead.\n".as_bytes());
        write("docs/new.rs", b"fn launch() {}\n");
        std::fs::remove_file(d.join("home/docs/budget.md")).unwrap();
        scan(&store, &cfg, &go).unwrap();
        assert_eq!(
            (
                names("ferry"),
                names("train"),
                names("launch"),
                names("fuel")
            ),
            (
                vec![],
                vec!["notes.txt".to_string()],
                vec!["new.rs".to_string()],
                vec![]
            )
        );
        assert_eq!(store.pending.load(Ordering::Relaxed), 0);
        assert_eq!(
            store
                .db
                .lock()
                .unwrap()
                .query_row("SELECT count(*) FROM hashes", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            0,
            "the copy's hash went with it"
        );

        // Deleting the index forgets everything, sizes included, until the next scan.
        store.clear().unwrap();
        assert_eq!((store.texts(), store.size(&home)), (0, None));

        // The store of a newer version is left as it is: refused, not thrown away.
        drop(store);
        let old = Connection::open(d.join("search.db")).unwrap();
        old.execute_batch(
            "INSERT INTO errors VALUES (0, NULL, 'old'); INSERT INTO chunks(file, n, vector) VALUES (1, 0, x'00');",
        )
        .unwrap();
        old.pragma_update(None, "user_version", NAMED + 1)
            .unwrap();
        drop(old);
        let err = Store::open(&d.join("search.db")).err().expect("a newer store is refused");
        assert!(err.to_string().contains("newer Coxswain"), "{err}");
        let newer = Connection::open(d.join("search.db")).unwrap();
        assert_eq!(
            (
                newer.pragma_query_value(None, "user_version", |r| r.get::<_, i32>(0)).unwrap(),
                newer.query_row("SELECT count(*) FROM errors", [], |r| r.get::<_, i64>(0)).unwrap(),
                newer.query_row("SELECT count(*) FROM chunks", [], |r| r.get::<_, i64>(0)).unwrap(),
            ),
            (NAMED + 1, 1, 1),
            "the newer store keeps its version and its rows"
        );

        // The store of an older version is filled afresh.
        newer.pragma_update(None, "user_version", VERSION - 1).unwrap();
        drop(newer);
        let store = Store::open(&d.join("search.db")).unwrap();
        assert_eq!(store.texts(), 0);
        let rows = |t: &str| {
            store
                .db
                .lock()
                .unwrap()
                .query_row(&format!("SELECT count(*) FROM {t}"), [], |r| {
                    r.get::<_, i64>(0)
                })
                .unwrap()
        };
        assert_eq!(
            (rows("errors"), rows("chunks")),
            (0, 0),
            "nothing of the old store stays"
        );
        drop(store);
        std::fs::remove_dir_all(d).unwrap();
    }

    /// Dated a minute back, as a file not just written.
    fn aged(p: &Path) {
        let f = std::fs::File::options().write(true).open(p).unwrap();
        f.set_modified(std::time::SystemTime::now() - Duration::from_secs(60))
            .unwrap();
    }

    /// A folder that cannot be listed for now (a mount that dropped, a refusal) keeps its files'
    /// text and vectors; one that is gone loses them (#965).
    #[test]
    fn store_keeps_a_folder_it_cannot_list() {
        let d = std::env::temp_dir().join(format!("coxswain-store-unlisted-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let (home, mnt) = (d.join("home"), d.join("home/mnt"));
        std::fs::create_dir_all(mnt.join("deep")).unwrap();
        std::fs::write(home.join("plan.txt"), "Orbit at dawn.\n").unwrap();
        std::fs::write(mnt.join("deep/log.txt"), "Ferry at noon.\n").unwrap();
        let cfg = SearchConfig {
            text_roots: vec![home.clone()],
            ..SearchConfig::default()
        };
        let (store, go) = (
            Store::open(&d.join("search.db")).unwrap(),
            AtomicBool::new(false),
        );
        let found = |q: &str| store.search(q, None, 10).total;
        let vectors = || {
            store
                .db
                .lock()
                .unwrap()
                .query_row("SELECT count(*) FROM chunks", [], |r| r.get::<_, i64>(0))
                .unwrap()
        };
        scan(&store, &cfg, &go).unwrap();
        let id: i64 = store
            .db
            .lock()
            .unwrap()
            .query_row(
                "SELECT id FROM files WHERE path = ?1",
                [key(&mnt.join("deep/log.txt")).unwrap()],
                |r| r.get(0),
            )
            .unwrap();
        store.put_vectors(id, &[vec![0u8; 8]]).unwrap();
        assert_eq!((found("ferry"), vectors()), (1, 1));

        // Refused: the folder and the one above it, in turn. Its file keeps text and vector.
        for refused in [mnt.join("deep"), mnt.clone()] {
            REFUSED.lock().unwrap().push(refused.clone());
            scan(&store, &cfg, &go).unwrap();
            REFUSED.lock().unwrap().retain(|p| *p != refused);
            assert_eq!((found("ferry"), vectors()), (1, 1), "{} refused", refused.display());
        }
        assert_eq!(found("orbit"), 1, "the rest is walked as before");

        // Gone for good: its rows go.
        std::fs::remove_dir_all(&mnt).unwrap();
        scan(&store, &cfg, &go).unwrap();
        assert_eq!((found("ferry"), vectors()), (0, 0));
        // Windows lets nobody delete a database that is open.
        drop(store);
        std::fs::remove_dir_all(d).unwrap();
    }

    /// The watcher's changes wait as a set: a path that changes again and again waits once, and
    /// past `WAITING_MAX` paths they make way for a scan (#968).
    #[test]
    fn changes_wait_once_each() {
        let (waiting, over) = (Mutex::new(HashSet::new()), AtomicBool::new(false));
        for _ in 0..1000 {
            wait_for(&waiting, vec![PathBuf::from("a"), PathBuf::from("b")], &over);
        }
        assert_eq!(waiting.lock().unwrap().len(), 2);
        wait_for(&waiting, (0..=WAITING_MAX).map(|n| PathBuf::from(n.to_string())).collect(), &over);
        assert!(waiting.lock().unwrap().is_empty() && over.load(Ordering::Relaxed));
        wait_for(&waiting, vec![PathBuf::from("c")], &over);
        assert!(waiting.lock().unwrap().is_empty(), "the scan to come sees it");
    }

    /// A folder below a root where a disk was mounted, empty now and on its parent's disk (the
    /// disk unplugged, or an encrypted folder not unlocked), keeps its files' text and vectors,
    /// found marked as away (#1010), and they are not read again when it is back; a folder gone
    /// loses them (#983).
    #[test]
    fn store_keeps_an_empty_mount_point() {
        let d = std::env::temp_dir().join(format!("coxswain-store-mount-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let (home, mnt) = (d.join("home"), d.join("home/mnt"));
        std::fs::create_dir_all(mnt.join("deep")).unwrap();
        std::fs::write(home.join("plan.txt"), "Orbit at dawn.\n").unwrap();
        std::fs::write(mnt.join("deep/log.txt"), "Ferry at noon.\n").unwrap();
        let cfg = SearchConfig {
            text_roots: vec![home.clone()],
            ..SearchConfig::default()
        };
        let (store, go) = (
            Store::open(&d.join("search.db")).unwrap(),
            AtomicBool::new(false),
        );
        let found = |q: &str| store.search(q, None, 10).total;
        let log = key(&mnt.join("deep/log.txt")).unwrap();
        // The file's row: whether it has its text and its vectors, and how many vectors.
        let row = || {
            let db = store.db.lock().unwrap();
            let had: Option<(Option<i64>, Option<i64>)> = db
                .query_row("SELECT has_text, embedded FROM files WHERE path = ?1", [&log], |r| {
                    Ok((r.get(0)?, r.get(1)?))
                })
                .ok();
            let vectors: i64 = db
                .query_row("SELECT count(*) FROM chunks", [], |r| r.get(0))
                .unwrap();
            (had, vectors)
        };
        MOUNTED.lock().unwrap().push(mnt.clone());
        scan(&store, &cfg, &go).unwrap();
        assert_eq!(store.mounts(), [key(&mnt).unwrap()].into_iter().collect());
        let id: i64 = store
            .db
            .lock()
            .unwrap()
            .query_row("SELECT id FROM files WHERE path = ?1", [&log], |r| r.get(0))
            .unwrap();
        store.put_vectors(id, &[vec![0u8; 8]]).unwrap();
        let read = row();
        assert_eq!((found("ferry"), read.1), (1, 1));

        // Unplugged: the folder is empty and on its parent's disk. The rows stay, found marked.
        std::fs::rename(mnt.join("deep"), d.join("deep")).unwrap();
        MOUNTED.lock().unwrap().retain(|p| *p != mnt);
        // What a locked encrypted folder or a Finder leaves there is not a file of its own.
        std::fs::write(mnt.join(".DS_Store"), "").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink("/nowhere/README.txt", mnt.join("README.txt")).unwrap();
        for _ in 0..2 {
            scan(&store, &cfg, &go).unwrap();
            assert_eq!(row(), read, "kept while away");
            assert_eq!(found("ferry"), 1, "found while away");
            let hit = store.search("ferry", None, 10).hits.remove(0);
            assert_eq!(hit.away.map(|a| a.label), Some("mnt".to_string()), "marked with its folder");
            assert_eq!(found("orbit"), 1, "the rest is walked as before");
            assert!(store.mounts().contains(&key(&mnt).unwrap()), "still known as a mount");
        }
        // A helper's start knows nothing away: the mark is set before the walk (stopped here
        // at once), and taken off before it once the disk is mounted there again (#1141).
        let marked = || store.search("ferry", None, 10).hits.first().is_some_and(|h| h.away.is_some());
        store.offline.lock().unwrap().clear();
        go.store(true, Ordering::Relaxed);
        scan(&store, &cfg, &go).unwrap();
        assert!(marked(), "marked before the walk");
        MOUNTED.lock().unwrap().push(mnt.clone());
        scan(&store, &cfg, &go).unwrap();
        assert!(!marked(), "unmarked before the walk");
        MOUNTED.lock().unwrap().retain(|p| *p != mnt);
        go.store(false, Ordering::Relaxed);
        scan(&store, &cfg, &go).unwrap();
        assert!(marked());
        // The watcher says the file went: it is away too.
        refresh(
            &store,
            &cfg,
            &mut [mnt.join("deep/log.txt")].into_iter().collect(),
            &mut HashSet::new(),
            &go,
        )
        .unwrap();
        assert_eq!(row(), read, "kept when the watcher saw it go");

        // Back: found again, nothing read or made again.
        std::fs::rename(d.join("deep"), mnt.join("deep")).unwrap();
        std::fs::remove_file(mnt.join(".DS_Store")).unwrap();
        #[cfg(unix)]
        std::fs::remove_file(mnt.join("README.txt")).unwrap();
        MOUNTED.lock().unwrap().push(mnt.clone());
        scan(&store, &cfg, &go).unwrap();
        assert_eq!((row(), found("ferry")), (read, 1));

        // Not a mount any more, and gone: its rows go.
        MOUNTED.lock().unwrap().retain(|p| *p != mnt);
        std::fs::remove_dir_all(&mnt).unwrap();
        scan(&store, &cfg, &go).unwrap();
        assert_eq!(row(), (None, 0));
        assert!(store.mounts().is_empty());
        drop(store);
        std::fs::remove_dir_all(d).unwrap();
    }

    /// A folder that stops being left out but has a part that cannot be listed loses its old
    /// total at once, not at the next scan (#1039).
    #[test]
    fn store_drops_the_total_of_a_folder_read_again_in_part() {
        let d = std::env::temp_dir().join(format!("coxswain-store-total-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let (home, out) = (d.join("home"), d.join("home/notes"));
        std::fs::create_dir_all(out.join("sub")).unwrap();
        std::fs::write(out.join(".nosearch"), "").unwrap();
        std::fs::write(out.join("sub/a.txt"), "Ferry at noon.\n").unwrap();
        let cfg = SearchConfig {
            text_roots: vec![home.clone()],
            ..SearchConfig::default()
        };
        let (store, go) = (
            Store::open(&d.join("search.db")).unwrap(),
            AtomicBool::new(false),
        );
        scan(&store, &cfg, &go).unwrap();
        assert_eq!(store.size(&out).map(|s| s.0), Some((15, 2)), "left out: its total");
        std::fs::remove_file(out.join(".nosearch")).unwrap();
        REFUSED.lock().unwrap().push(out.join("sub"));
        measure(&store, &cfg, &mut [out.clone()].into_iter().collect(), &go).unwrap();
        REFUSED.lock().unwrap().retain(|p| *p != out.join("sub"));
        assert_eq!(
            store.size(&out).map(|s| s.0),
            Some((0, 0)),
            "read again, its unlisted part not counted"
        );
        drop(store);
        std::fs::remove_dir_all(d).unwrap();
    }

    /// A panic in `keep_current`'s loop ends it at once, as the store's error, while the
    /// watcher's changes still come (#1039).
    #[test]
    fn a_panic_in_keep_current_shows_at_once() {
        let d = std::env::temp_dir().join(format!("coxswain-store-panic-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let store = Store::open(&d.join("search.db")).unwrap();
        PANIC_IN_LOOP.lock().unwrap().push(store.path.clone());
        let (tx, rx) = std::sync::mpsc::channel();
        let (go, ended) = (AtomicBool::new(false), AtomicBool::new(false));
        let mut alone = false;
        std::thread::scope(|s| {
            s.spawn(|| {
                // Its own folder, should the panic not come: never the real home.
                let cfg = SearchConfig {
                    text_roots: vec![d.clone()],
                    ..SearchConfig::default()
                };
                keep_current(&store, &cfg, &go, Some(rx));
                ended.store(true, Ordering::Relaxed);
            });
            let limit = Instant::now() + crate::test_limit(Duration::from_secs(10));
            while !ended.load(Ordering::Relaxed) && Instant::now() < limit {
                std::thread::sleep(Duration::from_millis(20));
            }
            alone = ended.load(Ordering::Relaxed);
            // Stop it either way, so a failure does not hang the test.
            go.store(true, Ordering::Relaxed);
        });
        PANIC_IN_LOOP.lock().unwrap().retain(|p| *p != store.path);
        drop(tx);
        assert!(alone, "ended without being stopped");
        assert!(
            store.error.lock().unwrap().as_deref().is_some_and(|e| e.contains("a test's panic")),
            "{:?}",
            store.error.lock().unwrap()
        );
        drop(store);
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn store_leaves_files_only_in_the_cloud_there() {
        let d = std::env::temp_dir().join(format!("coxswain-store-cloud-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let home = d.join("home");
        std::fs::create_dir_all(home.join("OneDrive")).unwrap();
        let (plan, copy) = (
            home.join("OneDrive/plan.txt"),
            home.join("OneDrive/copy.txt"),
        );
        std::fs::write(&plan, "Orbit at dawn, land by noon.\n").unwrap();
        std::fs::write(&copy, "Orbit at dawn, land by noon.\n").unwrap();
        // Hashes are kept only for files whose date is a few seconds old (`dupes::settled`).
        aged(&plan);
        aged(&copy);
        let cfg = SearchConfig {
            text_roots: vec![home.clone()],
            ..SearchConfig::default()
        };
        let (store, go) = (
            Store::open(&d.join("search.db")).unwrap(),
            AtomicBool::new(false),
        );
        let found = |q: &str| store.search(q, None, 10).total;
        let hashes = || {
            store
                .db
                .lock()
                .unwrap()
                .query_row("SELECT count(*) FROM hashes", [], |r| r.get::<_, i64>(0))
                .unwrap()
        };
        let id = || {
            store
                .db
                .lock()
                .unwrap()
                .query_row(
                    "SELECT id FROM files WHERE path = ?1",
                    [key(&plan).unwrap()],
                    |r| r.get::<_, i64>(0),
                )
                .unwrap()
        };
        let vectors = || {
            store
                .db
                .lock()
                .unwrap()
                .query_row("SELECT count(*) FROM chunks", [], |r| r.get::<_, i64>(0))
                .unwrap()
        };

        // Kept on the device: read, hashed, given vectors like any file.
        scan(&store, &cfg, &go).unwrap();
        assert_eq!((found("orbit"), hashes()), (2, 2));
        store.put_vectors(id(), &[vec![0u8; 8]]).unwrap();
        assert_eq!(vectors(), 1);

        // "Free up space": both go back to the cloud. Their text, vectors and hashes go; their
        // names and sizes stay.
        crate::cloud::pretend(&plan, true);
        crate::cloud::pretend(&copy, true);
        scan(&store, &cfg, &go).unwrap();
        assert_eq!((found("orbit"), hashes(), vectors()), (0, 0, 0));
        assert_eq!(
            store.size(&home).map(|s| s.0),
            Some(crate::fs::dir_size(&home))
        );
        assert_eq!(
            store.clouds(),
            [("OneDrive".to_string(), home.join("OneDrive"))]
        );
        assert!(
            crate::extract::text_of(&plan, 30, 1 << 20).is_none(),
            "never read"
        );
        assert!(store.unhashed().unwrap().is_none(), "never hashed");

        // Downloaded again (opened, or kept on this device): read at the next scan.
        crate::cloud::pretend(&plan, false);
        scan(&store, &cfg, &go).unwrap();
        assert_eq!(found("orbit"), 1);
        crate::cloud::pretend(&copy, false);
        // Windows lets nobody delete a database that is open.
        drop(store);
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    /// A Mercurial repository's commits are found too, each opening as its history folder.
    fn store_keeps_the_history_of_mercurial() {
        if !crate::user_menu::installed("hg") {
            return;
        }
        let home = std::env::temp_dir().join(format!("coxswain-store-hg-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).unwrap();
        let hg = |args: &[&str]| {
            let ok = std::process::Command::new("hg")
                .current_dir(&home)
                .args(args)
                .env("HGRCPATH", "")
                .env("HGUSER", "Ada <ada@example.org>")
                .stdout(std::process::Stdio::null())
                .status()
                .unwrap();
            assert!(ok.success(), "hg {args:?}");
        };
        hg(&["init"]);
        std::fs::write(home.join("engine.rs"), "fn main() {}\n").unwrap();
        hg(&["add"]);
        hg(&["commit", "-m", "Tune the rocket engine", "-d", "1700000000 0"]);
        let cfg = SearchConfig {
            text_roots: vec![home.clone()],
            ..SearchConfig::default()
        };
        let db = home.with_extension("db");
        let (store, go) = (Store::open(&db).unwrap(), AtomicBool::new(false));
        scan(&store, &cfg, &go).unwrap();
        let found = store.search("rocket", None, 10).hits;
        assert_eq!(found.len(), 1);
        let at = crate::history::split(&found[0].path).expect("a commit's history folder");
        assert_eq!(at.target, home);
        assert!(crate::history::show(&home, at.commit.as_deref().unwrap()).is_ok());
        assert_eq!(store.search("engine.rs", None, 10).hits.len(), 1, "by a path it changed");
        drop(store);
        let _ = std::fs::remove_file(&db);
        std::fs::remove_dir_all(home).unwrap();
    }

    /// Forget forgets which commits were read: a repository whose HEAD has not moved has its
    /// commits found again after the next scan (#1818).
    #[test]
    fn store_reads_the_commits_again_after_forget() {
        use crate::history::tests::{add, commit_as, repo};
        let Some(home) = repo("forget") else { return };
        std::fs::write(home.join("engine.rs"), "fn main() {}\n").unwrap();
        add(&home);
        commit_as(&home, "Ada", 1_700_000_000, "Tune the rocket engine");
        let cfg = SearchConfig { text_roots: vec![home.clone()], commit_changes: true, ..SearchConfig::default() };
        let db = home.with_extension("db");
        let (store, go) = (Store::open(&db).unwrap(), AtomicBool::new(false));
        scan(&store, &cfg, &go).unwrap();
        assert_eq!(store.search("rocket", None, 10).hits.len(), 1);
        store.clear().unwrap();
        let kept: i64 = store.db.lock().unwrap().query_row("SELECT count(*) FROM meta WHERE key GLOB 'history:*' OR key GLOB 'history_names:*' OR key GLOB 'changes:*'", [], |r| r.get(0)).unwrap();
        assert_eq!(kept, 0, "which commits were read is forgotten too");
        // As the service's loop does before each scan.
        store.cleared.store(false, Ordering::SeqCst);
        scan(&store, &cfg, &go).unwrap();
        assert_eq!(store.search("rocket", None, 10).hits.len(), 1, "the commit is found again");
        let changes: i64 = store.db.lock().unwrap().query_row("SELECT count(*) FROM files WHERE has_text = 2", [], |r| r.get(0)).unwrap();
        assert!(changes > 0, "and the text of its changes");
        drop(store);
        let _ = std::fs::remove_file(&db);
        std::fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn store_keeps_the_history_of_repositories() {
        use crate::history::tests::{add, commit_as, repo};
        let Some(home) = repo("store") else { return };
        std::fs::write(home.join("engine.rs"), "fn main() {}\n").unwrap();
        add(&home);
        commit_as(&home, "Ada", 1_700_000_000, "Tune the rocket engine");
        let cfg = SearchConfig {
            text_roots: vec![home.clone()],
            ..SearchConfig::default()
        };
        let db = home.with_extension("db");
        let (store, go) = (Store::open(&db).unwrap(), AtomicBool::new(false));
        scan(&store, &cfg, &go).unwrap();
        let hits = |q: &str| store.search(q, None, 10).hits;
        let found = hits("rocket");
        assert_eq!(found.len(), 1);
        let at = crate::history::split(&found[0].path).expect("a commit's history folder");
        assert_eq!(
            (at.target.as_path(), at.commit.as_ref().map(String::len)),
            (home.as_path(), Some(12))
        );
        assert!(
            found[0].snippet.as_deref().unwrap().starts_with("commit "),
            "{:?}",
            found[0].snippet
        );
        assert!(found[0].snippet.as_deref().unwrap().contains("· Ada ·"));
        assert_eq!(hits("Ada").len(), 1, "by its author");
        assert_eq!(hits("engine.rs").len(), 1, "by a path it changed");
        assert_eq!(
            store.size(&home).map(|s| s.0),
            Some(crate::fs::dir_size(&home)),
            "commits are no files in sizes"
        );

        // HEAD moves on: only the new commit is added, the old one stays.
        std::fs::write(home.join("engine.rs"), "fn main() { valve(); }\n").unwrap();
        commit_as(&home, "Bob", 1_700_100_000, "Fix the fuel valve");
        scan(&store, &cfg, &go).unwrap();
        assert_eq!((hits("fuel").len(), hits("rocket").len()), (1, 1));
        let rows = || {
            store
                .db
                .lock()
                .unwrap()
                .query_row(
                    "SELECT count(*) FROM files WHERE path LIKE 'git:%'",
                    [],
                    |r| r.get::<_, i64>(0),
                )
                .unwrap()
        };
        assert_eq!(rows(), 2);
        scan(&store, &cfg, &go).unwrap();
        assert_eq!(rows(), 2, "nothing new: nothing read again");

        // Turned off, its commits go.
        scan(
            &store,
            &SearchConfig {
                history: false,
                ..cfg.clone()
            },
            &go,
        )
        .unwrap();
        assert_eq!((rows(), hits("fuel").len()), (0, 0));

        // The text of the changes, turned on: found by a word only the diff has; no vectors.
        let on = SearchConfig { commit_changes: true, ..cfg.clone() };
        scan(&store, &on, &go).unwrap();
        let found = hits("valve");
        assert!(found.iter().any(|h| h.snippet.as_deref().is_some_and(|s| s.contains("changes"))), "{found:?}");
        assert!(found.iter().filter(|h| crate::history::is_history(&h.path)).all(|h| crate::history::split(&h.path).is_some_and(|at| at.commit.is_some() && at.inner.is_empty())), "a change goes to its commit: {:?}", found.iter().map(|h| h.path.clone()).collect::<Vec<_>>());
        let changed = |store: &Store| store.db.lock().unwrap().query_row("SELECT count(*) FROM files WHERE has_text = 2", [], |r| r.get::<_, i64>(0)).unwrap();
        assert_eq!(changed(&store), 2);
        assert_eq!(rows(), 4, "two commits and their changes");
        scan(&store, &on, &go).unwrap();
        assert_eq!(changed(&store), 2, "nothing new: nothing read again");
        // Off again: they go before the walk, and the room is said.
        scan(&store, &cfg, &go).unwrap();
        assert_eq!((changed(&store), rows()), (0, 2));
        assert!(store.changes_freed().is_some());
        // For one repository's folder alone.
        let one = SearchConfig { commit_changes_in: vec![home.clone()], ..cfg.clone() };
        scan(&store, &one, &go).unwrap();
        assert_eq!(changed(&store), 2);
        drop(store);
        std::fs::remove_dir_all(home).unwrap();
        for end in ["db", "db-wal", "db-shm"] {
            let _ = std::fs::remove_file(db.with_extension(end));
        }
    }

    #[test]
    fn taking_out_the_changes_of_commits_gives_the_room_back() {
        // A store made now gives back pages as it goes; one from before is vacuumed whole once.
        for old in [false, true] {
            let d = std::env::temp_dir().join(format!("coxswain-store-changes-{old}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&d);
            std::fs::create_dir_all(&d).unwrap();
            if old {
                Connection::open(d.join("search.db")).unwrap().execute_batch("PRAGMA auto_vacuum = NONE; CREATE TABLE before(a);").unwrap();
            }
            let store = Store::open(&d.join("search.db")).unwrap();
            let root = d.join("repo");
            let commits: Vec<(String, u64, String)> = (0..40).map(|i| (format!("{:012x}{:028x}", i + 1, 0), 1_700_000_000 + i, format!("commit {i}"))).collect();
            store.put_commits(&root, &commits, HISTORY_MAX).unwrap();
            // Text that does not compress into a few pages: every line its own words.
            let diff = |i: u64| (0..1500).map(|n| format!("+ line {n} of change {i} word{}x{}\n", n * 7919 % 10007, i * 31)).collect::<String>();
            let rows: Vec<(String, u64, String)> = commits.iter().map(|(h, t, _)| (h.clone(), *t, diff(*t))).collect();
            store.put_changes(&root, &rows).unwrap();
            let n: i64 = store.db.lock().unwrap().query_row("SELECT count(*) FROM files WHERE has_text = 2", [], |r| r.get(0)).unwrap();
            assert_eq!(n, 40);
            store.db.lock().unwrap().execute("INSERT INTO meta(key, value) VALUES (?1, 'x')", [format!("changes:{}", key(&root).unwrap())]).unwrap();
            store.db.lock().unwrap().execute_batch("PRAGMA wal_checkpoint(TRUNCATE);").unwrap();
            let before = store.bytes();
            let freed = drop_changes(&store, &SearchConfig::default()).unwrap().expect("they were kept");
            assert!(freed > before / 2, "{freed} of {before}");
            assert_eq!(store.bytes(), before - freed);
            assert_eq!(store.changes_freed().map(|f| f.0), Some(freed));
            // The commits stay.
            assert_eq!(store.db.lock().unwrap().query_row("SELECT count(*) FROM files WHERE has_text = 1", [], |r| r.get::<_, i64>(0)).unwrap(), 40);
            assert_eq!(drop_changes(&store, &SearchConfig::default()).unwrap(), None, "nothing left to take out");
            assert_eq!(store.db.lock().unwrap().pragma_query_value(None, "auto_vacuum", |r| r.get::<_, i32>(0)).unwrap(), 2);
            drop(store);
            let _ = std::fs::remove_dir_all(&d);
        }
    }

    #[test]
    fn store_follows_the_watcher() {
        let d = std::env::temp_dir().join(format!("coxswain-store-watch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let home = d.join("home");
        for sub in ["docs", "node_modules"] {
            std::fs::create_dir_all(home.join(sub)).unwrap();
        }
        let write = |name: &str, text: &[u8]| std::fs::write(home.join(name), text).unwrap();
        write("docs/plan.txt", b"launch window in march\n");
        write("node_modules/a.js", b"x");
        let cfg = SearchConfig {
            text_roots: vec![home.clone()],
            ..SearchConfig::default()
        };
        let (store, go) = (
            Store::open(&d.join("search.db")).unwrap(),
            AtomicBool::new(false),
        );
        scan(&store, &cfg, &go).unwrap();
        let names = |q: &str| {
            store
                .search(q, None, 10)
                .hits
                .iter()
                .map(|h| h.path.file_name().unwrap().to_string_lossy().into_owned())
                .collect::<Vec<_>>()
        };
        let size = |p: &Path| store.size(p).map(|s| s.0);
        let mut later = HashSet::new();
        let saw = |paths: &[PathBuf], later: &mut HashSet<PathBuf>| {
            refresh(
                &store,
                &cfg,
                &mut paths.iter().cloned().collect(),
                later,
                &go,
            )
            .unwrap()
        };

        // A file comes, one goes, a folder is moved in.
        write("docs/budget.txt", b"fuel for march\n");
        std::fs::remove_file(home.join("docs/plan.txt")).unwrap();
        std::fs::create_dir_all(d.join("elsewhere/deep")).unwrap();
        std::fs::write(d.join("elsewhere/deep/orbit.txt"), b"orbit\n").unwrap();
        std::fs::rename(d.join("elsewhere"), home.join("moved")).unwrap();
        saw(
            &[
                home.join("docs/budget.txt"),
                home.join("docs/plan.txt"),
                home.join("moved"),
            ],
            &mut later,
        );
        assert_eq!(
            (names("march"), names("orbit")),
            (
                vec!["budget.txt".to_string()],
                vec!["orbit.txt".to_string()]
            )
        );
        assert_eq!(size(&home), Some(crate::fs::dir_size(&home)));
        assert!(later.is_empty());

        // Inside a folder left out, and a folder that becomes one: measured later.
        write("node_modules/b.js", b"yy");
        write("moved/.nosearch", b"");
        saw(
            &[home.join("node_modules/b.js"), home.join("moved/.nosearch")],
            &mut later,
        );
        assert_eq!(
            later,
            [home.join("node_modules"), home.join("moved")]
                .into_iter()
                .collect()
        );
        measure(&store, &cfg, &mut later, &go).unwrap();
        assert_eq!(size(&home.join("node_modules")), Some((3, 2)));
        assert_eq!(names("orbit"), [""; 0], "a .nosearch folder loses its text");
        assert_eq!(size(&home), Some(crate::fs::dir_size(&home)));

        // A folder removed.
        std::fs::remove_dir_all(home.join("docs")).unwrap();
        saw(&[home.join("docs")], &mut later);
        assert_eq!(names("fuel"), [""; 0]);
        assert_eq!(size(&home), Some(crate::fs::dir_size(&home)));
        drop(store);
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn store_leaves_out_archives_in_caches() {
        let roots = [PathBuf::from("/h"), PathBuf::from("/w/target/keep")];
        for (path, cached) in [
            ("/h/p/a.zip", false),
            ("/h/p/node_modules/x/a.zip", true),
            ("/h/.cargo/registry/a.tar.gz", true),
            ("/h/target.zip", false),
            ("/w/target/keep/a.zip", false),
            ("/elsewhere/target/a.zip", false),
        ] {
            assert_eq!(in_cache(Path::new(path), &roots), cached, "{path}");
        }
        let cache = crate::dirs::cache_dir().unwrap();
        assert!(
            in_cache(&cache.join("a.zip"), std::slice::from_ref(&cache)),
            "a folder read that is one"
        );
    }

    /// A store made with the archive reader before 2.35 reads every file inside its archives
    /// once more, and lists its archives again (an archive inside one is new to the list), and
    /// nothing else; a store a newer reader made is left as it is.
    #[test]
    fn store_made_with_the_old_archive_reader_reads_its_archives_again_and_nothing_else() {
        let d = std::env::temp_dir().join(format!("coxswain-store-archive-reader-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let (home, src) = (d.join("home"), d.join("src"));
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(src.join("notes.txt"), "the launch window opens in march").unwrap();
        let inner = d.join("inner.zip");
        crate::archive::create(&inner, &[src.join("notes.txt")]).unwrap();
        let outer = home.join("outer.zip");
        crate::archive::create(&outer, &[src.join("notes.txt"), inner.clone()]).unwrap();
        std::fs::write(home.join("plain.txt"), "a note on disk").unwrap();
        let cfg = SearchConfig { text_roots: vec![home.clone()], ..SearchConfig::default() };
        let (store, go) = (Store::open(&d.join("search.db")).unwrap(), AtomicBool::new(false));
        scan(&store, &cfg, &go).unwrap();
        let entry = outer.join("notes.txt").to_string_lossy().into_owned();
        let nested = outer.join("inner.zip").join("notes.txt").to_string_lossy().into_owned();
        let plain = home.join("plain.txt").to_string_lossy().into_owned();
        let has_text = |p: &str| -> Option<i64> {
            store.db.lock().unwrap().query_row("SELECT has_text FROM files WHERE path = ?1", [p], |r| r.get(0)).ok()
        };
        assert_eq!((has_text(&entry), has_text(&nested), has_text(&plain)), (Some(1), Some(1), Some(1)));
        // As the old reader left it: no archive inside an archive, no tag; and a mark that
        // shows whether a file was read again (no text, which only a reading puts right).
        let as_before = |tag: Option<&str>| {
            let db = store.db.lock().unwrap();
            db.execute("DELETE FROM files WHERE path LIKE ?1", [format!("{}{}%", outer.join("inner.zip").to_string_lossy(), std::path::MAIN_SEPARATOR)]).unwrap();
            db.execute("UPDATE files SET has_text = 0 WHERE path IN (?1, ?2)", [&entry, &plain]).unwrap();
            match tag {
                Some(t) => db.execute("INSERT OR REPLACE INTO meta(key, value) VALUES ('readers.archive', ?1)", [t]).unwrap(),
                None => db.execute("DELETE FROM meta WHERE key = 'readers.archive'", []).unwrap(),
            };
        };
        as_before(None);
        scan(&store, &cfg, &go).unwrap();
        assert_eq!(has_text(&entry), Some(1), "the file inside the archive is read again");
        assert_eq!(has_text(&nested), Some(1), "the archive is listed again: the one inside it is looked into");
        assert_eq!(has_text(&plain), Some(0), "a file on disk is not read again");
        // Once: the next scan reads nothing again.
        as_before(Some("1"));
        scan(&store, &cfg, &go).unwrap();
        assert_eq!((has_text(&entry), has_text(&nested)), (Some(0), None), "read once, not every scan");
        // A newer reader's store: an older one leaves it be.
        as_before(Some("2"));
        scan(&store, &cfg, &go).unwrap();
        assert_eq!((has_text(&entry), has_text(&nested)), (Some(0), None), "a newer reader's work stays");
        drop(store);
        std::fs::remove_dir_all(d).unwrap();
    }

    /// Archives inside an archive are looked into, three deep: their files are known and their
    /// text found, named through them; one deeper is found by its own name only.
    #[test]
    fn store_reads_archives_inside_archives() {
        let d = std::env::temp_dir().join(format!("coxswain-store-nested-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let (home, src) = (d.join("home"), d.join("src"));
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(src.join("notes")).unwrap();
        std::fs::write(src.join("notes/deep.log"), "a stratospheric balloon rose over the lake").unwrap();
        std::fs::write(src.join("doc.txt"), "the subterranean river ran cold").unwrap();
        std::fs::write(src.join("bottom.txt"), "an abyssal note no one reads").unwrap();
        let tgz = d.join("nest-notes.tar.gz");
        crate::archive::create(&tgz, &[src.join("notes")]).unwrap();
        // Four deep: outer.zip / nest-inner.zip / nest-l2.zip / nest-l3.zip / nest-l4.zip / bottom.txt.
        let l4 = d.join("nest-l4.zip");
        crate::archive::create(&l4, &[src.join("bottom.txt")]).unwrap();
        let l3 = d.join("nest-l3.zip");
        crate::archive::create(&l3, std::slice::from_ref(&l4)).unwrap();
        let l2 = d.join("nest-l2.zip");
        crate::archive::create(&l2, std::slice::from_ref(&l3)).unwrap();
        let inner = d.join("nest-inner.zip");
        crate::archive::create(&inner, &[src.join("doc.txt"), l2.clone()]).unwrap();
        let outer = home.join("outer.zip");
        crate::archive::create(&outer, &[tgz.clone(), inner.clone()]).unwrap();
        let cfg = SearchConfig { text_roots: vec![home.clone()], ..SearchConfig::default() };
        let (store, go) = (Store::open(&d.join("search.db")).unwrap(), AtomicBool::new(false));
        scan(&store, &cfg, &go).unwrap();
        let paths = |q: &str| store.search(q, None, 10).hits.into_iter().map(|h| h.path).collect::<Vec<_>>();
        assert_eq!(paths("stratospheric"), [outer.join("nest-notes.tar.gz").join("notes").join("deep.log")]);
        assert_eq!(paths("subterranean"), [outer.join("nest-inner.zip").join("doc.txt")]);
        assert_eq!(paths("abyssal"), Vec::<PathBuf>::new(), "four deep: not looked into");
        let known = |p: &Path| {
            store.db.lock().unwrap().query_row("SELECT count(*) FROM files WHERE path = ?1", [p.to_string_lossy()], |r| r.get::<_, i64>(0)).unwrap()
        };
        let deep = outer.join("nest-inner.zip").join("nest-l2.zip").join("nest-l3.zip");
        assert_eq!(known(&deep.join("nest-l4.zip")), 1, "in the third: found by name");
        assert_eq!(known(&deep.join("nest-l4.zip").join("bottom.txt")), 0, "the fourth is not looked into");
        // No copy of these archives is left behind (other tests' copies come and go there).
        let ours = ["nest-notes.tar.gz", "nest-inner.zip", "nest-l2.zip", "nest-l3.zip", "nest-l4.zip"];
        assert_eq!(crate::archive::tests::copies_named(&["search-nested"], &ours), (0, 0), "a copy left in the cache");
        drop(store);
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn store_reads_the_files_of_a_container_image() {
        let d = std::env::temp_dir().join(format!("coxswain-store-image-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let home = d.join("home");
        std::fs::create_dir_all(&home).unwrap();
        use crate::container_image::tests::{docker_tar, tar_of};
        // A hard link: the same bytes under two names, each found by its text.
        let low = tar_of(&[("app/", b""), ("app/readme.txt", b"the payload manifest"), ("app/old.txt", b"obsolete gizmo"), ("app/copy.txt => app/readme.txt", b"")]);
        // Gzip-packed: a whiteout takes the old file away.
        let high = tar_of(&[("app/.wh.old.txt", b""), ("app/new.txt", b"fresh widget")]);
        let img = home.join("demo-image.tar");
        std::fs::write(&img, docker_tar(&[low, high])).unwrap();
        let cfg = SearchConfig { text_roots: vec![home.clone()], ..SearchConfig::default() };
        let (store, go) = (Store::open(&d.join("search.db")).unwrap(), AtomicBool::new(false));
        scan(&store, &cfg, &go).unwrap();
        let paths = |q: &str| store.search(q, None, 10).hits.into_iter().map(|h| h.path).collect::<Vec<_>>();
        let mut both = paths("payload");
        both.sort();
        assert_eq!(both, [img.join("app").join("copy.txt"), img.join("app").join("readme.txt")]);
        assert_eq!(paths("widget"), [img.join("app").join("new.txt")]);
        assert_eq!(paths("gizmo"), Vec::<PathBuf>::new(), "taken away by a later layer");
        assert_eq!(paths("RepoTags"), Vec::<PathBuf>::new(), "never the image's own blobs");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// An OCI image layout folder is looked into from its `index.json`, as an image tar is.
    #[test]
    fn store_reads_the_files_of_an_oci_layout_folder() {
        let d = std::env::temp_dir().join(format!("coxswain-store-oci-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let layout = d.join("home").join("demo-oci");
        use crate::container_image::tests::{oci_dir, tar_of};
        oci_dir(&layout, &[tar_of(&[("srv/", b""), ("srv/motd.txt", b"welcome aboard the spaceship")])]);
        let cfg = SearchConfig { text_roots: vec![d.join("home")], ..SearchConfig::default() };
        let (store, go) = (Store::open(&d.join("search.db")).unwrap(), AtomicBool::new(false));
        scan(&store, &cfg, &go).unwrap();
        let hits = store.search("spaceship", None, 10).hits.into_iter().map(|h| h.path).collect::<Vec<_>>();
        assert_eq!(hits, [layout.join("index.json").join("srv").join("motd.txt")]);
        // As a store made before layouts were looked into left it: listed again, once.
        {
            let db = store.db.lock().unwrap();
            db.execute("DELETE FROM files WHERE inside IS NOT NULL", []).unwrap();
            db.execute("DELETE FROM meta WHERE key = 'readers.image'", []).unwrap();
        }
        scan(&store, &cfg, &go).unwrap();
        assert_eq!(store.search("spaceship", None, 10).hits.len(), 1, "a known layout listed again");
        drop(store);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// An image tar too large to unpack for a listing is listed once it was opened (its tree
    /// kept), though the file did not change; one away when the image reader's redo ran is
    /// listed again once it is back, and the redo's tag is written meanwhile.
    #[test]
    fn a_large_image_opened_later_and_one_that_was_away_are_listed() {
        let d = std::env::temp_dir().join(format!("coxswain-store-image-wait-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let home = d.join("home");
        std::fs::create_dir_all(&home).unwrap();
        use crate::container_image::tests::{docker_tar, tar_of};
        let img = home.join("big-image.tar");
        std::fs::write(&img, docker_tar(&[tar_of(&[("app/", b""), ("app/readme.txt", b"the hidden treasure map")])])).unwrap();
        // Past the size listed without opening: zeros after a tar's end are no entries.
        std::fs::OpenOptions::new().write(true).open(&img).unwrap().set_len(crate::archive::SEARCH_UNPACK + 1).unwrap();
        let cfg = SearchConfig { text_roots: vec![home.clone()], ..SearchConfig::default() };
        let (store, go) = (Store::open(&d.join("search.db")).unwrap(), AtomicBool::new(false));
        scan(&store, &cfg, &go).unwrap();
        let found = || store.search("treasure", None, 10).hits.len();
        assert_eq!(found(), 0, "not listed before it was opened");
        crate::container_image::tree(&img).unwrap();
        scan(&store, &cfg, &go).unwrap();
        assert_eq!(found(), 1, "listed once opened");
        // The image reader's redo while the image is away (its disk unplugged).
        let away = home.join("elsewhere.bin");
        std::fs::rename(&img, &away).unwrap();
        let path = img.to_string_lossy().into_owned();
        let meta = |k: &str| -> Option<String> {
            store.db.lock().unwrap().query_row("SELECT value FROM meta WHERE key = ?1", [k], |r| r.get(0)).ok()
        };
        let modified = || -> i64 {
            store.db.lock().unwrap().query_row("SELECT modified FROM files WHERE path = ?1", [&path], |r| r.get(0)).unwrap()
        };
        store.db.lock().unwrap().execute("DELETE FROM meta WHERE key = 'readers.image'", []).unwrap();
        store.image_reader_changed("readers.image", "1", true).unwrap();
        assert_eq!(meta("readers.image").as_deref(), Some("1"));
        assert_eq!(meta(&format!("waiting:{path}")).as_deref(), Some("image"));
        store.waiting_ready(true).unwrap();
        assert_ne!(modified(), -1, "still away: waits on");
        std::fs::rename(&away, &img).unwrap();
        store.waiting_ready(true).unwrap();
        assert_eq!(modified(), -1, "back: the next walk lists it again");
        assert_eq!(meta(&format!("waiting:{path}")), None);
        drop(store);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A store made before a `.tar.gz` of many gzip members was read whole (#1812) lists each
    /// `.tar.gz` once more, and no other archive.
    #[test]
    fn store_made_before_the_gzip_fix_lists_its_tar_gz_again_and_nothing_else() {
        let d = std::env::temp_dir().join(format!("coxswain-store-gzip-tar-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let (home, src) = (d.join("home"), d.join("src"));
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(src.join("notes.txt"), "the launch window opens in march").unwrap();
        let (gz, tar) = (home.join("packed.tar.gz"), home.join("plain.tar"));
        crate::archive::create(&gz, &[src.join("notes.txt")]).unwrap();
        crate::archive::create(&tar, &[src.join("notes.txt")]).unwrap();
        let cfg = SearchConfig { text_roots: vec![home.clone()], ..SearchConfig::default() };
        let (store, go) = (Store::open(&d.join("search.db")).unwrap(), AtomicBool::new(false));
        scan(&store, &cfg, &go).unwrap();
        let s = |p: PathBuf| p.to_string_lossy().into_owned();
        let (in_gz, in_tar) = (s(gz.join("notes.txt")), s(tar.join("notes.txt")));
        let has_text = |p: &str| -> Option<i64> {
            store.db.lock().unwrap().query_row("SELECT has_text FROM files WHERE path = ?1", [p], |r| r.get(0)).ok()
        };
        assert_eq!((has_text(&in_gz), has_text(&in_tar)), (Some(1), Some(1)));
        // As a short list left it: a member missing from each, and no tag.
        let as_before = |tag: Option<&str>| {
            let db = store.db.lock().unwrap();
            for p in [&in_gz, &in_tar] {
                db.execute("DELETE FROM files WHERE path = ?1", [p]).unwrap();
            }
            match tag {
                Some(t) => db.execute("INSERT OR REPLACE INTO meta(key, value) VALUES ('readers.gzip-tar', ?1)", [t]).unwrap(),
                None => db.execute("DELETE FROM meta WHERE key = 'readers.gzip-tar'", []).unwrap(),
            };
        };
        as_before(None);
        scan(&store, &cfg, &go).unwrap();
        assert_eq!(has_text(&in_gz), Some(1), "the .tar.gz is listed again");
        assert_eq!(has_text(&in_tar), None, "a plain tar is not");
        as_before(Some("1"));
        scan(&store, &cfg, &go).unwrap();
        assert_eq!(has_text(&in_gz), None, "listed once, not every scan");
        drop(store);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A store made before search looked into container images lists its image tars once
    /// more, so the files of their layers are found, and redoes nothing else; a store a newer
    /// reader made is left as it is.
    #[test]
    fn store_made_with_the_old_image_reader_lists_its_images_again_and_nothing_else() {
        let d = std::env::temp_dir().join(format!("coxswain-store-image-reader-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let (home, src) = (d.join("home"), d.join("src"));
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&src).unwrap();
        use crate::container_image::tests::{docker_tar, tar_of};
        let img = home.join("demo-image.tar");
        std::fs::write(&img, docker_tar(&[tar_of(&[("app/", b""), ("app/readme.txt", b"the payload manifest")])])).unwrap();
        std::fs::write(src.join("notes.txt"), "the launch window opens in march").unwrap();
        let tar = home.join("plain.tar");
        crate::archive::create(&tar, &[src.join("notes.txt")]).unwrap();
        std::fs::write(home.join("plain.txt"), "a note on disk").unwrap();
        let cfg = SearchConfig { text_roots: vec![home.clone()], ..SearchConfig::default() };
        let (store, go) = (Store::open(&d.join("search.db")).unwrap(), AtomicBool::new(false));
        scan(&store, &cfg, &go).unwrap();
        let s = |p: PathBuf| p.to_string_lossy().into_owned();
        let (inner, member, plain) = (s(img.join("app").join("readme.txt")), s(tar.join("notes.txt")), s(home.join("plain.txt")));
        let has_text = |p: &str| -> Option<i64> {
            store.db.lock().unwrap().query_row("SELECT has_text FROM files WHERE path = ?1", [p], |r| r.get(0)).ok()
        };
        assert_eq!((has_text(&inner), has_text(&member), has_text(&plain)), (Some(1), Some(1), Some(1)));
        // As the old reader left it: nothing known inside the image, no tag; and marks that show
        // whether the plain tar was listed again (its member gone) or a file read again (no text).
        let as_before = |tag: Option<&str>| {
            let db = store.db.lock().unwrap();
            db.execute("DELETE FROM files WHERE path LIKE ?1", [format!("{}{}%", img.to_string_lossy(), std::path::MAIN_SEPARATOR)]).unwrap();
            db.execute("DELETE FROM files WHERE path = ?1", [&member]).unwrap();
            db.execute("UPDATE files SET has_text = 0 WHERE path = ?1", [&plain]).unwrap();
            match tag {
                Some(t) => db.execute("INSERT OR REPLACE INTO meta(key, value) VALUES ('readers.image', ?1)", [t]).unwrap(),
                None => db.execute("DELETE FROM meta WHERE key = 'readers.image'", []).unwrap(),
            };
        };
        as_before(None);
        scan(&store, &cfg, &go).unwrap();
        assert_eq!(has_text(&inner), Some(1), "the image is listed again: its files are read");
        assert_eq!(has_text(&member), None, "a plain tar is not listed again");
        assert_eq!(has_text(&plain), Some(0), "a file on disk is not read again");
        // Once: the next scan lists nothing again.
        as_before(Some("2"));
        scan(&store, &cfg, &go).unwrap();
        assert_eq!(has_text(&inner), None, "listed once, not every scan");
        // A newer reader's store: an older one leaves it be.
        as_before(Some("3"));
        scan(&store, &cfg, &go).unwrap();
        assert_eq!(has_text(&inner), None, "a newer reader's work stays");
        drop(store);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn store_reads_inside_archives_and_follows_their_changes() {
        let d = std::env::temp_dir().join(format!("coxswain-store-arc-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let (home, src) = (d.join("home"), d.join("src"));
        std::fs::create_dir_all(&home).unwrap();
        for (f, text) in [
            ("docs/plan.txt", "launch window in march"),
            ("docs/notes.md", "# Fuel\n\nTanks refilled twice."),
            ("budget.txt", "the orbit budget"),
            ("big.html", "<p>colossal words that go on and on and on</p>"),
            ("long.log", "voluminous lines of a log that go on and on"),
        ] {
            std::fs::create_dir_all(src.join(f).parent().unwrap()).unwrap();
            std::fs::write(src.join(f), text).unwrap();
        }
        let (zip, tgz) = (home.join("website.zip"), home.join("site.tar.gz"));
        crate::archive::create(&zip, &[src.join("docs")]).unwrap();
        crate::archive::create(&tgz, &[src.join("big.html"), src.join("long.log")]).unwrap();
        // A zip whose file is locked: its name is seen, its text is never read.
        let locked = home.join("locked.zip");
        let mut w = zip::ZipWriter::new(std::fs::File::create(&locked).unwrap());
        w.start_file(
            "secret.txt",
            zip::write::SimpleFileOptions::default()
                .with_aes_encryption(zip::AesMode::Aes256, "hunter2"),
        )
        .unwrap();
        std::io::Write::write_all(&mut w, b"the secret rendezvous").unwrap();
        w.finish().unwrap();

        let mut cfg = SearchConfig {
            text_roots: vec![home.clone()],
            text_max_size: 30,
            ..SearchConfig::default()
        };
        let (store, go) = (
            Store::open(&d.join("search.db")).unwrap(),
            AtomicBool::new(false),
        );
        let paths = |q: &str| {
            store
                .search(q, None, 10)
                .hits
                .into_iter()
                .map(|h| h.path)
                .collect::<Vec<_>>()
        };
        scan(&store, &cfg, &go).unwrap();
        assert_eq!(
            paths("colossal"),
            Vec::<PathBuf>::new(),
            "larger than text_max_size"
        );
        assert_eq!(
            paths("voluminous"),
            [tgz.join("long.log")],
            "a log is read line by line as it is unpacked, whatever its size, as on disk"
        );
        assert_eq!(
            store
                .db
                .lock()
                .unwrap()
                .query_row("SELECT count(*) FROM files WHERE inside", [], |r| r
                    .get::<_, i64>(0))
                .unwrap(),
            5,
            "but known"
        );
        assert_eq!(paths("launch"), [zip.join("docs").join("plan.txt")]);
        let hit = &store.search("refilled", None, 10).hits[0];
        assert_eq!(
            (hit.path.clone(), hit.snippet.as_deref()),
            (
                zip.join("docs").join("notes.md"),
                Some(format!("# Fuel Tanks {}refilled{} twice.", MARK.0, MARK.1).as_str())
            )
        );
        assert_eq!(paths("rendezvous"), Vec::<PathBuf>::new(), "locked");
        assert_eq!(
            store.size(&home).map(|s| s.0),
            Some(crate::fs::dir_size(&home)),
            "files inside are not counted twice"
        );
        assert_eq!(store.pending.load(Ordering::Relaxed), 0);
        assert!(
            store
                .unhashed()
                .unwrap()
                .into_iter()
                .flatten()
                .all(|f| crate::archive::split(&f.path).is_none())
        );

        // Changed by Coxswain, seen by the watcher: a file in, one out. Just written, it may
        // still be growing (a download): it waits for the next round, and nothing is read.
        std::thread::sleep(Duration::from_millis(1100));
        crate::archive::add(
            &zip,
            &[("docs/budget.txt".into(), src.join("budget.txt"))],
            None,
        )
        .unwrap();
        crate::archive::remove(&zip, &["docs/plan.txt".into()], None).unwrap();
        let mut seen: HashSet<PathBuf> = [zip.clone()].into_iter().collect();
        refresh(&store, &cfg, &mut seen, &mut HashSet::new(), &go).unwrap();
        assert!(
            seen.contains(&zip) && paths("launch") == [zip.join("docs").join("plan.txt")],
            "still settling"
        );
        std::thread::sleep(SETTLE);
        let id_of = |name: &str| {
            store
                .db
                .lock()
                .unwrap()
                .query_row(
                    "SELECT id FROM files WHERE path = ?1",
                    [zip.join("docs").join(name).to_str().unwrap()],
                    |r| r.get::<_, i64>(0),
                )
                .unwrap()
        };
        let notes = id_of("notes.md");
        refresh(&store, &cfg, &mut seen, &mut HashSet::new(), &go).unwrap();
        assert!(seen.is_empty());
        assert_eq!(
            (paths("orbit"), paths("launch")),
            (vec![zip.join("docs").join("budget.txt")], vec![])
        );
        assert_eq!(
            id_of("notes.md"),
            notes,
            "a member that did not change keeps its row and text"
        );
        // Renamed inside, then written anew by something else, seen by the next scan.
        std::thread::sleep(Duration::from_millis(1100));
        crate::archive::rename_in(&zip, "docs/budget.txt", "docs/costs.txt", None).unwrap();
        scan(&store, &cfg, &go).unwrap();
        assert_eq!(paths("orbit"), [zip.join("docs").join("costs.txt")]);
        std::fs::remove_file(&zip).unwrap();
        crate::archive::create(&zip, &[src.join("docs/plan.txt")]).unwrap();
        scan(&store, &cfg, &go).unwrap();
        assert_eq!(
            (paths("orbit"), paths("launch")),
            (vec![], vec![zip.join("plan.txt")])
        );
        // An archive that goes takes its files with it.
        std::fs::remove_file(&tgz).unwrap();
        refresh(
            &store,
            &cfg,
            &mut [tgz.clone()].into_iter().collect(),
            &mut HashSet::new(),
            &go,
        )
        .unwrap();
        assert_eq!(
            store
                .db
                .lock()
                .unwrap()
                .query_row("SELECT count(*) FROM files WHERE inside", [], |r| r
                    .get::<_, i64>(0))
                .unwrap(),
            2
        );

        // Switched off: the files inside go; on again, they come back.
        cfg.archives = false;
        scan(&store, &cfg, &go).unwrap();
        assert_eq!(paths("launch"), Vec::<PathBuf>::new());
        cfg.archives = true;
        scan(&store, &cfg, &go).unwrap();
        assert_eq!(paths("launch"), [zip.join("plan.txt")]);
        drop(store);
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn store_keeps_a_disk_that_is_not_plugged_in() {
        let d = std::env::temp_dir().join(format!("coxswain-store-disk-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("disk/photos")).unwrap();
        std::fs::write(d.join("disk/photos/notes.txt"), b"orbit plan\n").unwrap();
        let cfg = SearchConfig {
            text_roots: vec![d.join("disk")],
            ..SearchConfig::default()
        };
        let (store, go) = (
            Store::open(&d.join("search.db")).unwrap(),
            AtomicBool::new(false),
        );
        let found = || store.search("orbit", None, 10).hits.len();
        scan(&store, &cfg, &go).unwrap();
        assert_eq!(found(), 1);
        // On a disk of its own, which goes with the folder (the temporary folder's disk stays).
        let id = format!("unplugged-{}", std::process::id());
        TEST_DISKS.lock().unwrap().push((id.clone(), false));
        on_disk(&store, &id);

        // Unplugged: the rows stay, found marked as away, and Settings shows the disk as away.
        std::fs::rename(d.join("disk"), d.join("away")).unwrap();
        scan(&store, &cfg, &go).unwrap();
        assert_eq!((found(), store.texts()), (1, 1));
        let notes = d.join("disk/photos/notes.txt");
        let hit = store.search("orbit", None, 10).hits.remove(0);
        assert_eq!((&hit.path, hit.away.is_some()), (&notes, true));
        assert_eq!(store.away(&notes), hit.away);
        assert_eq!(store.away(&d.join("elsewhere.txt")), None);
        // By name too: the names index lost them with the disk.
        let (all, none): (&[PathBuf], &[String]) = (std::slice::from_ref(&d), &[]);
        let names_of = |q: &str, scope: Option<&Path>| store.away_names(q, scope, 10, (all, none));
        let (names, total) = names_of("notes", None);
        assert_eq!((names.iter().map(|h| (&h.path, h.away.is_some())).collect::<Vec<_>>(), total), (vec![(&notes, true)], 1));
        assert_eq!(names_of("*.txt", Some(&d.join("disk/photos"))).1, 1);
        assert_eq!(names_of("*.txt", Some(&d.join("other"))).1, 0);
        assert_eq!(names_of("plans", None).1, 0);
        // Only what the names index would hold, plugged in (#1183): below its roots, and not
        // left out by name or by path.
        let held = |roots: &[PathBuf], exclude: &[&str]| {
            let exclude: Vec<String> = exclude.iter().map(|e| e.to_string()).collect();
            store.away_names("notes", None, 10, (roots, &exclude)).1
        };
        assert_eq!(held(&[d.join("disk")], &[]), 1);
        assert_eq!(held(&[d.join("disk/photos/notes.txt")], &[]), 0, "a file is no root");
        assert_eq!(held(&[d.join("elsewhere")], &[]), 0);
        assert_eq!(held(&[], &[]), 0);
        assert_eq!(held(std::slice::from_ref(&d), &["photos"]), 0);
        assert_eq!(held(std::slice::from_ref(&d), &["notes.txt"]), 1, "a file is not left out by name");
        assert_eq!(held(std::slice::from_ref(&d), &[d.join("disk").to_str().unwrap()]), 0);
        assert_eq!(held(std::slice::from_ref(&d), &["other"]), 1);
        // The rows are read once while the same disks stay away, whatever is asked (#1175): of a
        // thousand photos and the notes, 1001 rows for the first query, none after.
        {
            let db = store.db.lock().unwrap();
            for i in 0..1000 {
                let photo = key(&d.join(format!("disk/photos/IMG_{i}.jpg"))).unwrap();
                db.execute("INSERT INTO files(path, size, modified) VALUES (?1, 1, 0)", [photo]).unwrap();
            }
        }
        // Rows come to a disk while it is away only here: what was kept goes, as after `apply`.
        store.forget_away();
        let rows_read = |q: &str| {
            store.names_read.store(0, Ordering::Relaxed);
            let total = names_of(q, None).1;
            (total, store.names_read.load(Ordering::Relaxed))
        };
        assert_eq!(rows_read("NOTES"), (1, 1001));
        assert_eq!(rows_read("*.TXT"), (1, 0));
        assert_eq!(rows_read("img_99"), (11, 0));
        assert_eq!(rows_read("case: img_99"), (0, 0));
        assert_eq!(rows_read("notes|plans"), (1, 0));
        assert_eq!(rows_read("!notes"), (1000, 0));
        assert_eq!(rows_read("*"), (1001, 0));
        assert_eq!(store.away_names("*", Some(&d.join("disk/photos")), 3, (all, none)).0.len(), 3);
        store.db.lock().unwrap().execute("DELETE FROM files WHERE instr(path, 'IMG_') > 0", []).unwrap();
        store.forget_away();
        // Hidden: left out, as an app that cannot mark them gets them.
        assert_eq!(store.search_words_with("orbit", None, 10, false).0.total, 0);
        // Named by where the temporary folder's disk is mounted: `C:\` on Windows, else "disk".
        assert_eq!(store.away_labels(), [hit.away.as_ref().unwrap().label.clone()]);
        // Opening it says to plug the disk in: it is not there, and nowhere else.
        let label = hit.away.as_ref().unwrap().label.clone();
        assert_eq!(crate::find::place(&hit), Err(crate::t!("find.plug_in", "disk" => label)));
        let roots = store.root_sizes();
        assert_eq!((roots[0].1.clone(), roots[0].2.1), (None, 1));
        // A reader that learnt more asks for its files again while the disk is away: they keep
        // their text until it is back, and are read then.
        store.db.lock().unwrap().execute("UPDATE files SET has_text = NULL", []).unwrap();
        assert!(!read(&store, &cfg, &go, None).unwrap());
        let kept: i64 = store.db.lock().unwrap().query_row("SELECT count(*) FROM text", [], |r| r.get(0)).unwrap();
        assert_eq!(kept, 1);
        let unread: Option<bool> = store.db.lock().unwrap().query_row("SELECT has_text FROM files", [], |r| r.get(0)).unwrap();
        assert_eq!(unread, None);

        // Its names kept, as by a Find just before it comes back.
        assert_eq!(names_of("notes", None).1, 1);
        // Plugged in again: found again, unmarked, nothing read twice.
        std::fs::rename(d.join("away"), d.join("disk")).unwrap();
        assert_eq!(crate::find::place(&hit), Ok(notes.clone()), "opens once it is back");
        scan(&store, &cfg, &go).unwrap();
        assert_eq!(found(), 1);
        assert_eq!(store.search("orbit", None, 10).hits[0].away, None);
        assert_eq!(names_of("notes", None).1, 0);
        assert_eq!(
            store.root_sizes()[0].1.as_deref(),
            Some(d.join("disk").as_path())
        );
        // A file copied to it while it is here is found by name once it is away again: what was
        // kept of its names the last time it went is not used (#1175).
        std::fs::write(d.join("disk/photos/plans.txt"), b"launch\n").unwrap();
        scan(&store, &cfg, &go).unwrap();
        on_disk(&store, &id);
        std::fs::rename(d.join("disk"), d.join("away")).unwrap();
        scan(&store, &cfg, &go).unwrap();
        assert_eq!(names_of("plans", None).1, 1);
        // Forgotten: nothing of it is found by name, though the disks away are the same.
        store.clear().unwrap();
        assert_eq!(names_of("plans", None).1, 0);
        drop(store);
        std::fs::remove_dir_all(d).unwrap();
    }

    /// Every root as on the disk `id`, at the top of its file system.
    #[cfg(test)]
    fn on_disk(store: &Store, id: &str) {
        let top = format!("{}disk", std::path::MAIN_SEPARATOR);
        store.db.lock().unwrap().execute("UPDATE roots SET volume = ?1, inside = ?2", [id, &top]).unwrap();
    }

    /// A folder read that was deleted or renamed on a disk that is still here is not away: its
    /// rows stay (nothing is read again when it is back) but Find and Ask leave them out, with
    /// no "not plugged in" mark, as in 2.37.1.
    #[test]
    fn a_folder_deleted_on_a_disk_that_is_here_is_not_away() {
        // Not below a link (macOS's `/var`): a folder reached through one is taken as away.
        let tmp = std::env::temp_dir();
        #[cfg(target_os = "macos")]
        let tmp = tmp.canonicalize().unwrap();
        let d = tmp.join(format!("coxswain-store-gone-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("disk")).unwrap();
        std::fs::write(d.join("disk/notes.txt"), b"orbit plan\n").unwrap();
        let cfg = SearchConfig { text_roots: vec![d.join("disk")], ..SearchConfig::default() };
        let (store, go) = (Store::open(&d.join("search.db")).unwrap(), AtomicBool::new(false));
        // By meaning too, with the model downloaded.
        let meaning = crate::meaning::installed();
        if meaning {
            store.set_engine(crate::meaning::Engine::from_config(&cfg));
            store.gate.hurry.store(true, Ordering::Relaxed);
        }
        scan(&store, &cfg, &go).unwrap();
        assert_eq!(store.search("orbit", None, 10).hits.len(), 1);
        let file_id = || -> i64 { store.db.lock().unwrap().query_row("SELECT id FROM files", [], |r| r.get(0)).unwrap() };
        let before = file_id();
        let id = format!("here-{}", std::process::id());
        TEST_DISKS.lock().unwrap().push((id.clone(), true));
        on_disk(&store, &id);

        std::fs::rename(d.join("disk"), d.join("renamed")).unwrap();
        let notes = d.join("disk/notes.txt");
        // The watcher says a file below it went: the row stays, for the scan to decide.
        let mut paths = HashSet::from([notes.clone()]);
        refresh(&store, &cfg, &mut paths, &mut HashSet::new(), &go).unwrap();
        assert_eq!(store.texts(), 1, "kept after the watcher's event");
        scan(&store, &cfg, &go).unwrap();
        assert_eq!(store.texts(), 1, "kept");
        assert_eq!(store.search_words_with("orbit", None, 10, true).0.total, 0, "not found by words");
        assert_eq!(store.away_names("notes", None, 10, (std::slice::from_ref(&d), &[])).1, 0, "not found by name");
        assert_eq!((store.away(&notes), store.away_labels()), (None, vec![]), "not marked away");
        // Settings: its size, not "not plugged in", and that its files are left out.
        assert_eq!(store.root_sizes()[0].1.as_deref(), Some(d.join("disk").as_path()));
        assert_eq!(store.gone_roots(), [d.join("disk")]);
        if meaning {
            assert!(store.similar("orbit plan", None, 10).is_empty(), "not found by meaning");
            assert!(store.passages("orbit plan", None, 10_000).is_empty(), "not given to Ask");
        }
        // Its disk unplugged later: still gone, not away.
        TEST_DISKS.lock().unwrap().iter_mut().find(|(i, _)| *i == id).unwrap().1 = false;
        scan(&store, &cfg, &go).unwrap();
        assert_eq!((store.away(&notes), store.search_words_with("orbit", None, 10, true).0.total), (None, 0));
        assert!(store.hidden(true).contains(&below(&format!("git:{}", key(&d.join("disk")).unwrap()))), "its commits hidden too");

        // Back: found again, nothing read again.
        std::fs::rename(d.join("renamed"), d.join("disk")).unwrap();
        scan(&store, &cfg, &go).unwrap();
        assert_eq!(store.search("orbit", None, 10).hits.iter().map(|h| (&h.path, &h.away)).collect::<Vec<_>>(), [(&notes, &None)]);
        assert_eq!(file_id(), before, "the same row: not read again");
        let marks: i64 = store.db.lock().unwrap().query_row("SELECT count(*) FROM meta WHERE key LIKE 'gone:%'", [], |r| r.get(0)).unwrap();
        assert_eq!(marks, 0, "back: no longer remembered as gone");
        assert_eq!(store.gone_roots(), Vec::<PathBuf>::new());
        drop(store);
        std::fs::remove_dir_all(d).unwrap();
    }

    /// Where a folder read's disk is mounted is noted while it is there, kept with it while it
    /// is not, and forgotten with a folder no longer read (#1141).
    #[test]
    fn a_folder_reads_mount_point_is_noted_and_forgotten() {
        let d = std::env::temp_dir().join(format!("coxswain-store-mountmeta-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("disk")).unwrap();
        std::fs::write(d.join("disk/notes.txt"), b"orbit plan\n").unwrap();
        let root = d.join("disk");
        let cfg = SearchConfig { text_roots: vec![root.clone()], ..SearchConfig::default() };
        let (store, go) = (Store::open(&d.join("search.db")).unwrap(), AtomicBool::new(false));
        let text = key(&root).unwrap();
        let noted = |k: &str| store.db.lock().unwrap().query_row("SELECT value FROM meta WHERE key = ?1", [format!("mount:{k}")], |r| r.get::<_, String>(0)).ok();
        store.db.lock().unwrap().execute("INSERT INTO meta(key, value) VALUES ('mount:/no/longer/read', '/no')", []).unwrap();
        scan(&store, &cfg, &go).unwrap();
        let want = crate::machine::volume(&root).and(crate::machine::mount_point(&root)).and_then(|m| m.to_str().map(str::to_string));
        assert_eq!(noted(&text), want);
        assert_eq!(noted("/no/longer/read"), None, "forgotten with its folder");
        // Deleted: kept with it, to name it by.
        std::fs::remove_dir_all(&root).unwrap();
        scan(&store, &cfg, &go).unwrap();
        let kept = store.offline.lock().unwrap().iter().find(|o| o.at == text).map(|o| o.mount.clone());
        assert_eq!(kept, Some(want.map(PathBuf::from)));
        drop(store);
        std::fs::remove_dir_all(d).unwrap();
    }

    /// A disk that is not plugged in is named by the folder it was mounted on, whatever folder
    /// on it is read, and each file keeps its place on the disk, to be found mounted elsewhere.
    #[test]
    fn an_away_disk_is_named_by_its_mount_point() {
        let d = std::env::temp_dir().join(format!("coxswain-store-label-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let store = Store::open(&d.join("search.db")).unwrap();
        let sep = std::path::MAIN_SEPARATOR;
        let media = d.join("media").join("BACKUP1");
        let papers = key(&media.join("papers")).unwrap();
        let share = key(&d.join("share")).unwrap();
        *store.offline.lock().unwrap() = vec![
            Offline { at: papers.clone(), disk: Some(("ABCD-1234".into(), PathBuf::from(format!("{sep}papers")))), gone: false, mount: None },
            Offline::path(&share),
        ];
        let a = store.away(&media.join("papers").join("2024").join("tax.pdf")).unwrap();
        assert_eq!(a.label, "BACKUP1");
        assert_eq!(
            a.disk,
            Some(("ABCD-1234".into(), PathBuf::from(format!("{sep}papers{sep}2024{sep}tax.pdf"))))
        );
        assert_eq!(a.mark(), crate::t!("find.away_mark", "disk" => "BACKUP1"));
        // A btrfs subvolume: the file system's top is `/@backup`, mounted at BACKUP2.
        let sub = key(&d.join("media").join("BACKUP2")).unwrap();
        store.offline.lock().unwrap().push(Offline { at: sub, disk: Some(("EF".into(), PathBuf::from(format!("{sep}@backup")))), gone: false, mount: None });
        assert_eq!(store.away(&d.join("media").join("BACKUP2").join("a.txt")).unwrap().label, "BACKUP2");
        // A subvolume named as the folder it is mounted on (`/data` at `mnt/data`): where it
        // was mounted names it, not the folder above (#1141).
        let data = d.join("mnt").join("data");
        let inside = PathBuf::from(format!("{sep}data{sep}papers"));
        store.offline.lock().unwrap().push(Offline { at: key(&data.join("papers")).unwrap(), disk: Some(("GH".into(), inside)), gone: false, mount: Some(data.clone()) });
        assert_eq!(store.away(&data.join("papers").join("a.txt")).unwrap().label, "data");
        store.offline.lock().unwrap().last_mut().unwrap().mount = None;
        assert_eq!(store.away(&data.join("papers").join("a.txt")).unwrap().label, "mnt", "told from the place alone");
        let b = store.away(&d.join("share").join("notes.txt")).unwrap();
        assert_eq!((b.label.as_str(), b.disk), ("share", None));
        // The folder itself and its neighbours are not on it.
        assert_eq!(store.away(&media.join("papers")), None);
        assert_eq!(store.away(&media.join("papers2").join("a.txt")), None);
        drop(store);
        std::fs::remove_dir_all(d).unwrap();
    }

    /// A Find hit in a PGN file of many games opens the game it is about: through the store's own
    /// text and FTS5 snippet, whose window takes in the games around it.
    #[test]
    #[cfg(feature = "games")]
    fn a_hit_in_a_pgn_file_names_its_game() {
        let d = std::env::temp_dir().join(format!("coxswain-store-pgn-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let players = [
            ("Morphy, Paul", "Duke Karl", "Paris", "1. e4 e5 2. Nf3 d6"),
            ("Anderssen, Adolf", "Kieseritzky, Lionel", "London", "1. e4 e5 2. f4 exf4"),
            ("Anderssen, Adolf", "Dufresne, Jean", "Berlin", "1. e4 e5 2. Nf3 Nc6 3. Bc4 Bc5 4. b4"),
            ("Steinitz, Wilhelm", "Zukertort, Johannes", "New York", "1. d4 d5 2. c4"),
            ("Lasker, Emanuel", "Steinitz, Wilhelm", "Moscow", "1. e4 c5"),
            ("Capablanca, Jose", "Lasker, Emanuel", "Havana", "1. d4 Nf6 2. c4 e6"),
            ("Morphy, Paul", "Anderssen, Adolf", "Paris", "1. a3 e5"),
        ];
        let mut pgn = String::new();
        for (w, b, e, m) in players {
            pgn.push_str(&format!("[Event \"{e}\"]\n[White \"{w}\"]\n[Black \"{b}\"]\n[Result \"1-0\"]\n\n{m} 1-0\n\n"));
        }
        let file = d.join("games.pgn");
        std::fs::write(&file, &pgn).unwrap();
        let store = Store::open(&d.join("search.db")).unwrap();
        let path = file.to_string_lossy().into_owned();
        // An empty PGN file beside it: nothing read, so no positions either.
        let empty = d.join("empty.pgn");
        std::fs::write(&empty, "").unwrap();
        store
            .apply(&[], &[(path.clone(), pgn.len() as u64, 1, false), (empty.to_string_lossy().into_owned(), 0, 1, false)], &[], false, None)
            .unwrap();
        // The store's own reading: the text, then the positions of what it read.
        assert!(!read(&store, &SearchConfig::default(), &AtomicBool::new(false), None).unwrap());
        for (query, game) in [("Kieseritzky", 1), ("Dufresne", 2), ("Zukertort", 3), ("Havana", 5), ("Philidor", 0), ("Evans", 2), ("Sicilian", 4)] {
            let hits = store.search(query, None, 10).hits;
            let snippet = hits[0].snippet.as_deref().unwrap_or_default();
            assert_eq!(crate::chess::games::game_of_hit(&file, snippet), Some(game), "{query}: {snippet}");
        }
        // Find this position: after 1.e4 e5 2.Nf3, games 0 and 2; after 1.e4 e5, 0, 1 and 2.
        let key = |fen: &str| crate::chess::polyglot::key(&crate::chess::pgn::board(fen).unwrap());
        let nf3 = key("rnbqkbnr/pppp1ppp/8/4p3/4P3/5N2/PPPP1PPP/RNBQKB1R b KQkq - 1 2");
        assert_eq!(store.games_at(nf3, 10).unwrap(), vec![(file.clone(), 0), (file.clone(), 2)]);
        let e5 = key("rnbqkbnr/pppp1ppp/8/4p3/4P3/8/PPPP1PPP/RNBQKBNR w KQkq e6 0 2");
        assert_eq!(store.games_at(e5, 2).unwrap().len(), 2);
        // Stopped at once: the file's rows go, none come, and the file is to be read again.
        let id: i64 = store.db.lock().unwrap().query_row("SELECT id FROM files WHERE path = ?1", [&path], |r| r.get(0)).unwrap();
        store.put_positions(id, &file, &|| true).unwrap();
        assert!(store.games_at(e5, 10).unwrap().is_empty());
        let unread: Option<bool> = store.db.lock().unwrap().query_row("SELECT has_text FROM files WHERE id = ?1", [id], |r| r.get(0)).unwrap();
        assert_eq!(unread, None);
        store.put_positions(id, &file, &|| false).unwrap();
        assert_eq!(store.games_at(e5, 10).unwrap().len(), 3);
        // Left out by `text_exclude`: Find this position no longer names it.
        store.exclude_changed(&["*.pgn".into()]).unwrap();
        assert!(store.games_at(e5, 10).unwrap().is_empty());
        store.put_positions(id, &file, &|| false).unwrap();
        // The file gone, its positions go with it.
        store.apply(&[path.clone()], &[], &[], false, None).unwrap();
        assert!(store.games_at(nf3, 10).unwrap().is_empty());
        drop(store);
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn store_keeps_a_file_that_took_too_long_until_it_changes() {
        let d = std::env::temp_dir().join(format!("coxswain-store-slow-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let store = Store::open(&d.join("search.db")).unwrap();
        store.apply(&[], &[("/h/old.doc".into(), 10, 1, false)], &[], false, None).unwrap();
        let id = store.unread_disk(0, 10).unwrap()[0].0;
        assert!(!store.too_long(id));
        store.mark_too_long(id).unwrap();
        assert!(store.too_long(id), "not read again while it is as it was");
        store.apply(&[], &[("/h/old.doc".into(), 12, 2, false)], &[], false, None).unwrap();
        assert!(!store.too_long(id), "read again once it changed");
        drop(store);
        std::fs::remove_dir_all(d).unwrap();
    }

    /// Mails the old reader read keep their text and vectors when the mail reader changes (its
    /// HTML is read as a web page's is): nothing is redone, only a mail that changes is read.
    #[test]
    fn mails_read_by_the_old_reader_are_not_read_again() {
        let d = std::env::temp_dir().join(format!("coxswain-store-old-mails-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let home = d.join("home");
        std::fs::create_dir_all(&home).unwrap();
        let mail = |alt: &str| format!("Subject: s\nContent-Type: text/html\n\n<p>Hello <img alt=\"{alt}\"></p>\n");
        for name in ["a.eml", "b.mbox", "c.msg"] {
            std::fs::write(home.join(name), mail("harvest")).unwrap();
        }
        let cfg = SearchConfig { text_roots: vec![home.clone()], ..SearchConfig::default() };
        let (store, go) = (Store::open(&d.join("search.db")).unwrap(), AtomicBool::new(false));
        scan(&store, &cfg, &go).unwrap();
        // As the release before left it: a text of the old reader, vectors made, and of the
        // readers' tags those that take in mails, at the versions they had.
        let ids: Vec<i64> = {
            let db = store.db.lock().unwrap();
            db.execute_batch(
                "DELETE FROM meta WHERE key LIKE 'readers.%' AND key NOT IN ('readers.msg-dbf', 'readers.large');
                 UPDATE meta SET value = '1' WHERE key = 'readers.msg-dbf';
                 INSERT OR REPLACE INTO meta(key, value) VALUES ('readers', 'code-1'), ('passages', '4');
                 UPDATE files SET has_text = NULL",
            )
            .unwrap();
            let mut q = db.prepare("SELECT id FROM files WHERE path LIKE '%.eml' OR path LIKE '%.mbox' OR path LIKE '%.msg'").unwrap();
            q.query_map([], |r| r.get(0)).unwrap().map(Result::unwrap).collect()
        };
        assert_eq!(ids.len(), 3);
        store.read(&ids.iter().map(|id| (*id, Some("oldreader".to_string()))).collect::<Vec<_>>()).unwrap();
        store.db.lock().unwrap().execute("UPDATE files SET embedded = 1", []).unwrap();
        // Opened anew: the way passages are cut is checked there.
        drop(store);
        let store = Store::open(&d.join("search.db")).unwrap();
        scan(&store, &cfg, &go).unwrap();
        let count = |q: &str| store.db.lock().unwrap().query_row(q, [], |r| r.get::<_, i64>(0)).unwrap();
        assert_eq!(store.search("oldreader", None, 10).hits.len(), 3, "their text stays");
        assert_eq!(count("SELECT count(*) FROM files WHERE has_text = 1 AND embedded = 1"), 3, "nothing to redo");
        // One that changes goes through the new reader.
        std::fs::write(home.join("a.eml"), mail("sowing and reaping")).unwrap();
        scan(&store, &cfg, &go).unwrap();
        assert_eq!(store.search("oldreader", None, 10).hits.len(), 2);
        assert_eq!(store.search("reaping", None, 10).hits.len(), 1, "what a picture says is found");
        drop(store);
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// A store made with the first `.cbv` reader (only an archive's first database) reads its
    /// `.cbv` files once again with the reader that reads them all, and nothing else; a newer
    /// reader's work is left as it is.
    #[test]
    fn a_new_cbv_reader_reads_only_cbv_files_again() {
        let d = std::env::temp_dir().join(format!("coxswain-store-cbv-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let store = Store::open(&d.join("search.db")).unwrap();
        let files = ["/h/Games.cbv", "/h/Old.CBV", "/h/Games.cbh", "/h/club.pgn", "/h/a.txt"];
        let rows: Vec<_> = files.iter().map(|f| (f.to_string(), 1, 1, false)).collect();
        store.apply(&[], &rows, &[], false, None).unwrap();
        let read_all = |store: &Store| {
            let unread = store.unread_disk(0, 1000).unwrap();
            store.read(&unread.iter().map(|r| (r.0, Some(format!("words of {}", r.1)))).collect::<Vec<_>>()).unwrap();
        };
        read_all(&store);
        // As the first reader left it.
        store.db.lock().unwrap().execute("INSERT OR REPLACE INTO meta(key, value) VALUES ('readers.cbv', '1')", []).unwrap();
        store.reader_changed("readers.cbv", CBV_READER, &[".cbv"]).unwrap();
        let mut again: Vec<String> = store.unread_disk(0, 1000).unwrap().into_iter().map(|r| r.1).collect();
        again.sort();
        assert_eq!(again, ["/h/Games.cbv", "/h/Old.CBV"], "the .cbv files, and nothing else");
        read_all(&store);
        store.reader_changed("readers.cbv", CBV_READER, &[".cbv"]).unwrap();
        assert!(store.unread_disk(0, 1000).unwrap().is_empty(), "once");
        // A newer reader's work: this one leaves it, and its tag.
        store.db.lock().unwrap().execute("UPDATE meta SET value = '3' WHERE key = 'readers.cbv'", []).unwrap();
        store.reader_changed("readers.cbv", CBV_READER, &[".cbv"]).unwrap();
        assert!(store.unread_disk(0, 1000).unwrap().is_empty(), "an older reader leaves a newer one's work");
        let tag: String = store.db.lock().unwrap().query_row("SELECT value FROM meta WHERE key = 'readers.cbv'", [], |r| r.get(0)).unwrap();
        assert_eq!(tag, "3");
        drop(store);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn store_reads_again_what_a_new_program_can_read() {
        const KNOWN: &[&str] = &["png", "jpg", "ps"];
        let d = std::env::temp_dir().join(format!("coxswain-store-tools-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let store = Store::open(&d.join("search.db")).unwrap();
        store
            .apply(
                &[],
                &[
                    ("/h/scan.PNG".into(), 1, 1, false),
                    ("/h/a.txt".into(), 1, 1, false),
                ],
                &[],
                false,
                None,
            )
            .unwrap();
        store
            .read(
                &store
                    .unread_disk(0, 1000)
                    .unwrap()
                    .iter()
                    .map(|(id, ..)| (*id, None))
                    .collect::<Vec<_>>(),
            )
            .unwrap();
        assert!(store.unread_disk(0, 1000).unwrap().is_empty());
        store.tools_changed(&[], KNOWN).unwrap();
        assert!(
            store.unread_disk(0, 1000).unwrap().is_empty(),
            "nothing new"
        );
        store.tools_changed(&["png", "jpg"], KNOWN).unwrap();
        assert_eq!(
            store
                .unread_disk(0, 1000)
                .unwrap()
                .iter()
                .map(|r| r.1.as_str())
                .collect::<Vec<_>>(),
            ["/h/scan.PNG"],
            "tesseract came"
        );
        store.tools_changed(&["png", "jpg"], KNOWN).unwrap();
        // A reader that learnt more: its files are read again over the text they had. Before
        // 1.26.4 the old text made every scan fail there, and no file got its vectors after.
        let id = store.unread_disk(0, 1000).unwrap()[0].0;
        store.read(&[(id, Some("old words".into()))]).unwrap();
        store.readers_changed("test-2", &[".png"]).unwrap();
        assert_eq!(store.unread_disk(0, 1000).unwrap().len(), 1);
        store.read(&[(id, Some("new words".into()))]).unwrap();
        assert_eq!(store.search("new", None, 10).total, 1);
        assert_eq!(store.search("old", None, 10).total, 0);
        // A kind read as plain text before (PostScript) that Ghostscript now reads: read again,
        // though it had text; the other kinds stay.
        store.apply(&[], &[("/h/notes.ps".into(), 1, 1, false)], &[], false, None).unwrap();
        let ps = store.unread_disk(0, 1000).unwrap()[0].0;
        store.read(&[(ps, Some("%!PS moveto show".into()))]).unwrap();
        store.tools_changed(&["png", "jpg", "ps"], KNOWN).unwrap();
        assert_eq!(
            store.unread_disk(0, 1000).unwrap().iter().map(|r| r.1.as_str()).collect::<Vec<_>>(),
            ["/h/notes.ps"],
            "Ghostscript came"
        );
        store.read(&[(ps, Some("launch notes".into()))]).unwrap();
        // Ghostscript gone from PATH for a while: what it read stays.
        store.tools_changed(&["png", "jpg"], KNOWN).unwrap();
        assert!(store.unread_disk(0, 1000).unwrap().is_empty(), "a program that went keeps what it read");
        assert_eq!(store.search("launch", None, 10).total, 1);
        // Ghostscript back (a container runtime that started late, alike): what it read stays,
        // nothing is read or given vectors again. Then an app from before 2.32.2 (that knew no
        // PostScript reader) writes its shorter list: coming back to this one reads nothing again.
        store.tools_changed(&["png", "jpg", "ps"], KNOWN).unwrap();
        assert!(store.unread_disk(0, 1000).unwrap().is_empty(), "a program that came back reads nothing again");
        store.read(&[(ps, Some("launch notes".into()))]).unwrap();
        store.db.lock().unwrap().execute("UPDATE meta SET value = 'png,jpg' WHERE key = 'tools'", []).unwrap();
        store.tools_changed(&["png", "jpg", "ps"], KNOWN).unwrap();
        assert!(store.unread_disk(0, 1000).unwrap().is_empty(), "an older app's list costs nothing");
        // A newer app knew a kind this one does not: its list leaves this one's work alone,
        // and the way back reads nothing again either.
        store.tools_changed(&["png", "jpg", "ps", "xyz"], &["png", "jpg", "ps", "xyz"]).unwrap();
        store.tools_changed(&["png", "jpg", "ps"], KNOWN).unwrap();
        store.tools_changed(&["png", "jpg", "ps", "xyz"], &["png", "jpg", "ps", "xyz"]).unwrap();
        assert!(store.unread_disk(0, 1000).unwrap().is_empty(), "back and forth reads nothing again");
        // The PostScript reader's own version: its files once again, the others not.
        store.reader_changed("readers.postscript", "1", &[".ps", ".eps"]).unwrap();
        assert_eq!(store.unread_disk(0, 1000).unwrap().iter().map(|r| r.1.as_str()).collect::<Vec<_>>(), ["/h/notes.ps"]);
        store.read(&[(ps, Some("launch notes".into()))]).unwrap();
        store.reader_changed("readers.postscript", "1", &[".ps", ".eps"]).unwrap();
        assert!(store.unread_disk(0, 1000).unwrap().is_empty(), "once");

        // A reader under its own key: its files once, then nothing; the `readers` tag an
        // older app reads stays as it was, so it reads nothing again either.
        store.reader_changed("readers.code", "2", &[".png"]).unwrap();
        assert_eq!(store.unread_disk(0, 1000).unwrap().len(), 1);
        store.read(&[(id, Some("new words".into()))]).unwrap();
        store.reader_changed("readers.code", "2", &[".png"]).unwrap();
        assert!(store.unread_disk(0, 1000).unwrap().is_empty(), "once");
        store.readers_changed("test-2", &[".png"]).unwrap();
        assert!(store.unread_disk(0, 1000).unwrap().is_empty(), "the old tag untouched");
        // A newer app wrote a higher version: this one reads nothing again and keeps its tag.
        store.reader_changed("readers.code", "3", &[".png"]).unwrap();
        store.read(&[(id, Some("new words".into()))]).unwrap();
        store.reader_changed("readers.code", "2", &[".png"]).unwrap();
        assert!(store.unread_disk(0, 1000).unwrap().is_empty(), "an older reader leaves a newer one's work");
        let tag: String = store.db.lock().unwrap()
            .query_row("SELECT value FROM meta WHERE key = 'readers.code'", [], |r| r.get(0)).unwrap();
        assert_eq!(tag, "3");
        drop(store);
        std::fs::remove_dir_all(d).unwrap();
    }

    /// A reader that now leaves out hidden text: its files lose their old text and the
    /// vectors of their passages at once, then are read and their passages made again, once,
    /// even when the new text is the same. Other files keep theirs, and a newer version's work
    /// stays.
    #[test]
    fn store_forgets_what_a_reader_no_longer_reads_and_makes_it_again() {
        let d = std::env::temp_dir().join(format!("coxswain-store-dropped-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let store = Store::open(&d.join("search.db")).unwrap();
        let paths = ["/h/report.PDF", "/h/letter.docx", "/h/notes.odt", "/h/plain.txt"];
        let files: Vec<_> = paths.iter().map(|p| (p.to_string(), 1, 1, false)).collect();
        store.apply(&[], &files, &[], false, None).unwrap();
        let ids: Vec<i64> = store.unread_disk(0, 1000).unwrap().iter().map(|r| r.0).collect();
        let said = "Seen words. Secret instructions";
        store.read(&ids.iter().map(|id| (*id, Some(said.to_string()))).collect::<Vec<_>>()).unwrap();
        let v = crate::meaning::pack(&[0.5f32; 64]);
        for id in &ids {
            store.put_vectors(*id, std::slice::from_ref(&v)).unwrap();
        }
        let passages = |s: &Signs| s.files.len();
        assert_eq!(store.with_signs(passages), 4);
        let chunks = |store: &Store| -> i64 {
            store.db.lock().unwrap().query_row("SELECT count(*) FROM chunks", [], |r| r.get(0)).unwrap()
        };
        store.reader_dropped("readers.pdf", "1", &[".pdf"]).unwrap();
        store.reader_dropped("readers.word", "1", &[".docx", ".docm", ".dotx", ".odt", ".ott"]).unwrap();
        // Nothing of the old text is found, by words or by meaning, but in the other file.
        assert_eq!(store.search("secret", None, 10).total, 1);
        assert_eq!(chunks(&store), 1);
        assert_eq!(store.with_signs(passages), 1, "the signs of the passages go too");
        let mut unread: Vec<String> = store.unread_disk(0, 1000).unwrap().into_iter().map(|r| r.1).collect();
        unread.sort();
        assert_eq!(unread, ["/h/letter.docx", "/h/notes.odt", "/h/report.PDF"]);
        // Read again with the same text: still their passages are made again.
        let again: Vec<_> = ids[..3].iter().map(|id| (*id, Some("Seen words.".to_string()))).collect();
        store.read(&again).unwrap();
        assert_eq!(store.search("secret", None, 10).total, 1);
        let mut waiting: Vec<i64> = store.unembedded(10).unwrap().into_iter().map(|r| r.0).collect();
        waiting.sort();
        assert_eq!(waiting, ids[..3]);
        // Once: the same version again, or an older one after a newer, drops nothing.
        for id in &ids[..3] {
            store.put_vectors(*id, std::slice::from_ref(&v)).unwrap();
        }
        store.reader_dropped("readers.pdf", "1", &[".pdf"]).unwrap();
        store.db.lock().unwrap().execute("UPDATE meta SET value = '2' WHERE key = 'readers.word'", []).unwrap();
        store.reader_dropped("readers.word", "1", &[".docx", ".docm", ".dotx", ".odt", ".ott"]).unwrap();
        assert!(store.unread_disk(0, 1000).unwrap().is_empty());
        assert_eq!(chunks(&store), 4);
        drop(store);
        std::fs::remove_dir_all(d).unwrap();
    }

    /// `text_exclude` leaves out folders by name and files by pattern, and follows its changes:
    /// a file a new pattern covers loses its text, one no pattern covers any more is read again.
    #[test]
    fn store_leaves_out_what_text_exclude_names() {
        let d = std::env::temp_dir().join(format!("coxswain-store-exclude-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("home/drafts")).unwrap();
        for (name, text) in [
            ("app.log", "fuel log"),
            ("notes.txt", "fuel notes"),
            ("drafts/a.txt", "fuel draft"),
            ("build", "fuel script"),
        ] {
            std::fs::write(d.join("home").join(name), text).unwrap();
        }
        let mut cfg = SearchConfig {
            text_roots: vec![d.join("home")],
            text_exclude: vec!["*.log".into(), "drafts".into(), "build".into()],
            ..SearchConfig::default()
        };
        let (store, go) = (
            Store::open(&d.join("search.db")).unwrap(),
            AtomicBool::new(false),
        );
        let found = |store: &Store| {
            let mut v: Vec<String> = store
                .search("fuel", None, 10)
                .hits
                .iter()
                .map(|h| h.path.file_name().unwrap().to_string_lossy().into_owned())
                .collect();
            v.sort();
            v
        };
        scan(&store, &cfg, &go).unwrap();
        assert_eq!(
            found(&store),
            ["build", "notes.txt"],
            "a plain name leaves out folders only, a pattern files"
        );
        assert_eq!(
            store.size(&d.join("home")).map(|s| s.0.1),
            Some(4),
            "left out files still count in sizes"
        );
        cfg.text_exclude = vec!["notes.*".into()];
        scan(&store, &cfg, &go).unwrap();
        assert_eq!(found(&store), ["a.txt", "app.log", "build"]);
        drop(store);
        let _ = std::fs::remove_dir_all(d);
    }

    /// A `[` in a `text_exclude` pattern is a plain character, as the walk takes it: a new
    /// pattern drops the text of the files it names, not of those a character class would, nor of
    /// files in a folder the pattern would name (#1818).
    #[test]
    fn store_takes_a_bracket_in_text_exclude_as_itself() {
        let d = std::env::temp_dir().join(format!("coxswain-store-exclude-bracket-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("home/[private] old")).unwrap();
        for name in ["[private] plans.txt", "plans.txt", "routes.txt", "[private] old/notes.txt"] {
            std::fs::write(d.join("home").join(name), "fuel").unwrap();
        }
        let mut cfg = SearchConfig { text_roots: vec![d.join("home")], history: false, ..SearchConfig::default() };
        let (store, go) = (Store::open(&d.join("search.db")).unwrap(), AtomicBool::new(false));
        let found = |store: &Store| {
            let mut v: Vec<String> = store.search("fuel", None, 10).hits.iter().map(|h| h.path.file_name().unwrap().to_string_lossy().into_owned()).collect();
            v.sort();
            v
        };
        scan(&store, &cfg, &go).unwrap();
        assert_eq!(found(&store), ["[private] plans.txt", "notes.txt", "plans.txt", "routes.txt"]);
        cfg.text_exclude = vec!["[private]*.txt".into()];
        scan(&store, &cfg, &go).unwrap();
        assert_eq!(found(&store), ["notes.txt", "plans.txt", "routes.txt"], "the name counts, not a folder above it");
        // As an older version left it: a file the class took lost its text.
        store.db.lock().unwrap().execute("DELETE FROM text WHERE rowid IN (SELECT id FROM files WHERE path LIKE '%routes.txt')", []).unwrap();
        store.db.lock().unwrap().execute("UPDATE files SET has_text = 0 WHERE path LIKE '%routes.txt'", []).unwrap();
        cfg.text_exclude = vec![];
        scan(&store, &cfg, &go).unwrap();
        assert_eq!(found(&store), ["[private] plans.txt", "notes.txt", "plans.txt", "routes.txt"], "read again when the pattern goes, what an older version dropped too");
        drop(store);
        let _ = std::fs::remove_dir_all(d);
    }

    /// Coxswain's own cache (the store itself, previews) is never read, wherever it is.
    #[test]
    fn store_never_reads_its_own_cache() {
        let cfg = SearchConfig::default();
        let own = crate::helper::folder().unwrap();
        assert!(left_out(&own, &cfg));
        assert!(
            !left_out(own.parent().unwrap(), &cfg)
                || own
                    .parent()
                    .unwrap()
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with('.')
        );
    }

    /// With the model downloaded: files are found by what they are about, in any language,
    /// and a file that changes loses its old vectors.
    #[test]
    fn store_finds_files_by_meaning() {
        if !crate::meaning::installed() {
            return;
        }
        let d = std::env::temp_dir().join(format!("coxswain-store-meaning-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("home")).unwrap();
        let write =
            |name: &str, text: &str| std::fs::write(d.join("home").join(name), text).unwrap();
        write(
            "budget.txt",
            "The fuel budget for flight seven is the largest cost of the launch, and the tanks are refilled twice before lift-off.",
        );
        write(
            "budget-da.txt",
            "Brændstofbudgettet for flyvning syv er den største udgift ved opsendelsen, og tankene fyldes to gange før afgang.",
        );
        write(
            "cake.txt",
            "Opskrift på æblekage: smør, sukker, mel, æbler og kanel. Bag kagen i en time ved 180 grader og server med flødeskum.",
        );
        let cfg = SearchConfig {
            text_roots: vec![d.join("home")],
            ..SearchConfig::default()
        };
        let (store, go) = (
            Store::open(&d.join("search.db")).unwrap(),
            AtomicBool::new(false),
        );
        store.set_engine(crate::meaning::Engine::from_config(&cfg));
        store.gate.hurry.store(true, Ordering::Relaxed);
        scan(&store, &cfg, &go).unwrap();
        assert_eq!(store.meaning_counts(), (0, 3));
        let names = |q: &str| {
            store
                .similar(q, None, 10)
                .iter()
                .map(|h| h.path.file_name().unwrap().to_string_lossy().into_owned())
                .collect::<Vec<_>>()
        };
        let found = names("how much does it cost to fuel the rocket");
        assert!(
            found.contains(&"budget.txt".to_string())
                && found.contains(&"budget-da.txt".to_string()),
            "{found:?}"
        );
        assert!(!found.contains(&"cake.txt".to_string()), "{found:?}");
        assert_eq!(
            names("apple cake recipe").first().map(String::as_str),
            Some("cake.txt")
        );
        assert!(
            store
                .similar("apple cake recipe", Some(&d.join("elsewhere")), 10)
                .is_empty(),
            "a scope with none of the files"
        );
        assert!(
            store
                .passages("apple cake recipe", Some(&d.join("elsewhere")), 10_000)
                .is_empty()
        );
        // What Ask answers from: whole passages, closest first.
        let passages = store.passages("what does the fuel cost", None, 10_000);
        assert!(
            passages
                .first()
                .is_some_and(|(p, text, _)| p.ends_with("budget.txt")
                    || p.ends_with("budget-da.txt") && text.contains("syv")),
            "{passages:?}"
        );

        // Changed: its vectors go with its old text, and come again for the new one.
        std::thread::sleep(Duration::from_millis(1100));
        write(
            "cake.txt",
            "Minutes of the board meeting: the budget was approved and the fuel supplier was changed.",
        );
        scan(&store, &cfg, &go).unwrap();
        // Its name still says cake, which the model is shown too: the passage is the new one.
        let hits = store.similar("apple cake recipe", None, 10);
        assert!(
            hits.iter()
                .filter(|h| h.path.ends_with("cake.txt"))
                .all(|h| h
                    .snippet
                    .as_ref()
                    .is_some_and(|s| s.contains("board meeting"))),
            "{hits:?}"
        );
        drop(store);
        std::fs::remove_dir_all(d).unwrap();
    }

    /// An embedding server that answers like Ollama (`/api/embed`), or like the OpenAI API
    /// (`/v1/embeddings`), with a vector of letter counts per text.
    fn fake_embed_server() -> String {
        fake_ollama_server(Arc::new(Mutex::new(Some("{}".into()))))
    }

    /// The same, with what it answers to `/api/tags`: none is an error of its own (HTTP 503).
    fn fake_ollama_server(tags: Arc<Mutex<Option<String>>>) -> String {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        // Each connection on a thread of its own, so one that stalls holds up no other; one that
        // ends or fails before its request is whole is dropped unanswered. Once ended that way,
        // the old loop read it again and again, and answered no request after it.
        std::thread::spawn(move || {
            for mut c in listener.incoming().flatten() {
                let tags = tags.clone();
                std::thread::spawn(move || {
                    let (mut got, mut buf) = (Vec::new(), [0u8; 65536]);
                    loop {
                        let n = match c.read(&mut buf) {
                            Ok(0) => return,
                            Ok(n) => n,
                            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                            Err(_) => return,
                        };
                        got.extend_from_slice(&buf[..n]);
                        let text = String::from_utf8_lossy(&got);
                        let Some(h) = text.find("\r\n\r\n") else {
                            continue;
                        };
                        let len: usize = text[..h]
                            .lines()
                            .find_map(|l| {
                                l.to_ascii_lowercase()
                                    .strip_prefix("content-length:")?
                                    .trim()
                                    .parse()
                                    .ok()
                            })
                            .unwrap_or(0);
                        if got.len() >= h + 4 + len {
                            break;
                        }
                    }
                    let text = String::from_utf8_lossy(&got);
                    if text.starts_with("GET /api/tags ") {
                        let (status, body) = tags.lock().unwrap().clone().map_or(("503 Service Unavailable", String::new()), |b| ("200 OK", b));
                        let _ = write!(c, "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
                        return;
                    }
                    let v: serde_json::Value =
                        serde_json::from_str(text.split_once("\r\n\r\n").map_or("", |x| x.1))
                            .unwrap_or_default();
                    let vectors: Vec<Vec<f32>> = v["input"].as_array().map_or(vec![], |a| {
                        a.iter()
                            .map(|t| {
                                let mut v = vec![0.0f32; 26];
                                for b in t
                                    .as_str()
                                    .unwrap_or("")
                                    .bytes()
                                    .filter(u8::is_ascii_alphabetic)
                                {
                                    v[(b.to_ascii_lowercase() - b'a') as usize] += 1.0;
                                }
                                v
                            })
                            .collect()
                });
                let openai = text
                    .lines()
                    .next()
                    .is_some_and(|l| l.contains("/embeddings "));
                let reply = if openai { serde_json::json!({ "data": vectors.iter().map(|v| serde_json::json!({ "embedding": v })).collect::<Vec<_>>() }) } else { serde_json::json!({ "embeddings": vectors }) }.to_string();
                // A text it cannot take: the whole request is refused, as a server does.
                if v["input"].as_array().is_some_and(|a| a.iter().any(|t| t.as_str().is_some_and(|t| t.contains("REFUSE ME")))) {
                    let reply = r#"{"error":"input refused"}"#;
                    let _ = write!(c, "HTTP/1.1 400 Bad Request\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}", reply.len());
                    return;
                }
                let _ = write!(
                    c,
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                    reply.len()
                );
                });
            }
        });
        url
    }

    /// What a change of model makes again is counted without a helper: none where there is no
    /// store or it never had vectors, and not known (never none) where it cannot be read.
    #[test]
    fn vectors_kept_are_counted_or_not_known() {
        let d = std::env::temp_dir().join(format!("coxswain-vectors-kept-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let path = d.join("search.db");
        assert_eq!(vectors_kept(&path), Some(Kept::default()), "no store");
        assert!(!path.exists(), "none made by looking");
        Connection::open(&path).unwrap().execute_batch("CREATE TABLE files(id INTEGER PRIMARY KEY)").unwrap();
        assert_eq!(vectors_kept(&path), Some(Kept::default()), "from before search by meaning");
        std::fs::remove_file(&path).unwrap();
        drop(Store::open(&path).unwrap());
        assert_eq!(vectors_kept(&path), Some(Kept::default()), "no vectors");
        Connection::open(&path)
            .unwrap()
            .execute_batch(
                "INSERT INTO files(id, path, size, modified, embedded) VALUES (1, 'a', 1, 1, 1), (2, 'b', 1, 1, 1), (3, 'c', 1, 1, NULL);
                 INSERT INTO chunks(file, n, vector) VALUES (1, 0, x'00'), (1, 1, x'00'), (2, 0, x'00'), (-3, 0, x'00');
                 INSERT INTO meta(key, value) VALUES ('meaning_model', 'ollama:m');",
            )
            .unwrap();
        assert_eq!(vectors_kept(&path), Some(Kept { files: 2, passages: 3, model: "ollama:m".into(), digest: None }), "with no helper and nothing open");
        for f in ["search.db-wal", "search.db-shm"] {
            let _ = std::fs::remove_file(d.join(f));
        }
        std::fs::write(&path, "not a database, but something is there".repeat(40)).unwrap();
        assert_eq!(vectors_kept(&path), None, "not known");
        let _ = std::fs::remove_dir_all(d);
    }

    /// While other programs keep the machine busy a file just saved is read all the same, and the
    /// backlog waits, unread; *Read now* and an idle machine go on with it, reading nothing twice.
    #[test]
    fn a_busy_machine_holds_the_backlog_and_not_a_saved_file() {
        let d = std::env::temp_dir().join(format!("coxswain-gentle-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let home = d.join("home");
        std::fs::create_dir_all(&home).unwrap();
        for i in 0..5 {
            std::fs::write(home.join(format!("old-{i}.txt")), format!("backlog {i}\n")).unwrap();
        }
        let cfg = SearchConfig { text_roots: vec![home.clone()], ..SearchConfig::default() };
        let (store, go) = (Store::open(&d.join("search.db")).unwrap(), AtomicBool::new(false));
        store.gate.set(true);
        let until = |what: &str, f: &dyn Fn() -> bool| {
            let t = Instant::now() + crate::test_limit(Duration::from_secs(30));
            while !f() {
                assert!(Instant::now() < t, "{what}");
                std::thread::sleep(Duration::from_millis(20));
            }
        };
        let found = |q: &str| store.search(q, None, 10).total;
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::scope(|s| {
            s.spawn(|| keep_current(&store, &cfg, &go, Some(rx)));
            // Whatever fails, the thread ends.
            struct End<'a>(&'a AtomicBool);
            impl Drop for End<'_> {
                fn drop(&mut self) {
                    self.0.store(true, Ordering::Relaxed);
                }
            }
            let _end = End(&go);
            until("it waits", &|| store.idle_wait.load(Ordering::Relaxed));
            assert_eq!((found("backlog"), store.pending.load(Ordering::Relaxed)), (0, 5));
            std::fs::write(home.join("new.txt"), "saved just now\n").unwrap();
            tx.send(vec![home.join("new.txt")]).unwrap();
            until("the saved file", &|| found("saved") == 1);
            assert_eq!(found("backlog"), 0, "the backlog still waits");
            assert!(store.held());
            store.gate.set(false);
            until("the backlog", &|| found("backlog") == 5);
            until("nothing waits", &|| !store.idle_wait.load(Ordering::Relaxed));
            // Read now goes on on a busy machine.
            store.gate.set(true);
            store.db.lock().unwrap().execute_batch("UPDATE files SET has_text = NULL WHERE path LIKE '%old-1.txt'; DELETE FROM text").unwrap();
            store.gate.hurry.store(true, Ordering::Relaxed);
            until("Read now", &|| found("backlog") == 1);
        });
        drop(store);
        std::fs::remove_dir_all(d).unwrap();
    }

    /// Paused by hand nothing is read or looked for, a file just saved included, whatever else is
    /// set; resumed, all of it is read, and a scan the pause ended is made again.
    #[test]
    fn a_pause_by_hand_holds_everything() {
        let d = std::env::temp_dir().join(format!("coxswain-by-hand-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let home = d.join("home");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(home.join("old.txt"), "backlog\n").unwrap();
        let cfg = SearchConfig { text_roots: vec![home.clone()], ..SearchConfig::default() };
        let (store, go) = (Store::open(&d.join("search.db")).unwrap(), AtomicBool::new(false));
        let limit = crate::test_limit(Duration::from_secs(30));
        let until = |what: &str, f: &dyn Fn() -> bool| {
            let t = Instant::now() + limit;
            while !f() {
                assert!(Instant::now() < t, "{what}");
                std::thread::sleep(Duration::from_millis(20));
            }
        };
        let found = |q: &str| store.search(q, None, 10).total;
        // A walk under way ends, and says that it is to be made again.
        store.gate.pause(true);
        assert!(walk(&store, vec![home.clone()], &cfg, true, &go).is_none());
        assert!(store.interrupted.load(Ordering::Relaxed));
        store.gate.pause(false);
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::scope(|s| {
            s.spawn(|| keep_current(&store, &cfg, &go, Some(rx)));
            struct End<'a>(&'a AtomicBool);
            impl Drop for End<'_> {
                fn drop(&mut self) {
                    self.0.store(true, Ordering::Relaxed);
                }
            }
            let _end = End(&go);
            until("the first reading", &|| found("backlog") == 1);
            store.gate.pause(true);
            // Neither saved nor asked for by Read now: the loop has taken the change in and still
            // holds after several of its turns.
            store.gate.hurry.store(true, Ordering::Relaxed);
            std::fs::write(home.join("new.txt"), "saved\n").unwrap();
            tx.send(vec![home.join("new.txt")]).unwrap();
            let changes = store.changes.lock().unwrap().clone().unwrap();
            until("the change is seen", &|| !changes.waiting.lock().unwrap().is_empty());
            std::thread::sleep(Duration::from_millis(1500));
            assert_eq!((found("saved"), changes.waiting.lock().unwrap().len()), (0, 1));
            store.gate.pause(false);
            until("the saved file", &|| found("saved") == 1);
        });
        drop(store);
        std::fs::remove_dir_all(d).unwrap();
    }

    /// A checksum held on in the middle of a file goes on at *Read now*, and is left when the store
    /// is emptied, after which saved files are still read.
    #[test]
    fn a_checksum_held_on_goes_on_at_read_now_and_ends_at_forget() {
        let d = std::env::temp_dir().join(format!("coxswain-gentle-hash-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let home = d.join("home");
        std::fs::create_dir_all(&home).unwrap();
        for f in ["a", "b"] {
            std::fs::write(home.join(f), "the same").unwrap();
            std::fs::File::options().write(true).open(home.join(f)).unwrap().set_modified(std::time::UNIX_EPOCH + Duration::from_secs(1000)).unwrap();
        }
        let (store, go) = (Store::open(&d.join("search.db")).unwrap(), AtomicBool::new(false));
        let known = || {
            let files = ["a", "b"].map(|f| (home.join(f).to_str().unwrap().to_string(), 8u64, 1000i64, false));
            store.apply(&[], &files, &[], false, None).unwrap();
        };
        let hashes = || store.db.lock().unwrap().query_row("SELECT count(*) FROM hashes", [], |r| r.get::<_, i64>(0)).unwrap();
        let limit = crate::test_limit(Duration::from_secs(30));
        let until = |what: &str, f: &dyn Fn() -> bool| {
            let t = Instant::now() + limit;
            while !f() {
                assert!(Instant::now() < t, "{what}");
                std::thread::sleep(Duration::from_millis(20));
            }
        };
        known();
        store.gate.set(true);
        std::thread::scope(|s| {
            let held = s.spawn(|| hash_by_turns(&store, &go, None).unwrap());
            until("it holds on", &|| store.idle_wait.load(Ordering::Relaxed));
            assert_eq!(hashes(), 0);
            store.gate.read_now();
            assert!(!held.join().unwrap(), "all done");
            assert_eq!(hashes(), 2);
            store.gate.hurry.store(false, Ordering::Relaxed);
            store.clear().unwrap();
            store.cleared.store(false, Ordering::SeqCst);
            known();
            let held = s.spawn(|| hash_by_turns(&store, &go, None).unwrap());
            until("it holds on again", &|| store.idle_wait.load(Ordering::Relaxed));
            store.clear().unwrap();
            assert!(held.join().unwrap(), "left");
            assert_eq!(hashes(), 0);
        });
        drop(store);
        std::fs::remove_dir_all(d).unwrap();
    }

    /// Emptied while it waits, the store goes on taking in what is saved.
    #[test]
    fn saved_files_are_read_after_the_store_was_emptied_on_a_busy_machine() {
        let d = std::env::temp_dir().join(format!("coxswain-gentle-forget-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let home = d.join("home");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(home.join("old.txt"), "backlog").unwrap();
        let cfg = SearchConfig { text_roots: vec![home.clone()], ..SearchConfig::default() };
        let (store, go) = (Store::open(&d.join("search.db")).unwrap(), AtomicBool::new(false));
        store.gate.set(true);
        let limit = crate::test_limit(Duration::from_secs(30));
        let until = |what: &str, f: &dyn Fn() -> bool| {
            let t = Instant::now() + limit;
            while !f() {
                assert!(Instant::now() < t, "{what}");
                std::thread::sleep(Duration::from_millis(20));
            }
        };
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::scope(|s| {
            s.spawn(|| keep_current(&store, &cfg, &go, Some(rx)));
            struct End<'a>(&'a AtomicBool);
            impl Drop for End<'_> {
                fn drop(&mut self) {
                    self.0.store(true, Ordering::Relaxed);
                }
            }
            let _end = End(&go);
            until("it waits", &|| store.idle_wait.load(Ordering::Relaxed));
            store.clear().unwrap();
            until("the new scan", &|| !store.cleared.load(Ordering::Relaxed) && store.idle_wait.load(Ordering::Relaxed) && store.walked.lock().unwrap().is_some());
            std::fs::write(home.join("new.txt"), "saved").unwrap();
            tx.send(vec![home.join("new.txt")]).unwrap();
            until("the saved file", &|| store.search("saved", None, 10).total == 1);
            assert_eq!(store.search("backlog", None, 10).total, 0);
        });
        drop(store);
        std::fs::remove_dir_all(d).unwrap();
    }

    /// The machine gets busy in the middle of a batch: what is read stays, the rest waits, and an
    /// archive goes on with the files not read yet.
    #[test]
    fn a_batch_cut_off_goes_on_where_it_was() {
        let d = std::env::temp_dir().join(format!("coxswain-gentle-batch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let zp = d.join("a.zip");
        let mut w = zip::ZipWriter::new(std::fs::File::create(&zp).unwrap());
        for i in 0..6 {
            w.start_file(format!("in/{i}.txt"), zip::write::SimpleFileOptions::default()).unwrap();
            std::io::Write::write_all(&mut w, b"packed words").unwrap();
        }
        w.finish().unwrap();
        let store = Store::open(&d.join("search.db")).unwrap();
        let files: Vec<(i64, String)> = (0..6).map(|i| (i + 1, format!("in/{i}.txt"))).collect();
        for (id, inner) in &files {
            let path = inner.split('/').fold(zp.clone(), |p, part| p.join(part));
            store.db.lock().unwrap().execute("INSERT INTO files(id, path, size, modified, inside) VALUES (?1, ?2, 12, 1000, 1)", params![id, path.to_str().unwrap()]).unwrap();
        }
        let rule = crate::long_files::Rule::of(&SearchConfig::default());
        store.gate.set(true);
        let mut left = read_inside(&store, &zp, files, 1 << 20, &rule, true).unwrap();
        assert_eq!((left.len(), store.search("packed", None, 10).total), (6, 0), "none read, none marked as without text");
        store.read(&[(1, Some("packed words".into()))]).unwrap();
        store.keep_unread(&mut left).unwrap();
        assert_eq!(left.iter().map(|f| f.0).collect::<Vec<_>>(), [2, 3, 4, 5, 6]);
        store.gate.set(false);
        assert_eq!(read_inside(&store, &zp, left, 1 << 20, &rule, true).unwrap(), []);
        assert_eq!(store.search("packed", None, 10).total, 6);
        drop(store);
        std::fs::remove_dir_all(d).unwrap();
    }

    /// The model is asked with no lock held, so a search is answered however long it takes at a
    /// low priority; and vectors give way between two askings, writing nothing half done.
    #[test]
    fn vectors_give_way_and_never_hold_up_a_search() {
        let d = std::env::temp_dir().join(format!("coxswain-gentle-vectors-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let home = d.join("home");
        std::fs::create_dir_all(&home).unwrap();
        for i in 0..40 {
            std::fs::write(home.join(format!("{i}.txt")), format!("words of file {i} ").repeat(20)).unwrap();
        }
        let cfg = SearchConfig {
            text_roots: vec![home.clone()],
            meaning: true,
            meaning_engine: "ollama".into(),
            meaning_model: "fake".into(),
            ..SearchConfig::default()
        };
        let store = Store::open(&d.join("search.db")).unwrap();
        store.quiet.store(0, Ordering::Relaxed);
        let stop = AtomicBool::new(false);
        scan(&store, &cfg, &stop).unwrap();
        // A server that searches while it is asked, and makes the machine busy at the third asking.
        let (asked, back) = (fake_embed_server(), std::net::TcpListener::bind("127.0.0.1:0").unwrap());
        let at = back.local_addr().unwrap();
        let url = format!("http://{at}");
        store.ms_per_passage.store(1000, Ordering::Relaxed);
        std::thread::scope(|s| {
            let (store, stop) = (&store, &stop);
            // OpenBSD now and then never wakes who waits in a plain connect (#2115).
            let connect = |to| std::net::TcpStream::connect_timeout(&to, crate::test_limit(std::time::Duration::from_secs(10)));
            // The listener is its own: a check that fails in it closes the port, and the next
            // request is refused instead of waiting for ever.
            s.spawn(move || {
                for n in 1.. {
                    let Ok((mut c, _)) = back.accept() else { return };
                    if stop.load(Ordering::Relaxed) {
                        return;
                    }
                    assert!(store.db.try_lock().is_ok(), "the store is free while the model works");
                    if n == 3 {
                        store.gate.set(true);
                    }
                    let mut to = connect(asked.trim_start_matches("http://").parse().unwrap()).unwrap();
                    let (mut c2, mut to2) = (c.try_clone().unwrap(), to.try_clone().unwrap());
                    std::thread::spawn(move || std::io::copy(&mut c2, &mut to2));
                    let _ = std::io::copy(&mut to, &mut c);
                    let _ = c.shutdown(std::net::Shutdown::Both);
                }
            });
            store.set_engine(crate::meaning::Engine::from_config(&SearchConfig { meaning_url: url.clone(), ..cfg.clone() }));
            store.gate.set(false);
            let more = embed(store, stop, None);
            let (left, done) = store.meaning_counts();
            store.gate.set(false);
            let rest = embed(store, stop, None);
            stop.store(true, Ordering::Relaxed);
            let _ = connect(at);
            assert!(more.unwrap(), "there is more to do");
            assert!(left > 0 && left + done == 40, "{left} left, {done} done");
            assert!(!rest.unwrap());
        });
        assert_eq!(store.meaning_counts(), (0, 40));
        drop(store);
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn passages_of_many_files_go_to_the_model_together_and_come_back_to_each() {
        let d = std::env::temp_dir().join(format!("coxswain-embed-batches-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let home = d.join("home");
        std::fs::create_dir_all(&home).unwrap();
        // Many short files of a passage or two, a few long ones, and one the server refuses
        // in the middle of them.
        for i in 0..150 {
            let text = match i {
                70 => "REFUSE ME ".repeat(30),
                i if i % 25 == 0 => format!("long file {i} about apples and pears. ").repeat(400),
                i => format!("note {i}: {} ", ["zebra", "quartz", "lemon", "harbour"][i % 4]).repeat(1 + i % 5),
            };
            std::fs::write(home.join(format!("doc-{i:03}.txt")), text).unwrap();
        }
        let cfg = SearchConfig {
            text_roots: vec![home.clone()],
            meaning: true,
            meaning_engine: "ollama".into(),
            meaning_url: fake_embed_server(),
            meaning_model: "fake".into(),
            ..SearchConfig::default()
        };
        let store = Store::open(&d.join("search.db")).unwrap();
        store.set_engine(crate::meaning::Engine::from_config(&cfg));
        store.gate.hurry.store(true, Ordering::Relaxed);
        store.quiet.store(0, Ordering::Relaxed);
        scan(&store, &cfg, &AtomicBool::new(false)).unwrap();
        assert_eq!(store.meaning_counts(), (0, 149), "all but the refused one");
        let kept = vectors_kept(&d.join("search.db")).unwrap();
        assert!(crate::meaning::same_model(&kept.model, &crate::meaning::config_id(&cfg)), "{kept:?}");
        assert_eq!((kept.files, kept.passages), (149, store.passage_count()), "counted beside the helper that writes");
        // Each file's vectors are the ones it gets alone, in its passages' order.
        let engine = store.engine().unwrap();
        let rows: Vec<(i64, String, String, Option<i64>)> = {
            let db = store.db.lock().unwrap();
            let mut q = db.prepare("SELECT f.id, f.path, coalesce(t.body, ''), f.embedded FROM files f LEFT JOIN text t ON t.rowid = f.id WHERE f.has_text = 1").unwrap();
            q.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))).unwrap().map(Result::unwrap).collect()
        };
        assert_eq!(rows.len(), 150);
        let mut passages = 0;
        for (id, path, body, embedded) in rows {
            let texts: Vec<String> = crate::meaning::passages(&body, &path)
                .iter()
                .map(|p| crate::meaning::shown_to_model(&path, p))
                .collect();
            if path.ends_with("doc-070.txt") {
                assert_eq!(embedded, Some(0), "refused alone");
                continue;
            }
            let alone: Vec<Vec<u8>> = engine.passages(&texts).unwrap().iter().map(|v| crate::meaning::pack(v)).collect();
            let kept: Vec<Vec<u8>> = {
                let db = store.db.lock().unwrap();
                let mut q = db.prepare("SELECT vector FROM chunks WHERE file = ?1 ORDER BY n").unwrap();
                q.query_map([id], |r| r.get(0)).unwrap().map(Result::unwrap).collect()
            };
            assert!(kept == alone, "{path}");
            passages += kept.len();
        }
        assert!(passages > 200, "{passages} passages");
        // Closed first: Windows does not remove a file still open.
        drop(store);
        std::fs::remove_dir_all(d).unwrap();
    }

    /// Stopped with files still queued: the thread making their passages ends too, and only
    /// whole files have vectors.
    #[test]
    fn a_stop_with_files_queued_ends_the_round() {
        let d = std::env::temp_dir().join(format!("coxswain-embed-stop-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let home = d.join("home");
        std::fs::create_dir_all(&home).unwrap();
        for i in 0..40 {
            std::fs::write(home.join(format!("doc-{i:02}.txt")), format!("zebra quartz {i} ").repeat(300)).unwrap();
        }
        let mut cfg = SearchConfig { text_roots: vec![home], history: false, ..SearchConfig::default() };
        let store = Store::open(&d.join("search.db")).unwrap();
        store.gate.hurry.store(true, Ordering::Relaxed);
        store.quiet.store(0, Ordering::Relaxed);
        scan(&store, &cfg, &AtomicBool::new(false)).unwrap();
        cfg.meaning = true;
        cfg.meaning_engine = "ollama".into();
        cfg.meaning_url = fake_embed_server();
        cfg.meaning_model = "fake".into();
        store.set_engine(crate::meaning::Engine::from_config(&cfg));
        assert!(!embed(&store, &AtomicBool::new(true), None).unwrap());
        let (waiting, done) = store.meaning_counts();
        assert!(done > 0 && waiting + done == 40, "{waiting} waiting, {done} done");
        let partial: i64 = store.db.lock().unwrap().query_row("SELECT count(*) FROM files f WHERE embedded IS NULL AND EXISTS (SELECT 1 FROM chunks c WHERE c.file = f.id)", [], |r| r.get(0)).unwrap();
        assert_eq!(partial, 0, "no file has a part of its vectors");
        // Closed first: Windows does not remove a file still open.
        drop(store);
        std::fs::remove_dir_all(d).unwrap();
    }

    /// A file left out (a folder gone from a disk that is here) that scores best does not set
    /// the window the live hits must be in (#1149): "zebra on a road" scores 0.72, below the
    /// hidden file's 1.0 less the window (0.15), and is still found.
    #[test]
    fn hidden_files_do_not_set_the_meaning_window() {
        let d = std::env::temp_dir().join(format!("coxswain-store-window-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("home/old")).unwrap();
        std::fs::write(d.join("home/old/exact.txt"), "zebra quartz ".repeat(50)).unwrap();
        std::fs::write(d.join("home/road.txt"), "zebra on a road ".repeat(50)).unwrap();
        let cfg = SearchConfig {
            text_roots: vec![d.join("home")],
            meaning: true,
            meaning_engine: "ollama".into(),
            meaning_url: fake_embed_server(),
            meaning_model: "fake".into(),
            ..SearchConfig::default()
        };
        let (store, go) = (Store::open(&d.join("search.db")).unwrap(), AtomicBool::new(false));
        store.set_engine(crate::meaning::Engine::from_config(&cfg));
        store.gate.hurry.store(true, Ordering::Relaxed);
        scan(&store, &cfg, &go).unwrap();
        let found = || store.similar("zebra quartz", None, 10).into_iter().map(|h| h.path).collect::<Vec<_>>();
        assert_eq!(found(), [d.join("home/old/exact.txt")], "the window under the best");
        let old = key(&d.join("home/old")).unwrap();
        *store.offline.lock().unwrap() = vec![Offline { at: old.clone(), disk: None, gone: true, mount: None }];
        assert_eq!(found(), [d.join("home/road.txt")]);
        // The hidden files' ids are read once, not at every query (#1262).
        let kept = store.hidden_ids.lock().unwrap().as_ref().map(|k| k.1.clone()).unwrap();
        assert_eq!(found(), [d.join("home/road.txt")]);
        assert!(Arc::ptr_eq(&kept, &store.hidden_ids.lock().unwrap().as_ref().unwrap().1));
        store.forget_away();
        assert!(store.hidden_ids.lock().unwrap().is_none());
        // The sieve gives none of its places to the hidden file.
        let exact: i64 = store.db.lock().unwrap().query_row("SELECT id FROM files WHERE path = ?1", [key(&d.join("home/old/exact.txt")).unwrap()], |r| r.get(0)).unwrap();
        let sieved = store.with_signs(|s| (s.closest(&s.bits[..s.width], 1000, &HashSet::new()), s.closest(&s.bits[..s.width], 1000, &HashSet::from([exact]))));
        assert!(sieved.0.iter().any(|(f, _)| *f == exact) && !sieved.1.is_empty() && sieved.1.iter().all(|(f, _)| *f != exact));
        assert_eq!(store.passages("zebra quartz", None, 10_000).into_iter().map(|p| p.0).collect::<Vec<_>>(), [d.join("home/road.txt")]);
        // Away and left out (Find's line off): the same.
        *store.offline.lock().unwrap() = vec![Offline::path(&old)];
        assert_eq!(store.similar_with("zebra quartz", None, 10, false).unwrap().into_iter().map(|h| h.path).collect::<Vec<_>>(), [d.join("home/road.txt")]);
        drop(store);
        std::fs::remove_dir_all(d).unwrap();
    }

    /// A search by meaning reads the text of the files it shows, not of every candidate.
    #[test]
    fn store_meaning_reads_only_the_files_it_shows() {
        let d = std::env::temp_dir().join(format!("coxswain-store-lazy-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("home")).unwrap();
        for i in 0..40 {
            std::fs::write(
                d.join("home").join(format!("doc-{i}.txt")),
                format!("zebra quartz {i} ").repeat(300),
            )
            .unwrap();
        }
        let cfg = SearchConfig {
            text_roots: vec![d.join("home")],
            meaning: true,
            meaning_engine: "ollama".into(),
            meaning_url: fake_embed_server(),
            meaning_model: "fake".into(),
            ..SearchConfig::default()
        };
        let (store, go) = (
            Store::open(&d.join("search.db")).unwrap(),
            AtomicBool::new(false),
        );
        store.set_engine(crate::meaning::Engine::from_config(&cfg));
        store.gate.hurry.store(true, Ordering::Relaxed);
        scan(&store, &cfg, &go).unwrap();
        assert_eq!(store.meaning_counts(), (0, 40));
        store.bodies_read.store(0, Ordering::Relaxed);
        assert_eq!(store.similar("zebra quartz", None, 5).len(), 5);
        assert_eq!(
            store.bodies_read.load(Ordering::Relaxed),
            5,
            "five files shown, five read"
        );
        store.bodies_read.store(0, Ordering::Relaxed);
        let found = store.passages("zebra quartz", None, 6000);
        assert!(
            !found.is_empty()
                && found
                    .iter()
                    .map(|(p, t, _)| p.as_os_str().len() + 8 + t.len())
                    .sum::<usize>()
                    <= 6000,
            "{found:?}"
        );
        assert!(
            store.bodies_read.load(Ordering::Relaxed) <= ASK_FILES,
            "only the files that can give an excerpt are read"
        );
        drop(store);
        std::fs::remove_dir_all(d).unwrap();
    }

    /// Ask's excerpts: a hit with the passages before and after it, in the file's order, the
    /// strongest file first; the same text in a second file once; neighbours left out when
    /// they do not fit.
    #[test]
    fn ask_excerpts_read_as_a_whole() {
        let d =
            std::env::temp_dir().join(format!("coxswain-store-excerpts-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("home")).unwrap();
        // Letters the question does not have, but for the hit: the fake model counts letters.
        let text = format!(
            "# One\n{}\n# Two\n{}\n# Three\n{}\n# Four\n{}\n",
            "mill kiln ".repeat(30),
            "zebra quartz ".repeat(30),
            "milk hill ".repeat(30),
            "lily silk ".repeat(30)
        );
        std::fs::write(d.join("home/a.md"), &text).unwrap();
        std::fs::write(d.join("home/b.md"), &text).unwrap();
        let cfg = SearchConfig {
            text_roots: vec![d.join("home")],
            meaning: true,
            meaning_engine: "ollama".into(),
            meaning_url: fake_embed_server(),
            meaning_model: "fake".into(),
            ..SearchConfig::default()
        };
        let (store, go) = (
            Store::open(&d.join("search.db")).unwrap(),
            AtomicBool::new(false),
        );
        store.set_engine(crate::meaning::Engine::from_config(&cfg));
        store.gate.hurry.store(true, Ordering::Relaxed);
        scan(&store, &cfg, &go).unwrap();
        let found = store.passages("zebra quartz", None, 10_000);
        assert_eq!(found.len(), 1, "the copy's text is given once: {found:?}");
        assert_eq!(found[0].2, 1, "and stands for the copy");
        let t = &found[0].1;
        let (before, hit, after) = (
            t.find("kiln").unwrap(),
            t.find("zebra").unwrap(),
            t.find("milk").unwrap(),
        );
        assert!(
            before < hit && hit < after && !t.contains("lily"),
            "the hit and its neighbours, in order: {t}"
        );
        let tight = store.passages("zebra quartz", None, 600);
        assert!(
            tight[0].1.contains("zebra") && !tight[0].1.contains("kiln"),
            "{tight:?}"
        );
        drop(store);
        std::fs::remove_dir_all(d).unwrap();
    }

    /// Fifty near copies of one text (a number apart, which the fake model does not see) and
    /// one other source: the copies fold into one source that says it stands for 49 more, and
    /// the other source gets a slot. Without folding the copies took all sixteen.
    #[test]
    fn ask_folds_near_copies_so_another_source_gets_a_slot() {
        let d = std::env::temp_dir().join(format!("coxswain-store-copies-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("home")).unwrap();
        for i in 0..50 {
            std::fs::write(
                d.join("home").join(format!("copy-{i}.txt")),
                format!("zebra quartz {i} ").repeat(30),
            )
            .unwrap();
        }
        std::fs::write(d.join("home/real.txt"), "zebra quartz milk ".repeat(30)).unwrap();
        let cfg = SearchConfig {
            text_roots: vec![d.join("home")],
            meaning: true,
            meaning_engine: "ollama".into(),
            meaning_url: fake_embed_server(),
            meaning_model: "fake".into(),
            ..SearchConfig::default()
        };
        let (store, go) = (Store::open(&d.join("search.db")).unwrap(), AtomicBool::new(false));
        store.set_engine(crate::meaning::Engine::from_config(&cfg));
        store.gate.hurry.store(true, Ordering::Relaxed);
        scan(&store, &cfg, &go).unwrap();
        let found = store.passages("zebra quartz", None, 20_000);
        let names: Vec<String> = found
            .iter()
            .map(|(p, _, n)| format!("{} {n}", p.file_name().unwrap().to_string_lossy()))
            .collect();
        assert_eq!(found.len(), 2, "{names:?}");
        assert!(names[0].starts_with("copy-") && names[0].ends_with(" 49"), "{names:?}");
        assert_eq!(names[1], "real.txt 0");
        drop(store);
        std::fs::remove_dir_all(d).unwrap();
    }

    /// Vectors of passages cut the old way (scheme 1: the first 960 words) are dropped when the
    /// store is opened, the text stays, and the files get new ones, the last changed first;
    /// vectors of this scheme stay, whatever model tag the store names.
    #[test]
    fn store_renews_vectors_of_an_older_passage_scheme() {
        let d = std::env::temp_dir().join(format!("coxswain-store-renew-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("home")).unwrap();
        for i in 0..3 {
            std::fs::write(
                d.join("home").join(format!("doc-{i}.txt")),
                format!("zebra quartz {i} ").repeat(600),
            )
            .unwrap();
        }
        let cfg = SearchConfig {
            text_roots: vec![d.join("home")],
            meaning: true,
            meaning_engine: "ollama".into(),
            meaning_url: fake_embed_server(),
            meaning_model: "fake".into(),
            ..SearchConfig::default()
        };
        let go = AtomicBool::new(false);
        let open = || {
            let store = Store::open(&d.join("search.db")).unwrap();
            store.set_engine(crate::meaning::Engine::from_config(&cfg));
            store.gate.hurry.store(true, Ordering::Relaxed);
            store
        };
        let store = open();
        assert_eq!(
            store.renewing.load(Ordering::Relaxed),
            0,
            "a new store has nothing to renew"
        );
        scan(&store, &cfg, &go).unwrap();
        assert_eq!(store.meaning_counts(), (0, 3));
        let chunks = |s: &Store| {
            s.db.lock()
                .unwrap()
                .query_row("SELECT count(*) FROM chunks", [], |r| r.get::<_, i64>(0))
                .unwrap()
        };
        assert!(
            chunks(&store) > 3 * 8,
            "the whole of each file, not its first eight passages"
        );
        // Scheme 1, as a store from before had it (no `passages` in its meta).
        store.db.lock().unwrap().execute_batch("DELETE FROM meta WHERE key = 'passages'; UPDATE files SET modified = 5 WHERE path LIKE '%doc-1.txt'").unwrap();
        drop(store);

        let store = open();
        assert_eq!(store.renewing.load(Ordering::Relaxed), 3);
        drop(store);
        let store = open();
        assert_eq!(
            store.renewing.load(Ordering::Relaxed),
            3,
            "still renewing after a restart, or when another process opened the store first"
        );
        assert_eq!(
            (store.meaning_counts(), chunks(&store)),
            ((3, 0), 0),
            "the vectors went"
        );
        assert_eq!(store.search("zebra", None, 10).total, 3, "the text stayed");
        let first = store
            .unembedded(3)
            .unwrap()
            .into_iter()
            .map(|(_, path, _)| path)
            .collect::<Vec<_>>();
        assert!(
            first[2].ends_with("doc-1.txt"),
            "the last changed first: {first:?}"
        );
        scan(&store, &cfg, &go).unwrap();
        assert_eq!(store.meaning_counts(), (0, 3));
        assert_eq!(store.renewing.load(Ordering::Relaxed), 0, "renewed");
        let had = chunks(&store);
        drop(store);

        // This scheme: left alone, also when the model's id gains a tag (that is the model's
        // check, not this one).
        let store = open();
        store.db.lock().unwrap().execute("INSERT OR REPLACE INTO meta(key, value) VALUES ('meaning_model', 'ollama:fake:latest')", []).unwrap();
        drop(store);
        let store = open();
        assert_eq!(
            (
                store.renewing.load(Ordering::Relaxed),
                store.meaning_counts(),
                chunks(&store)
            ),
            (0, (0, 3), had)
        );
        drop(store);
        std::fs::remove_dir_all(d).unwrap();
    }

    /// A store whose passages a newer Coxswain cut keeps its vectors when an older one opens it.
    #[test]
    fn an_older_scheme_keeps_the_vectors_of_a_newer_one() {
        let d = std::env::temp_dir().join(format!("coxswain-store-newer-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let store = Store::open(&d.join("search.db")).unwrap();
        {
            let db = store.db.lock().unwrap();
            db.execute("INSERT INTO files(id, path, size, modified, has_text, embedded) VALUES (1, '/a.txt', 1, 1, 1, 1)", []).unwrap();
            db.execute("INSERT INTO chunks(file, n, vector) VALUES (1, 0, x'00')", []).unwrap();
            db.execute("INSERT OR REPLACE INTO meta(key, value) VALUES ('passages', '999')", []).unwrap();
        }
        drop(store);
        let store = Store::open(&d.join("search.db")).unwrap();
        assert_eq!(store.renewing.load(Ordering::Relaxed), 0);
        let db = store.db.lock().unwrap();
        let one = |q: &str| db.query_row(q, [], |r| r.get::<_, String>(0)).unwrap();
        assert_eq!(one("SELECT CAST(count(*) AS TEXT) FROM chunks"), "1", "the vectors stayed");
        assert_eq!(one("SELECT value FROM meta WHERE key = 'passages'"), "999");
        drop(db);
        drop(store);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// `bge-m3` picked again from Ollama's list as `bge-m3:latest`, or the same weights under
    /// another name, keep the vectors; another model does not.
    #[test]
    fn vectors_stay_when_only_the_way_the_model_is_written_changes() {
        assert!(crate::meaning::same_model(
            "ollama:bge-m3",
            "ollama:bge-m3:latest"
        ));
        assert!(!crate::meaning::same_model(
            "ollama:bge-m3",
            "ollama:nomic-embed-text"
        ));
        assert!(!crate::meaning::same_model(
            "openai:bge-m3",
            "ollama:bge-m3"
        ));
        let d = std::env::temp_dir().join(format!("coxswain-store-model-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let store = Store::open(&d.join("search.db")).unwrap();
        let vectors = || {
            let db = store.db.lock().unwrap();
            db.execute("INSERT OR IGNORE INTO files(id, path, size, modified, has_text) VALUES (1, '/a.txt', 1, 1, 1)", []).unwrap();
            db.execute(
                "INSERT OR REPLACE INTO chunks(file, n, vector) VALUES (1, 0, x'00')",
                [],
            )
            .unwrap();
            db.execute("UPDATE files SET embedded = 1", []).unwrap();
        };
        store.model_is("ollama:bge-m3", None).unwrap();
        vectors();
        store
            .model_is("ollama:bge-m3:latest", Some("sha256:1"))
            .unwrap();
        assert_eq!(
            store.meaning_counts(),
            (0, 1),
            "the same model with its tag"
        );
        store
            .model_is("ollama:m3-renamed:latest", Some("sha256:1"))
            .unwrap();
        assert_eq!(
            store.meaning_counts(),
            (0, 1),
            "the same weights under another name"
        );
        store
            .model_is("ollama:nomic-embed-text:latest", Some("sha256:2"))
            .unwrap();
        assert_eq!(
            store.meaning_counts(),
            (1, 0),
            "another model: the vectors go"
        );
        // A model named from Hugging Face marks the store so an older Coxswain leaves it alone;
        // the default one's id takes the mark off again.
        let version = || store.db.lock().unwrap().pragma_query_value(None, "user_version", |r| r.get::<_, i32>(0)).unwrap();
        store.model_is("builtin:org/bge@aaaaaaaa", None).unwrap();
        assert_eq!(version(), NAMED);
        store.model_is("builtin:multilingual-e5-small@614241f6", None).unwrap();
        assert_eq!(version(), VERSION);
        store.model_is("ollama:nomic-embed-text:latest", Some("sha256:2")).unwrap();
        // An Ollama model, then one without a digest (built in), then the first again: the
        // vectors made between are that model's, and go (#963).
        vectors();
        store.model_is("builtin:bge-small", None).unwrap();
        assert_eq!(store.meaning_counts(), (1, 0), "a model without a digest");
        vectors();
        store
            .model_is("ollama:nomic-embed-text:latest", Some("sha256:2"))
            .unwrap();
        assert_eq!(
            store.meaning_counts(),
            (1, 0),
            "back from a model without a digest: its vectors go"
        );
        drop(store);
        std::fs::remove_dir_all(d).unwrap();
    }

    /// The same weights under another name, and a server that does not say so: the vectors neither
    /// go nor count as the new name's. Once it answers they stay, or go when it is another model.
    #[test]
    fn a_server_that_does_not_answer_is_never_the_same_model() {
        let d = std::env::temp_dir().join(format!("coxswain-store-unanswered-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("home")).unwrap();
        std::fs::write(d.join("home/a.txt"), "zebra quartz ".repeat(20)).unwrap();
        let says = |other: &str| Some(format!(r#"{{"models":[{{"name":"fake:latest","digest":"1"}},{{"name":"renamed:latest","digest":"1"}},{{"name":"other:latest","digest":"{other}"}}]}}"#));
        let tags = Arc::new(Mutex::new(says("2")));
        let cfg = |model: &str, url: &str| SearchConfig {
            text_roots: vec![d.join("home")],
            meaning: true,
            meaning_engine: "ollama".into(),
            meaning_url: url.into(),
            meaning_model: model.into(),
            ..SearchConfig::default()
        };
        let url = fake_ollama_server(tags.clone());
        let store = Store::open(&d.join("search.db")).unwrap();
        store.gate.hurry.store(true, Ordering::Relaxed);
        store.quiet.store(0, Ordering::Relaxed);
        let go = |model: &str| {
            let cfg = cfg(model, &url);
            store.set_engine(crate::meaning::Engine::from_config(&cfg));
            scan(&store, &cfg, &AtomicBool::new(false)).unwrap();
            let down = store.meaning_error.lock().unwrap().is_some();
            (store.meaning_counts().1, down, store.similar("zebra quartz", None, 10).len())
        };
        let kept = || vectors_kept(&d.join("search.db")).unwrap();
        assert_eq!(go("fake"), (1, false, 1));
        assert_eq!((kept().model.as_str(), kept().digest.as_deref()), ("ollama:fake:latest", Some("1")));
        for model in ["renamed", "other"] {
            *tags.lock().unwrap() = None;
            assert_eq!(go(model), (1, true, 0), "{model}: kept, and not searched as its own");
            assert_eq!(kept().model, "ollama:fake:latest");
        }
        // Nor does an answer that is no list say anything.
        for odd in ["<html>", ""] {
            *tags.lock().unwrap() = Some(odd.into());
            assert_eq!(go("renamed"), (1, true, 0), "{odd:?}");
        }
        let made = |s: &Store| s.db.lock().unwrap().query_row("SELECT max(rowid) FROM chunks", [], |r| r.get::<_, i64>(0)).unwrap();
        let before = made(&store);
        *tags.lock().unwrap() = says("2");
        assert_eq!(go("renamed"), (1, false, 1));
        assert_eq!((made(&store), kept().model.as_str()), (before, "ollama:renamed:latest"), "it answers: the same weights, nothing made again");
        assert_eq!(go("other"), (1, false, 1));
        assert_eq!(kept().digest.as_deref(), Some("2"), "another model: made again");
        // The question before the change says the same: nothing for the same weights, asked for
        // another model and while the server does not answer.
        let asks = |model: &str| crate::meaning::change_notice(&cfg("other", &url), &cfg(model, &url), Some(kept())).is_some();
        assert!(asks("renamed"));
        *tags.lock().unwrap() = says("1");
        assert!(asks("fake"), "the list now gives both names one digest; the vectors were made with another");
        *tags.lock().unwrap() = says("2").map(|t| t.replace(r#""1""#, r#""2""#));
        assert!(!asks("renamed"));
        *tags.lock().unwrap() = None;
        assert!(asks("renamed"), "no answer: asked");
        drop(store);
        std::fs::remove_dir_all(d).unwrap();
    }

    /// Other weights under the same name (the model pulled again, another server's): the vectors
    /// are kept, not searched, none is added, until the server has the old weights again or the
    /// user has every file read again. The same yes is the way out when the server never says.
    /// Known at the scan's start, so on battery too, where nothing is embedded.
    #[test]
    fn other_weights_under_the_same_name_wait_for_the_user() {
        let d = std::env::temp_dir().join(format!("coxswain-store-same-name-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("home")).unwrap();
        std::fs::write(d.join("home/a.txt"), "zebra quartz ".repeat(20)).unwrap();
        let says = |digest: &str| Some(format!(r#"{{"models":[{{"name":"fake:latest","digest":"{digest}"}},{{"name":"renamed:latest","digest":"{digest}"}}]}}"#));
        let tags = Arc::new(Mutex::new(says("1")));
        let url = fake_ollama_server(tags.clone());
        let cfg = |model: &str| SearchConfig {
            text_roots: vec![d.join("home")],
            meaning: true,
            meaning_engine: "ollama".into(),
            meaning_url: url.clone(),
            meaning_model: model.into(),
            ..SearchConfig::default()
        };
        let open = |model: &str| {
            let store = Store::open(&d.join("search.db")).unwrap();
            store.gate.hurry.store(true, Ordering::Relaxed);
            store.quiet.store(0, Ordering::Relaxed);
            store.set_engine(crate::meaning::Engine::from_config(&cfg(model)));
            store
        };
        // `began`: the scan's start alone, as far as one on battery comes with the vectors.
        let go = |store: &Store, model: &str, began: bool| {
            scan(store, &cfg(model), &AtomicBool::new(began)).unwrap();
            (store.meaning_counts(), store.similar("zebra quartz", None, 10).len(), store.vectors_held())
        };
        let digest = || vectors_kept(&d.join("search.db")).unwrap().digest;
        let changed = || Some(Held::Changed("2".into()));
        let store = open("fake");
        assert_eq!(go(&store, "fake", false), ((0, 1), 1, None));
        *tags.lock().unwrap() = says("2");
        std::fs::write(d.join("home/b.txt"), "quartz zebra ".repeat(20)).unwrap();
        assert_eq!(go(&store, "fake", true).1, 0, "known before anything is read");
        assert_eq!(go(&store, "fake", false), ((1, 1), 0, changed()), "kept, not searched, none added");
        assert_eq!(digest().as_deref(), Some("1"));
        drop(store);
        // So it stays in a new helper, before it has asked the server and when that is down.
        let store = open("fake");
        assert_eq!((store.similar("zebra quartz", None, 10).len(), store.vectors_held()), (0, changed()));
        *tags.lock().unwrap() = None;
        assert_eq!(go(&store, "fake", false), ((1, 1), 0, changed()));
        // The old weights are back: as if nothing had been.
        *tags.lock().unwrap() = says("1");
        assert_eq!(go(&store, "fake", false), ((0, 2), 2, None));
        // A yes with nothing held does nothing; with other weights everything is made with them.
        store.read_again().unwrap();
        assert_eq!(store.meaning_counts(), (0, 2));
        *tags.lock().unwrap() = says("2");
        assert_eq!(go(&store, "fake", false), ((0, 2), 0, changed()));
        store.read_again().unwrap();
        assert_eq!((store.meaning_counts(), store.vectors_held()), ((2, 0), None));
        assert_eq!(go(&store, "fake", false), ((0, 2), 2, None));
        assert_eq!(digest().as_deref(), Some("2"));
        // Another name, and a server that never says: held until the yes, then made without it.
        *tags.lock().unwrap() = None;
        store.set_engine(crate::meaning::Engine::from_config(&cfg("renamed")));
        assert_eq!(go(&store, "renamed", false), ((0, 2), 0, Some(Held::Unsaid)));
        store.read_again().unwrap();
        assert_eq!(go(&store, "renamed", false), ((0, 2), 2, None));
        assert_eq!(digest(), None);
        // It says at last: these weights are the ones the vectors were made with.
        *tags.lock().unwrap() = says("3");
        assert_eq!(go(&store, "renamed", false), ((0, 2), 2, None));
        assert_eq!(digest().as_deref(), Some("3"));
        // The same name on another server that never says: held too, also in a new helper before
        // its first scan, until back at the first server or the yes.
        let elsewhere = SearchConfig { meaning_url: fake_ollama_server(Arc::default()), ..cfg("renamed") };
        store.set_engine(crate::meaning::Engine::from_config(&elsewhere));
        scan(&store, &elsewhere, &AtomicBool::new(false)).unwrap();
        assert_eq!((store.meaning_counts(), store.vectors_held()), ((0, 2), Some(Held::Unsaid)));
        // Nor does a list that does not name the model say anything.
        let unlisted = SearchConfig { meaning_url: fake_ollama_server(Arc::new(Mutex::new(Some(r#"{"models":[]}"#.into())))), ..cfg("renamed") };
        store.set_engine(crate::meaning::Engine::from_config(&unlisted));
        scan(&store, &unlisted, &AtomicBool::new(false)).unwrap();
        assert_eq!((store.meaning_counts(), store.vectors_held()), ((0, 2), Some(Held::Unsaid)));
        drop(store);
        let store = open("renamed");
        assert_eq!(store.vectors_held(), Some(Held::Unsaid));
        *tags.lock().unwrap() = None;
        assert_eq!(go(&store, "renamed", false), ((0, 2), 2, None), "the first server, not answering now, is still the one they were made with");
        *tags.lock().unwrap() = says("3");
        // Vectors that are all being made again already wait for nobody.
        store.db.lock().unwrap().execute_batch("UPDATE files SET embedded = NULL; UPDATE meta SET value = 'stale' WHERE key = 'meaning_digest'").unwrap();
        assert_eq!(go(&store, "renamed", false), ((0, 2), 2, None));
        // Another model is taken at the scan's start, on battery too: found by it at once, as its
        // weights are the same.
        store.set_engine(crate::meaning::Engine::from_config(&cfg("fake")));
        assert_eq!(go(&store, "fake", true), ((0, 2), 2, None));
        drop(store);
        std::fs::remove_dir_all(d).unwrap();
    }

    /// Other weights are noticed while reading is paused by hand and while it waits for an idle
    /// machine, with nothing read for it; and the files without vectors, which then wait for the
    /// user, are not said to wait for the machine.
    #[test]
    fn other_weights_are_noticed_while_reading_waits() {
        let d = std::env::temp_dir().join(format!("coxswain-store-weights-wait-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("home")).unwrap();
        // Of two sizes, so there is nothing to hash.
        std::fs::write(d.join("home/a.txt"), "zebra quartz ".repeat(20)).unwrap();
        std::fs::write(d.join("home/b.txt"), "quartz zebra ".repeat(30)).unwrap();
        let says = |digest: &str| Some(format!(r#"{{"models":[{{"name":"fake:latest","digest":"{digest}"}}]}}"#));
        let tags = Arc::new(Mutex::new(says("1")));
        let cfg = SearchConfig {
            text_roots: vec![d.join("home")],
            meaning: true,
            meaning_engine: "ollama".into(),
            meaning_url: fake_ollama_server(tags.clone()),
            meaning_model: "fake".into(),
            ..SearchConfig::default()
        };
        let store = Store::open(&d.join("search.db")).unwrap();
        store.quiet.store(0, Ordering::Relaxed);
        store.set_engine(crate::meaning::Engine::from_config(&cfg));
        scan(&store, &cfg, &AtomicBool::new(false)).unwrap();
        assert_eq!(store.meaning_counts(), (0, 2));
        store.db.lock().unwrap().execute_batch("UPDATE files SET embedded = NULL WHERE path LIKE '%b.txt'").unwrap();
        let limit = crate::test_limit(Duration::from_secs(30));
        let until = |what: &str, f: &dyn Fn() -> bool| {
            let t = Instant::now() + limit;
            while !f() {
                assert!(Instant::now() < t, "{what}");
                std::thread::sleep(Duration::from_millis(20));
            }
        };
        let go = AtomicBool::new(false);
        // The server is asked again now, as after ten minutes.
        let again = || {
            *store.weights.lock().unwrap() = None;
            store.gate.bell.ring();
        };
        store.gate.pause(true);
        *tags.lock().unwrap() = says("2");
        again();
        std::thread::scope(|s| {
            s.spawn(|| keep_current(&store, &cfg, &go, None));
            struct End<'a>(&'a AtomicBool);
            impl Drop for End<'_> {
                fn drop(&mut self) {
                    self.0.store(true, Ordering::Relaxed);
                }
            }
            let _end = End(&go);
            until("noticed while paused by hand", &|| store.vectors_held() == Some(Held::Changed("2".into())));
            // The old weights are back: the file without vectors waits for the machine again.
            *tags.lock().unwrap() = says("1");
            again();
            until("the old weights", &|| store.vectors_held().is_none());
            store.gate.set(true);
            store.gate.pause(false);
            until("it waits for an idle machine", &|| store.idle_wait.load(Ordering::Relaxed));
            // Other weights: it waits for the user, which *Read now* would not end.
            *tags.lock().unwrap() = says("2");
            again();
            until("noticed on a busy machine", &|| store.vectors_held() == Some(Held::Changed("2".into())));
            until("nothing waits for the machine", &|| !store.idle_wait.load(Ordering::Relaxed));
            assert_eq!(store.meaning_counts(), (1, 1), "nothing was made meanwhile");
        });
        // Another name: its vectors go with the scan, which a pause by hand holds, never with this.
        let named = SearchConfig { meaning_model: "another".into(), ..cfg.clone() };
        store.set_engine(crate::meaning::Engine::from_config(&named));
        let waited = std::cell::Cell::new(false);
        watch_weights(&store, &|| waited.get(), &|_, _| waited.set(true));
        assert!(store.weights.lock().unwrap().is_some() && store.has_vectors(), "asked, and kept");
        assert_eq!(crate::find::nothing_close(&store, Some(&d), None), Some(crate::find::Off::MeaningMaking(0, 2)), "why Ask finds nothing");
        assert_eq!(crate::find::nothing_close(&store, Some(&d.join("elsewhere")), None), None, "nothing waits there");
        drop(store);
        std::fs::remove_dir_all(d).unwrap();
    }

    /// The weights are looked at every ten minutes and no more often, also with no model and with
    /// a server that said nothing; another model and the end are noticed at once.
    #[test]
    fn the_weights_are_not_looked_at_again_and_again() {
        let d = std::env::temp_dir().join(format!("coxswain-store-weights-sleep-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let store = Store::open(&d.join("search.db")).unwrap();
        // The waits asked for, none of them waited; over after three.
        let waits = |store: &Store| {
            let waits = Mutex::new(vec![]);
            watch_weights(store, &|| waits.lock().unwrap().len() == 3, &|_, most| waits.lock().unwrap().push(most));
            waits.into_inner().unwrap()
        };
        assert_eq!(waits(&store), [WEIGHTS_AGAIN; 3], "without a model");
        let nobody = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
        let cfg = SearchConfig { meaning: true, meaning_engine: "ollama".into(), meaning_url: format!("http://{nobody}"), meaning_model: "fake".into(), ..SearchConfig::default() };
        store.set_engine(crate::meaning::Engine::from_config(&cfg));
        let after = waits(&store);
        assert!(matches!(*store.weights.lock().unwrap(), Some((_, Err(())))), "asked once, and nothing said");
        assert!(after.iter().all(|w| *w > WEIGHTS_AGAIN / 2), "{after:?}");
        // Asleep for ten minutes: only the bell ends the wait within the test.
        store.set_engine(None);
        let over = AtomicBool::new(false);
        let (asleep, sleeps) = std::sync::mpsc::channel();
        std::thread::scope(|s| {
            s.spawn(|| {
                let asleep = asleep;
                watch_weights(&store, &|| over.load(Ordering::Relaxed), &|heard, most| {
                    if most == WEIGHTS_AGAIN {
                        asleep.send(()).unwrap();
                    }
                    store.gate.bell.wait(heard, most);
                });
            });
            let limit = crate::test_limit(Duration::from_secs(30));
            sleeps.recv_timeout(limit).unwrap();
            store.set_engine(crate::meaning::Engine::from_config(&cfg));
            let t = Instant::now() + limit;
            while store.weights.lock().unwrap().is_none() {
                assert!(Instant::now() < t, "another model is not noticed");
                std::thread::sleep(Duration::from_millis(20));
            }
            store.set_engine(None);
            sleeps.recv_timeout(limit).unwrap();
            over.store(true, Ordering::Relaxed);
            store.gate.bell.ring();
        });
        // A server that came after the first question is asked again with the next query it answers.
        let (heard, said) = (store.gate.bell.heard(), || store.weights.lock().unwrap().is_some());
        *store.weights.lock().unwrap() = Some((Instant::now(), Ok(None)));
        store.server_is_back();
        assert!(said() && store.gate.bell.heard() == heard, "it has said");
        *store.weights.lock().unwrap() = Some((Instant::now(), Err(())));
        store.server_is_back();
        assert!(!said() && store.gate.bell.heard() > heard, "asked again");
        // It refuses that and answers questions: not asked with each of them.
        *store.weights.lock().unwrap() = Some((Instant::now(), Err(())));
        store.server_is_back();
        assert!(said(), "once in ten minutes");
        // What the store's loop waits for rings too.
        let rings = |f: &dyn Fn()| {
            let before = store.gate.bell.heard();
            f();
            store.gate.bell.heard() > before
        };
        assert!(rings(&|| store.gate.read_now()) && rings(&|| store.gate.pause(true)) && rings(&|| store.gate.set(true)));
        assert!(rings(&|| store.clear().unwrap()) && !rings(&|| store.gate.pause(true)), "only when it changes");
        drop(store);
        std::fs::remove_dir_all(d).unwrap();
    }

    /// An app older than the helper gets a reason it can read, else it drops the whole answer.
    #[test]
    fn an_older_app_is_told_of_changed_weights_in_words() {
        let off = crate::find::Off::MeaningChanged("ollama:m".into(), 3);
        assert_eq!(off.clone().for_app("1.0.0"), crate::find::Off::MeaningError(off.text()));
        assert_eq!(off.clone().for_app(crate::update::VERSION), off);
    }

    /// A store from before #963 was fixed: an Ollama model with its digest may hold another
    /// model's vectors, so they are made again once, as a renewal; a digest left beside a model
    /// without one goes and the vectors stay. A new store, and a store repaired once, keep theirs.
    #[test]
    fn stores_that_may_hold_another_models_vectors_are_repaired_once() {
        let d = std::env::temp_dir().join(format!("coxswain-store-one-model-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let path = d.join("search.db");
        let store = Store::open(&path).unwrap();
        let set = |store: &Store, model: &str, digest: Option<&str>| {
            let db = store.db.lock().unwrap();
            db.execute_batch("DELETE FROM meta WHERE key IN ('one_model', 'meaning_digest', 'renew');
                INSERT OR IGNORE INTO files(id, path, size, modified, has_text) VALUES (1, '/a.txt', 1, 1, 1), (2, '/b.txt', 1, 1, 1);
                INSERT OR REPLACE INTO chunks(file, n, vector) VALUES (1, 0, x'00'), (2, 0, x'00');
                UPDATE files SET embedded = 1;").unwrap();
            db.execute("INSERT OR REPLACE INTO meta(key, value) VALUES ('meaning_model', ?1)", [model]).unwrap();
            if let Some(g) = digest {
                db.execute("INSERT OR REPLACE INTO meta(key, value) VALUES ('meaning_digest', ?1)", [g]).unwrap();
            }
        };
        let digest = |store: &Store| {
            store.db.lock().unwrap()
                .query_row("SELECT value FROM meta WHERE key = 'meaning_digest'", [], |r| r.get::<_, String>(0))
                .ok()
        };
        assert_eq!((store.renewing.load(Ordering::Relaxed), store.meaning_counts()), (0, (0, 0)), "a new store");
        set(&store, "ollama:bge-m3:latest", Some("sha256:1"));
        drop(store);
        let store = Store::open(&path).unwrap();
        assert_eq!(
            (store.renewing.load(Ordering::Relaxed), store.meaning_counts()),
            (2, (2, 0)),
            "an Ollama model with its digest: every vector made again"
        );
        assert_eq!(digest(&store).as_deref(), Some("sha256:1"), "the digest stays");
        // The old vectors stay until each file has new ones: found meanwhile, with the server
        // stopped or search by meaning off too (#1262). The notice names the reason.
        let chunks: i64 = store.db.lock().unwrap().query_row("SELECT count(*) FROM chunks", [], |r| r.get(0)).unwrap();
        assert_eq!((chunks, store.renew_model.load(Ordering::Relaxed)), (2, true));
        // A file that ends without new ones (refused, unreadable) loses the kept ones: another
        // model's never stay for good.
        store.drop_old(1).unwrap();
        let left: i64 = store.db.lock().unwrap().query_row("SELECT count(*) FROM chunks WHERE file = 1", [], |r| r.get(0)).unwrap();
        assert_eq!(left, 0);
        store.db.lock().unwrap().execute("INSERT INTO chunks(file, n, vector) VALUES (1, 0, x'00')", []).unwrap();
        drop(store);
        let store = Store::open(&path).unwrap();
        assert_eq!(store.renewing.load(Ordering::Relaxed), 2, "still renewing after a restart");
        // Its new vectors made: opened again, nothing goes.
        store.db.lock().unwrap().execute_batch("INSERT OR REPLACE INTO chunks(file, n, vector) VALUES (1, 0, x'00'); UPDATE files SET embedded = 1; DELETE FROM meta WHERE key = 'renew';").unwrap();
        drop(store);
        let store = Store::open(&path).unwrap();
        assert_eq!((store.renewing.load(Ordering::Relaxed), store.meaning_counts()), (0, (0, 2)), "repaired once only");

        // The built-in model with the digest of the Ollama model before it.
        set(&store, "builtin:bge-small", Some("sha256:1"));
        drop(store);
        let store = Store::open(&path).unwrap();
        assert_eq!((store.renewing.load(Ordering::Relaxed), store.meaning_counts()), (0, (0, 2)), "its vectors stay");
        assert_eq!(digest(&store), None, "the digest left behind goes");
        // Without it, the Ollama model coming back cannot keep the built-in model's vectors.
        store.model_is("ollama:bge-m3:latest", Some("sha256:1")).unwrap();
        assert_eq!(store.meaning_counts(), (2, 0));

        // A renewal under way: its count stands when it is the larger.
        set(&store, "ollama:bge-m3:latest", Some("sha256:1"));
        store.db.lock().unwrap().execute("INSERT OR REPLACE INTO meta(key, value) VALUES ('renew', '7')", []).unwrap();
        drop(store);
        let store = Store::open(&path).unwrap();
        assert_eq!((store.renewing.load(Ordering::Relaxed), store.meaning_counts()), (7, (2, 0)));
        // Passages a newer Coxswain cut: its vectors stay.
        set(&store, "ollama:bge-m3:latest", Some("sha256:1"));
        store.db.lock().unwrap().execute("INSERT OR REPLACE INTO meta(key, value) VALUES ('passages', '999')", []).unwrap();
        drop(store);
        let store = Store::open(&path).unwrap();
        assert_eq!((store.renewing.load(Ordering::Relaxed), store.meaning_counts()), (0, (0, 2)), "a newer version's vectors");
        store.db.lock().unwrap().execute("INSERT OR REPLACE INTO meta(key, value) VALUES ('passages', ?1)", [crate::meaning::SCHEME]).unwrap();

        // An Ollama model whose server never gave a digest: its vectors stay.
        set(&store, "ollama:bge-m3:latest", None);
        drop(store);
        let store = Store::open(&path).unwrap();
        assert_eq!((store.renewing.load(Ordering::Relaxed), store.meaning_counts()), (0, (0, 2)));
        drop(store);
        std::fs::remove_dir_all(d).unwrap();
    }

    /// A large store: 20,000 files of 100 passages, 1,024 numbers each (bge-m3's), made once in
    /// `COXSWAIN_BENCH_DIR` (the temp folder by default). What the signs take in memory, and
    /// what a search costs: `cargo test --release -p coxswain-core --lib perf_meaning_large --
    /// --ignored --nocapture`. The numbers are in docs/reference/performance.md.
    #[test]
    #[ignore]
    fn perf_meaning_large_store() {
        const FILES: i64 = 20_000;
        const PER: i64 = 100;
        const DIMS: usize = 1024;
        let dir =
            std::env::var_os("COXSWAIN_BENCH_DIR").map_or_else(std::env::temp_dir, PathBuf::from);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("meaning-large.db");
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        let mut unit = || {
            let v: Vec<f32> = (0..DIMS)
                .map(|_| {
                    seed ^= seed << 13;
                    seed ^= seed >> 7;
                    seed ^= seed << 17;
                    (seed >> 40) as f32 / (1u64 << 24) as f32 - 0.5
                })
                .collect();
            let n = v.iter().map(|x| x * x).sum::<f32>().sqrt();
            v.into_iter().map(|x| x / n).collect::<Vec<f32>>()
        };
        let store = Store::open(&path).unwrap();
        if store.meaning_counts().1 < FILES as usize {
            let t = Instant::now();
            let mut db = store.db.lock().unwrap();
            let tx = db.transaction().unwrap();
            let words =
                "the launch plan and the fuel budget for the flight, written out in plain words "
                    .repeat(8);
            for f in 1..=FILES {
                tx.execute("INSERT INTO files(id, path, size, modified, has_text, embedded) VALUES (?1, ?2, 1, 1, 1, 1)", params![f, format!("/home/u/docs/doc-{f}.txt")]).unwrap();
                tx.execute(
                    "INSERT INTO text(rowid, body) VALUES (?1, ?2)",
                    params![
                        f,
                        (0..PER)
                            .map(|_| words.as_str())
                            .collect::<Vec<_>>()
                            .join("\n\n")
                    ],
                )
                .unwrap();
                for n in 0..PER {
                    tx.execute(
                        "INSERT INTO chunks(file, n, vector) VALUES (?1, ?2, ?3)",
                        params![f, n, crate::meaning::pack(&unit())],
                    )
                    .unwrap();
                }
            }
            tx.commit().unwrap();
            println!("made in {:.0} s", t.elapsed().as_secs_f64());
        }
        println!("store: {} MB", store.bytes() >> 20);
        let q = unit();
        let t = Instant::now();
        let (count, bytes) = store.with_signs(|s| {
            (
                s.files.len(),
                s.bits.capacity() * 8 + s.files.capacity() * 8 + s.ns.capacity(),
            )
        });
        println!(
            "signs of {count} passages: {} MB, read in {:.0} ms",
            bytes >> 20,
            t.elapsed().as_secs_f64() * 1000.0
        );
        let wanted = crate::meaning::signs(&crate::meaning::pack(&q));
        let db = store.db.lock().unwrap();
        for _ in 0..3 {
            let t = Instant::now();
            let close = store.with_signs(|s| s.closest(&wanted, 1000, &HashSet::new()));
            let sieve = t.elapsed().as_secs_f64() * 1000.0;
            let t = Instant::now();
            let mut vec = db
                .prepare_cached("SELECT vector FROM chunks WHERE file = ?1 AND n = ?2")
                .unwrap();
            let scored: Vec<f32> = close
                .iter()
                .filter_map(|(f, n)| {
                    vec.query_row(params![f, *n as i64], |r| {
                        Ok(crate::meaning::score(r.get_ref(0)?.as_blob()?, &q))
                    })
                    .ok()
                })
                .collect();
            println!(
                "sieve {sieve:.1} ms, {} vectors scored in {:.1} ms",
                scored.len(),
                t.elapsed().as_secs_f64() * 1000.0
            );
        }
        let long =
            "the launch plan and the fuel budget for the flight, written out in plain words "
                .repeat(2000);
        for _ in 0..3 {
            let t = Instant::now();
            let n = crate::meaning::passages(&long, "long.txt").len();
            println!(
                "passages of a 30,000-word text: {n} in {:.1} ms",
                t.elapsed().as_secs_f64() * 1000.0
            );
        }
    }

    /// The vectors come from a server (a fake one, so the test does not depend on what runs on
    /// the machine), through Ollama's API and the OpenAI one; a switch of model redoes them, and
    /// a server that does not answer leaves the files to wait.
    #[test]
    fn store_takes_its_vectors_from_a_server() {
        takes_vectors_from(&fake_embed_server(), "fake", "fake");
    }

    /// The same against the Ollama on this machine, with a small embedding model pulled
    /// (`ollama pull all-minilm`): `cargo test -p coxswain-core -- --ignored real_ollama`.
    /// Ignored, as it depends on what runs on the machine.
    #[test]
    #[ignore = "needs Ollama on localhost:11434 with all-minilm pulled"]
    fn store_takes_its_vectors_from_a_real_ollama() {
        takes_vectors_from(crate::meaning::OLLAMA, "all-minilm", "real");
    }

    fn takes_vectors_from(server: &str, model: &str, name: &str) {
        let d = std::env::temp_dir().join(format!(
            "coxswain-store-server-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("home")).unwrap();
        std::fs::write(d.join("home/budget.txt"), "The fuel budget for flight seven is the largest cost of the launch, and the tanks are refilled twice before lift-off.").unwrap();
        std::fs::write(d.join("home/cake.txt"), "An apple cake: butter, sugar, flour, apples and cinnamon. Bake it for an hour and serve it with whipped cream.").unwrap();
        let mut cfg = SearchConfig {
            text_roots: vec![d.join("home")],
            meaning: true,
            meaning_engine: "ollama".into(),
            meaning_url: server.into(),
            meaning_model: model.into(),
            ..SearchConfig::default()
        };
        let (store, go) = (
            Store::open(&d.join("search.db")).unwrap(),
            AtomicBool::new(false),
        );
        store.set_engine(crate::meaning::Engine::from_config(&cfg));
        store.gate.hurry.store(true, Ordering::Relaxed);
        scan(&store, &cfg, &go).unwrap();
        assert_eq!(store.meaning_counts(), (0, 2));
        let first = |q: &str| {
            store
                .similar(q, None, 10)
                .first()
                .map(|h| h.path.file_name().unwrap().to_string_lossy().into_owned())
        };
        assert_eq!(
            first("how much does fuelling the rocket cost").as_deref(),
            Some("budget.txt")
        );
        assert_eq!(first("a recipe for baking").as_deref(), Some("cake.txt"));

        // The same model through the OpenAI API (Ollama speaks it too, as Lemonade does).
        cfg.meaning_engine = "openai".into();
        cfg.meaning_url = format!("{server}/v1");
        store.set_engine(crate::meaning::Engine::from_config(&cfg));
        scan(&store, &cfg, &go).unwrap();
        assert_eq!(store.meaning_counts(), (0, 2));
        assert_eq!(first("a recipe for baking").as_deref(), Some("cake.txt"));

        // Nobody answers there: the files wait, and Settings is told why.
        cfg.meaning_url = "http://127.0.0.1:9".into();
        cfg.meaning_model = "other".into();
        store.set_engine(crate::meaning::Engine::from_config(&cfg));
        scan(&store, &cfg, &go).unwrap();
        assert_eq!(
            store.meaning_counts(),
            (2, 0),
            "another model: the old vectors went"
        );
        assert!(store.meaning_error.lock().unwrap().is_some());
        drop(store);
        std::fs::remove_dir_all(d).unwrap();
    }

    /// A file an app keeps saving is found by its words at once and counted as changing, not
    /// as to go; it gets its vectors once unchanged for `QUIET`, and a new change, or a date
    /// in the future, makes it changing again.
    #[test]
    fn a_changing_file_gets_its_vectors_once_quiet() {
        let d = std::env::temp_dir().join(format!("coxswain-store-quiet-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("home")).unwrap();
        let file = d.join("home").join("session.json");
        std::fs::write(&file, "zebra quartz ").unwrap();
        let cfg = SearchConfig {
            text_roots: vec![d.join("home")],
            meaning: true,
            meaning_engine: "ollama".into(),
            meaning_url: fake_embed_server(),
            meaning_model: "fake".into(),
            ..SearchConfig::default()
        };
        let go = AtomicBool::new(false);
        let store = Store::open(&d.join("search.db")).unwrap();
        store.set_engine(crate::meaning::Engine::from_config(&cfg));
        store.quiet.store(QUIET, Ordering::Relaxed);
        let state = |s: &Store| (s.meaning_counts(), s.meaning_changing());
        let date = |s: &Store, at: i64| {
            s.db.lock()
                .unwrap()
                .execute("UPDATE files SET modified = ?1", [at])
                .unwrap()
        };
        scan(&store, &cfg, &go).unwrap();
        assert_eq!(store.search("zebra", None, 10).total, 1, "its words at once");
        assert_eq!(state(&store), ((0, 0), 1), "changing, not to go");
        assert!(store.unembedded(8).unwrap().is_empty());
        assert!(!has_backlog(&store, &AtomicBool::new(false)).unwrap());

        // Five minutes on.
        date(&store, quiet_since(QUIET));
        assert_eq!(state(&store), ((1, 0), 0), "quiet: to go");
        assert_eq!(store.unembedded(8).unwrap().len(), 1);
        embed(&store, &go, None).unwrap();
        assert_eq!(state(&store), ((0, 1), 0), "it has its vectors");

        std::fs::write(&file, "zebra quartz orbit ").unwrap();
        scan(&store, &cfg, &go).unwrap();
        assert_eq!(state(&store), ((0, 0), 1), "saved again: changing again");

        date(&store, crate::fs::now() as i64 + 3600);
        assert_eq!(state(&store), ((0, 0), 1), "a date in the future is changing");
        // Dated in the future on disk too: unchanged at the next scan, it is quiet.
        let ahead = std::time::SystemTime::now() + Duration::from_secs(7200);
        std::fs::File::options().write(true).open(&file).unwrap().set_modified(ahead).unwrap();
        scan(&store, &cfg, &go).unwrap();
        assert_eq!(state(&store), ((0, 0), 1), "first seen with that date: changing");
        scan(&store, &cfg, &go).unwrap();
        assert_eq!(state(&store), ((0, 1), 0), "unchanged since: quiet, and the scan gave it its vectors");
        drop(store);
        std::fs::remove_dir_all(d).unwrap();
    }

    /// A log with more text than is kept gets its passages from the whole file: its last
    /// words are in its last passage, and its passages are as many as the cap. One within the
    /// limit is cut from its text, as before.
    #[test]
    fn a_long_log_gets_its_passages_from_the_whole_file() {
        let d = std::env::temp_dir().join(format!("coxswain-long-passages-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let log = d.join("big.log");
        let mut text = String::new();
        let mut i = 0;
        while text.len() < crate::extract::MAX_TEXT * 3 / 2 {
            text.push_str(&format!("line {i} of the engine log, pressure nominal and valves closed\n"));
            i += 1;
        }
        text.push_str("finally the rocket landed safely in the harbour after its long flight\n");
        std::fs::write(&log, &text).unwrap();
        let path = log.to_string_lossy().into_owned();
        let body = crate::extract::text_of(&log, text.len() as u64, 20 << 20).unwrap();
        assert!(body.len() + LONG_MARGIN >= crate::extract::MAX_TEXT);
        let cut = crate::meaning::passages(&body, &path);
        let whole = whole_passages(&path, &body).expect("long: from the whole file");
        assert_eq!(whole.len(), crate::meaning::PASSAGES);
        assert!(whole.last().unwrap().text.contains("harbour"));
        assert!(!cut.iter().any(|p| p.text.contains("harbour")));
        assert_eq!(whole[0], cut[0], "the same start");
        let short = d.join("short.log");
        std::fs::write(&short, "a short log of a launch, all well, nothing more to say here\n").unwrap();
        assert!(whole_passages(&short.to_string_lossy(), "a short log").is_none());
        std::fs::remove_dir_all(d).unwrap();
    }

    /// Long texts are found part by part: one past the first part is marked as well, and
    /// A Word file with more text than is kept gets its passages from the whole file, its end
    /// too; a short one gets those of its text.
    #[test]
    fn a_long_document_gets_its_passages_from_the_whole_file() {
        let d = std::env::temp_dir().join(format!("coxswain-long-docx-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let docx = |name: &str, n: usize, last: &str| {
            let mut body: String = (0..n).map(|i| format!("<w:p><w:r><w:t>launch {i} of the rocket with its crew and fuel, all well</w:t></w:r></w:p>")).collect();
            body.push_str(&format!("<w:p><w:r><w:t>{last}</w:t></w:r></w:p>"));
            let p = d.join(name);
            crate::extract::tests::zip_file(&p, &[("word/document.xml", format!("<w:document xmlns:w=\"w\"><w:body>{body}</w:body></w:document>").as_bytes())]);
            p
        };
        let long = docx("long.docx", 80_000, "the ship reached the harbour at dawn and the crew went ashore");
        let path = long.to_string_lossy().into_owned();
        let body = crate::extract::text_of(&long, std::fs::metadata(&long).unwrap().len(), u64::MAX).unwrap();
        let whole = whole_passages(&path, &body).expect("long: from the whole file");
        assert_eq!(whole.len(), crate::meaning::PASSAGES);
        assert!(whole.last().unwrap().text.contains("harbour"));
        assert!(!crate::meaning::passages(&body, &path).iter().any(|p| p.text.contains("harbour")));
        let short = docx("short.docx", 30, "the harbour");
        let body = crate::extract::text_of(&short, std::fs::metadata(&short).unwrap().len(), u64::MAX).unwrap();
        assert!(whole_passages(&short.to_string_lossy(), &body).is_none());
        std::fs::remove_dir_all(d).unwrap();
    }

    /// #525: a store as coxswain 2.33.0 left it, long Word texts kept whole with only their
    /// first passages: exactly those get their vectors again, once; the rest stay.
    #[test]
    fn whole_files_cut_short_get_their_vectors_again_once() {
        let d = std::env::temp_dir().join(format!("coxswain-whole-cut-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let store = Store::open(&d.join("search.db")).unwrap();
        let mut body = String::new();
        for i in 0.. {
            if body.len() >= crate::extract::MAX_TEXT - 1000 {
                break;
            }
            body.push_str(&format!("Crew {i} checks the valve and the fuel line by the harbour wall.\n"));
        }
        let n = crate::meaning::every_passage(&body, "/r/a.docx").len();
        // (id, path, chunks, whole, partial)
        let rows: [(i64, &str, usize, bool, bool); 8] = [
            (1, "/r/cut.docx", n / 5, true, false),
            (2, "/r/all.odt", n, true, false),
            (3, "/r/cut.xlsx", n / 5, true, false),
            (4, "/r/part.docx", n / 5, true, true),
            (5, "/r/sampled.docx", n / 5, false, false),
            (6, "/r/cut.epub", n - 1, true, false),
            // #564: past what its text kept gives; and a short text with many passages.
            (7, "/r/past.docx", n + 3, true, false),
            (8, "/r/short.docx", n, true, false),
        ];
        {
            let mut db = store.db.lock().unwrap();
            let tx = db.transaction().unwrap();
            for (id, path, chunks, whole, partial) in rows {
                tx.execute(
                    "INSERT INTO files(id, path, size, modified, has_text, embedded, whole, partial) VALUES (?1, ?2, 1, 7, 1, 1, ?3, ?4)",
                    params![id, path, whole.then_some(7), partial.then_some(7)],
                ).unwrap();
                tx.execute("INSERT INTO text(rowid, body) VALUES (?1, ?2)", params![id, if id == 8 { "A short text." } else { body.as_str() }]).unwrap();
                for k in 0..chunks {
                    tx.execute("INSERT INTO chunks(file, n, vector) VALUES (?1, ?2, x'00')", params![id, k as i64]).unwrap();
                }
            }
            tx.commit().unwrap();
        }
        let renewed = || -> Vec<i64> {
            store.db.lock().unwrap().prepare("SELECT id FROM files WHERE embedded IS NULL ORDER BY id").unwrap().query_map([], |r| r.get(0)).unwrap().collect::<rusqlite::Result<_>>().unwrap()
        };
        // A newer version's tag: left be.
        store.set_tag("passages.whole-cut", "2").unwrap();
        store.whole_cut_short("passages.whole-cut", "1", false).unwrap();
        assert!(renewed().is_empty());
        store.db.lock().unwrap().execute("DELETE FROM meta WHERE key = 'passages.whole-cut'", []).unwrap();
        store.whole_cut_short("passages.whole-cut", "1", false).unwrap();
        assert_eq!(renewed(), [1, 6], "only the Word text and the book cut short");
        // Their old vectors stay until the new ones are in.
        let kept: i64 = store.db.lock().unwrap().query_row("SELECT count(*) FROM chunks WHERE file = 1", [], |r| r.get(0)).unwrap();
        assert_eq!(kept as usize, n / 5);
        // Once: done again as it was, nothing more.
        store.db.lock().unwrap().execute("UPDATE files SET embedded = 1", []).unwrap();
        store.whole_cut_short("passages.whole-cut", "1", false).unwrap();
        assert!(renewed().is_empty());
        // #564: every long Word or OpenDocument text kept whole with as many passages as its
        // text kept gives, or more, once, under a tag of its own; not a short one, not a book.
        store.set_tag("passages.whole-past", "2").unwrap();
        store.whole_cut_short("passages.whole-past", "1", true).unwrap();
        assert!(renewed().is_empty(), "a newer version's tag: left be");
        store.db.lock().unwrap().execute("DELETE FROM meta WHERE key = 'passages.whole-past'", []).unwrap();
        store.whole_cut_short("passages.whole-past", "1", true).unwrap();
        assert_eq!(renewed(), [2, 7]);
        store.db.lock().unwrap().execute("UPDATE files SET embedded = 1", []).unwrap();
        store.whole_cut_short("passages.whole-past", "1", true).unwrap();
        assert!(renewed().is_empty(), "once");
        // What the rule rests on, on a real file: streamed to its end, a Word text cut at what is
        // kept has at least as many passages as that text gives, so a whole one is never taken
        // for one cut short.
        let mut xml: String = (0..80_000).map(|i| format!("<w:p><w:r><w:t>launch {i} of the rocket with its crew and fuel, all well</w:t></w:r></w:p>")).collect();
        xml = format!("<w:document xmlns:w=\"w\"><w:body>{xml}</w:body></w:document>");
        let long = d.join("long.docx");
        crate::extract::tests::zip_file(&long, &[("word/document.xml", xml.as_bytes())]);
        let path = long.to_string_lossy().into_owned();
        let body = crate::extract::text_of(&long, std::fs::metadata(&long).unwrap().len(), u64::MAX).unwrap();
        assert!(long_text(&path, &body));
        let mut streamed = 0;
        crate::meaning::every_passage_streamed(&path, &mut |f| whole_lines(&path, f), &mut |_, _| {
            streamed += 1;
            true
        })
        .unwrap();
        assert!(streamed >= crate::meaning::every_passage(&body, &path).len(), "{streamed}");
        drop(store);
        std::fs::remove_dir_all(d).unwrap();
    }

    /// #746: a Word or OpenDocument text heavy with tags, with more XML than the reader for words
    /// reads (16 MB) and far less text than is kept, gets its passages from the whole file, read
    /// to its end; a store that made them from the cut text makes them again, once, for those
    /// files alone: not a short one, not one long enough to be read whole already.
    #[test]
    fn a_document_of_tags_past_the_xml_limit_gets_passages_from_all_of_it() {
        let d = std::env::temp_dir().join(format!("coxswain-word-xml-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        // Each word in a run of its own with its fonts and size, as Word writes pasted text.
        // Long names in its tags, so that few words make the XML (and the test) no longer than it must be.
        let font = "Calibri Light ".repeat(30);
        let run = |i: usize| format!("<w:r><w:rPr><w:rFonts w:ascii=\"{font}\" w:hAnsi=\"Calibri\" w:cs=\"Calibri\"/><w:sz w:val=\"24\"/></w:rPr><w:t xml:space=\"preserve\">word{i} </w:t></w:r>");
        let span = |i: usize| format!("<text:span text:style-name=\"T1\" text:class-names=\"{font}\">word{i} </text:span>");
        let words = 36_000;
        let paragraphs = |open: &str, close: &str, piece: &dyn Fn(usize) -> String| -> String {
            let mut xml = String::new();
            for p in 0..words / 10 {
                xml += open;
                (p * 10..p * 10 + 10).for_each(|i| xml += &piece(i));
                xml += close;
            }
            xml + open + "the very last words" + close
        };
        let docx = d.join("tags.docx");
        let xml = format!("<w:document xmlns:w=\"w\"><w:body>{}</w:body></w:document>", paragraphs("<w:p>", "</w:p>", &run).replace("the very last words", "<w:r><w:t>the very last words</w:t></w:r>"));
        assert!(xml.len() as u64 > 16 << 20);
        crate::extract::tests::zip_file(&docx, &[("word/document.xml", xml.as_bytes())]);
        let odt = d.join("tags.odt");
        let xml = format!("<office:document-content xmlns:office=\"o\" xmlns:text=\"t\"><office:body><office:text>{}</office:text></office:body></office:document-content>", paragraphs("<text:p>", "</text:p>", &span));
        assert!(xml.len() as u64 > 16 << 20);
        crate::extract::tests::zip_file(&odt, &[("content.xml", xml.as_bytes())]);
        let small = d.join("small.docx");
        crate::extract::tests::zip_file(&small, &[("word/document.xml", b"<w:document xmlns:w=\"w\"><w:body><w:p><w:r><w:t>short</w:t></w:r></w:p></w:body></w:document>")]);
        let mut bodies = vec![];
        for file in [&docx, &odt] {
            let path = file.to_string_lossy().into_owned();
            let body = crate::extract::text_of(file, std::fs::metadata(file).unwrap().len(), u64::MAX).unwrap();
            // What is kept for words stops at the XML limit, far below the text kept of a file.
            assert!(!body.contains("the very last words") && body.len() + DOCUMENT_MARGIN < crate::extract::MAX_TEXT, "{path}");
            assert!(long_text(&path, &body), "{path}");
            assert!(prepare(1, path.clone(), body.clone(), true).streamed, "{path}");
            let mut last = String::new();
            assert_eq!(whole_read(&path, &mut |l| last = l.to_string()), Some(true), "{path}");
            assert!(last.contains("the very last words"), "{path}: {last}");
            bodies.push((path, body));
        }
        let small_path = small.to_string_lossy().into_owned();
        assert!(!long_text(&small_path, "short"));
        // A store from before: these files' vectors were made from their cut text.
        let store = Store::open(&d.join("search.db")).unwrap();
        let long = "x".repeat(crate::extract::MAX_TEXT);
        {
            let db = store.db.lock().unwrap();
            let rows = [(1, bodies[0].0.as_str(), bodies[0].1.as_str()), (2, bodies[1].0.as_str(), bodies[1].1.as_str()), (3, small_path.as_str(), "short"), (4, bodies[0].0.as_str(), long.as_str())];
            for (id, path, body) in rows {
                // The long one under another name, so the paths stay unique.
                let path = if id == 4 { path.replace("tags", "long") } else { path.to_string() };
                db.execute("INSERT INTO files(id, path, size, modified, has_text, embedded) VALUES (?1, ?2, 1, 0, 1, 1)", params![id, path]).unwrap();
                db.execute("INSERT INTO text(rowid, body) VALUES (?1, ?2)", params![id, body]).unwrap();
            }
        }
        std::fs::copy(&docx, d.join("long.docx")).unwrap();
        let renewed = || -> Vec<i64> {
            store.db.lock().unwrap().prepare("SELECT id FROM files WHERE embedded IS NULL ORDER BY id").unwrap().query_map([], |r| r.get(0)).unwrap().collect::<rusqlite::Result<_>>().unwrap()
        };
        let pass = || store.long_passages("passages.word-xml", "1", DOCUMENT_MARGIN, word_xml).unwrap();
        // A newer version's tag: left be.
        store.set_tag("passages.word-xml", "2").unwrap();
        pass();
        assert!(renewed().is_empty());
        store.db.lock().unwrap().execute("DELETE FROM meta WHERE key = 'passages.word-xml'", []).unwrap();
        pass();
        assert_eq!(renewed(), [1, 2], "the two texts of tags alone");
        let text: i64 = store.db.lock().unwrap().query_row("SELECT count(*) FROM text", [], |r| r.get(0)).unwrap();
        assert_eq!(text, 4, "their text stays");
        // Once.
        store.db.lock().unwrap().execute("UPDATE files SET embedded = 1", []).unwrap();
        pass();
        assert!(renewed().is_empty());
        // On a disk not plugged in: kept for a later scan, never taken as done (#907).
        store.db.lock().unwrap().execute("DELETE FROM meta WHERE key = 'passages.word-xml'", []).unwrap();
        let gone = d.join("gone.docx");
        std::fs::rename(&docx, &gone).unwrap();
        pass();
        assert_eq!(renewed(), [2], "the one there");
        assert!(!store.tag_reached("passages.word-xml", "1"), "not done while one is away");
        store.db.lock().unwrap().execute("UPDATE files SET embedded = 1", []).unwrap();
        pass();
        assert!(renewed().is_empty(), "the rest is not looked at again");
        std::fs::rename(&gone, &docx).unwrap();
        pass();
        assert_eq!(renewed(), [1], "back: made again");
        assert!(store.tag_reached("passages.word-xml", "1"));
        let left: i64 = store.db.lock().unwrap().query_row("SELECT count(*) FROM meta WHERE key LIKE 'passages.word-xml.%'", [], |r| r.get(0)).unwrap();
        assert_eq!(left, 0);
        drop(store);
        std::fs::remove_dir_all(d).unwrap();
    }

    /// A store made before the games tables (2.36) gets one for each game file over the text
    /// limit, once: later scans do nothing. A file left out gets none.
    #[test]
    #[cfg(feature = "games")]
    fn games_tables_are_made_once_for_a_store_made_before() {
        let d = std::env::temp_dir().join(format!("coxswain-games-tables-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let game = "[White \"A\"]\n[Black \"B\"]\n[Result \"1-0\"]\n\n1.e4 e5 1-0\n\n";
        let (big, out) = (d.join("big.pgn"), d.join("out.pgn"));
        std::fs::write(&big, game.repeat(5)).unwrap();
        std::fs::write(&out, game.repeat(7)).unwrap();
        let store = Store::open(&d.join("search.db")).unwrap();
        // Rows as a store of 2.35 holds them: the files read for text, sizes past the limit.
        let size = crate::extract::MAX_TEXT as u64 + 1;
        let file = |p: &Path| (p.to_string_lossy().into_owned(), size, 1, false);
        store.apply(&[], &[file(&big), file(&out)], &[], false, None).unwrap();
        store.db.lock().unwrap().execute("UPDATE files SET has_text = 1", []).unwrap();
        let out_name = out.to_string_lossy().into_owned();
        store.games_tables_made("tables.games", "1", &|p| p == out_name, &|| false, Instant::now() + Duration::from_secs(60)).unwrap();
        assert!(store.tag_reached("tables.games", "1"));
        let kept = |p: &Path| crate::chess::Library::open(p).map(|l| l.progress().kept).unwrap_or(false);
        assert!(kept(&big), "its table was made by the pass");
        assert!(!kept(&out), "a file left out got none (opening it now makes one)");
        // Once: a second scan looks at no file.
        store.games_tables_made("tables.games", "1", &|_| panic!("looked at a file again"), &|| false, Instant::now() + Duration::from_secs(60)).unwrap();
        let _ = std::fs::remove_dir_all(&d);
    }

    /// #527: a PGN file whose positions the splitter before 2.34.0 numbered (an unclosed
    /// comment ran the games after it into one) gets its positions again, once, numbered as
    /// the table's rows; a PGN file whose numbers match keeps its rows, and no text is read.
    #[test]
    #[cfg(feature = "games")]
    fn pgn_positions_numbered_by_the_old_splitter_are_made_again_once() {
        let d = std::env::temp_dir().join(format!("coxswain-pgn-renumber-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let odd = d.join("odd.pgn");
        std::fs::write(&odd, "[Event \"a\"]\n\n1.e4 {never closed\n\n[Event \"b\"]\n\n1.d4 d5 *\n[Event \"x\"]\n[Event \"c\"]\n\n1.c4 $1 e5 *\n").unwrap();
        let plain = d.join("plain.pgn");
        std::fs::write(&plain, "[Event \"p\"]\n\n1.e4 e5 1-0\n\n[Event \"q\"]\n\n1.d4 d5 1-0\n").unwrap();
        let store = Store::open(&d.join("search.db")).unwrap();
        let file = |p: &Path| (p.to_string_lossy().into_owned(), std::fs::metadata(p).unwrap().len(), 1, false);
        store.apply(&[], &[file(&odd), file(&plain)], &[], false, None).unwrap();
        assert!(!read(&store, &SearchConfig::default(), &AtomicBool::new(false), None).unwrap());
        let id = |p: &Path| -> i64 { store.db.lock().unwrap().query_row("SELECT id FROM files WHERE path = ?1", [p.to_string_lossy()], |r| r.get(0)).unwrap() };
        let (odd_id, plain_id) = (id(&odd), id(&plain));
        let games = |f: i64| -> Vec<i64> {
            store.db.lock().unwrap().prepare("SELECT DISTINCT game FROM positions WHERE file = ?1 ORDER BY game").unwrap().query_map([f], |r| r.get(0)).unwrap().collect::<rusqlite::Result<_>>().unwrap()
        };
        let right = games(odd_id);
        assert_eq!(right, [0, 1, 3], "game 2, the lone Event tag, has no moves");
        // As the old splitter left them: everything after the open comment in game 0; and a
        // row of the plain file's that would go if it were read again.
        {
            let db = store.db.lock().unwrap();
            db.execute("UPDATE OR IGNORE positions SET game = 0 WHERE file = ?1", [odd_id]).unwrap();
            db.execute("DELETE FROM positions WHERE file = ?1 AND game > 0", [odd_id]).unwrap();
            db.execute("INSERT INTO positions(hash, file, game) VALUES (12345, ?1, 0)", [plain_id]).unwrap();
            db.execute("INSERT OR REPLACE INTO meta(key, value) VALUES ('readers.pgn', '2')", []).unwrap();
        }
        let text_before: String = store.db.lock().unwrap().query_row("SELECT body FROM text WHERE rowid = ?1", [odd_id], |r| r.get(0)).unwrap();
        store.pgn_positions_renumbered("readers.pgn", "3", &|| false).unwrap();
        assert_eq!(games(odd_id), right);
        let kept: i64 = store.db.lock().unwrap().query_row("SELECT count(*) FROM positions WHERE file = ?1 AND hash = 12345", [plain_id], |r| r.get(0)).unwrap();
        assert_eq!(kept, 1, "the plain file was not read again");
        let text_after: String = store.db.lock().unwrap().query_row("SELECT body FROM text WHERE rowid = ?1", [odd_id], |r| r.get(0)).unwrap();
        assert_eq!(text_before, text_after);
        let has_text: Option<i64> = store.db.lock().unwrap().query_row("SELECT has_text FROM files WHERE id = ?1", [odd_id], |r| r.get(0)).unwrap();
        assert_eq!(has_text, Some(1), "not read again for its text");
        // Once: the old numbers again, and nothing is done.
        store.db.lock().unwrap().execute("DELETE FROM positions WHERE file = ?1 AND game > 0", [odd_id]).unwrap();
        store.pgn_positions_renumbered("readers.pgn", "3", &|| false).unwrap();
        assert_eq!(games(odd_id), [0]);
        // The version before leaves the newer tag be.
        store.reader_changed("readers.pgn", "2", &[".pgn", ".pgn.gz", ".pgn.zst"]).unwrap();
        let tag: String = store.db.lock().unwrap().query_row("SELECT value FROM meta WHERE key = 'readers.pgn'", [], |r| r.get(0)).unwrap();
        assert_eq!(tag, "3");
        drop(store);
        std::fs::remove_dir_all(d).unwrap();
    }

    /// The positions redo goes on where it got to: a file whose last game has no moves is picked
    /// (its last numbered game comes before its last line) and stays so once made again, yet
    /// is made again once, not at every scan while another file waits for its disk; the one
    /// away is made again once it is back, and the tag written then; a file whose numbers reach
    /// past its text (more games than its text keeps) is left be.
    #[test]
    #[cfg(feature = "games")]
    fn pgn_positions_redo_goes_on_where_it_got_to_and_never_repeats() {
        let d = std::env::temp_dir().join(format!("coxswain-pgn-redo-on-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let tail = d.join("tail.pgn");
        std::fs::write(&tail, "[Event \"a\"]\n\n1.e4 e5 1-0\n\n[Event \"b\"]\n\n1.d4 d5 1-0\n\n[Event \"stub\"]\n[Result \"*\"]\n\n*\n").unwrap();
        let store = Store::open(&d.join("search.db")).unwrap();
        let file = |p: &Path| (p.to_string_lossy().into_owned(), std::fs::metadata(p).unwrap().len(), 1, false);
        store.apply(&[], &[file(&tail)], &[], false, None).unwrap();
        assert!(!read(&store, &SearchConfig::default(), &AtomicBool::new(false), None).unwrap());
        let gone = d.join("gone").join("x.pgn");
        let big = d.join("big.pgn");
        let (tail_id, gone_id, big_id) = {
            let db = store.db.lock().unwrap();
            let tail_id: i64 = db.query_row("SELECT id FROM files WHERE path = ?1", [tail.to_string_lossy()], |r| r.get(0)).unwrap();
            // On a disk not plugged in: a line of text, no game numbered past 0.
            db.execute("INSERT INTO files(id, path, size, modified, has_text) VALUES (?1, ?2, 1, 1, 1)", params![tail_id + 1, gone.to_string_lossy()]).unwrap();
            db.execute("INSERT INTO text(rowid, body) VALUES (?1, 'a\nb')", [tail_id + 1]).unwrap();
            db.execute("INSERT INTO positions(hash, file, game) VALUES (1, ?1, 0)", [tail_id + 1]).unwrap();
            // Its text keeps fewer games than its positions number.
            db.execute("INSERT INTO files(id, path, size, modified, has_text) VALUES (?1, ?2, 1, 1, 1)", params![tail_id + 2, big.to_string_lossy()]).unwrap();
            db.execute("INSERT INTO text(rowid, body) VALUES (?1, 'one line')", [tail_id + 2]).unwrap();
            db.execute("INSERT INTO positions(hash, file, game) VALUES (1, ?1, 5)", [tail_id + 2]).unwrap();
            db.execute("INSERT OR REPLACE INTO meta(key, value) VALUES ('readers.pgn', '2')", []).unwrap();
            (tail_id, tail_id + 1, tail_id + 2)
        };
        let games = |f: i64| -> Vec<i64> {
            store.db.lock().unwrap().prepare("SELECT DISTINCT game FROM positions WHERE file = ?1 ORDER BY game").unwrap().query_map([f], |r| r.get(0)).unwrap().collect::<rusqlite::Result<_>>().unwrap()
        };
        assert_eq!(games(tail_id), [0, 1], "the stub has no moves");
        let mark = || store.db.lock().unwrap().execute("INSERT OR IGNORE INTO positions(hash, file, game) VALUES (999, ?1, 0)", [tail_id]).unwrap();
        let marked = || -> i64 { store.db.lock().unwrap().query_row("SELECT count(*) FROM positions WHERE file = ?1 AND hash = 999", [tail_id], |r| r.get(0)).unwrap() };
        mark();
        store.pgn_positions_renumbered("readers.pgn", "3", &|| false).unwrap();
        assert_eq!((marked(), games(tail_id)), (0, vec![0, 1]), "made again");
        assert!(!store.tag_reached("readers.pgn", "3"), "one waits for its disk");
        assert_eq!(games(big_id), [5], "left be");
        // The next scan, the disk still away: not made again.
        mark();
        store.pgn_positions_renumbered("readers.pgn", "3", &|| false).unwrap();
        assert_eq!(marked(), 1, "made again once, not at every scan");
        assert!(!store.tag_reached("readers.pgn", "3"));
        // Back: made again, and the pass is done.
        std::fs::create_dir_all(gone.parent().unwrap()).unwrap();
        std::fs::write(&gone, "[Event \"p\"]\n\n1.e4 e5 1-0\n\n[Event \"q\"]\n\n1.d4 d5 1-0\n").unwrap();
        store.pgn_positions_renumbered("readers.pgn", "3", &|| false).unwrap();
        assert_eq!((games(gone_id), marked()), (vec![0, 1], 1));
        assert!(store.tag_reached("readers.pgn", "3"));
        let left: i64 = store.db.lock().unwrap().query_row("SELECT count(*) FROM meta WHERE key LIKE 'readers.pgn.%'", [], |r| r.get(0)).unwrap();
        assert_eq!(left, 0);
        drop(store);
        std::fs::remove_dir_all(d).unwrap();
    }

    /// A one-page PDF drawing `content` in Helvetica.
    fn one_page_pdf(content: &str) -> Vec<u8> {
        let objects = [
            "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 4 0 R >> >> /Contents 5 0 R >>".to_string(),
            "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_string(),
            format!("<< /Length {} >>\nstream\n{content}\nendstream", content.len() + 1),
        ];
        let mut file = b"%PDF-1.4\n".to_vec();
        let mut starts = vec![];
        for (n, o) in objects.iter().enumerate() {
            starts.push(file.len());
            file.extend(format!("{} 0 obj\n{o}\nendobj\n", n + 1).bytes());
        }
        let table = file.len();
        file.extend(format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).bytes());
        starts.iter().for_each(|at| file.extend(format!("{at:010} 00000 n \n").bytes()));
        file.extend(format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{table}\n%%EOF\n", objects.len() + 1).bytes());
        file
    }

    /// #526: PDFs as the reader before 2.34.0 left them: one with its text cut short, one with
    /// text taken for a scan and read by OCR, one taken for a scan without OCR (no text). Only
    /// those are read again, once; a real scan keeps its OCR text, and is never OCR'd again; a
    /// PDF read whole, and one below the size looked at, stay.
    #[test]
    fn pdfs_the_old_reader_got_less_of_are_read_again_once() {
        let d = std::env::temp_dir().join(format!("coxswain-pdf-layers-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let text = one_page_pdf("BT /F1 12 Tf 72 700 Td (The crew checks the valve and the fuel line by the harbour.) Tj ET");
        let scan = one_page_pdf("0 0 1 rg 0 0 612 792 re f");
        let store = Store::open(&d.join("search.db")).unwrap();
        let layer = {
            let p = d.join("probe.pdf");
            std::fs::write(&p, &text).unwrap();
            crate::extract::pdf_layer(&p, text.len() as u64, u64::MAX).unwrap()
        };
        assert!(layer.contains("harbour"), "{layer}");
        assert!(crate::extract::pdf_layer(&{ let p = d.join("probe-scan.pdf"); std::fs::write(&p, &scan).unwrap(); p }, scan.len() as u64, u64::MAX).is_none());
        // (id, name, file, stored text, size in the store)
        let rows: [(i64, &str, &[u8], Option<&str>, usize); 8] = [
            (1, "cut.pdf", &text, Some("The crew checks"), text.len()),
            (2, "ocr.pdf", &text, Some("Tho crow chocks"), text.len()),
            (3, "none.pdf", &text, None, text.len()),
            (4, "whole.pdf", &text, Some(&layer), text.len()),
            (5, "scan.pdf", &scan, Some("words a scan shows, by OCR"), scan.len()),
            (6, "small.pdf", &text, Some("The crew"), 10),
            (7, "away/cut.pdf", &text, Some("The crew"), text.len()),
            // Small, with no text kept (#563): read again, by OCR where it needs it.
            (8, "small-empty.pdf", &text, None, 10),
        ];
        {
            let mut db = store.db.lock().unwrap();
            let tx = db.transaction().unwrap();
            for (id, name, bytes, body, size) in rows {
                let p = d.join(name);
                // A disk not plugged in: its file is not there yet.
                if id != 7 {
                    std::fs::write(&p, bytes).unwrap();
                }
                tx.execute(
                    "INSERT INTO files(id, path, size, modified, has_text, embedded) VALUES (?1, ?2, ?3, 7, ?4, 1)",
                    params![id, p.to_string_lossy(), size as i64, body.is_some()],
                ).unwrap();
                if let Some(body) = body {
                    tx.execute("INSERT INTO text(rowid, body) VALUES (?1, ?2)", params![id, body]).unwrap();
                }
            }
            tx.commit().unwrap();
        }
        let again = || -> Vec<i64> {
            store.db.lock().unwrap().prepare("SELECT id FROM files WHERE has_text IS NULL AND embedded IS NULL ORDER BY id").unwrap().query_map([], |r| r.get(0)).unwrap().collect::<rusqlite::Result<_>>().unwrap()
        };
        let min = text.len().min(scan.len()) as u64;
        let run = |until: Instant| store.pdf_layers("readers.pdf-pages", "1", min, u64::MAX, &|_| false, &|| false, until).unwrap();
        // Out of time at once: nothing yet, and not done.
        run(Instant::now());
        assert!(again().is_empty());
        assert!(!store.tag_reached("readers.pdf-pages", "1"));
        run(Instant::now() + Duration::from_secs(3600));
        assert_eq!(again(), [1, 2, 3, 8]);
        // The one on the disk that is away waits for it, alone: the others are not looked at again.
        assert!(!store.tag_reached("readers.pdf-pages", "1"));
        store.db.lock().unwrap().execute("UPDATE files SET has_text = 1, embedded = 1 WHERE id = 1", []).unwrap();
        run(Instant::now() + Duration::from_secs(3600));
        assert_eq!(again(), [2, 3, 8]);
        assert!(!store.tag_reached("readers.pdf-pages", "1"));
        std::fs::create_dir_all(d.join("away")).unwrap();
        std::fs::write(d.join("away/cut.pdf"), &text).unwrap();
        run(Instant::now() + Duration::from_secs(3600));
        assert_eq!(again(), [2, 3, 7, 8]);
        assert!(store.tag_reached("readers.pdf-pages", "1"));
        store.db.lock().unwrap().execute("UPDATE files SET has_text = NULL, embedded = NULL WHERE id = 1", []).unwrap();
        // The store's own reading then gives them the text layer, not OCR.
        assert!(!read(&store, &SearchConfig::default(), &AtomicBool::new(false), None).unwrap());
        for id in [1, 2, 3, 7, 8] {
            let body: String = store.db.lock().unwrap().query_row("SELECT body FROM text WHERE rowid = ?1", [id], |r| r.get(0)).unwrap();
            assert_eq!(body, layer);
        }
        let scan_text: String = store.db.lock().unwrap().query_row("SELECT body FROM text WHERE rowid = 5", [], |r| r.get(0)).unwrap();
        assert_eq!(scan_text, "words a scan shows, by OCR");
        // Once: a small PDF with text never, and the small empty one not twice.
        store.db.lock().unwrap().execute("UPDATE files SET has_text = 1, embedded = 1 WHERE id = 6", []).unwrap();
        store.db.lock().unwrap().execute("DELETE FROM text WHERE rowid = 8", []).unwrap();
        store.db.lock().unwrap().execute("UPDATE files SET has_text = 0, embedded = 1 WHERE id = 8", []).unwrap();
        run(Instant::now() + Duration::from_secs(3600));
        assert!(again().is_empty());
        drop(store);
        std::fs::remove_dir_all(d).unwrap();
    }

    /// only a file read line by line.
    #[test]
    fn long_passages_are_found_past_the_first_part() {
        let d = std::env::temp_dir().join(format!("coxswain-long-parts-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let store = Store::open(&d.join("search.db")).unwrap();
        let long = "x".repeat(crate::extract::MAX_TEXT);
        {
            let mut db = store.db.lock().unwrap();
            let tx = db.transaction().unwrap();
            for id in 1..=2500i64 {
                let ext = if id == 10 { "pdf" } else { "log" };
                tx.execute("INSERT INTO files(id, path, size, modified, has_text, embedded) VALUES (?1, ?2, 1, 0, 1, 1)", params![id, format!("/r/{id}.{ext}")]).unwrap();
                let body = if id == 10 || id == 2400 { long.as_str() } else { "short" };
                tx.execute("INSERT INTO text(rowid, body) VALUES (?1, ?2)", params![id, body]).unwrap();
            }
            tx.commit().unwrap();
        }
        store.long_passages("passages.test", "1", LONG_MARGIN, |p, long| Some(long && crate::extract::streams(p))).unwrap();
        let renewed: Vec<i64> = store.db.lock().unwrap().prepare("SELECT id FROM files WHERE embedded IS NULL").unwrap().query_map([], |r| r.get(0)).unwrap().collect::<rusqlite::Result<_>>().unwrap();
        assert_eq!(renewed, [2400], "the long log, past the first part; not the PDF");
        drop(store);
        std::fs::remove_dir_all(d).unwrap();
    }

    /// A store stopped between adding `passage` and `heading` gets the second when opened.
    #[test]
    fn a_store_with_half_its_new_columns_gets_the_rest() {
        let d = std::env::temp_dir().join(format!("coxswain-store-columns-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let path = d.join("search.db");
        drop(Store::open(&path).unwrap());
        Connection::open(&path).unwrap().execute_batch("ALTER TABLE chunks DROP COLUMN heading").unwrap();
        let store = Store::open(&path).unwrap();
        assert!(store.db.lock().unwrap().prepare("SELECT passage, heading FROM chunks LIMIT 0").is_ok());
        drop(store);
        std::fs::remove_dir_all(d).unwrap();
    }

    /// A file kept whole whose reader gives up part way is not done with a part of its
    /// passages: the vectors it had stay, nothing is left under its staged rows, and it is
    /// not tried again until it changes (`embedded` 2), or at the next scan when it cannot be
    /// opened now. Read to its end, its new vectors take their place. A file that changed or
    /// went while it was read gets nothing of what was read.
    #[test]
    fn a_file_kept_whole_read_part_way_keeps_the_vectors_it_had() {
        let d = std::env::temp_dir().join(format!("coxswain-streamed-unread-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let store = Store::open(&d.join("search.db")).unwrap();
        let cfg = SearchConfig {
            meaning: true,
            meaning_engine: "ollama".into(),
            meaning_url: fake_embed_server(),
            meaning_model: "fake".into(),
            ..SearchConfig::default()
        };
        store.set_engine(crate::meaning::Engine::from_config(&cfg));
        let engine = store.engine().unwrap();
        let id = 7i64;
        let file = d.join("long.log");
        std::fs::write(&file, "on the disk").unwrap();
        let path = file.to_str().unwrap();
        {
            let db = store.db.lock().unwrap();
            db.execute("INSERT INTO files(id, path, size, modified, has_text) VALUES (?1, ?2, 1, 0, 1)", params![id, path]).unwrap();
            for n in 0..3i64 {
                db.execute("INSERT INTO chunks(file, n, vector) VALUES (?1, ?2, ?3)", params![id, n, vec![n as u8; 8]]).unwrap();
            }
        }
        let rows = |file: i64| -> i64 { store.db.lock().unwrap().query_row("SELECT count(*) FROM chunks WHERE file = ?1", [file], |r| r.get(0)).unwrap() };
        let embedded = || -> Option<i64> { store.db.lock().unwrap().query_row("SELECT embedded FROM files WHERE id = ?1", [id], |r| r.get(0)).unwrap() };
        let again = || store.db.lock().unwrap().execute("UPDATE files SET embedded = NULL WHERE id = ?1", [id]).unwrap();
        // A reader that gives up after 5,000 lines, well past the first batches.
        let line = |i: usize| format!("line {i} of the engine log, pressure nominal and valves closed");
        let mut gives_up = |f: &mut dyn FnMut(&str)| {
            (0..5000).for_each(|i| f(&line(i)));
            None
        };
        let end = embed_streamed(&store, &engine, id, path, &mut gives_up, &AtomicBool::new(false)).unwrap();
        assert!(matches!(end, Streamed::Unread));
        assert_eq!((rows(id), rows(-id), embedded()), (3, 0, Some(2)), "the vectors before stay, the part read goes, not tried again as it is");
        // The next scan leaves it be; a change of the file brings it back (`apply`).
        store.again(now() + 2 * PART_AGAIN).unwrap();
        assert_eq!(embedded(), Some(2));
        again();
        let mut whole = |f: &mut dyn FnMut(&str)| {
            (0..5000).for_each(|i| f(&line(i)));
            Some(true)
        };
        let n = match embed_streamed(&store, &engine, id, path, &mut whole, &AtomicBool::new(false)).unwrap() {
            Streamed::Done(n) => n,
            other => panic!("read to its end: {other:?}"),
        };
        assert!(n > 64, "{n}");
        assert_eq!((rows(id), rows(-id), embedded()), (n as i64, 0, Some(1)));
        // Out of time, it keeps the vectors of all of it it has.
        again();
        let mut late = |f: &mut dyn FnMut(&str)| {
            (0..1000).for_each(|i| f(&line(i)));
            Some(false)
        };
        assert!(matches!(embed_streamed(&store, &engine, id, path, &mut late, &AtomicBool::new(false)).unwrap(), Streamed::Part(0)));
        assert_eq!((rows(id), rows(-id), embedded()), (n as i64, 0, Some(2)));
        // One that cannot be opened now is tried at the next scan.
        std::fs::remove_file(&file).unwrap();
        again();
        assert!(matches!(embed_streamed(&store, &engine, id, path, &mut gives_up, &AtomicBool::new(false)).unwrap(), Streamed::Unread));
        assert_eq!((rows(id), rows(-id), embedded()), (n as i64, 0, Some(0)));
        // Changed, or gone, while it was read: nothing of it is written.
        for gone in [false, true] {
            again();
            let mut moves = |f: &mut dyn FnMut(&str)| {
                (0..2500).for_each(|i| f(&line(i)));
                let db = store.db.lock().unwrap();
                match gone {
                    false => db.execute("UPDATE files SET size = 2 WHERE id = ?1", [id]),
                    true => db.execute("DELETE FROM files WHERE id = ?1", [id]),
                }
                .unwrap();
                drop(db);
                (2500..5000).for_each(|i| f(&line(i)));
                Some(true)
            };
            let end = embed_streamed(&store, &engine, id, path, &mut moves, &AtomicBool::new(false)).unwrap();
            assert!(matches!(end, Streamed::Moved), "gone: {gone}");
            assert_eq!((rows(id), rows(-id)), (n as i64, 0), "gone: {gone}");
        }
        drop(store);
        std::fs::remove_dir_all(d).unwrap();
    }

    /// While an Ollama store's vectors are made again, a file kept whole whose share is not
    /// mounted keeps the ones it had, also once the renewal has ended; back, they go for new
    /// ones, however few, or with none when it cannot be read or is refused: another model's
    /// never stay for good (#1333).
    #[test]
    fn a_file_away_during_the_renewal_keeps_its_vectors_until_it_is_back() {
        let d = std::env::temp_dir().join(format!("coxswain-renew-away-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let store = Store::open(&d.join("search.db")).unwrap();
        let cfg = SearchConfig {
            meaning: true,
            meaning_engine: "ollama".into(),
            meaning_url: fake_embed_server(),
            meaning_model: "fake".into(),
            ..SearchConfig::default()
        };
        store.set_engine(crate::meaning::Engine::from_config(&cfg));
        let engine = store.engine().unwrap();
        let file = d.join("share/long.log");
        let path = file.to_str().unwrap();
        let rows = |id: i64| -> i64 { store.db.lock().unwrap().query_row("SELECT count(*) FROM chunks WHERE file = ?1", [id], |r| r.get(0)).unwrap() };
        let lines_read = AtomicBool::new(true);
        let tried = |read: Option<bool>| {
            store.again(now()).unwrap();
            let mut lines = |f: &mut dyn FnMut(&str)| {
                if read.is_some() && lines_read.load(Ordering::Relaxed) {
                    (0..100).for_each(|i| f(&format!("line {i} of the engine log, pressure nominal and valves closed")));
                }
                read
            };
            embed_streamed(&store, &engine, 7, path, &mut lines, &AtomicBool::new(false)).unwrap()
        };
        // How the file is found once its share is back: read, read in part, unreadable, refused,
        // out of time before its first passage.
        for back in ["read", "part", "unreadable", "refused", "nothing"] {
            let _ = std::fs::remove_dir_all(d.join("share"));
            {
                let db = store.db.lock().unwrap();
                db.execute("DELETE FROM chunks", []).unwrap();
                db.execute("INSERT OR REPLACE INTO files(id, path, size, modified, has_text, embedded) VALUES (7, ?1, 1, 0, 1, NULL)", [path]).unwrap();
                for n in 0..500i64 {
                    db.execute("INSERT INTO chunks(file, n, vector) VALUES (7, ?1, ?2)", params![n, vec![1u8; 8]]).unwrap();
                }
            }
            store.renew_model.store(true, Ordering::Relaxed);
            assert!(matches!(tried(None), Streamed::Unread));
            assert_eq!(rows(7), 500, "{back}: away, they stay");
            // Every other file has its new ones: the renewal is over, this one still away.
            store.renew_model.store(false, Ordering::Relaxed);
            assert!(matches!(tried(None), Streamed::Unread));
            assert_eq!(rows(7), 500, "{back}: still away");
            std::fs::create_dir(d.join("share")).unwrap();
            std::fs::write(&file, "on the disk").unwrap();
            match back {
                "read" => {
                    let Streamed::Done(n) = tried(Some(true)) else { panic!("read") };
                    assert_eq!(rows(7), n as i64);
                }
                "part" => {
                    let Streamed::Part(n) = tried(Some(false)) else { panic!("part") };
                    assert!(n > 0, "the old ones are not counted as its own");
                    assert_eq!(rows(7), n as i64);
                }
                "unreadable" => {
                    assert!(matches!(tried(None), Streamed::Unread));
                    assert_eq!(rows(7), 0);
                }
                "nothing" => {
                    lines_read.store(false, Ordering::Relaxed);
                    assert!(matches!(tried(Some(false)), Streamed::Part(0)));
                    assert_eq!(rows(7), 0);
                }
                _ => {
                    store.drop_old(7).unwrap();
                    assert_eq!(rows(7), 0);
                }
            }
            // Whatever it has now is its own: not dropped with another refusal.
            let own = rows(7);
            store.drop_old(7).unwrap();
            assert_eq!(rows(7), own, "{back}");
        }
        drop(store);
        std::fs::remove_dir_all(d).unwrap();
    }

    /// Files with vectors count those kept with the vectors of a part or the ones they had,
    /// so they add up with the passages; the store's own errors are shown in the user's words.
    #[test]
    fn files_with_vectors_count_those_with_a_part_and_errors_are_shown_translated() {
        let d = std::env::temp_dir().join(format!("coxswain-with-vectors-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let store = Store::open(&d.join("search.db")).unwrap();
        {
            let db = store.db.lock().unwrap();
            // (embedded, has passages): done without and with, kept, a part, kept with none,
            // refused, waiting.
            for (id, (embedded, chunks)) in [(Some(1), false), (Some(1), true), (Some(2), true), (Some(3), true), (Some(2), false), (Some(0), false), (None::<i64>, true)].into_iter().enumerate() {
                db.execute("INSERT INTO files(id, path, size, modified, has_text, embedded) VALUES (?1, ?2, 1, 0, 1, ?3)", params![id as i64 + 1, format!("/r/{id}.txt"), embedded]).unwrap();
                if chunks {
                    db.execute("INSERT INTO chunks(file, n, vector) VALUES (?1, 0, x'00')", [id as i64 + 1]).unwrap();
                }
            }
        }
        assert_eq!(store.meaning_counts().1, 4);
        assert_eq!(shown_error("HTTP 500"), "HTTP 500");
        let load = format!("{}: the plugin cannot be loaded: not a component", NOTED[6].0);
        assert!(shown_error(&load).ends_with(": the plugin cannot be loaded: not a component"), "the reason kept");
        assert_eq!(shown_error(&format!("{}x", NOTED[6].0)), format!("{}x", NOTED[6].0), "a prefix alone is not ours");
        assert_eq!(shown_error("took too long: a server's words"), "took too long: a server's words", "only the load note has a reason");
        for (kept, key) in NOTED {
            assert_ne!(shown_error(kept), *key, "{key} has words");
        }
        drop(store);
        std::fs::remove_dir_all(d).unwrap();
    }

    /// A file kept whole whose reader runs out of its time, with no vectors yet, gets those of
    /// the part read, marked partial, rather than none; a day later it is read once more, and
    /// out of time again it keeps the larger part and waits until it changes. Read to its end,
    /// its vectors are of all of it.
    #[test]
    fn a_file_kept_whole_out_of_time_keeps_the_part_read_and_is_read_again_a_day_later() {
        let d = std::env::temp_dir().join(format!("coxswain-streamed-part-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let store = Store::open(&d.join("search.db")).unwrap();
        let cfg = SearchConfig {
            meaning: true,
            meaning_engine: "ollama".into(),
            meaning_url: fake_embed_server(),
            meaning_model: "fake".into(),
            ..SearchConfig::default()
        };
        store.set_engine(crate::meaning::Engine::from_config(&cfg));
        let engine = store.engine().unwrap();
        let id = 9i64;
        let file = d.join("long.epub");
        std::fs::write(&file, "on the disk").unwrap();
        let path = file.to_str().unwrap();
        store.db.lock().unwrap().execute("INSERT INTO files(id, path, size, modified, has_text) VALUES (?1, ?2, 1, 0, 1)", params![id, path]).unwrap();
        let rows = |file: i64| -> i64 { store.db.lock().unwrap().query_row("SELECT count(*) FROM chunks WHERE file = ?1", [file], |r| r.get(0)).unwrap() };
        let state = || -> (Option<i64>, bool) {
            store.db.lock().unwrap().query_row("SELECT embedded, partial IS NOT NULL FROM files WHERE id = ?1", [id], |r| Ok((r.get(0)?, r.get(1)?))).unwrap()
        };
        let line = |i: usize| format!("chapter {i}: the crew checks the valves and the pressure holds");
        let late = |lines: usize| {
            move |f: &mut dyn FnMut(&str)| {
                (0..lines).for_each(|i| f(&line(i)));
                Some(false)
            }
        };
        let embed = |reader: &mut (dyn FnMut(&mut dyn FnMut(&str)) -> Option<bool> + Send)| embed_streamed(&store, &engine, id, path, reader, &AtomicBool::new(false)).unwrap();
        // Each says what came back instead: a request that failed on a slow machine shows as such.
        let first = match embed(&mut late(3000)) {
            Streamed::Part(n) => n,
            other => panic!("a part, not {other:?}"),
        };
        assert!(first > 64, "{first}");
        assert_eq!((rows(id), rows(-id), state()), (first as i64, 0, (Some(3), true)));
        // Not before a day has gone by.
        store.again(now()).unwrap();
        assert_eq!(state(), (Some(3), true));
        store.again(now() + PART_AGAIN + 60).unwrap();
        assert_eq!(state(), (None, true));
        // Out of time again, further: the larger part, and no more tries until it changes.
        let second = match embed(&mut late(6000)) {
            Streamed::Part(n) => n,
            other => panic!("a part, not {other:?}"),
        };
        assert!(second > first, "{second} {first}");
        assert_eq!((rows(id), rows(-id), state()), (second as i64, 0, (Some(2), true)));
        store.again(now() + 3 * PART_AGAIN).unwrap();
        assert_eq!(state(), (Some(2), true));
        // A shorter part does not take the place of a longer one.
        store.db.lock().unwrap().execute("UPDATE files SET embedded = NULL WHERE id = ?1", [id]).unwrap();
        assert!(matches!(embed(&mut late(1000)), Streamed::Part(0)));
        assert_eq!((rows(id), rows(-id), state()), (second as i64, 0, (Some(2), true)));
        // Read to its end: all of it, no longer partial.
        store.db.lock().unwrap().execute("UPDATE files SET embedded = NULL WHERE id = ?1", [id]).unwrap();
        let mut whole = |f: &mut dyn FnMut(&str)| {
            (0..6000).for_each(|i| f(&line(i)));
            Some(true)
        };
        let all = match embed(&mut whole) {
            Streamed::Done(n) => n,
            other => panic!("read to its end, not {other:?}"),
        };
        assert!(all >= second);
        assert_eq!((rows(id), rows(-id), state()), (all as i64, 0, (Some(1), false)));
        drop(store);
        std::fs::remove_dir_all(d).unwrap();
    }

    /// Rows a file kept whole was given while it streamed go with the file, and those of a
    /// file already gone at the next scan; those of a file still there stay, and none of them
    /// is counted as passages.
    #[test]
    fn staged_rows_go_with_their_file() {
        let d = std::env::temp_dir().join(format!("coxswain-staged-rows-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let store = Store::open(&d.join("search.db")).unwrap();
        {
            let db = store.db.lock().unwrap();
            for (id, path) in [(7i64, "/r/a.log"), (8, "/r/b.log")] {
                db.execute("INSERT INTO files(id, path, size, modified, has_text) VALUES (?1, ?2, 1, 0, 1)", params![id, path]).unwrap();
            }
            for file in [7i64, -7, -8, -9] {
                db.execute("INSERT INTO chunks(file, n, vector) VALUES (?1, 0, ?2)", params![file, vec![1u8; 8]]).unwrap();
            }
        }
        let staged = || -> Vec<i64> { store.db.lock().unwrap().prepare("SELECT file FROM chunks WHERE file < 0 ORDER BY file DESC").unwrap().query_map([], |r| r.get(0)).unwrap().map(Result::unwrap).collect() };
        assert_eq!(store.passage_count(), 1, "staged rows are no passages");
        store.apply(&["/r/b.log".to_string()], &[], &[], true, None).unwrap();
        assert_eq!(staged(), [-7, -9], "the deleted file's go with it");
        store.drop_staged().unwrap();
        assert_eq!(staged(), [-7], "those of a file gone go at the scan; a file still streaming keeps its own");
        drop(store);
        std::fs::remove_dir_all(d).unwrap();
    }

    /// A file kept whole that cannot be read to its end is marked as one the server refused:
    /// tried again at the next scan, its error noted, the vectors it had kept, and the round
    /// goes on.
    #[test]
    fn a_round_marks_a_file_not_read_to_its_end_for_the_next_scan() {
        let d = std::env::temp_dir().join(format!("coxswain-round-unread-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let store = Store::open(&d.join("search.db")).unwrap();
        let cfg = SearchConfig {
            meaning: true,
            meaning_engine: "ollama".into(),
            meaning_url: fake_embed_server(),
            meaning_model: "fake".into(),
            ..SearchConfig::default()
        };
        store.set_engine(crate::meaning::Engine::from_config(&cfg));
        let engine = store.engine().unwrap();
        // Not there: it cannot be read now.
        let path = d.join("gone.log").to_string_lossy().into_owned();
        {
            let db = store.db.lock().unwrap();
            db.execute("INSERT INTO files(id, path, size, modified, has_text) VALUES (5, ?1, 1, 0, 1)", [&path]).unwrap();
            db.execute("INSERT INTO chunks(file, n, vector) VALUES (5, 0, ?1)", [vec![1u8; 8]]).unwrap();
        }
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        tx.send(Prepared { id: 5, path: path.clone(), streamed: true, texts: vec![], whole: None, starts: None }).unwrap();
        drop(tx);
        assert_eq!(embed_round(&store, &engine, &rx, &AtomicBool::new(false), None).unwrap(), None, "the round goes on");
        let db = store.db.lock().unwrap();
        let embedded: Option<i64> = db.query_row("SELECT embedded FROM files WHERE id = 5", [], |r| r.get(0)).unwrap();
        let chunks: i64 = db.query_row("SELECT count(*) FROM chunks WHERE file = 5", [], |r| r.get(0)).unwrap();
        let noted: i64 = db.query_row("SELECT count(*) FROM errors WHERE path = ?1", [&path], |r| r.get(0)).unwrap();
        assert_eq!((embedded, chunks, noted), (Some(0), 1, 1));
        drop(db);
        drop(store);
        std::fs::remove_dir_all(d).unwrap();
    }

    /// *Everything* for a folder keeps all of a long log's text and a passage for every part
    /// of it, as the warning said beforehand; back to *Sample*, nothing is read or embedded
    /// again, the vectors and the text are exactly those *Sample* made, and the store shrinks.
    #[test]
    fn long_files_everything_and_back_to_sample() {
        let d = std::env::temp_dir().join(format!("coxswain-long-files-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let home = d.join("home");
        std::fs::create_dir_all(&home).unwrap();
        let mut log = String::new();
        let mut i = 0;
        while log.len() < crate::extract::MAX_TEXT + (1 << 20) {
            log.push_str(&format!("line {i} of the engine log, pressure nominal and valves closed\n"));
            i += 1;
        }
        log.push_str("finally the rocket landed safely in the harbour after its long flight\n");
        std::fs::write(home.join("big.log"), &log).unwrap();
        // More passages than Sample keeps, well within what is kept of its text.
        let notes: String = (0..400).map(|i| format!("Chapter {i}. The crew checked the fuel, the valves and the pressure of tank {i} before the launch.\n\n")).collect::<String>().repeat(6);
        std::fs::write(home.join("notes.txt"), &notes).unwrap();
        std::fs::write(home.join("short.txt"), "a short note about the launch window and nothing more").unwrap();
        // A Word file with more text than is kept: its passages come from all of it.
        let paras: String = (0..80_000).map(|i| format!("<w:p><w:r><w:t>Report {i} of the mission control room, all systems nominal</w:t></w:r></w:p>")).collect();
        let report = format!("<w:document xmlns:w=\"w\"><w:body>{paras}<w:p><w:r><w:t>the capsule splashed down near the lighthouse at dawn and the crew was well</w:t></w:r></w:p></w:body></w:document>");
        crate::extract::tests::zip_file(&home.join("report.docx"), &[("word/document.xml", report.as_bytes())]);
        let sample = SearchConfig {
            text_roots: vec![home.clone()],
            meaning: true,
            meaning_engine: "ollama".into(),
            meaning_url: fake_embed_server(),
            meaning_model: "fake".into(),
            ..SearchConfig::default()
        };
        let everything = SearchConfig { long_files_everything: vec![home.clone()], ..sample.clone() };
        let (store, go) = (Store::open(&d.join("search.db")).unwrap(), AtomicBool::new(false));
        let mode: i64 = store.db.lock().unwrap().pragma_query_value(None, "auto_vacuum", |r| r.get(0)).unwrap();
        assert_eq!(mode, 2, "a new store vacuums incrementally");
        store.set_engine(crate::meaning::Engine::from_config(&sample));
        store.gate.hurry.store(true, Ordering::Relaxed);
        scan(&store, &sample, &go).unwrap();
        let id = |name: &str| -> i64 {
            store.db.lock().unwrap().query_row("SELECT id FROM files WHERE path = ?1", [home.join(name).to_string_lossy()], |r| r.get(0)).unwrap()
        };
        let (big, notes_id, short, docx) = (id("big.log"), id("notes.txt"), id("short.txt"), id("report.docx"));
        let vectors = |file: i64| -> Vec<Vec<u8>> {
            let db = store.db.lock().unwrap();
            let mut q = db.prepare("SELECT vector FROM chunks WHERE file = ?1 ORDER BY n").unwrap();
            q.query_map([file], |r| r.get(0)).unwrap().map(Result::unwrap).collect()
        };
        let body = |file: i64| -> String { store.db.lock().unwrap().query_row("SELECT body FROM text WHERE rowid = ?1", [file], |r| r.get(0)).unwrap() };
        let size = || {
            store.db.lock().unwrap().execute_batch("PRAGMA wal_checkpoint(TRUNCATE);").unwrap();
            std::fs::metadata(d.join("search.db")).unwrap().len()
        };
        let (big_sampled, notes_sampled, big_text) = (vectors(big), vectors(notes_id), body(big));
        let docx_sampled = vectors(docx);
        assert_eq!((big_sampled.len(), notes_sampled.len(), docx_sampled.len()), (crate::meaning::PASSAGES, crate::meaning::PASSAGES, crate::meaning::PASSAGES));
        let kept: Vec<String> = store.db.lock().unwrap().prepare("SELECT passage FROM chunks WHERE file = ?1 AND passage IS NOT NULL ORDER BY n").unwrap().query_map([docx], |r| r.get(0)).unwrap().map(Result::unwrap).collect();
        assert!(kept.last().is_some_and(|p| p.contains("lighthouse")), "Sample: the Word file's passages reach its end");
        assert!(big_text.len() <= crate::extract::MAX_TEXT);
        assert_eq!(store.search("harbour", None, 10).total, 0, "Sample keeps the first 4 MB of text");
        let short_vectors = vectors(short);

        // The warning: the two long files, more passages and room, the log read again.
        let cost = store.long_files_cost(&crate::long_files::Rule::of(&everything), None).unwrap();
        assert_eq!((cost.files, cost.back), (3, 0), "{cost:?}");
        assert!(cost.passages > 5000 && cost.bytes > (1 << 20) && cost.read >= log.len() as u64, "{cost:?}");
        assert_eq!(store.long_files_cost(&crate::long_files::Rule::of(&sample), None).unwrap(), crate::long_files::Cost::default(), "nothing changes");
        let small = size();

        scan(&store, &everything, &go).unwrap();
        let (big_all, notes_all) = (vectors(big), vectors(notes_id));
        assert!(big_all.len() > 5000 && notes_all.len() > crate::meaning::PASSAGES, "{} {}", big_all.len(), notes_all.len());
        // Its first 4 MB of text would give about 5,800.
        assert!(vectors(docx).len() >= 7900, "Everything: a passage for every part of the whole Word file: {}", vectors(docx).len());
        assert_eq!(store.search("harbour", None, 10).total, 1, "Everything keeps all the text");
        assert!(body(big).len() > crate::extract::MAX_TEXT);
        assert_eq!(vectors(short), short_vectors, "a short file stays as it was");
        assert!(store.meaning_counts().0 == 0, "every file has its vectors");
        let large = size();
        assert!(large > small, "{large} > {small}");
        // Found by what its last part is about.
        assert!(store.similar("rocket landed harbour flight", None, 3).iter().any(|h| h.path.ends_with("big.log")));
        // Its passages past the 256th are numbered as they are kept, and read one by one.
        let asked = store.passages("finally the rocket landed safely in the harbour", None, 6000);
        assert!(asked.iter().any(|(p, text, _)| p.ends_with("big.log") && text.contains("harbour")), "{asked:?}");

        // The cost of going back, then going back: nothing read or embedded again.
        let back = store.long_files_cost(&crate::long_files::Rule::of(&sample), None).unwrap();
        assert_eq!((back.files, back.back), (0, 3), "{back:?}");
        assert!(back.freed > (1 << 20), "{back:?}");
        store.long_files_changed(&crate::long_files::Rule::of(&sample)).unwrap();
        assert_eq!(store.unread_count().unwrap(), 0, "nothing is read again");
        assert!(store.unembedded(8).unwrap().is_empty(), "no vectors are made again");
        assert_eq!(vectors(big), big_sampled, "the log's vectors are Sample's");
        assert_eq!(vectors(notes_id), notes_sampled, "the notes' vectors are Sample's");
        assert_eq!(vectors(docx), docx_sampled, "the Word file's vectors are Sample's");
        assert_eq!(body(big), big_text, "the text is cut back as reading would cut it");
        assert_eq!(store.search("harbour", None, 10).total, 0);
        let mode: i64 = store.db.lock().unwrap().pragma_query_value(None, "auto_vacuum", |r| r.get(0)).unwrap();
        assert_eq!(mode, 2);
        let after = size();
        assert!(after < large, "the store gave the room back: {after} < {large}");
        // A scan after it changes nothing more.
        scan(&store, &sample, &go).unwrap();
        assert_eq!(vectors(big), big_sampled);
        drop(store);
        std::fs::remove_dir_all(d).unwrap();
    }

    /// A long text inside an archive in a folder kept whole keeps all its text and gets a
    /// passage for every part of it, read out of the archive as it is unpacked (never copied),
    /// as a file on disk does; in a folder sampled, its passages still come from all of it. No
    /// error is noted and nothing is tried again.
    #[test]
    fn long_files_everything_reads_a_long_text_inside_an_archive_whole() {
        let d = std::env::temp_dir().join(format!("coxswain-long-inside-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let (home, sampled) = (d.join("home"), d.join("sampled"));
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&sampled).unwrap();
        let mut log = String::new();
        let mut i = 0;
        while log.len() < crate::extract::MAX_TEXT + (1 << 20) {
            log.push_str(&format!("line {i} of the engine log, pressure nominal and valves closed\n"));
            i += 1;
        }
        log.push_str("finally the rocket landed safely in the harbour after its long flight\n");
        crate::extract::tests::zip_file(&home.join("logs.zip"), &[("big.log", log.as_bytes())]);
        // The other ends otherwise: passages near the same as one taken fold into it.
        let other = log.replace("finally the rocket landed safely in the harbour after its long flight", "at last the balloon drifted gently over the mountain lake at sunset");
        crate::extract::tests::zip_file(&sampled.join("logs.zip"), &[("big.log", other.as_bytes())]);
        let cfg = SearchConfig {
            text_roots: vec![home.clone(), sampled.clone()],
            long_files_everything: vec![home.clone()],
            meaning: true,
            meaning_engine: "ollama".into(),
            meaning_url: fake_embed_server(),
            meaning_model: "fake".into(),
            ..SearchConfig::default()
        };
        let (store, go) = (Store::open(&d.join("search.db")).unwrap(), AtomicBool::new(false));
        store.set_engine(crate::meaning::Engine::from_config(&cfg));
        store.gate.hurry.store(true, Ordering::Relaxed);
        let row = |at: &Path| -> (i64, Option<i64>, Option<i64>, i64, i64, usize) {
            let entry = at.join("logs.zip").join("big.log").to_string_lossy().into_owned();
            let db = store.db.lock().unwrap();
            let (id, embedded, whole): (i64, Option<i64>, Option<i64>) =
                db.query_row("SELECT id, embedded, whole FROM files WHERE path = ?1", [&entry], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap();
            let chunks = db.query_row("SELECT count(*) FROM chunks WHERE file = ?1", [id], |r| r.get(0)).unwrap();
            let errors = db.query_row("SELECT count(*) FROM errors WHERE path = ?1", [&entry], |r| r.get(0)).unwrap();
            let body: String = db.query_row("SELECT body FROM text WHERE rowid = ?1", [id], |r| r.get(0)).unwrap();
            (id, embedded, whole, chunks, errors, body.len())
        };
        for round in 0..2 {
            scan(&store, &cfg, &go).unwrap();
            let (_, embedded, whole, chunks, errors, len) = row(&home);
            assert!(len > crate::extract::MAX_TEXT, "round {round}: all its text: {len}");
            assert!(whole.is_some(), "round {round}: kept whole");
            assert_ne!(embedded, Some(0), "round {round}: given its vectors");
            assert!(chunks > crate::meaning::PASSAGES as i64 * 4, "round {round}: a passage for every part: {chunks}");
            assert_eq!(errors, 0, "round {round}: no error noted");
            let (_, _, whole, chunks, errors, len) = row(&sampled);
            assert!(len <= crate::extract::MAX_TEXT && whole.is_none(), "round {round}: sampled, {len}");
            assert_eq!((chunks, errors), (crate::meaning::PASSAGES as i64, 0), "round {round}");
        }
        assert!(store.meaning_counts().0 == 0, "every file has its vectors");
        let reached = |at: &Path, question: &str, word: &str| {
            store.passages(question, None, 20_000).iter().any(|(p, text, _)| p.starts_with(at) && text.contains(word))
        };
        assert!(reached(&home, "finally the rocket landed safely in the harbour", "harbour"), "kept whole: a passage of its end");
        assert!(reached(&sampled, "the balloon drifted gently over the mountain lake", "balloon"), "sampled: its passages are taken from all of it");
        drop(store);
        std::fs::remove_dir_all(d).unwrap();
    }

    /// A store made before incremental vacuum gets it at its first compaction.
    #[test]
    fn long_files_compaction_turns_an_old_store_incremental() {
        let d = std::env::temp_dir().join(format!("coxswain-compact-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let old = Connection::open(d.join("search.db")).unwrap();
        old.execute_batch("CREATE TABLE old(x); DROP TABLE old;").unwrap();
        drop(old);
        let store = Store::open(&d.join("search.db")).unwrap();
        let mode = || -> i64 { store.db.lock().unwrap().pragma_query_value(None, "auto_vacuum", |r| r.get(0)).unwrap() };
        assert_eq!(mode(), 0);
        store.compact().unwrap();
        assert_eq!(mode(), 2);
        store.compact().unwrap();
        drop(store);
        std::fs::remove_dir_all(d).unwrap();
    }
}
