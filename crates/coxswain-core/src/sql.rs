//! SQL over one file of tables, the one its preview shows (#1563, #1900, `docs/previews/sql.md`),
//! run in a child process of its own, stopped by Esc. A Parquet or CSV file is the view `data` of
//! DuckDB, compiled in; a workbook's sheets are DuckDB tables, loaded from what Coxswain's own
//! reader finds in it (`extract::sheet::grid`), the first also the view `data`; a SQLite database
//! is queried by SQLite itself, in SQLite's SQL, opened as any file from anywhere is
//! (`wc::untrusted_sqlite`).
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
//!
//! A SQLite database needs no DuckDB, so every build has SQL over one: SQLite opens it to read
//! only (`immutable`, `query_only`, defensive, its schema not trusted), an authorizer lets the
//! statement read and call functions and nothing else (no `ATTACH`, no `PRAGMA` that sets), and
//! it must be one statement that SQLite finds read-only.

use std::ffi::OsString;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, mpsc};
use std::time::Duration;

/// Whether this build has DuckDB: the `sql` feature, on every system but illumos, where DuckDB
/// does not build. SQL over a SQLite database needs none ([`Format::runs`]).
pub const BUILT: bool = cfg!(all(feature = "sql", not(any(target_os = "illumos", target_os = "solaris"))));

/// A Parquet, CSV or workbook file was previewed in a build without DuckDB: a notice says so once.
pub static MISSING: AtomicBool = AtomicBool::new(false);

/// The view the file is, in the user's SQL (a workbook's first sheet).
pub const VIEW: &str = "data";

/// The query a prompt starts with (a database's names its first table: [`first`]).
pub const FIRST: &str = "SELECT * FROM data LIMIT 100";

/// The query a prompt over a database starts with: its first table's rows.
pub fn first(table: &str) -> String {
    format!("SELECT * FROM {} LIMIT 100", ident(table))
}

/// A name as an SQL identifier, in double quotes.
pub fn ident(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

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
/// `csv`, `sqlite`, `workbook` or `workbook-letters`) and the file after it, the query on stdin,
/// the answer on stdout.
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
    /// A SQLite database, queried by SQLite.
    Sqlite,
    /// A workbook (`.xlsx`, `.xlsm`, `.xlsb`, `.xls`, `.ods`): each sheet a DuckDB table. With
    /// `header`, a sheet's first row names its columns, as the preview shows it; without, they are
    /// A, B, C and the first row is data.
    Workbook { header: bool },
}

impl Format {
    fn arg(self) -> &'static str {
        match self {
            Format::Parquet => "parquet",
            Format::Csv => "csv",
            Format::Sqlite => "sqlite",
            Format::Workbook { header: true } => "workbook",
            Format::Workbook { header: false } => "workbook-letters",
        }
    }

    fn of_arg(arg: &str) -> Option<Format> {
        [Format::Parquet, Format::Csv, Format::Sqlite, Format::Workbook { header: true }, Format::Workbook { header: false }].into_iter().find(|f| f.arg() == arg)
    }

    /// Whether this build runs SQL over a file of this format: a database in every build, the
    /// others where DuckDB is ([`BUILT`]).
    pub fn runs(self) -> bool {
        self == Format::Sqlite || BUILT
    }

    /// Whether DuckDB reads the file by its path, which must then be no glob (`globbed`).
    fn read_by_duckdb(self) -> bool {
        matches!(self, Format::Parquet | Format::Csv)
    }
}

/// A query's answer: the column names and the rows, every value as text.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Answer {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<String>>,
    /// More rows came than [`MOST_ROWS`] or [`MOST_CELLS`] keep.
    pub cut: bool,
    /// The lines above a CSV's table (a title, comments) that no query sees.
    pub above: usize,
    /// A CSV whose lines end both in LF and in CRLF, read by Coxswain (`ends`).
    pub mixed_ends: bool,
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
    if !format.runs() {
        return Err(crate::t!("sql.not_built"));
    }
    // A Windows path may come verbatim (`\\?\C:\…`): its `?` is no glob, and DuckDB wants it plain.
    let path = dunce::simplified(path);
    // DuckDB and SQLite take a path as UTF-8 text: another name would open another file, or none.
    if path.to_str().is_none() {
        return Err(crate::t!("sql.odd_name"));
    }
    if format.read_by_duckdb() && globbed(path) {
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
        // Asked to stop: killed then, and again here (`tools::end`).
        let past = over(pid) || stop.asked();
        match child.try_wait() {
            Ok(Some(s)) => break Some(s),
            Ok(None) if !past => {}
            _ => {
                crate::tools::end(child, false);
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
        crate::tools::end(&mut c, false);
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
    let mut facts = lines.next()?.split(' ');
    let cut = match facts.next()? {
        "cut" => true,
        "whole" => false,
        _ => return None,
    };
    let above = facts.next()?.parse().ok()?;
    let mixed_ends = facts.next() == Some("mixed");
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
    Some(Answer { columns, rows, cut, above, mixed_ends })
}

/// The answer as the child writes it: `MARK`, `cut` or `whole` and the lines left out above (and
/// `mixed`), the columns, then a line a row, tabs between the cells (a cell holds neither).
fn write(out: &mut impl Write, a: &Answer) -> std::io::Result<()> {
    out.write_all(MARK)?;
    writeln!(out, "{} {}{}", if a.cut { "cut" } else { "whole" }, a.above, if a.mixed_ends { " mixed" } else { "" })?;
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
    let Some(format) = format.as_deref().and_then(|f| f.to_str()).and_then(Format::of_arg) else {
        eprintln!("{ARG} needs a format (parquet, csv, sqlite, workbook or workbook-letters) and a file");
        return MISUSED;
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

/// The answer as it is gathered, a row at a time, held to [`MOST_ROWS`], [`MOST_CELLS`] and
/// [`MOST_BYTES`].
#[derive(Default)]
struct Gather {
    answer: Answer,
    bytes: usize,
}

impl Gather {
    /// Keeps the row: false, and the answer cut, once it is past a limit, so the rest is not read.
    fn take(&mut self, row: Vec<String>) -> bool {
        let a = &mut self.answer;
        let width = row.len().max(1);
        if a.rows.len() >= MOST_ROWS || (a.rows.len() + 1) * width > MOST_CELLS || self.bytes > MOST_BYTES {
            a.cut = true;
            return false;
        }
        self.bytes += row.iter().map(|c| c.len() + 24).sum::<usize>();
        a.rows.push(row);
        true
    }
}

/// The query over the file, in the child: a database by SQLite, any other by DuckDB.
fn answer(path: &Path, format: Format, sql: &str) -> Result<Answer, Refusal> {
    match format {
        Format::Sqlite => sqlite_answer(path, sql),
        _ => duck_answer(path, format, sql),
    }
}

/// SQLite's functions a query may not call, though the build should have none of them working:
/// loading a library, and the shell's file functions.
const SQLITE_REFUSED: [&str; 4] = ["load_extension", "fts3_tokenizer", "readfile", "writefile"];

/// The pragmas a query may name with an argument: each only reads the schema.
const SQLITE_PRAGMAS: [&str; 7] = ["table_info", "table_xinfo", "table_list", "index_list", "index_info", "index_xinfo", "foreign_key_list"];

/// The query over a database, in the child: SQLite opened as any file from anywhere is
/// (`wc::untrusted_sqlite`: read only, immutable, defensive, its schema not trusted, `query_only`),
/// no database attached, and an authorizer that lets the statement read and call functions and
/// nothing else. It must be one statement, and one SQLite finds read-only.
fn sqlite_answer(path: &Path, sql: &str) -> Result<Answer, Refusal> {
    use rusqlite::hooks::{AuthAction, Authorization};
    let mut conn = crate::wc::untrusted_sqlite(path).ok_or_else(|| Refusal::Duck(crate::t!("preview.not_a_database")))?;
    // SAFETY: the connection's own handle, used while it is open, for one limit.
    unsafe { rusqlite::ffi::sqlite3_limit(conn.handle(), rusqlite::ffi::SQLITE_LIMIT_ATTACHED, 0) };
    // A sort or a temporary index is held in memory, where the child's limit bounds it, never
    // spilled to a file (the bundled SQLite's default).
    conn.execute_batch("PRAGMA temp_store = MEMORY").map_err(|e| Refusal::Duck(e.to_string()))?;
    let refused = Arc::new(AtomicBool::new(false));
    let r = refused.clone();
    conn.authorizer(Some(move |ctx: rusqlite::hooks::AuthContext<'_>| {
        let ok = match ctx.action {
            AuthAction::Select | AuthAction::Read { .. } | AuthAction::Recursive => true,
            AuthAction::Function { function_name } => !SQLITE_REFUSED.iter().any(|f| function_name.eq_ignore_ascii_case(f)),
            // `pragma_table_info('t')` in a query, or `PRAGMA table_info(t)`: what reads the schema.
            AuthAction::Pragma { pragma_name, .. } => SQLITE_PRAGMAS.iter().any(|p| pragma_name.eq_ignore_ascii_case(p)),
            _ => false,
        };
        if !ok {
            r.store(true, Ordering::SeqCst);
        }
        if ok { Authorization::Allow } else { Authorization::Deny }
    }))
    .map_err(|e| Refusal::Duck(e.to_string()))?;
    let sql = sql.trim().trim_end_matches(|c: char| c == ';' || c.is_whitespace());
    let mut q = match conn.prepare(sql) {
        Ok(q) => q,
        Err(rusqlite::Error::MultipleStatement | rusqlite::Error::Empty) => return Err(Refusal::NotOne),
        Err(_) if refused.load(Ordering::SeqCst) => return Err(Refusal::NotSelect),
        Err(e) => return Err(Refusal::Duck(e.to_string())),
    };
    if !q.readonly() || q.column_count() == 0 {
        return Err(Refusal::NotSelect);
    }
    let mut gather = Gather::default();
    gather.answer.columns = q.column_names().into_iter().map(cell).collect();
    let width = gather.answer.columns.len();
    let mut rows = q.raw_query();
    // A table-valued pragma or function is authorized as it first runs: refused, it ends here.
    let failed = |e: rusqlite::Error| if refused.load(Ordering::SeqCst) { Refusal::NotSelect } else { Refusal::Duck(e.to_string()) };
    while let Some(row) = rows.next().map_err(failed)? {
        let mut cells = Vec::with_capacity(width);
        for i in 0..width {
            use rusqlite::types::ValueRef;
            cells.push(match row.get_ref(i).map_err(|e| Refusal::Duck(e.to_string()))? {
                ValueRef::Null => String::new(),
                ValueRef::Integer(v) => v.to_string(),
                ValueRef::Real(v) => real(v),
                ValueRef::Text(v) => cell(&String::from_utf8_lossy(&v[..v.len().min(4 * (CELL + 1))])),
                ValueRef::Blob(v) => format!("<{} bytes>", v.len()),
            });
        }
        if !gather.take(cells) {
            break;
        }
    }
    Ok(gather.answer)
}

/// A real number as SQLite writes one: `3.0`, `2.5`, `1.0e+300`.
fn real(v: f64) -> String {
    let a = v.abs();
    if v.is_finite() && a != 0.0 && !(1e-4..1e15).contains(&a) {
        let e = format!("{v:e}");
        let (m, x) = e.split_once('e').unwrap_or((&e, "0"));
        let m = if m.contains('.') { m.to_string() } else { format!("{m}.0") };
        let x = x.strip_prefix('-').map_or(format!("+{x:0>2}"), |x| format!("-{x:0>2}"));
        format!("{m}e{x}")
    } else if v.is_finite() && v.fract() == 0.0 {
        format!("{v:.1}")
    } else {
        v.to_string()
    }
}

#[cfg(not(all(feature = "sql", not(any(target_os = "illumos", target_os = "solaris")))))]
fn duck_answer(_: &Path, _: Format, _: &str) -> Result<Answer, Refusal> {
    Err(Refusal::Duck(crate::t!("sql.not_built")))
}

/// The query over a file DuckDB reads, in the child. A CSV's types are DuckDB's guess from its
/// first rows, and a later value may not fit: the query is stopped at it (or by a value that is
/// no such type at all) and run again with types that fit the whole file ([`csv_view`]). SQL's
/// `TRY` does not catch the stop. A CSV DuckDB then refuses, and which [`ends::mixed`] finds clean
/// but for its line ends, is read by Coxswain instead; what breaks CSV's rules stays refused.
#[cfg(all(feature = "sql", not(any(target_os = "illumos", target_os = "solaris"))))]
fn duck_answer(path: &Path, format: Format, sql: &str) -> Result<Answer, Refusal> {
    let mut got = duck_read(path, format, sql, false, None);
    if format != Format::Csv {
        return got;
    }
    if matches!(&got, Err(Refusal::Duck(e)) if e.contains(LATE) || e.starts_with("Conversion Error")) {
        got = duck_read(path, format, sql, true, None);
    }
    match got {
        Err(Refusal::Duck(e)) if ["Invalid Input Error", "Conversion Error", "Not implemented Error"].iter().any(|k| e.starts_with(k)) => match ends::mixed(path) {
            Some(clean) => match duck_read(path, format, sql, true, Some(&clean)) {
                Err(Refusal::Duck(u)) if u == ends::UNSURE => Err(Refusal::Duck(e)),
                got => got.map(|a| Answer { mixed_ends: true, ..a }),
            },
            None => Err(Refusal::Duck(e)),
        },
        got => got,
    }
}

/// DuckDB opened by [`open`], the SQL found to be one `SELECT` by DuckDB's parser, then run as
/// [`statement`] makes it.
#[cfg(all(feature = "sql", not(any(target_os = "illumos", target_os = "solaris"))))]
fn duck_read(path: &Path, format: Format, sql: &str, whole: bool, mixed: Option<&ends::Clean>) -> Result<Answer, Refusal> {
    let (db, above) = open(path, format, whole, mixed)?;
    if !db.prepare_one(sql)?.is_select() {
        return Err(Refusal::NotSelect);
    }
    let q = db.prepare_one(&statement(sql)).map_err(unwrapped)?;
    if !q.is_select() {
        return Err(Refusal::NotSelect);
    }
    let mut gather = Gather::default();
    // Past a limit the rest is not read: dropping the result ends the query.
    let mut columns = vec![];
    q.run(&mut columns, |row| gather.take(row)).map_err(unwrapped)?;
    gather.answer.columns = columns;
    gather.answer.above = above;
    Ok(gather.answer)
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

/// DuckDB on `path`, shut in, with the file as the view `data` (a workbook's sheets as tables):
/// the only way Coxswain opens DuckDB for a query. Every setting is set before the view is made
/// and locked after, so the user's SQL reads this file and nothing else (a workbook: nothing at
/// all, its cells are in memory), reaches no network, loads no extension, writes nothing to disk
/// and cannot change any of that. `whole`: a CSV's types are to fit every row ([`csv_view`]).
/// `mixed`: a CSV that [`ends::mixed`] passed, whose rows Coxswain reads as it does a workbook's.
#[cfg(all(feature = "sql", not(any(target_os = "illumos", target_os = "solaris"))))]
fn open(path: &Path, format: Format, whole: bool, mixed: Option<&ends::Clean>) -> Result<(duck::Db, usize), String> {
    let threads = std::thread::available_parallelism().map_or(2, |n| n.get().clamp(1, 4));
    let db = duck::Db::open(&[
        ("autoinstall_known_extensions", "false"),
        ("autoload_known_extensions", "false"),
        ("allow_community_extensions", "false"),
        ("max_memory", MEMORY),
        ("threads", &threads.to_string()),
        // The threads that read ahead: DuckDB starts four for each of the machine's cores, also
        // those a pinned process may not use, and their stacks count against `CHILD_MEMORY` (8 MB
        // each with glibc: half of it on 32 cores, all of it on 64).
        ("async_threads", &threads.to_string()),
    ])?;
    let file = literal(&path.to_string_lossy());
    // What Coxswain reads itself, DuckDB does not: it may open no file at all.
    let allowed = if matches!(format, Format::Parquet | Format::Csv) { format!("SET allowed_paths = [{file}]") } else { "SET allowed_paths = []".to_string() };
    for s in ["SET temp_directory = ''".to_string(), allowed, "SET enable_external_access = false".to_string()] {
        db.exec(&s)?;
    }
    let mut above = 0;
    let view = |select: String| db.exec(&format!("CREATE VIEW {VIEW} AS {select}"));
    match format {
        Format::Parquet => view(format!("SELECT * FROM read_parquet({file})"))?,
        Format::Csv if mixed.is_none() => {
            let (options, left_out) = csv_options(&db, path, &file);
            above = left_out;
            view(csv_view(&db, &file, &options, whole)?)?
        }
        Format::Csv => above = mixed.map_or(Ok(0), |clean| ends::load(&db, path, clean))?,
        Format::Workbook { header } => book::load(&db, path, header)?,
        Format::Sqlite => return Err("DuckDB reads no database".into()),
    }
    db.exec("SET lock_configuration = true")?;
    Ok((db, above))
}

/// A column as DuckDB's sniffer finds it, and what it finds for the file.
#[cfg(all(feature = "sql", not(any(target_os = "illumos", target_os = "solaris"))))]
struct Sniffed {
    /// Whether the first row names the columns: `true` or `false`.
    header: String,
    /// The separator's code.
    delim: String,
    /// The formats of dates and of times, empty where none is set.
    date: String,
    time: String,
    /// None: no UTF-8.
    name: Option<String>,
    kind: String,
}

/// The columns DuckDB finds in a CSV read with `options`; None when it refuses the file.
#[cfg(all(feature = "sql", not(any(target_os = "illumos", target_os = "solaris"))))]
fn sniffed(db: &duck::Db, file: &str, options: &str) -> Option<Vec<Sniffed>> {
    // A cell of an answer is cut at `CELL` and shows no line end: a name comes in hex, in pieces.
    let facts = format!(
        "WITH s AS (SELECT HasHeader AS h, ascii(Delimiter) AS d, coalesce(DateFormat, '') AS f, coalesce(TimestampFormat, '') AS g, Columns AS cs FROM sniff_csv({file}, {options})),
        c AS (SELECT h, d, f, g, i, hex(cs[i].name) AS n, cs[i].type AS t FROM s, unnest(range(1, len(cs) + 1)) AS u(i))
        SELECT CAST(h AS VARCHAR), CAST(f AS VARCHAR), CAST(t AS VARCHAR), CAST(i AS VARCHAR), substr(n, k * {CELL} + 1, {CELL}), CAST(g AS VARCHAR), CAST(d AS VARCHAR)
        FROM c, unnest(range(0, length(n) // {CELL} + 1)) AS v(k) ORDER BY i, k"
    );
    let mut found: Vec<Vec<String>> = vec![];
    let looked = db.prepare_one(&facts).and_then(|q| {
        q.run(&mut vec![], |row| {
            match found.last_mut().filter(|last| last[3] == row[3]) {
                Some(last) => last[4].push_str(&row[4]),
                None => found.push(row),
            }
            true
        })
    });
    let name = |hex: &str| String::from_utf8((0..hex.len()).step_by(2).map(|i| u8::from_str_radix(hex.get(i..i + 2)?, 16).ok()).collect::<Option<_>>()?).ok();
    let columns = found.into_iter().map(|mut r| {
        let mut take = |i: usize| std::mem::take(&mut r[i]);
        Sniffed { header: take(0), date: take(1), kind: take(2), name: name(&take(4)), time: take(5), delim: take(6) }
    });
    Some(columns.collect::<Vec<_>>()).filter(|c| looked.is_ok() && !c.is_empty())
}

/// The error that stops a query at a value its column's type would change.
#[cfg(all(feature = "sql", not(any(target_os = "illumos", target_os = "solaris"))))]
const LATE: &str = "coxswain: a value that its column's type would change";

/// The CSV read so that no value changes without a word. DuckDB takes the types from about the
/// first 20,000 rows and casts the rest to them: a later `2.5` in a column of whole numbers would
/// be 3, a date lose its time of day, a time its zone. Such columns are read as text and cast
/// here, which a value that would lose something stops ([`LATE`]). With `whole`, every row is
/// looked at first and each such column read with a type that holds them all: `DOUBLE` for whole
/// numbers (text when one is too long for it, starts with 0 or is hex), `TIMESTAMP` for dates, else text.
#[cfg(all(feature = "sql", not(any(target_os = "illumos", target_os = "solaris"))))]
fn csv_view(db: &duck::Db, file: &str, options: &str, whole: bool) -> Result<String, String> {
    let plain = format!("SELECT * FROM read_csv({file}, {options})");
    let Some(found) = sniffed(db, file, options) else {
        return Ok(plain); // The view says what is wrong with the file.
    };
    let header = &found[0].header;
    // As found with the types: with text alone every first line looks like a header.
    let header = if options.contains("header = ") { String::new() } else { format!(", header = {header}") };
    // For each column at risk: its name, type, and what is true of a value the type would change.
    let whole_day = |c: &str, time: &str| format!("regexp_full_match(trim({c}), '([0-9]{{4,}}-[0-9]{{1,2}}-[0-9]{{1,2}}{time}|-?infinity|epoch)', 'i')");
    let zone = |c: &str| format!("((regexp_matches({c}, '[A-SU-Za-su-z+]') OR contains(substr({c}, 11), '-')) AND NOT {})", whole_day(c, ""));
    // `00501` is a code, which the sample would have made text; `0x1E` a whole number.
    let code = |c: &str| format!("(starts_with({c}, '0') AND regexp_full_match({c}, '[0-9]{{2,}}'))");
    let risky: Vec<(String, &str, String)> = found
        .iter()
        .filter_map(|r| {
            let c = ident(r.name.as_ref()?);
            let changes = match r.kind.as_str() {
                "BIGINT" => format!("((contains({c}, '.') OR contains({c}, 'e') OR contains({c}, 'E') OR {}) AND NOT contains(lower({c}), 'x'))", code(&c)),
                // A date or time written another way is read by its format, and refuses any other.
                "DATE" if r.date == "%Y-%m-%d" => format!("NOT {}", whole_day(&c, "")),
                "TIMESTAMP" if r.time.is_empty() => zone(&c),
                "TIME" => format!("regexp_matches(trim({c}), '[A-Za-z+/ -]')"),
                _ => return None,
            };
            Some((r.name.clone()?, r.kind.as_str(), changes))
        })
        .collect();
    if risky.is_empty() {
        return Ok(plain);
    }
    let read = |types: &[(&str, &str)]| {
        let list: Vec<String> = types.iter().map(|(n, t)| format!("{}: '{t}'", literal(n))).collect();
        format!("read_csv({file}, {options}{header}, types = {{{}}})", list.join(", "))
    };
    if !whole {
        let casts: Vec<String> = risky.iter().map(|(n, t, changes)| format!("CASE WHEN {changes} THEN error({}) ELSE CAST({c} AS {t}) END AS {c}", literal(LATE), c = ident(n))).collect();
        let text: Vec<(&str, &str)> = risky.iter().map(|(n, ..)| (n.as_str(), "VARCHAR")).collect();
        return Ok(format!("SELECT * REPLACE ({}) FROM {}", casts.join(", "), read(&text)));
    }
    let held: Vec<String> = risky
        .iter()
        .map(|(n, t, changes)| {
            let c = ident(n);
            let (wide, beyond) = match *t {
                "BIGINT" => ("DOUBLE", format!("length(ltrim(split_part({c}, '.', 1), ' +-')) > 15 OR regexp_matches({c}, '[xXbB]') OR {}", code(&c))),
                "DATE" => ("TIMESTAMP", format!("NOT {}", whole_day(&c, "([ T][0-9]{1,2}:[0-9]{2}(:[0-9]{2}(\\.[0-9]+)?)?)?"))),
                // UTC at every time, as some databases write them, is no loss.
                "TIMESTAMP" => ("TIMESTAMP", format!("NOT ends_with(trim({c}), ' UTC')")),
                _ => ("VARCHAR", "false".into()),
            };
            format!("CASE WHEN NOT coalesce(bool_or({changes}), false) THEN '' WHEN bool_or({beyond}) THEN 'VARCHAR' ELSE '{wide}' END")
        })
        .collect();
    // Every column as text: a value of another column that does not fit its type is no fault here.
    let look = format!("SELECT {} FROM read_csv({file}, {options}{header}, all_varchar = true)", held.join(", "));
    let mut wide = vec![];
    db.prepare_one(&look).and_then(|q| q.run(&mut vec![], |row| {
        wide = row;
        false
    }))
    .map_err(|r| if let Refusal::Duck(e) = r { e } else { "the file could not be looked through".into() })?;
    let types: Vec<(&str, &str)> = risky.iter().zip(&wide).filter(|(_, w)| !w.is_empty()).map(|((n, ..), w)| (n.as_str(), w.as_str())).collect();
    Ok(if types.is_empty() { plain } else { format!("SELECT * FROM {}", read(&types)) })
}

/// The `read_csv` options that leave no row out without a word, and how many lines above the table
/// they leave out, which the answer says. DuckDB finds a CSV's dialect by itself, and two of its
/// guesses drop rows: that a line starting with `#` is a comment (off here), and that the lines
/// above the first one as wide as the widest are no part of the table. Where it leaves lines out,
/// or finds one column where the file has more, the top is looked at here ([`notes`]): a title or
/// comments are left out, anything else is a row, short rows filled with NULL.
#[cfg(all(feature = "sql", not(any(target_os = "illumos", target_os = "solaris"))))]
fn csv_options(db: &duck::Db, path: &Path, file: &str) -> (String, usize) {
    const NO_COMMENTS: &str = "comment = ''";
    // What DuckDB finds with these options: the lines it leaves out, the columns, the separator.
    let sniff = |options: &str| -> Option<(usize, usize, u8)> {
        let sql = format!("SELECT CAST(SkipRows AS VARCHAR), CAST(len(Columns) AS VARCHAR), CAST(ascii(Delimiter) AS VARCHAR) FROM sniff_csv({file}{options})");
        let mut found = None;
        let q = db.prepare_one(&sql).ok()?;
        q.run(&mut vec![], |row| {
            found = (|| Some((row[0].parse().ok()?, row[1].parse().ok()?, row[2].parse().ok()?)))();
            false
        })
        .ok()?;
        found
    };
    let plain = (NO_COMMENTS.to_string(), 0);
    let mut head = vec![];
    let read = std::fs::File::open(path).and_then(|f| f.take(1 << 16).read_to_end(&mut head));
    if read.is_err() {
        return plain; // The view says what is wrong with the file.
    }
    // None: `#` lines alone may stand in DuckDB's way.
    let found = sniff(&format!(", {NO_COMMENTS}"));
    let (skipped, width, delim) = found.unwrap_or_default();
    let text = head.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(&head);
    let lines = lines(text);
    let blank = lines.iter().take_while(|l| l.is_empty()).count();
    // Whether the preview leaves a title or comments out too, not blank lines alone: then a `#` line
    // as wide as the table, which DuckDB takes for the header, or wider may be a comment.
    let sure = crate::preview::tables::above(path, text, head.len() < 1 << 16).is_some_and(|(left, ..)| text[..left].iter().any(|b| !matches!(b, b'\r' | b'\n')));
    if width > 1 && skipped <= blank && !sure {
        return plain; // Blank lines above the header are no rows.
    }
    let sep = crate::preview::tables::separator(path, text);
    // DuckDB took the table for one by another separator, and its header for a title.
    if skipped > blank && delim != sep && lines.get(blank).is_some_and(|l| !l.starts_with(b"#")) && crate::preview::tables::even(text, sep, head.len() < 1 << 16) {
        return (format!("{NO_COMMENTS}, delim = {}", literal(&char::from(sep).to_string())), 0);
    }
    // The table's separator and width, best known where `#` lines are left aside.
    let (sep, wide) = match sniff("") {
        Some((_, w, d)) if w > 1 => (d, w),
        _ if width > 1 => (delim, width),
        _ if found.is_some() && lines.get(blank).is_some_and(|l| l.contains(&sep)) => (sep, fields(lines[blank], sep)),
        _ => return plain,
    };
    let top = notes(&lines, sep, wide, sure);
    let above = lines[..top].iter().filter(|l| !l.is_empty()).count();
    // A quoted title over two lines is one line to DuckDB, or two: a skip told to it may be wrong.
    let odd = lines[..top].iter().filter(|l| l.iter().filter(|b| **b == b'"').count() % 2 == 1).count();
    if width > 1 && (skipped == top || skipped == top - odd / 2) {
        return (NO_COMMENTS.into(), above);
    }
    let all = format!("{NO_COMMENTS}, delim = {}", literal(&char::from(sep).to_string()));
    let under = format!("{all}, skip = {top}");
    if odd == 0 && sniff(&format!(", {under}")).is_some_and(|(s, w, _)| w > 1 && s == top) {
        return (under, above);
    }
    // In parallel DuckDB refuses padding where a quoted value holds a line end. The quote is the
    // preview's; where a stray one stands in the way, DuckDB finds its own. Told to skip, DuckDB
    // takes no row wider than the first: then the top is read too, its first line the names.
    let pad = "null_padding = true, parallel = false";
    let (header, quote) = (", header = true", ", quote = '\"'");
    let whole = format!("{all}, {pad}{}", if blank == 0 { header } else { "" });
    let under = format!("{under}, {pad}{header}");
    let mut tries = vec![(format!("{whole}{quote}"), 0)];
    if top > 0 && odd == 0 {
        tries.splice(..0, [(format!("{under}{quote}"), above), (under, above)]);
    }
    tries.into_iter().find(|t| sniff(&format!(", {}", t.0)).is_some_and(|f| f.1 > 1)).unwrap_or(if found.is_some() { (whole, 0) } else { plain })
}

/// The lines of `text`, without their ends (LF, CRLF or CR).
#[cfg(all(feature = "sql", not(any(target_os = "illumos", target_os = "solaris"))))]
fn lines(text: &[u8]) -> Vec<&[u8]> {
    let mut at = 0;
    let mut out = vec![];
    while let Some(n) = text[at..].iter().position(|b| matches!(b, b'\r' | b'\n')) {
        out.push(&text[at..at + n]);
        at += n + if text[at + n..].starts_with(b"\r\n") { 2 } else { 1 };
    }
    out.push(&text[at..]);
    out
}

/// How many fields the preview's reader finds in a line.
#[cfg(all(feature = "sql", not(any(target_os = "illumos", target_os = "solaris"))))]
fn fields(line: &[u8], sep: u8) -> usize {
    cells(line, sep).len()
}

/// A line's fields, as the preview's reader gives them.
#[cfg(all(feature = "sql", not(any(target_os = "illumos", target_os = "solaris"))))]
fn cells(mut line: &[u8], sep: u8) -> Vec<Vec<u8>> {
    let mut cells = vec![];
    let _ = crate::preview::tables::record(&mut line, sep, Some(&mut cells), None);
    cells
}

/// The lines at the top that are a title or comments over a table `width` wide: blank, of one
/// field, Excel's `sep=;`, or a `#` line that is no header, as the preview tells them
/// ([`comment`](crate::preview::tables::comment)); one wider than the table, or right above a row of
/// another width, only when `sure` or when a line below names the columns.
#[cfg(all(feature = "sql", not(any(target_os = "illumos", target_os = "solaris"))))]
fn notes(lines: &[&[u8]], sep: u8, width: usize, sure: bool) -> usize {
    use crate::preview::tables::{comment, names};
    // The first plain line below (blank ones and titles of one field aside), looked for once for all the `#` lines above it.
    let mut below = (0, false);
    let mut row = |at: usize| {
        let n = fields(lines[at], sep);
        if lines[at].starts_with(b"#") && below.0 <= at {
            let plain = (at + 1..lines.len()).find(|&i| !lines[i].starts_with(b"#") && fields(lines[i], sep) > 1);
            below = plain.map_or((lines.len(), false), |i| (i, names(&cells(lines[i], sep), width)));
        }
        let under = lines.get(at + 1).filter(|l| !l.starts_with(b"#")).map_or(0, |l| fields(l, sep));
        let note = match lines[at] {
            l @ [b'#', ..] => (sure || below.1 || n < width || n == width && under < 2) && comment(l, n, width, under, below.1),
            l => l.get(..4).is_some_and(|l| l.eq_ignore_ascii_case(b"sep=")),
        };
        n > 1 && !note
    };
    // None found: no table in what is read of the file.
    (0..lines.len()).find(|&at| row(at)).unwrap_or(0)
}

#[cfg(all(feature = "sql", not(any(target_os = "illumos", target_os = "solaris"))))]
mod ends;

/// A workbook's sheets as DuckDB tables, in the child.
#[cfg(all(feature = "sql", not(any(target_os = "illumos", target_os = "solaris"))))]
mod book {
    use super::{VIEW, cell, duck::Db, ident};
    use std::collections::HashSet;
    use std::path::Path;

    /// The most columns of a sheet, as the preview shows them: past them a cell is left out.
    const COLUMNS: usize = 4096;

    /// The most places a workbook's tables may hold, its empty cells between full ones too (a row
    /// of one cell in its last column holds as many as the sheet is wide): past them nothing runs.
    /// Well inside what the child's memory holds.
    pub(super) const PLACES: usize = 8 << 20;

    /// The places added before the appender writes them to its table, so its buffer stays small.
    const FLUSH: usize = 1 << 20;

    /// What a value of a column looks like, read strictly: a type is given only when no value of
    /// the column would change by it.
    #[derive(Clone, Copy, PartialEq, Eq)]
    pub(super) enum Kind {
        /// Digits, a sign before them, no leading zero, within 64 bits.
        Whole,
        /// The same with more than 15 digits, which a decimal number cannot hold.
        Long,
        /// A number with a point or an exponent (or a whole one of the above).
        Number,
        /// `2026-03-14`, a real day.
        Date,
        /// `2026-03-14 10:30` or with seconds (and their fraction), `T` or a blank between.
        Stamp,
        /// `TRUE` or `FALSE`, case aside.
        Bool,
        Text,
    }

    pub(super) fn kind(v: &str) -> Kind {
        let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
        let unsigned = v.strip_prefix(['+', '-']).unwrap_or(v);
        if digits(unsigned) {
            // `02134` is a code, not a number; past 64 bits an id would lose its digits.
            let leading = unsigned.len() > 1 && unsigned.starts_with('0');
            return match v.parse::<i64>() {
                Ok(_) if leading => Kind::Text,
                Ok(_) if unsigned.len() > 15 => Kind::Long,
                Ok(_) => Kind::Whole,
                Err(_) => Kind::Text,
            };
        }
        if v.eq_ignore_ascii_case("true") || v.eq_ignore_ascii_case("false") {
            return Kind::Bool;
        }
        // A day before a number: `2026-03-14` is made of a number's characters too.
        match date(v) {
            Some("") => return Kind::Date,
            Some(rest) if rest.starts_with([' ', 'T']) && time(&rest[1..]) => return Kind::Stamp,
            Some(_) => return Kind::Text,
            None => {}
        }
        if v.bytes().all(|b| b.is_ascii_digit() || b"+-.eE".contains(&b)) && v.bytes().any(|b| b.is_ascii_digit()) {
            let lead = unsigned.split(['.', 'e', 'E']).next().unwrap_or("");
            let leading = lead.len() > 1 && lead.starts_with('0');
            return if !leading && v.parse::<f64>().is_ok_and(f64::is_finite) { Kind::Number } else { Kind::Text };
        }
        Kind::Text
    }

    /// `YYYY-MM-DD` at the start, a day the calendar has: what follows it.
    fn date(v: &str) -> Option<&str> {
        let b = v.as_bytes();
        if b.len() < 10 || b[4] != b'-' || b[7] != b'-' {
            return None;
        }
        let num = |r: std::ops::Range<usize>| v.get(r).filter(|s| s.bytes().all(|c| c.is_ascii_digit()))?.parse::<u32>().ok();
        let (y, m, d) = (num(0..4)?, num(5..7)?, num(8..10)?);
        let leap = y % 4 == 0 && (y % 100 != 0 || y % 400 == 0);
        let days = match m {
            1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
            4 | 6 | 9 | 11 => 30,
            2 if leap => 29,
            2 => 28,
            _ => return None,
        };
        (y >= 1 && (1..=days).contains(&d)).then(|| &v[10..])
    }

    /// `HH:MM`, `HH:MM:SS` or `HH:MM:SS.ffffff`, a time of day.
    fn time(v: &str) -> bool {
        let (hms, frac) = v.split_once('.').map_or((v, None), |(a, b)| (a, Some(b)));
        let parts: Vec<&str> = hms.split(':').collect();
        let two = |s: &str, most: u32| s.len() == 2 && s.bytes().all(|c| c.is_ascii_digit()) && s.parse::<u32>().is_ok_and(|n| n <= most);
        let ok = match parts.as_slice() {
            [h, m] => frac.is_none() && two(h, 23) && two(m, 59),
            [h, m, s] => two(h, 23) && two(m, 59) && two(s, 59),
            _ => false,
        };
        ok && frac.is_none_or(|f| (1..=6).contains(&f.len()) && f.bytes().all(|c| c.is_ascii_digit()))
    }

    /// The type a column of these kinds takes, the first that every value fits: else text.
    pub(super) fn column_type(kinds: &[Kind]) -> &'static str {
        let all = |ok: &[Kind]| !kinds.is_empty() && kinds.iter().all(|k| ok.contains(k));
        if all(&[Kind::Whole, Kind::Long]) {
            "BIGINT"
        } else if all(&[Kind::Whole, Kind::Number]) {
            "DOUBLE"
        } else if all(&[Kind::Date]) {
            "DATE"
        } else if all(&[Kind::Date, Kind::Stamp]) {
            "TIMESTAMP"
        } else if all(&[Kind::Bool]) {
            "BOOLEAN"
        } else {
            "VARCHAR"
        }
    }

    /// Whether a column of type `t` ([`column_type`]) holds `v` unchanged.
    pub(super) fn fits(v: &str, t: &str) -> bool {
        match t {
            "BIGINT" => matches!(kind(v), Kind::Whole | Kind::Long),
            "DOUBLE" => matches!(kind(v), Kind::Whole | Kind::Number),
            "DATE" => kind(v) == Kind::Date,
            "TIMESTAMP" => matches!(kind(v), Kind::Date | Kind::Stamp),
            "BOOLEAN" => kind(v) == Kind::Bool,
            _ => true,
        }
    }

    /// Each sheet of the workbook at `path` as a table named as the sheet (`sheetN` when it has
    /// no name, the N its place from 1), read by Coxswain's own reader (`extract::sheet::grid`,
    /// held to its bounds); the first sheet also the view `data`, unless a sheet has that name.
    /// With `header`, a sheet's first row names its columns (one with none keeps its letter);
    /// without, the columns are A, B, C. Each column takes the type all its values fit
    /// ([`column_type`], read strictly), and the appender casts the text into it.
    pub(super) fn load(db: &Db, path: &Path, header: bool) -> Result<(), String> {
        let grid = crate::extract::sheet::grid(path).ok_or_else(|| crate::t!("sql.not_a_workbook"))?;
        let mut names: Vec<String> = vec![];
        let mut places = 0usize;
        for (i, mut sheet) in grid.sheets.into_iter().enumerate() {
            // As a cell shows it: no control character (a NUL would end the name in C).
            let name = cell(&sheet.name);
            let name = if name.trim().is_empty() { format!("sheet{}", i + 1) } else { name };
            // DuckDB's names are the same in any case: a second sheet of one name is left out.
            if names.iter().any(|n| n.eq_ignore_ascii_case(&name)) {
                continue;
            }
            sheet.cells.retain(|c| (c.1 as usize) < COLUMNS);
            sheet.cells.sort_unstable_by_key(|c| (c.0, c.1));
            let width = sheet.cells.iter().map(|c| c.1 as usize + 1).max().unwrap_or(1);
            let mut columns: Vec<String> = (0..width as u32).map(letters).collect();
            let from = u32::from(header);
            if header {
                for (_, c, text) in sheet.cells.iter().take_while(|c| c.0 == 0) {
                    if !text.trim().is_empty() {
                        columns[*c as usize] = cell(text);
                    }
                }
            }
            unique(&mut columns);
            let body: Vec<&(u32, u32, String)> = sheet.cells.iter().filter(|c| c.0 >= from).collect();
            // An empty row is left out: only the rows that hold a cell take room.
            let rows = body.chunk_by(|a, b| a.0 == b.0).count();
            places = places.saturating_add(rows.saturating_mul(width));
            if places > PLACES {
                return Err(crate::t!("sql.book_too_large", "cells" => PLACES));
            }
            let mut kinds: Vec<Vec<Kind>> = vec![vec![]; width];
            for (_, c, text) in &body {
                kinds[*c as usize].push(kind(text.trim()));
            }
            let types: Vec<&str> = kinds.iter().map(|k| column_type(k)).collect();
            let list: Vec<String> = columns.iter().zip(&types).map(|(c, t)| format!("{} {t}", ident(c))).collect();
            db.exec(&format!("CREATE TABLE {} ({})", ident(&name), list.join(", ")))?;
            let mut app = db.appender(&name)?;
            let mut row = vec![None::<&str>; width];
            let mut since = 0;
            for one in body.chunk_by(|a, b| a.0 == b.0) {
                row.iter_mut().for_each(|c| *c = None);
                for (_, c, text) in one {
                    let c = *c as usize;
                    // A typed value goes in without the blanks around it, which its type would refuse.
                    row[c] = Some(if types[c] == "VARCHAR" { text.as_str() } else { text.trim() });
                }
                app.row(&row)?;
                since += width;
                if since >= FLUSH {
                    app.flush()?;
                    since = 0;
                }
            }
            app.close()?;
            names.push(name);
        }
        match names.first() {
            Some(first) if !names.iter().any(|n| n.eq_ignore_ascii_case(VIEW)) => db.exec(&format!("CREATE VIEW {VIEW} AS SELECT * FROM {}", ident(first))),
            _ => Ok(()),
        }
    }

    /// A spreadsheet's name of column `n` (from 0): A, B, … Z, AA.
    fn letters(n: u32) -> String {
        let (mut n, mut out) = (n + 1, vec![]);
        while n > 0 {
            n -= 1;
            out.push(b'A' + (n % 26) as u8);
            n /= 26;
        }
        out.reverse();
        String::from_utf8(out).unwrap_or_default()
    }

    /// Column names made apart, case aside, as DuckDB tells them: a second `x` is `x_2`.
    fn unique(columns: &mut [String]) {
        let mut seen: HashSet<String> = HashSet::new();
        let mut next: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
        for c in columns.iter_mut() {
            let base = c.to_lowercase();
            if seen.insert(base.clone()) {
                continue;
            }
            let n = next.entry(base).or_insert(1);
            let name = loop {
                *n += 1;
                let name = format!("{c}_{n}");
                if seen.insert(name.to_lowercase()) {
                    break name;
                }
            };
            *c = name;
        }
    }

    #[cfg(test)]
    #[test]
    fn values_are_typed_strictly() {
        let t = |vals: &[&str]| column_type(&vals.iter().map(|v| kind(v)).collect::<Vec<_>>());
        assert_eq!(t(&["3", "-4"]), "BIGINT");
        assert_eq!(t(&["3", "4.5", "1e3"]), "DOUBLE");
        assert_eq!(t(&["9007199254740993", "3"]), "BIGINT");
        assert_eq!(t(&["9007199254740993", "4.5"]), "VARCHAR", "a DOUBLE would round the id");
        assert_eq!(t(&["02134", "7"]), "VARCHAR", "a leading zero is a code");
        assert_eq!(t(&["123456789012345678901", "1"]), "VARCHAR", "past 64 bits an id keeps its digits");
        assert_eq!(t(&["2026-03-14", "2024-02-29"]), "DATE");
        assert_eq!(t(&["2026-02-29"]), "VARCHAR", "no such day");
        assert_eq!(t(&["2026-03-14 10:30:00", "2026-03-15"]), "TIMESTAMP", "a time is kept");
        assert_eq!(t(&["2026-03-14T23:59", "2026-03-14 10:30:00.25"]), "TIMESTAMP");
        assert_eq!(t(&["2026-03-14 24:00"]), "VARCHAR");
        assert_eq!(t(&["TRUE", "false"]), "BOOLEAN");
        assert_eq!(t(&["yes", "no"]), "VARCHAR");
        assert_eq!(t(&["inf"]), "VARCHAR");
        assert_eq!(t(&["12.5%"]), "VARCHAR");
        assert_eq!(t(&[]), "VARCHAR");
        let mut names: Vec<String> = ["a", "A", "a", "a_2"].map(String::from).to_vec();
        unique(&mut names);
        assert_eq!(names, ["a", "A_2", "a_3", "a_2_2"]);
        let mut many = vec!["x".to_string(); 4096];
        unique(&mut many);
        assert_eq!((many[1].as_str(), many[4095].as_str()), ("x_2", "x_4096"));
    }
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

        /// An appender to the table `name` in the main schema, which adds rows of text.
        pub(super) fn appender(&self, name: &str) -> Result<Appender<'_>, String> {
            let table = c(name)?;
            let mut a: ffi::duckdb_appender = null_mut();
            // SAFETY: the appender made here is destroyed once, by Appender's Drop (even when
            // making it failed, as DuckDB asks).
            unsafe {
                let ok = ffi::duckdb_appender_create(self.conn, null(), table.as_ptr(), &mut a) == ffi::DuckDBSuccess;
                let app = Appender { a, _db: std::marker::PhantomData };
                if ok { Ok(app) } else { Err(app.error()) }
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

    /// Rows added to a table of text columns, which it cannot outlive.
    pub(super) struct Appender<'a> {
        a: ffi::duckdb_appender,
        _db: std::marker::PhantomData<&'a Db>,
    }

    impl Appender<'_> {
        fn error(&self) -> String {
            // SAFETY: the appender's error lives as long as the appender, and is copied here.
            let e = unsafe { text(ffi::duckdb_appender_error(self.a)) };
            if e.is_empty() { "DuckDB could not add the rows".into() } else { e }
        }

        /// One row: a value a column, as text, or NULL.
        pub(super) fn row(&mut self, cells: &[Option<&str>]) -> Result<(), String> {
            // SAFETY: an appender made without error; each text is given with its length, and
            // DuckDB copies it.
            unsafe {
                for v in cells {
                    let ok = match v {
                        Some(t) => ffi::duckdb_append_varchar_length(self.a, t.as_ptr().cast(), t.len() as ffi::idx_t),
                        None => ffi::duckdb_append_null(self.a),
                    };
                    if ok != ffi::DuckDBSuccess {
                        return Err(self.error());
                    }
                }
                if ffi::duckdb_appender_end_row(self.a) != ffi::DuckDBSuccess {
                    return Err(self.error());
                }
            }
            Ok(())
        }

        /// The rows added so far, written to the table.
        pub(super) fn flush(&mut self) -> Result<(), String> {
            // SAFETY: an appender made without error.
            if unsafe { ffi::duckdb_appender_flush(self.a) } != ffi::DuckDBSuccess {
                return Err(self.error());
            }
            Ok(())
        }

        /// The rows added, written to the table.
        pub(super) fn close(self) -> Result<(), String> {
            // SAFETY: an appender made without error; Drop then destroys it.
            if unsafe { ffi::duckdb_appender_close(self.a) } != ffi::DuckDBSuccess {
                return Err(self.error());
            }
            Ok(())
        }
    }

    impl Drop for Appender<'_> {
        fn drop(&mut self) {
            // SAFETY: made by `Db::appender`, destroyed only here.
            unsafe {
                ffi::duckdb_appender_destroy(&mut self.a);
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
