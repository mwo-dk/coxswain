//! SQL over one table file, the one its preview shows (#1563, `docs/previews/sql.md`): DuckDB,
//! compiled in, run in a child process of its own, stopped by Esc. The file is the view `data`.
//!
//! The child is the app itself, started with [`ARG`] (as a plugin's SVG is drawn,
//! `plugins::svg`): it holds its own memory to [`CHILD_MEMORY`] before it reads a byte, so a
//! query that needs more, or a DuckDB that fails on a crafted file, ends that child and never the
//! app. What each system enforces: the private memory on Linux and Android (`RLIMIT_DATA`, every
//! private writable map, not what is only reserved), the data size on OpenBSD (`RLIMIT_DATA`, the
//! heap and anonymous maps), the address space on
//! FreeBSD, NetBSD and DragonFly, whose data size counts only the heap (`RLIMIT_AS`, to
//! [`CHILD_SPACE`], as what is reserved counts there too), a job's memory limit on Windows; macOS
//! enforces neither, so the app watches the child's footprint there and stops it past
//! `CHILD_MEMORY`. A child that cannot set its limit runs nothing (`sql.no_limit`).
//!
//! In the child, DuckDB is opened only by [`open`], which shuts it in before the user's SQL runs:
//! no file but this one (`allowed_paths`, `enable_external_access`), no network and no
//! extensions (none installed or loaded, and the patched library has neither an HTTP client nor
//! an installer: `vendor/libduckdb-sys`), nothing written to disk (`temp_directory`), a memory
//! limit and a few threads, and the settings locked so the SQL cannot change them back. Then the
//! SQL must be exactly one statement, by DuckDB's own parser (`duckdb_extract_statements`), and
//! a `SELECT` once prepared, or nothing runs.

use std::ffi::OsString;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, mpsc};
use std::time::Duration;

/// Whether this build has SQL: the `sql` feature, on every system but illumos, where DuckDB
/// does not build.
pub const BUILT: bool = cfg!(all(feature = "sql", not(any(target_os = "illumos", target_os = "solaris"))));

/// A Parquet or CSV file was previewed in a build without SQL: a notice says so once.
pub static MISSING: AtomicBool = AtomicBool::new(false);

/// The view the file is, in the user's SQL.
pub const VIEW: &str = "data";

/// The query a prompt starts with.
pub const FIRST: &str = "SELECT * FROM data LIMIT 100";

/// DuckDB's own memory: a query whose data needs more ends with DuckDB's *Out of Memory Error*
/// (nothing spills to disk). What DuckDB does not count against it is held by [`CHILD_MEMORY`].
pub const MEMORY: &str = "512MB";

/// The child's memory at most, enforced by the system (the module's comment says how on each).
pub const CHILD_MEMORY: u64 = 2 << 30;
/// The child's address space at most, where the system limits that and not its private memory
/// (FreeBSD, NetBSD, DragonFly): what DuckDB and the allocator only reserve counts there too
/// (2.3 GB of it before a query starts, on Linux with glibc).
pub const CHILD_SPACE: u64 = 6 << 30;

/// The hidden argument the apps start themselves with to run one query: the format (`parquet`,
/// `csv`) and the file after it, the query on stdin, the answer on stdout.
pub const ARG: &str = "--sql-query";

/// The most rows, cells and bytes of text an answer keeps; the rest are left out and said so.
pub const MOST_ROWS: usize = 100_000;
pub const MOST_CELLS: usize = 2_000_000;
pub const MOST_BYTES: usize = 64 << 20;

/// Characters shown of a value, here and in the table previews.
pub(crate) const CELL: usize = 200;

/// The longest query the child reads.
const MAX_SQL: usize = 1 << 20;

/// What the child's answer starts with, after anything a test harness writes first.
const MARK: &[u8] = b"\x1ecoxswain-sql\n";

/// The child's exit codes besides 0 (an answer) and 1 (DuckDB's error on stderr).
const MISUSED: i32 = 2;
const NO_LIMIT: i32 = 3;
const NOT_ONE: i32 = 4;
const NOT_SELECT: i32 = 5;
/// The app that started it is gone (its stdin closed): nobody reads the answer.
const ORPHAN: i32 = 6;

/// What kind of file the view reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Parquet,
    /// CSV or TSV text: DuckDB finds the separator and the header itself.
    Csv,
}

impl Format {
    fn arg(self) -> &'static str {
        match self {
            Format::Parquet => "parquet",
            Format::Csv => "csv",
        }
    }
}

/// A query's answer: the column names and the rows, every value as text.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Answer {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<String>>,
    /// More rows came than [`MOST_ROWS`] or [`MOST_CELLS`] keep.
    pub cut: bool,
}

/// How the apps start a query's child: themselves, with `ARG`. None in a program that has not
/// registered (a library user): it has no SQL.
static RUNNER: OnceLock<PathBuf> = OnceLock::new();

/// At the start of each app's `main`: when started with [`ARG`], runs the query and exits;
/// otherwise makes this program the one that runs queries.
pub fn start() {
    let mut args = std::env::args_os().skip(1);
    if args.next().is_some_and(|a| a == ARG) {
        std::process::exit(child(args.next(), args.next()));
    }
    if let Ok(exe) = std::env::current_exe() {
        let _ = RUNNER.set(exe);
    }
}

/// A query running in its child. Dropping it stops the query.
pub struct Query {
    stop: Arc<Stop>,
    done: mpsc::Receiver<Result<Answer, String>>,
}

#[derive(Default)]
struct Stop {
    asked: AtomicBool,
    /// The query's thread is done: its child, if it started one, has ended and been waited for.
    ended: AtomicBool,
    /// The child while it runs. Killed under this lock, and waited for under it, so a stop never
    /// reaches a process that has already been waited for (whose PID may be another's by then).
    child: Mutex<Option<Child>>,
}

impl Stop {
    fn stop(&self) {
        self.asked.store(true, Ordering::SeqCst);
        if let Some(c) = self.child.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
            let _ = c.kill();
        }
    }

    fn asked(&self) -> bool {
        self.asked.load(Ordering::SeqCst)
    }
}

/// Sets `ended` when the query's thread is done, by panic too.
struct Ended(Arc<Stop>);

impl Drop for Ended {
    fn drop(&mut self) {
        self.0.ended.store(true, Ordering::SeqCst);
    }
}

impl Query {
    /// Runs `sql` over the file at `path` in a child process, waited for on a thread of its own.
    pub fn start(path: &Path, format: Format, sql: &str) -> Query {
        let stop = Arc::new(Stop::default());
        let (tx, done) = mpsc::channel();
        let (path, sql, s) = (path.to_path_buf(), sql.to_string(), stop.clone());
        std::thread::spawn(move || {
            let _ended = Ended(s.clone());
            let got = run(&path, format, &sql, &s);
            let got = if s.asked() { Err(crate::t!("sql.stopped")) } else { got };
            let _ = tx.send(got);
        });
        Query { stop, done }
    }

    /// Stops the query: its child is killed, and it ends with [`crate::t!`]`("sql.stopped")`.
    pub fn stop(&self) {
        self.stop.stop();
    }

    /// The answer, once the query has ended.
    pub fn done(&self) -> Option<Result<Answer, String>> {
        match self.done.try_recv() {
            Ok(got) => Some(got),
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => Some(Err(crate::t!("sql.stopped"))),
        }
    }
}

impl Drop for Query {
    /// Stops the query: its child is killed at once, and its thread waits for it.
    fn drop(&mut self) {
        self.stop.stop();
    }
}

/// A value as a cell shows it, here and in the table previews (`preview::tables`): on one line,
/// cut to `CELL` characters. No tab or newline is left in it, which the child's answer relies on.
#[cfg_attr(not(any(feature = "data", all(feature = "sql", not(any(target_os = "illumos", target_os = "solaris"))))), allow(dead_code))]
pub(crate) fn cell(s: &str) -> String {
    let mut out: String = s.chars().take(CELL + 1).map(|c| if c.is_control() { ' ' } else { c }).collect();
    if out.chars().count() > CELL {
        out = out.chars().take(CELL - 1).chain(['…']).collect();
    }
    out
}

/// A text as an SQL string literal.
#[cfg_attr(not(any(feature = "data", all(feature = "sql", not(any(target_os = "illumos", target_os = "solaris"))))), allow(dead_code))]
pub(crate) fn literal(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

/// The user's SQL as it is run, once DuckDB's parser has found it to be one `SELECT`: handed to
/// `query()` as one string literal, which parses it again and refuses anything but one `SELECT`.
/// No `)` or `;` in it can get out of the literal. Each value comes back as text cut to `CELL +
/// 1` characters inside DuckDB, so a long one is never handed over whole; `'\1'` keeps each
/// column's name. Semicolons and blanks at the end are left out.
#[cfg_attr(not(all(feature = "sql", not(any(target_os = "illumos", target_os = "solaris")))), allow(dead_code))]
fn statement(sql: &str) -> String {
    let sql = sql.trim().trim_end_matches(|c: char| c == ';' || c.is_whitespace());
    format!(r"SELECT left(COLUMNS('(.*)')::VARCHAR, {}) AS '\1' FROM query({})", CELL + 1, literal(sql))
}

/// Whether DuckDB would take the file's name for a glob, which `allowed_paths` (an exact path)
/// then refuses: `*`, `?` or `[` in it. In a folder's name they are read as they are.
fn globbed(path: &Path) -> bool {
    path.file_name().is_some_and(|n| n.to_string_lossy().contains(['*', '?', '[']))
}

/// The query, in its child: the app's side. Refuses a path DuckDB cannot be given as it is,
/// starts the child, feeds it the query, waits for it (killed by a stop, or past its memory where
/// the system does not enforce it) and reads its answer.
fn run(path: &Path, format: Format, sql: &str, stop: &Stop) -> Result<Answer, String> {
    if !BUILT {
        return Err(crate::t!("sql.not_built"));
    }
    // A Windows path may come verbatim (`\\?\C:\…`): its `?` is no glob, and DuckDB wants it plain.
    let path = dunce::simplified(path);
    // DuckDB takes a path as UTF-8 text: another name would open another file, or none.
    if path.to_str().is_none() {
        return Err(crate::t!("sql.odd_name"));
    }
    if globbed(path) {
        return Err(crate::t!("sql.glob_name"));
    }
    if sql.len() > MAX_SQL {
        return Err(crate::t!("sql.too_long", "size" => format!("{} KiB", MAX_SQL >> 10)));
    }
    let Some(mut c) = command() else {
        return Err(crate::t!("sql.not_built"));
    };
    c.arg(format.arg()).arg(path).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    // CREATE_NO_WINDOW: the desktop app's child flashes no console.
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut c, 0x0800_0000);
    let crashed = crashed;
    let (pid, stdin, stdout, stderr) = {
        let mut slot = stop.child.lock().unwrap_or_else(|e| e.into_inner());
        if stop.asked() {
            return Err(crate::t!("sql.stopped"));
        }
        // The program replaced while it ran (an update: its path then names a deleted file).
        let mut child = c.spawn().map_err(|e| if e.kind() == std::io::ErrorKind::NotFound { crate::t!("sql.restart") } else { e.to_string() })?;
        let pipes = (child.id(), child.stdin.take(), child.stdout.take(), child.stderr.take());
        *slot = Some(child);
        pipes
    };
    let (Some(mut stdin), Some(stdout), Some(stderr)) = (stdin, stdout, stderr) else {
        stop.stop();
        reap(stop);
        return Err(crashed());
    };
    // The query, then stdin stays open while the child runs: it ends when it sees it close.
    let sql = sql.to_string();
    let feeder = std::thread::spawn(move || {
        let _ = stdin.write_all(format!("{}\n", sql.len()).as_bytes()).and_then(|_| stdin.write_all(sql.as_bytes())).and_then(|_| stdin.flush());
        stdin
    });
    let read = |mut r: Box<dyn Read + Send>, cap: u64| {
        std::thread::spawn(move || {
            let mut b = Vec::new();
            let _ = (&mut r).take(cap + 1).read_to_end(&mut b);
            let _ = std::io::copy(&mut r, &mut std::io::sink());
            b
        })
    };
    // The child stops writing past MOST_BYTES counted its way (more than the bytes it writes).
    let most = MOST_BYTES as u64 + (1 << 20);
    let (out, said) = (read(Box::new(stdout), most), read(Box::new(stderr), 64 * 1024));
    let status = loop {
        let mut slot = stop.child.lock().unwrap_or_else(|e| e.into_inner());
        let Some(child) = slot.as_mut() else { break None };
        let past = over(pid);
        match child.try_wait() {
            Ok(Some(s)) => break Some(s),
            Ok(None) if !past => {}
            _ => {
                let _ = child.kill();
                // One that ended by itself just before the kill (its footprint then unreadable)
                // keeps its own status.
                break crate::process_limits::ended_by_itself(child.wait().ok());
            }
        }
        drop(slot);
        std::thread::sleep(Duration::from_millis(10));
    };
    stop.child.lock().unwrap_or_else(|e| e.into_inner()).take();
    drop(feeder.join());
    let (out, said) = (out.join().unwrap_or_default(), said.join().unwrap_or_default());
    match status.and_then(|s| s.code()) {
        Some(0) if out.len() as u64 <= most => parse(&out).ok_or_else(crashed),
        Some(1) => {
            let said = String::from_utf8_lossy(&said);
            let said = said.trim();
            Err(if said.is_empty() { crashed() } else { said.chars().take(4000).collect() })
        }
        Some(NO_LIMIT) => Err(crate::t!("sql.no_limit")),
        Some(NOT_ONE) => Err(crate::t!("sql.one_statement")),
        Some(NOT_SELECT) => Err(crate::t!("sql.only_select")),
        // Killed (by a stop, or past its memory), a signal, an abort, a panic.
        _ => Err(crashed()),
    }
}

/// What a query that ended without an answer says: the bound its system holds it to.
fn crashed() -> String {
    if cfg!(any(target_os = "freebsd", target_os = "netbsd", target_os = "dragonfly")) {
        crate::t!("sql.crashed_space", "memory" => format!("{} GB", CHILD_SPACE >> 30))
    } else {
        crate::t!("sql.crashed", "memory" => format!("{} GB", CHILD_MEMORY >> 30))
    }
}

/// The child killed and waited for, once something went wrong before its watch.
fn reap(stop: &Stop) {
    if let Some(mut c) = stop.child.lock().unwrap_or_else(|e| e.into_inner()).take() {
        let _ = c.kill();
        let _ = c.wait();
    }
}

fn command() -> Option<Command> {
    #[cfg(test)]
    if RUNNER.get().is_none() {
        return Some(tests::child_command());
    }
    let mut c = Command::new(RUNNER.get()?);
    c.arg(ARG);
    Some(c)
}

/// Whether the child is past `CHILD_MEMORY`, where its own limit is not enforced (macOS).
fn over(_pid: u32) -> bool {
    #[cfg(target_os = "macos")]
    return crate::process_limits::past(crate::process_limits::resident(_pid), CHILD_MEMORY);
    #[cfg(not(target_os = "macos"))]
    false
}

/// The child's answer, as `write` wrote it.
fn parse(out: &[u8]) -> Option<Answer> {
    let at = out.windows(MARK.len()).position(|w| w == MARK)? + MARK.len();
    let text = std::str::from_utf8(&out[at..]).ok()?;
    let mut lines = text.strip_suffix('\n')?.split('\n');
    let cut = match lines.next()? {
        "cut" => true,
        "whole" => false,
        _ => return None,
    };
    // The child is not trusted: no more columns, rows or cells than it may send, each cell shown
    // as `cell` shows it.
    let columns: Vec<String> = lines.next()?.split('\t').map(cell).collect();
    if columns.len() > MOST_CELLS {
        return None;
    }
    let mut rows = Vec::new();
    for l in lines {
        if rows.len() >= MOST_ROWS || (rows.len() + 1) * columns.len() > MOST_CELLS {
            return None;
        }
        let row: Vec<String> = l.split('\t').map(cell).collect();
        if row.len() != columns.len() {
            return None;
        }
        rows.push(row);
    }
    Some(Answer { columns, rows, cut })
}

/// The answer as the child writes it: `MARK`, `cut` or `whole`, the columns, then a line a row,
/// tabs between the cells (a cell holds neither).
fn write(out: &mut impl Write, a: &Answer) -> std::io::Result<()> {
    out.write_all(MARK)?;
    writeln!(out, "{}", if a.cut { "cut" } else { "whole" })?;
    writeln!(out, "{}", a.columns.join("\t"))?;
    for r in &a.rows {
        writeln!(out, "{}", r.join("\t"))?;
    }
    out.flush()
}

/// The child: limits its memory, reads the query from stdin, runs it and writes the answer to
/// stdout. Exit 0 with the answer, 1 with DuckDB's error on stderr, or one of the codes above.
fn child(format: Option<OsString>, path: Option<OsString>) -> i32 {
    use std::io::{BufRead, IsTerminal};
    if std::io::stdin().is_terminal() {
        eprintln!("{ARG} is for Coxswain itself: it reads a query on its standard input");
        return MISUSED;
    }
    if !crate::process_limits::limit_private(CHILD_MEMORY, CHILD_SPACE) {
        return NO_LIMIT;
    }
    let format = match format.as_deref().and_then(|f| f.to_str()) {
        Some("parquet") => Format::Parquet,
        Some("csv") => Format::Csv,
        _ => {
            eprintln!("{ARG} needs a format (parquet or csv) and a file");
            return MISUSED;
        }
    };
    let Some(path) = path.map(PathBuf::from) else {
        eprintln!("{ARG} needs a file");
        return MISUSED;
    };
    let mut input = std::io::BufReader::new(std::io::stdin());
    let mut head = String::new();
    let len = (&mut input).take(16).read_line(&mut head).ok().and_then(|_| head.trim_end().parse::<usize>().ok()).filter(|n| *n <= MAX_SQL);
    let Some(len) = len else {
        eprintln!("the query is longer than {} KiB, or was not sent", MAX_SQL >> 10);
        return 1;
    };
    let mut sql = vec![0; len];
    if input.read_exact(&mut sql).is_err() {
        return ORPHAN;
    }
    let Ok(sql) = String::from_utf8(sql) else {
        eprintln!("the query is not UTF-8 text");
        return 1;
    };
    // The app that started this keeps stdin open while it waits: closed, it is gone.
    std::thread::spawn(move || {
        let _ = std::io::copy(&mut input, &mut std::io::sink());
        // At once, without C++'s exit handlers, which would tear DuckDB down under its threads.
        #[cfg(unix)]
        // SAFETY: _exit ends the process and touches nothing of it.
        unsafe {
            libc::_exit(ORPHAN)
        };
        #[cfg(not(unix))]
        std::process::exit(ORPHAN);
    });
    match answer(&path, format, &sql) {
        Ok(a) => match write(&mut std::io::BufWriter::new(std::io::stdout().lock()), &a) {
            Ok(()) => 0,
            Err(_) => ORPHAN,
        },
        Err(Refusal::Duck(e)) => {
            eprintln!("{e}");
            1
        }
        Err(Refusal::NotOne) => NOT_ONE,
        Err(Refusal::NotSelect) => NOT_SELECT,
    }
}

/// Why a query gave no answer, in the child.
#[cfg_attr(not(all(feature = "sql", not(any(target_os = "illumos", target_os = "solaris")))), allow(dead_code))]
#[derive(Debug)]
enum Refusal {
    /// DuckDB's own error, in its words.
    Duck(String),
    /// None or more than one statement.
    NotOne,
    /// One statement that is not a `SELECT`.
    NotSelect,
}

impl From<String> for Refusal {
    fn from(e: String) -> Refusal {
        Refusal::Duck(e)
    }
}

#[cfg(not(all(feature = "sql", not(any(target_os = "illumos", target_os = "solaris")))))]
fn answer(_: &Path, _: Format, _: &str) -> Result<Answer, Refusal> {
    Err(Refusal::Duck(crate::t!("sql.not_built")))
}

/// The query over the file, in the child: DuckDB opened by [`open`], the SQL found to be one
/// `SELECT` by DuckDB's parser, then run as [`statement`] makes it.
#[cfg(all(feature = "sql", not(any(target_os = "illumos", target_os = "solaris"))))]
fn answer(path: &Path, format: Format, sql: &str) -> Result<Answer, Refusal> {
    let db = open(path, format)?;
    if !db.prepare_one(sql)?.is_select() {
        return Err(Refusal::NotSelect);
    }
    let q = db.prepare_one(&statement(sql)).map_err(unwrapped)?;
    if !q.is_select() {
        return Err(Refusal::NotSelect);
    }
    let mut answer = Answer::default();
    let mut bytes = 0;
    q.run(&mut answer.columns, |row| {
        let width = row.len().max(1);
        if answer.rows.len() >= MOST_ROWS || (answer.rows.len() + 1) * width > MOST_CELLS || bytes > MOST_BYTES {
            answer.cut = true;
            // The rest is not read: dropping the result ends the query.
            return false;
        }
        bytes += row.iter().map(|c| c.len() + 24).sum::<usize>();
        answer.rows.push(row);
        true
    })
    .map_err(unwrapped)?;
    Ok(answer)
}

/// DuckDB's error without the lines that quote the statement around the user's query (`LINE 1:
/// SELECT left(COLUMNS(…` and its caret), which the user never wrote.
#[cfg(all(feature = "sql", not(any(target_os = "illumos", target_os = "solaris"))))]
fn unwrapped(r: Refusal) -> Refusal {
    match r {
        Refusal::Duck(e) => Refusal::Duck(match e.find("\nLINE ") {
            Some(at) if e[at..].contains("COLUMNS('(.*)')") => e[..at].trim_end().to_string(),
            _ => e,
        }),
        other => other,
    }
}

/// DuckDB on `path`, shut in, with the file as the view `data`: the only way Coxswain opens
/// DuckDB for a query. Every setting is set before the view is made and locked after, so the
/// user's SQL reads this file and nothing else, reaches no network, loads no extension, writes
/// nothing to disk and cannot change any of that.
#[cfg(all(feature = "sql", not(any(target_os = "illumos", target_os = "solaris"))))]
fn open(path: &Path, format: Format) -> Result<duck::Db, String> {
    let threads = std::thread::available_parallelism().map_or(2, |n| n.get().clamp(1, 4));
    let db = duck::Db::open(&[
        ("autoinstall_known_extensions", "false"),
        ("autoload_known_extensions", "false"),
        ("allow_community_extensions", "false"),
        ("max_memory", MEMORY),
        ("threads", &threads.to_string()),
    ])?;
    let file = literal(&path.to_string_lossy());
    let read = match format {
        Format::Parquet => format!("read_parquet({file})"),
        Format::Csv => format!("read_csv({file})"),
    };
    for s in [
        "SET temp_directory = ''".to_string(),
        format!("SET allowed_paths = [{file}]"),
        "SET enable_external_access = false".to_string(),
        format!("CREATE VIEW {VIEW} AS SELECT * FROM {read}"),
        "SET lock_configuration = true".to_string(),
    ] {
        db.exec(&s)?;
    }
    Ok(db)
}

/// DuckDB through its C API (`libduckdb-sys`): a database in memory and its one connection, a
/// statement prepared, its answer read. Every value read is VARCHAR (`statement` casts each
/// column), which is checked before a byte of it is read.
#[cfg(all(feature = "sql", not(any(target_os = "illumos", target_os = "solaris"))))]
mod duck {
    use super::Refusal;
    use libduckdb_sys as ffi;
    use std::ffi::{CStr, CString, c_char};
    use std::ptr::{null, null_mut};

    /// A C string DuckDB gave, as text: empty when there is none.
    fn text(p: *const c_char) -> String {
        if p.is_null() {
            return String::new();
        }
        // SAFETY: DuckDB's strings end with a NUL, and live as long as what holds them, which
        // outlives this copy.
        unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned()
    }

    fn c(s: &str) -> Result<CString, String> {
        CString::new(s).map_err(|_| "the query holds a NUL character".to_string())
    }

    pub(super) struct Db {
        db: ffi::duckdb_database,
        conn: ffi::duckdb_connection,
    }

    impl Db {
        /// A database in memory with `settings` set when it is made.
        pub(super) fn open(settings: &[(&str, &str)]) -> Result<Db, String> {
            // SAFETY: each handle is made by DuckDB, checked, and destroyed once: the config here,
            // the database and connection by Drop (or here, when the connection fails).
            unsafe {
                let mut config: ffi::duckdb_config = null_mut();
                if ffi::duckdb_create_config(&mut config) != ffi::DuckDBSuccess {
                    return Err("DuckDB cannot be configured".into());
                }
                for (k, v) in settings {
                    let (ck, cv) = (c(k)?, c(v)?);
                    if ffi::duckdb_set_config(config, ck.as_ptr(), cv.as_ptr()) != ffi::DuckDBSuccess {
                        ffi::duckdb_destroy_config(&mut config);
                        return Err(format!("DuckDB refuses its setting {k}"));
                    }
                }
                let (mut db, mut err): (ffi::duckdb_database, *mut c_char) = (null_mut(), null_mut());
                let opened = ffi::duckdb_open_ext(null(), &mut db, config, &mut err);
                ffi::duckdb_destroy_config(&mut config);
                if opened != ffi::DuckDBSuccess {
                    let e = text(err);
                    if !err.is_null() {
                        ffi::duckdb_free(err.cast());
                    }
                    return Err(e);
                }
                let mut conn: ffi::duckdb_connection = null_mut();
                if ffi::duckdb_connect(db, &mut conn) != ffi::DuckDBSuccess {
                    ffi::duckdb_close(&mut db);
                    return Err("DuckDB cannot be connected to".into());
                }
                Ok(Db { db, conn })
            }
        }

        /// Runs `sql`, all its statements, as DuckDB's `duckdb_query` does: for the settings, and
        /// the tests.
        pub(super) fn exec(&self, sql: &str) -> Result<(), String> {
            let q = c(sql)?;
            // SAFETY: a zeroed result is what duckdb_query fills; it is destroyed whatever the
            // outcome, as DuckDB asks.
            unsafe {
                let mut r: ffi::duckdb_result = std::mem::zeroed();
                let failed = ffi::duckdb_query(self.conn, q.as_ptr(), &mut r) != ffi::DuckDBSuccess;
                let e = failed.then(|| text(ffi::duckdb_result_error(&mut r)));
                ffi::duckdb_destroy_result(&mut r);
                e.map_or(Ok(()), Err)
            }
        }

        /// `sql` prepared, when DuckDB's parser finds exactly one statement in it. Preparing
        /// runs nothing.
        pub(super) fn prepare_one(&self, sql: &str) -> Result<Prepared<'_>, Refusal> {
            let q = c(sql)?;
            // SAFETY: the extracted statements are destroyed once, after the one prepared from
            // them (which does not borrow them); the prepared statement is Prepared's to destroy.
            unsafe {
                let mut ex: ffi::duckdb_extracted_statements = null_mut();
                let n = ffi::duckdb_extract_statements(self.conn, q.as_ptr(), &mut ex);
                let got = if n == 1 {
                    let mut p: ffi::duckdb_prepared_statement = null_mut();
                    let ok = ffi::duckdb_prepare_extracted_statement(self.conn, ex, 0, &mut p) == ffi::DuckDBSuccess;
                    let prepared = Prepared { p, _db: std::marker::PhantomData };
                    let why = || Some(text(ffi::duckdb_prepare_error(p))).filter(|e| !e.is_empty()).unwrap_or_else(|| "DuckDB could not prepare the query".into());
                    if ok { Ok(prepared) } else { Err(Refusal::Duck(why())) }
                } else {
                    let e = if ex.is_null() { String::new() } else { text(ffi::duckdb_extract_statements_error(ex)) };
                    Err(if n == 0 && !e.is_empty() { Refusal::Duck(e) } else { Refusal::NotOne })
                };
                if !ex.is_null() {
                    ffi::duckdb_destroy_extracted(&mut ex);
                }
                got
            }
        }
    }

    impl Drop for Db {
        fn drop(&mut self) {
            // SAFETY: made by `open`, destroyed only here, the connection before its database.
            unsafe {
                ffi::duckdb_disconnect(&mut self.conn);
                ffi::duckdb_close(&mut self.db);
            }
        }
    }

    /// A statement prepared on a `Db`, which it cannot outlive.
    pub(super) struct Prepared<'a> {
        p: ffi::duckdb_prepared_statement,
        _db: std::marker::PhantomData<&'a Db>,
    }

    impl Prepared<'_> {
        pub(super) fn is_select(&self) -> bool {
            // SAFETY: a statement prepared without error.
            unsafe { ffi::duckdb_prepared_statement_type(self.p) == ffi::duckdb_statement_type_DUCKDB_STATEMENT_TYPE_SELECT }
        }

        /// Runs the statement, streaming: the column names into `columns`, then each row to
        /// `row`, every value as text and NULL as an empty cell, until it returns false or the
        /// rows end. Every column must be VARCHAR.
        pub(super) fn run(&self, columns: &mut Vec<String>, mut row: impl FnMut(Vec<String>) -> bool) -> Result<(), Refusal> {
            // SAFETY: the result is destroyed once, by `Res`, whatever happens; each chunk by
            // `Chunk`. A vector's data is read only for a VARCHAR column (an array of
            // duckdb_string_t, as many as the chunk's rows) and only below the chunk's size; a
            // string's bytes are copied while its chunk lives.
            unsafe {
                struct Res(ffi::duckdb_result);
                impl Drop for Res {
                    fn drop(&mut self) {
                        unsafe { ffi::duckdb_destroy_result(&mut self.0) }
                    }
                }
                struct Chunk(ffi::duckdb_data_chunk);
                impl Drop for Chunk {
                    fn drop(&mut self) {
                        unsafe { ffi::duckdb_destroy_data_chunk(&mut self.0) }
                    }
                }
                let mut r = Res(std::mem::zeroed());
                if ffi::duckdb_execute_prepared_streaming(self.p, &mut r.0) != ffi::DuckDBSuccess {
                    return Err(Refusal::Duck(text(ffi::duckdb_result_error(&mut r.0))));
                }
                let width = ffi::duckdb_column_count(&mut r.0);
                for i in 0..width {
                    if ffi::duckdb_column_type(&mut r.0, i) != ffi::DUCKDB_TYPE_DUCKDB_TYPE_VARCHAR {
                        return Err(Refusal::Duck("a column did not come as text".into()));
                    }
                    columns.push(super::cell(&text(ffi::duckdb_column_name(&mut r.0, i))));
                }
                loop {
                    let chunk = ffi::duckdb_fetch_chunk(r.0);
                    if chunk.is_null() {
                        break;
                    }
                    let chunk = Chunk(chunk);
                    if ffi::duckdb_data_chunk_get_column_count(chunk.0) != width {
                        return Err(Refusal::Duck("a part of the answer has other columns".into()));
                    }
                    let n = ffi::duckdb_data_chunk_get_size(chunk.0);
                    let cols: Vec<(*mut ffi::duckdb_string_t, *mut u64)> = (0..width)
                        .map(|i| {
                            let v = ffi::duckdb_data_chunk_get_vector(chunk.0, i);
                            (ffi::duckdb_vector_get_data(v).cast(), ffi::duckdb_vector_get_validity(v))
                        })
                        .collect();
                    for at in 0..n {
                        let cells = cols
                            .iter()
                            .map(|&(data, valid)| {
                                if data.is_null() || (!valid.is_null() && !ffi::duckdb_validity_row_is_valid(valid, at)) {
                                    return String::new();
                                }
                                let s = data.add(at as usize);
                                let len = ffi::duckdb_string_t_length(*s) as usize;
                                let bytes = std::slice::from_raw_parts(ffi::duckdb_string_t_data(s).cast::<u8>(), len);
                                super::cell(&String::from_utf8_lossy(bytes))
                            })
                            .collect();
                        if !row(cells) {
                            return Ok(());
                        }
                    }
                }
                // A query that failed while streaming ends its chunks early: its error says so.
                let e = ffi::duckdb_result_error(&mut r.0);
                if e.is_null() { Ok(()) } else { Err(Refusal::Duck(text(e))) }
            }
        }
    }

    impl Drop for Prepared<'_> {
        fn drop(&mut self) {
            // SAFETY: made by prepare_one, destroyed only here (a null one is skipped by DuckDB).
            unsafe { ffi::duckdb_destroy_prepare(&mut self.p) }
        }
    }
}

#[cfg(test)]
mod tests;
