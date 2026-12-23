//! SQL over one table file, the one its preview shows (#1563, `docs/previews/sql.md`): DuckDB,
//! compiled in, run on a thread of its own, stopped by Esc. The file is the view `data`.
//!
//! DuckDB is opened only by [`open`], which shuts it in before the user's SQL runs: no file but
//! this one (`allowed_paths`, `enable_external_access`), no network and no extensions (none
//! installed or loaded, and the patched library has neither an HTTP client nor an installer:
//! `vendor/libduckdb-sys`), nothing written to disk (`temp_directory`), a memory limit and a
//! few threads, and the settings locked so the SQL cannot change them back.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};

/// Whether this build has SQL: the `sql` feature, on every system but illumos, where DuckDB
/// does not build.
pub const BUILT: bool = cfg!(all(feature = "sql", not(any(target_os = "illumos", target_os = "solaris"))));

/// A Parquet or CSV file was previewed in a build without SQL: a notice says so once.
pub static MISSING: AtomicBool = AtomicBool::new(false);

/// The view the file is, in the user's SQL.
pub const VIEW: &str = "data";

/// The query a prompt starts with.
pub const FIRST: &str = "SELECT * FROM data LIMIT 100";

/// DuckDB's memory: a query that needs more ends with an error (nothing spills to disk).
pub const MEMORY: &str = "512MB";

/// The most rows, cells and bytes of text an answer keeps; the rest are left out and said so.
pub const MOST_ROWS: usize = 100_000;
pub const MOST_CELLS: usize = 2_000_000;
pub const MOST_BYTES: usize = 64 << 20;

/// Characters shown of a value.
const CELL: usize = 200;

/// What kind of file the view reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Parquet,
    /// CSV or TSV text: DuckDB finds the separator and the header itself.
    Csv,
}

/// A query's answer: the column names and the rows, every value as text.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Answer {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<String>>,
    /// More rows came than [`MOST_ROWS`] or [`MOST_CELLS`] keep.
    pub cut: bool,
}

/// A query running on its thread. Dropping it stops the query.
pub struct Query {
    stop: Arc<Stop>,
    done: mpsc::Receiver<Result<Answer, String>>,
}

#[derive(Default)]
struct Stop {
    asked: AtomicBool,
    /// The query's thread is done with DuckDB.
    ended: AtomicBool,
    #[cfg(all(feature = "sql", not(any(target_os = "illumos", target_os = "solaris"))))]
    handle: Mutex<Option<Arc<duckdb::InterruptHandle>>>,
    #[cfg(not(all(feature = "sql", not(any(target_os = "illumos", target_os = "solaris")))))]
    handle: Mutex<()>,
}

impl Stop {
    fn stop(&self) {
        self.asked.store(true, Ordering::SeqCst);
        #[cfg(all(feature = "sql", not(any(target_os = "illumos", target_os = "solaris"))))]
        if let Some(h) = self.handle.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
            h.interrupt();
        }
        #[cfg(not(all(feature = "sql", not(any(target_os = "illumos", target_os = "solaris")))))]
        let _ = &self.handle;
    }

    fn asked(&self) -> bool {
        self.asked.load(Ordering::SeqCst)
    }
}

impl Query {
    /// Runs `sql` over the file at `path` on a thread of its own.
    pub fn start(path: &Path, format: Format, sql: &str) -> Query {
        let stop = Arc::new(Stop::default());
        let (tx, done) = mpsc::channel();
        let (path, sql, s) = (path.to_path_buf(), sql.to_string(), stop.clone());
        std::thread::spawn(move || {
            let got = run(&path, format, &sql, &s);
            s.ended.store(true, Ordering::SeqCst);
            let got = if s.asked() { Err(crate::t!("sql.stopped")) } else { got };
            let _ = tx.send(got);
        });
        Query { stop, done }
    }

    /// Stops the query: it ends with [`crate::t!`]`("sql.stopped")` within milliseconds.
    pub fn stop(&self) {
        self.stop.stop();
    }

    /// The answer, once the query has ended. Asked while a stop is asked for, it sends the stop
    /// again: DuckDB forgets one that came between two of its steps (a new transaction clears it).
    pub fn done(&self) -> Option<Result<Answer, String>> {
        if self.stop.asked() {
            self.stop.stop();
        }
        match self.done.try_recv() {
            Ok(got) => Some(got),
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => Some(Err(crate::t!("sql.stopped"))),
        }
    }
}

impl Drop for Query {
    /// Stops the query, and keeps sending the stop until its thread is done with DuckDB: one
    /// that comes between two of DuckDB's steps is forgotten, and nothing polls `done` any more.
    fn drop(&mut self) {
        self.stop.stop();
        if self.stop.ended.load(Ordering::SeqCst) {
            return;
        }
        let stop = self.stop.clone();
        std::thread::spawn(move || {
            while !stop.ended.load(Ordering::SeqCst) {
                std::thread::sleep(std::time::Duration::from_millis(20));
                stop.stop();
            }
        });
    }
}

/// A value as a cell shows it: on one line, cut to `CELL` characters.
#[cfg_attr(not(all(feature = "sql", not(any(target_os = "illumos", target_os = "solaris")))), allow(dead_code))]
fn cell(s: &str) -> String {
    let mut out: String = s.chars().take(CELL + 1).map(|c| if c.is_control() { ' ' } else { c }).collect();
    if out.chars().count() > CELL {
        out = out.chars().take(CELL - 1).chain(['…']).collect();
    }
    out
}

/// A text as an SQL string literal.
#[cfg_attr(not(all(feature = "sql", not(any(target_os = "illumos", target_os = "solaris")))), allow(dead_code))]
fn literal(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

/// The user's SQL as it is run. DuckDB's `query()` takes it as one string literal and parses it
/// itself: exactly one statement, and a `SELECT`, or it refuses it before anything runs. No `)`
/// or `;` in it can get out of the literal. This matters: DuckDB's `allowed_paths` lets a
/// `COPY … TO` write the file it may read, and a prepare runs every statement before the last.
/// Each value comes back as text cut to `CELL + 1` characters inside DuckDB, so a huge one
/// (`repeat('x', 1e9)`) is never handed over whole; `'\1'` keeps each column's name.
/// Semicolons and blanks at the end are left out.
#[cfg_attr(not(all(feature = "sql", not(any(target_os = "illumos", target_os = "solaris")))), allow(dead_code))]
fn statement(sql: &str) -> String {
    let sql = sql.trim().trim_end_matches(|c: char| c == ';' || c.is_whitespace());
    format!(r"SELECT left(COLUMNS('(.*)')::VARCHAR, {}) AS '\1' FROM query({})", CELL + 1, literal(sql))
}

/// Whether DuckDB would take the file's path for a glob, which `allowed_paths` (an exact path)
/// then refuses: `*`, `?` and `[` in it.
#[cfg_attr(not(all(feature = "sql", not(any(target_os = "illumos", target_os = "solaris")))), allow(dead_code))]
fn globbed(path: &Path) -> bool {
    path.to_string_lossy().contains(['*', '?', '['])
}

#[cfg(all(feature = "sql", not(any(target_os = "illumos", target_os = "solaris"))))]
fn run(path: &Path, format: Format, sql: &str, stop: &Stop) -> Result<Answer, String> {
    use duckdb::arrow::util::display::{ArrayFormatter, FormatOptions};
    // A Windows path may come verbatim (`\\?\C:\…`): its `?` is no glob, and DuckDB wants it plain.
    let path = dunce::simplified(path);
    if globbed(path) {
        return Err(crate::t!("sql.glob_name"));
    }
    let conn = open(path, format).map_err(|e| e.to_string())?;
    {
        let mut h = stop.handle.lock().unwrap_or_else(|e| e.into_inner());
        if stop.asked() {
            return Err(crate::t!("sql.stopped"));
        }
        *h = Some(conn.interrupt_handle());
    }
    let mut q = conn.prepare(&statement(sql)).map_err(|e| e.to_string())?;
    // A stop that came while preparing: DuckDB's next transaction would forget it.
    if stop.asked() {
        return Err(crate::t!("sql.stopped"));
    }
    let mut stream = q.stream_arrow([]).map_err(|e| e.to_string())?;
    let mut answer = Answer { columns: stream.get_schema().fields().iter().map(|f| cell(f.name())).collect(), ..Answer::default() };
    let (width, mut bytes) = (answer.columns.len().max(1), 0);
    let options = FormatOptions::default().with_null("");
    for batch in stream.by_ref() {
        let batch = batch.map_err(|e| e.to_string())?;
        if stop.asked() {
            return Err(crate::t!("sql.stopped"));
        }
        let shown: Vec<ArrayFormatter> = batch.columns().iter().map(|c| ArrayFormatter::try_new(c.as_ref(), &options)).collect::<Result<_, _>>().map_err(|e| e.to_string())?;
        for r in 0..batch.num_rows() {
            if answer.rows.len() >= MOST_ROWS || (answer.rows.len() + 1) * width > MOST_CELLS || bytes > MOST_BYTES {
                answer.cut = true;
                // The rest is not read: dropping the stream ends the query.
                return Ok(answer);
            }
            let row: Vec<String> = shown.iter().map(|f| cell(&f.value(r).to_string())).collect();
            bytes += row.iter().map(|c| c.len() + 24).sum::<usize>();
            answer.rows.push(row);
        }
    }
    Ok(answer)
}

#[cfg(not(all(feature = "sql", not(any(target_os = "illumos", target_os = "solaris")))))]
fn run(_: &Path, _: Format, _: &str, _: &Stop) -> Result<Answer, String> {
    Err(crate::t!("sql.not_built"))
}

/// DuckDB on `path`, shut in, with the file as the view `data`: the only way Coxswain opens
/// DuckDB. Every setting is set before the view is made and locked after, so the user's SQL
/// reads this file and nothing else, reaches no network, loads no extension, writes nothing to
/// disk and cannot change any of that.
#[cfg(all(feature = "sql", not(any(target_os = "illumos", target_os = "solaris"))))]
pub fn open(path: &Path, format: Format) -> duckdb::Result<duckdb::Connection> {
    let threads = std::thread::available_parallelism().map_or(2, |n| n.get().clamp(1, 4)) as i64;
    // enable_autoload_extension(false) sets both autoinstall_ and autoload_known_extensions.
    let config = duckdb::Config::default()
        .enable_autoload_extension(false)?
        .with("allow_community_extensions", "false")?
        .max_memory(MEMORY)?
        .threads(threads)?;
    let conn = duckdb::Connection::open_in_memory_with_flags(config)?;
    let file = literal(&path.to_string_lossy());
    let read = match format {
        Format::Parquet => format!("read_parquet({file})"),
        Format::Csv => format!("read_csv({file})"),
    };
    conn.execute_batch(&format!(
        "SET temp_directory = ''; \
         SET allowed_paths = [{file}]; \
         SET enable_external_access = false; \
         CREATE VIEW {VIEW} AS SELECT * FROM {read}; \
         SET lock_configuration = true;"
    ))?;
    Ok(conn)
}

#[cfg(all(test, feature = "sql", not(any(target_os = "illumos", target_os = "solaris"))))]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::time::{Duration, Instant};

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("coxswain-sql-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// A Parquet file of `rows` rows (id, name, score), written by a DuckDB of the test's own.
    fn parquet(dir: &Path, name: &str, rows: u64) -> PathBuf {
        let path = dir.join(name);
        let w = duckdb::Connection::open_in_memory().unwrap();
        w.execute_batch(&format!(
            "COPY (SELECT i AS id, 'name ' || i AS name, i % 7 AS score FROM range({rows}) t(i)) TO {} (FORMAT parquet)",
            literal(&path.to_string_lossy())
        ))
        .unwrap();
        path
    }

    fn wait(q: &Query) -> Result<Answer, String> {
        let until = Instant::now() + crate::test_limit(Duration::from_secs(30));
        loop {
            if let Some(got) = q.done() {
                return got;
            }
            assert!(Instant::now() < until, "the query ends");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn ask(path: &Path, format: Format, sql: &str) -> Result<Answer, String> {
        wait(&Query::start(path, format, sql))
    }

    #[test]
    fn a_query_over_the_file_answers() {
        let d = dir("answer");
        let p = parquet(&d, "t.parquet", 1000);
        let a = ask(&p, Format::Parquet, "SELECT score, count(*) AS n FROM data GROUP BY score ORDER BY score;  ").unwrap();
        assert_eq!(a.columns, ["score", "n"]);
        assert_eq!(a.rows.len(), 7);
        assert_eq!(a.rows[0], ["0", "143"]);
        assert!(!a.cut);
        // NULL is an empty cell.
        let a = ask(&p, Format::Parquet, "SELECT NULL AS x, 1.5 AS y").unwrap();
        assert_eq!(a.rows, [["", "1.5"]]);
        // CSV text too, its header found by DuckDB.
        let csv = d.join("t.csv");
        std::fs::write(&csv, "a;b\n1;x\n2;y\n").unwrap();
        let a = ask(&csv, Format::Csv, "SELECT b FROM data WHERE a = 2").unwrap();
        assert_eq!((a.columns, a.rows), (vec!["b".to_string()], vec![vec!["y".to_string()]]));
        // A mistake says what DuckDB says.
        assert!(ask(&p, Format::Parquet, "SELEC 1").unwrap_err().contains("syntax"));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_large_answer_is_cut() {
        let d = dir("cut");
        let p = parquet(&d, "t.parquet", 10);
        let a = ask(&p, Format::Parquet, &format!("SELECT * FROM range({})", MOST_ROWS + 5)).unwrap();
        assert_eq!(a.rows.len(), MOST_ROWS);
        assert!(a.cut);
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// Everything outside the file is refused: another file beside it, a glob, system files,
    /// the network, extensions, writing, and changing the settings back.
    #[test]
    fn nothing_but_the_file_is_reached() {
        let d = dir("shut");
        let p = parquet(&d, "t.parquet", 10);
        let other = parquet(&d, "other.parquet", 10);
        let o = literal(&other.to_string_lossy());
        let glob = literal(&d.join("*.parquet").to_string_lossy());
        let out = d.join("out.csv");
        let own = literal(&p.to_string_lossy());
        let escapes = [
            format!("SELECT * FROM read_parquet({o})"),
            format!("SELECT * FROM {o}"),
            format!("SELECT * FROM read_parquet({glob})"),
            format!("SELECT * FROM glob({})", literal(&d.join("*").to_string_lossy())),
            "SELECT * FROM read_text('/etc/passwd')".to_string(),
            "SELECT * FROM read_csv('/etc/passwd')".to_string(),
            "SELECT * FROM read_parquet('https://example.invalid/x.parquet')".to_string(),
            "SELECT * FROM read_parquet('s3://bucket/x.parquet')".to_string(),
            "INSTALL httpfs".to_string(),
            "LOAD httpfs".to_string(),
            "LOAD json".to_string(),
            format!("COPY (SELECT 1) TO {}", literal(&out.to_string_lossy())),
            // The file itself: allowed_paths would let DuckDB write it.
            format!("COPY (SELECT 1 AS x) TO {} (FORMAT parquet, USE_TMP_FILE false)", literal(&p.to_string_lossy())),
            format!("COPY (SELECT 1 AS x) TO {} (FORMAT parquet, USE_TMP_FILE false); SELECT 1", literal(&p.to_string_lossy())),
            "SELECT 1; SELECT 2".to_string(),
            // Out of the wrapper by `)` and `;` (Fable's probe), by a quote, by a comment.
            format!("SELECT 1) ; COPY (SELECT 42) TO {own} (FORMAT parquet, USE_TMP_FILE false) ; SELECT * FROM (SELECT 2"),
            format!("SELECT 1)); COPY (SELECT 42) TO {own} (FORMAT parquet, USE_TMP_FILE false); SELECT ((1"),
            format!("SELECT 1'); COPY (SELECT 42) TO {own} (FORMAT parquet, USE_TMP_FILE false); SELECT ('1"),
            format!("SELECT 1 /* */ ); COPY (SELECT 42) TO {own} (FORMAT parquet, USE_TMP_FILE false) --"),
            format!("SELECT * FROM data; COPY data TO {own} (FORMAT parquet, USE_TMP_FILE false)"),
            format!("COPY data TO {own} (FORMAT parquet, USE_TMP_FILE false);"),
            "CREATE TABLE x AS SELECT 1; SELECT * FROM x".to_string(),
            "SELECT 1 UNION ALL SELECT 2; SET threads = 64".to_string(),
            "PRAGMA version".to_string(),
            format!("ATTACH {} AS x", literal(&d.join("x.duckdb").to_string_lossy())),
            format!("EXPORT DATABASE {}", literal(&d.join("export").to_string_lossy())),
            "SET enable_external_access = true".to_string(),
            "SET allowed_paths = ['/']".to_string(),
            "RESET allowed_paths".to_string(),
            "SET memory_limit = '64GB'".to_string(),
            "SET threads = 64".to_string(),
            "SET temp_directory = '/tmp'".to_string(),
            "SET lock_configuration = false".to_string(),
        ];
        let before = std::fs::read(&p).unwrap();
        for sql in &escapes {
            assert!(ask(&p, Format::Parquet, sql).is_err(), "refused: {sql}");
        }
        assert!(!out.exists() && !d.join("x.duckdb").exists() && !d.join("export").exists());
        assert_eq!(std::fs::read(&p).unwrap(), before, "the file is unchanged");
        // What a query may be: DESCRIBE, SUMMARIZE, a comment at its end, an ORDER BY kept.
        assert_eq!(ask(&p, Format::Parquet, "DESCRIBE data").unwrap().rows.len(), 3);
        assert_eq!(ask(&p, Format::Parquet, "SUMMARIZE data").unwrap().rows.len(), 3);
        assert_eq!(ask(&p, Format::Parquet, "SELECT id FROM data ORDER BY id DESC -- newest first").unwrap().rows[0], ["9"]);
        // `)` and `;` inside a query's own strings are text; FROM data alone is a query.
        assert_eq!(ask(&p, Format::Parquet, "SELECT ');' AS x").unwrap().rows, [[");"]]);
        assert_eq!(ask(&p, Format::Parquet, "FROM data LIMIT 1").unwrap().columns, ["id", "name", "score"]);
        // PIVOT with its columns named runs; without them DuckDB would run a query of its own first,
        // which query() refuses (docs/previews/sql.md says so).
        assert_eq!(ask(&p, Format::Parquet, "PIVOT data ON score IN (0, 1) USING count(*) GROUP BY name ORDER BY name LIMIT 1").unwrap().columns, ["name", "0", "1"]);
        assert!(ask(&p, Format::Parquet, "PIVOT data ON score USING count(*)").is_err());
        // A huge value is cut inside DuckDB, to a cell's length.
        let a = ask(&p, Format::Parquet, "SELECT repeat('x', 100000000) AS big").unwrap();
        assert_eq!((a.columns, a.rows[0][0].chars().count()), (vec!["big".to_string()], CELL));
        // A name DuckDB would take for a glob: said, not refused in DuckDB's words.
        let odd = std::fs::copy(&p, d.join("t [1].parquet")).map(|_| d.join("t [1].parquet")).unwrap();
        assert_eq!(ask(&odd, Format::Parquet, "SELECT 1").unwrap_err(), crate::t!("sql.glob_name"));
        // The file itself, by its view and by its name.
        assert_eq!(ask(&p, Format::Parquet, "SELECT count(*) FROM data").unwrap().rows, [["10"]]);
        assert_eq!(ask(&p, Format::Parquet, &format!("SELECT count(*) FROM read_parquet({own})")).unwrap().rows, [["10"]]);
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// Esc stops a query that would run for minutes, at once.
    #[test]
    fn stop_ends_a_long_query() {
        let d = dir("stop");
        let p = parquet(&d, "t.parquet", 10);
        let q = Query::start(&p, Format::Parquet, "SELECT count(*) FROM range(100000000000) a WHERE a.range % 7 = 3");
        // Running: no answer after a turn of the loop.
        std::thread::sleep(Duration::from_millis(200));
        assert!(q.done().is_none(), "still running");
        q.stop();
        assert_eq!(wait(&q).unwrap_err(), crate::t!("sql.stopped"));
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// A query dropped while it runs (the preview closed) ends too.
    #[test]
    fn dropping_a_query_ends_it() {
        let d = dir("drop");
        let p = parquet(&d, "t.parquet", 10);
        let q = Query::start(&p, Format::Parquet, "SELECT count(*) FROM range(100000000000) a WHERE a.range % 7 = 3");
        let stop = q.stop.clone();
        drop(q);
        let until = Instant::now() + crate::test_limit(Duration::from_secs(30));
        while !stop.ended.load(Ordering::SeqCst) {
            assert!(Instant::now() < until, "the dropped query ends");
            std::thread::sleep(Duration::from_millis(5));
        }
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn statements_lose_their_semicolons() {
        assert_eq!(statement(" SELECT 'a' ;; \n"), r"SELECT left(COLUMNS('(.*)')::VARCHAR, 201) AS '\1' FROM query('SELECT ''a''')");
        assert_eq!(literal("it's"), "'it''s'");
        assert!(globbed(Path::new("t [1].parquet")) && !globbed(Path::new("t (1).parquet")));
        #[cfg(windows)]
        assert!(!globbed(dunce::simplified(Path::new(r"\\?\C:\data\t.parquet"))), "a verbatim path's ? is no glob");
    }
}
