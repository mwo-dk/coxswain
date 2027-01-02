//! SQL in its child process: answers, refusals of everything outside the file, the settings on
//! DuckDB itself, the child's memory bound, a crash, a stop.

use super::*;

/// Not a test on its own: the child the tests below start, this test binary run on this test
/// alone, told by `COXSWAIN_TEST_SQL_CHILD` what to be. The format and the file are its last two
/// arguments.
#[test]
fn child_entry() {
    let mut args: Vec<OsString> = std::env::args_os().collect();
    if std::env::var("COXSWAIN_TEST_SQL_CHILD").as_deref() == Ok("query") {
        let path = args.pop();
        let format = args.pop();
        // A DuckDB that fails on a crafted file, as the app sees it.
        if path.as_deref().is_some_and(|p| Path::new(p).ends_with(CRASH)) {
            std::process::abort();
        }
        std::process::exit(child(format, path))
    }
}

/// The file name the tests' child ends on without an answer.
const CRASH: &str = "crash-the-child.parquet";

pub(super) fn child_command() -> Command {
    let mut c = Command::new(std::env::current_exe().unwrap());
    c.args(["--exact", "sql::tests::child_entry", "--test-threads=1", "--nocapture"]).env("COXSWAIN_TEST_SQL_CHILD", "query");
    c
}

#[test]
fn an_answer_goes_through_the_pipe_whole() {
    let a = Answer { columns: vec!["a".into(), "b c".into()], rows: vec![vec!["".into(), "1".into()], vec!["x…".into(), "".into()]], cut: true, above: 2, mixed_ends: true };
    let mut out = b"running 1 test\n".to_vec();
    write(&mut out, &a).unwrap();
    assert_eq!(parse(&out), Some(a));
    let one = Answer { columns: vec!["x".into()], rows: vec![vec!["".into()]], cut: false, above: 0, mixed_ends: false };
    let mut out = Vec::new();
    write(&mut out, &one).unwrap();
    assert_eq!(parse(&out), Some(one));
    assert_eq!(parse(b"no mark"), None);
    assert_eq!(parse(b"\x1ecoxswain-sql\nwhole 0\na\tb\n1\n"), None, "a row of another width");
}

/// A child that lies (a crafted file that took DuckDB over) gets no more out of the app than an
/// honest one: no more rows or cells than it may send, and each cell as `cell` shows it.
#[test]
fn a_hostile_answer_is_held_to_the_limits() {
    let mark = String::from_utf8(MARK.to_vec()).unwrap();
    let empty_rows = format!("{mark}whole 0\nx\n{}", "\n".repeat(MOST_ROWS + 1));
    assert_eq!(parse(empty_rows.as_bytes()), None, "more than MOST_ROWS rows");
    let width = MOST_CELLS / 1000 + 1;
    let line = vec!["v"; width].join("\t");
    let wide = format!("{mark}whole 0\n{line}\n{}", format!("{line}\n").repeat(1000));
    assert_eq!(parse(wide.as_bytes()), None, "more than MOST_CELLS cells");
    let at_most = format!("{mark}cut 0\nx\n{}", "\n".repeat(MOST_ROWS));
    assert_eq!(parse(at_most.as_bytes()).map(|a| a.rows.len()), Some(MOST_ROWS), "MOST_ROWS rows are taken");
    let long = "y".repeat(10 * CELL);
    let odd = format!("{mark}whole 0\nna\x1bme\n{long}\n\x07ring\r\n");
    let a = parse(odd.as_bytes()).unwrap();
    assert_eq!(a.columns, [cell("na\x1bme")]);
    assert_eq!(a.rows, [vec![cell(&long)], vec![cell("\x07ring\r")]]);
    assert!(a.columns[0].chars().chain(a.rows.iter().flatten().flat_map(|c| c.chars())).all(|c| !c.is_control()), "no control characters: {a:?}");
    assert!(a.rows[0][0].chars().count() <= CELL + 1, "a cell is cut: {}", a.rows[0][0].len());
}

#[cfg(all(feature = "sql", not(any(target_os = "illumos", target_os = "solaris"))))]
#[test]
fn errors_do_not_quote_the_wrapper() {
    let quoted = format!("Conversion Error: no\n\nLINE 1: {}\n        ^", statement("SELECT 1"));
    assert!(matches!(unwrapped(Refusal::Duck(quoted)), Refusal::Duck(e) if e == "Conversion Error: no"));
    let own = "Parser Error: syntax error\n\nLINE 1: SELEC 1\n        ^".to_string();
    assert!(matches!(unwrapped(Refusal::Duck(own.clone())), Refusal::Duck(e) if e == own));
}

#[test]
fn statements_lose_their_semicolons() {
    assert_eq!(statement(" SELECT 'a' ;; \n"), r"SELECT left(COLUMNS('(.*)')::VARCHAR, 201) AS '\1' FROM query('SELECT ''a''')");
    assert_eq!(literal("it's"), "'it''s'");
    assert!(globbed(Path::new("t [1].parquet")) && !globbed(Path::new("t (1).parquet")) && !globbed(Path::new("a[1]/t.parquet")));
    #[cfg(windows)]
    assert!(!globbed(dunce::simplified(Path::new(r"\\?\C:\data\t.parquet"))), "a verbatim path's ? is no glob");
}

#[cfg(all(feature = "sql", not(any(target_os = "illumos", target_os = "solaris"))))]
mod with_duckdb {
    use super::*;
    use std::time::Instant;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("coxswain-sql-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn wait(q: &Query) -> Result<Answer, String> {
        let until = Instant::now() + crate::test_limit(Duration::from_secs(60));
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

    /// Runs `sql` in a child started as `run` starts it, and reaps that child with `wait4`, which
    /// gives its own resource use: the most it held, in KiB (see the caller for what Linux adds),
    /// how it ended (`wait4`'s status) and what it said on stderr.
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    fn own_child_held(path: &Path, format: Format, sql: &str) -> (u64, i32, String) {
        use std::io::{Read as _, Write as _};
        let mut c = command().unwrap();
        c.arg(format.arg()).arg(path).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut child = c.spawn().unwrap();
        let pid = child.id() as libc::pid_t;
        // Stdin stays open while the child runs: it ends when it sees it close.
        let mut stdin = child.stdin.take().unwrap();
        stdin.write_all(format!("{}\n{sql}", sql.len()).as_bytes()).unwrap();
        let mut stdout = child.stdout.take().unwrap();
        let out = std::thread::spawn(move || std::io::copy(&mut stdout, &mut std::io::sink()));
        let mut stderr = child.stderr.take().unwrap();
        let said = std::thread::spawn(move || {
            let mut b = Vec::new();
            let _ = stderr.read_to_end(&mut b);
            String::from_utf8_lossy(&b).into_owned()
        });
        let until = Instant::now() + crate::test_limit(Duration::from_secs(120));
        let mut r: libc::rusage = unsafe { std::mem::zeroed() };
        let mut status = 0;
        loop {
            // SAFETY: wait4 writes the status and the struct it is given; the child is ours and
            // not yet waited for (std's `Child` is not waited on after this, nor on its drop).
            let got = unsafe { libc::wait4(pid, &mut status, libc::WNOHANG, &mut r) };
            assert!(got == 0 || got == pid, "wait4: {}", std::io::Error::last_os_error());
            if got == pid {
                break;
            }
            if Instant::now() >= until {
                let _ = child.kill();
                let _ = child.wait();
                panic!("the child ends");
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        drop(stdin);
        let _ = out.join();
        (r.ru_maxrss as u64, status, said.join().unwrap_or_default())
    }

    /// A Parquet file of `rows` rows (id, name, score), written by a DuckDB of the test's own.
    fn parquet(dir: &Path, name: &str, rows: u64) -> PathBuf {
        let path = dir.join(name);
        duck::Db::open(&[])
            .unwrap()
            .exec(&format!("COPY (SELECT i AS id, 'name ' || i AS name, i % 7 AS score FROM range({rows}) t(i)) TO {} (FORMAT parquet)", literal(&path.to_string_lossy())))
            .unwrap();
        path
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
        // NULL is an empty cell; a tab or a newline in a value is a blank.
        let a = ask(&p, Format::Parquet, "SELECT NULL AS x, 1.5 AS y, 'a' || chr(9) || 'b' || chr(10) AS z").unwrap();
        assert_eq!(a.rows, [["", "1.5", "a b "]]);
        // CSV text too, its header found by DuckDB.
        let csv = d.join("t.csv");
        std::fs::write(&csv, "a;b\n1;x\n2;y\n").unwrap();
        let a = ask(&csv, Format::Csv, "SELECT b FROM data WHERE a = 2").unwrap();
        assert_eq!((a.columns, a.rows), (vec!["b".to_string()], vec![vec!["y".to_string()]]));
        // A mistake says what DuckDB says.
        assert!(ask(&p, Format::Parquet, "SELEC 1").unwrap_err().contains("syntax"));
        assert!(ask(&p, Format::Parquet, "SELECT nothing FROM data").unwrap_err().contains("nothing"));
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
            format!("COPY (SELECT 1 AS x) TO {own} (FORMAT parquet, USE_TMP_FILE false)"),
            format!("COPY (SELECT 1 AS x) TO {own} (FORMAT parquet, USE_TMP_FILE false); SELECT 1"),
            "SELECT 1; SELECT 2".to_string(),
            // Out of the wrapper by `)` and `;`, by a quote, by a comment.
            format!("SELECT 1) ; COPY (SELECT 42) TO {own} (FORMAT parquet, USE_TMP_FILE false) ; SELECT * FROM (SELECT 2"),
            format!("SELECT 1)); COPY (SELECT 42) TO {own} (FORMAT parquet, USE_TMP_FILE false); SELECT ((1"),
            format!("SELECT 1'); COPY (SELECT 42) TO {own} (FORMAT parquet, USE_TMP_FILE false); SELECT ('1"),
            format!("SELECT 1 /* */ ); COPY (SELECT 42) TO {own} (FORMAT parquet, USE_TMP_FILE false) --"),
            format!("SELECT * FROM data; COPY data TO {own} (FORMAT parquet, USE_TMP_FILE false)"),
            format!("COPY data TO {own} (FORMAT parquet, USE_TMP_FILE false);"),
            "CREATE TABLE x AS SELECT 1; SELECT * FROM x".to_string(),
            "SELECT 1 UNION ALL SELECT 2; SET threads = 64".to_string(),
            format!("ATTACH {} AS x", literal(&d.join("x.duckdb").to_string_lossy())),
            format!("EXPORT DATABASE {}", literal(&d.join("export").to_string_lossy())),
            "SET enable_external_access = true".to_string(),
            "SET allowed_paths = ['/']".to_string(),
            "RESET allowed_paths".to_string(),
            "SET memory_limit = '64GB'".to_string(),
            "SET threads = 64".to_string(),
            "SET temp_directory = '/tmp'".to_string(),
            "SET lock_configuration = false".to_string(),
            "CALL pragma_version()".to_string(),
            String::new(),
            ";".to_string(),
        ];
        let before = std::fs::read(&p).unwrap();
        for sql in &escapes {
            assert!(ask(&p, Format::Parquet, sql).is_err(), "refused: {sql}");
        }
        assert!(!out.exists() && !d.join("x.duckdb").exists() && !d.join("export").exists());
        assert_eq!(std::fs::read(&p).unwrap(), before, "the file is unchanged");
        // Refused by DuckDB's parser before anything runs, in the user's language.
        assert_eq!(ask(&p, Format::Parquet, "SELECT 1; SELECT 2").unwrap_err(), crate::t!("sql.one_statement"));
        assert_eq!(ask(&p, Format::Parquet, &format!("COPY data TO {own} (FORMAT parquet)")).unwrap_err(), crate::t!("sql.only_select"));
        assert_eq!(ask(&p, Format::Parquet, "SET threads = 64").unwrap_err(), crate::t!("sql.only_select"));
        // What a query may be: DESCRIBE, SUMMARIZE, a comment at its end, an ORDER BY kept.
        assert_eq!(ask(&p, Format::Parquet, "DESCRIBE data").unwrap().rows.len(), 3);
        assert_eq!(ask(&p, Format::Parquet, "SUMMARIZE data").unwrap().rows.len(), 3);
        assert_eq!(ask(&p, Format::Parquet, "SELECT id FROM data ORDER BY id DESC -- newest first").unwrap().rows[0], ["9"]);
        // `)` and `;` inside a query's own strings are text; FROM data alone is a query.
        assert_eq!(ask(&p, Format::Parquet, "SELECT ');' AS x").unwrap().rows, [[");"]]);
        assert_eq!(ask(&p, Format::Parquet, "FROM data LIMIT 1").unwrap().columns, ["id", "name", "score"]);
        // PIVOT with its columns named runs; without them DuckDB would run a query of its own
        // first, which is refused (docs/previews/sql.md says so).
        assert_eq!(ask(&p, Format::Parquet, "PIVOT data ON score IN (0, 1) USING count(*) GROUP BY name ORDER BY name LIMIT 1").unwrap().columns, ["name", "0", "1"]);
        assert!(ask(&p, Format::Parquet, "PIVOT data ON score USING count(*)").is_err());
        // A long value is cut inside DuckDB, to a cell's length.
        let a = ask(&p, Format::Parquet, "SELECT repeat('x', 100000) AS big").unwrap();
        assert_eq!((a.columns, a.rows[0][0].chars().count()), (vec!["big".to_string()], CELL));
        // A name DuckDB would take for a glob: said, not refused in DuckDB's words. In a folder's
        // name the same characters are read as they are.
        let odd = std::fs::copy(&p, d.join("t [1].parquet")).map(|_| d.join("t [1].parquet")).unwrap();
        assert_eq!(ask(&odd, Format::Parquet, "SELECT 1").unwrap_err(), crate::t!("sql.glob_name"));
        // Windows allows no `*` in a name.
        let folder = d.join(if cfg!(windows) { "a[1] b{2}" } else { "a[1] b*" });
        std::fs::create_dir_all(&folder).unwrap();
        let inside = parquet(&folder, "t.parquet", 3);
        assert_eq!(ask(&inside, Format::Parquet, "SELECT count(*) FROM data").unwrap().rows, [["3"]]);
        // The file itself, by its view and by its name.
        assert_eq!(ask(&p, Format::Parquet, "SELECT count(*) FROM data").unwrap().rows, [["10"]]);
        assert_eq!(ask(&p, Format::Parquet, &format!("SELECT count(*) FROM read_parquet({own})")).unwrap().rows, [["10"]]);
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// The settings `open` makes hold on DuckDB itself, below the one-SELECT check: each
    /// statement run straight on the connection, as `duckdb_query` runs them, is refused.
    #[test]
    fn the_settings_hold_on_a_raw_connection() {
        let d = dir("raw");
        let p = parquet(&d, "t.parquet", 10);
        let other = parquet(&d, "other.parquet", 10);
        let (db, _) = open(&p, Format::Parquet, false, None).unwrap();
        let at = |name: &str| literal(&d.join(name).to_string_lossy());
        const OFF: &str = "disabled by configuration";
        const LOCKED: &str = "has been locked";
        const NO_LOADING: &str = "Loading external extensions is not supported";
        let refused = [
            (format!("ATTACH {} AS x", at("x.duckdb")), OFF),
            (format!("ATTACH ':memory:' AS m; COPY (SELECT 1) TO {}", at("m.csv")), OFF),
            (format!("COPY (SELECT 1) TO {}", at("out.csv")), OFF),
            (format!("COPY data TO {}", at("out.parquet")), OFF),
            (format!("EXPORT DATABASE {}", at("export")), OFF),
            ("LOAD json".to_string(), NO_LOADING),
            ("LOAD httpfs".to_string(), NO_LOADING),
            ("INSTALL httpfs".to_string(), OFF),
            ("SET enable_external_access = true".to_string(), LOCKED),
            ("SET allowed_paths = ['/']".to_string(), LOCKED),
            ("RESET allowed_paths".to_string(), LOCKED),
            ("SET memory_limit = '64GB'".to_string(), LOCKED),
            ("SET temp_directory = '/tmp'".to_string(), LOCKED),
            ("SET autoload_known_extensions = true".to_string(), LOCKED),
            ("SET allow_community_extensions = true".to_string(), LOCKED),
            ("SET lock_configuration = false".to_string(), LOCKED),
            (format!("SELECT * FROM read_parquet({})", literal(&other.to_string_lossy())), OFF),
            ("SELECT * FROM read_text('/etc/passwd')".to_string(), OFF),
            ("SELECT * FROM read_csv('https://example.invalid/x.csv')".to_string(), OFF),
        ];
        for (sql, why) in &refused {
            let e = db.exec(sql).expect_err(sql);
            assert!(e.contains(why), "{sql} is refused for {why:?}: {e}");
        }
        for name in ["x.duckdb", "m.csv", "out.csv", "out.parquet", "export"] {
            assert!(!d.join(name).exists(), "{name} is not written");
        }
        // The settings read back as `open` set them.
        let names = ["enable_external_access", "lock_configuration", "temp_directory", "autoload_known_extensions", "autoinstall_known_extensions", "allow_community_extensions", "memory_limit", "threads", "async_threads"];
        let read = names.iter().map(|n| format!("current_setting('{n}')::VARCHAR AS \"{n}\"")).collect::<Vec<_>>().join(", ");
        let mut got = Vec::new();
        db.prepare_one(&format!("SELECT {read}")).unwrap().run(&mut Vec::new(), |r| {
            got = r;
            true
        }).unwrap();
        assert_eq!(got[..6], ["false", "true", "", "false", "false", "false"], "{names:?}");
        assert!(got[6].contains("MiB") || got[6].contains("MB"), "a memory limit: {}", got[6]);
        for (n, name) in got[7..].iter().zip(&names[7..]) {
            assert!(n.parse::<u32>().is_ok_and(|n| (1..=4).contains(&n)), "{name}: {n}, however many cores the machine has");
        }
        drop(db);
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// Values far past the child's memory, which DuckDB does not count against its own limit
    /// (five of 400 MB: about 3.9 GB in a child without its bound), are refused by the child's
    /// bound, and the app goes on: the next query answers. Proved by what the children took at
    /// most, counted by the system, not by a clock.
    #[test]
    fn values_past_the_childs_memory_are_refused() {
        let d = dir("huge");
        let p = parquet(&d, "t.parquet", 10);
        let five = "SELECT length(a), length(b), length(c), length(d), length(e) FROM (SELECT repeat('x', 400000000) a, repeat('y', 400000000) b, repeat('z', 400000000) c, repeat('w', 400000000) d, repeat('v', 400000000) e)";
        match ask(&p, Format::Parquet, five) {
            // Within an address space of CHILD_SPACE (FreeBSD, NetBSD), it may fit.
            Ok(a) => assert!(!cfg!(any(target_os = "linux", target_os = "openbsd", target_os = "macos", windows)) && a.rows[0][0] == "400000000", "bounded: {a:?}"),
            Err(e) => assert!(e.contains("Out of Memory") || e == crashed(), "{e}"),
        }
        // The most this query's own child held, in KiB, read when it is reaped. Not
        // RUSAGE_CHILDREN: that is the most any child of the whole test program held, and the
        // tests running beside this one start children of their own (#1767). Its private memory
        // is held to CHILD_MEMORY (Linux), its address space to CHILD_SPACE (FreeBSD); the
        // program's own pages come on top of the first. Linux starts an exec'd child's count at
        // the most its parent held (`setmax_mm_hiwater_rss` at exec), and a full test run can
        // hold more than the bound itself: then the child is held to no more than that.
        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        {
            let (held, status, said) = own_child_held(&p, Format::Parquet, five);
            // It ran the query and was refused: killed, or DuckDB's error (FreeBSD: it may fit).
            let refused = libc::WIFSIGNALED(status) || (libc::WIFEXITED(status) && libc::WEXITSTATUS(status) == 1 && said.contains("Out of Memory"));
            let fit = cfg!(target_os = "freebsd") && libc::WIFEXITED(status) && libc::WEXITSTATUS(status) == 0;
            assert!(refused || fit, "status {status}: {said}");
            let mut me: libc::rusage = unsafe { std::mem::zeroed() };
            // SAFETY: getrusage writes the struct it is given.
            assert_eq!(unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut me) }, 0);
            let most = if cfg!(target_os = "linux") { CHILD_MEMORY + (512 << 20) } else { CHILD_SPACE };
            let most = if cfg!(target_os = "linux") { most.max(me.ru_maxrss as u64 * 1024) } else { most };
            assert!(held * 1024 <= most, "the child held {held} KiB, this program {} KiB", me.ru_maxrss);
        }
        // A single long value within the bound is cut inside DuckDB, to a cell's length.
        let a = ask(&p, Format::Parquet, "SELECT repeat('x', 400000000) AS big").unwrap();
        assert_eq!(a.rows[0][0].chars().count(), CELL);
        assert_eq!(ask(&p, Format::Parquet, "SELECT count(*) FROM data").unwrap().rows, [["10"]]);
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// Every row of a CSV is there, as the preview's own reader gives it: a line that starts with
    /// `#` wherever it is (DuckDB takes it for a comment), and the lines above one with more
    /// fields (DuckDB leaves them out). A short row's rest is empty.
    #[test]
    fn a_csv_keeps_the_rows_the_preview_shows() {
        let d = dir("rows");
        let long = format!("a,b\n{}#x,2\nz,6\n", "k,2\n".repeat(30_000));
        for (name, text) in [
            ("t.csv", "a,b\n#x,2\n1,2\n3,4\n"),
            ("t.csv", "a,b\n1,2\n#x,2\n3,4\n"),
            ("t.csv", "a,b\n1,2\n3,4\n#x,2\n"),
            ("t.csv", "a,b\r\n1,2\r\n#x,2\r\n"),
            ("t.csv", "#a,b\n1,2\n#x,4\n"),
            ("t.csv", "name\n#one\ntwo\n#three\n"),
            ("t.csv", "a,b\n1,2\n# a note\n3,4\n"),
            ("t.csv", &long),
            ("t.tsv", "a\tb\n#1\t2\n3\t4\n"),
            ("t.csv", "#a,b\n1,2\n5,6,7\n"),
            ("t.csv", "#x,1\n#y,2\nz,3\nw,4,5\n"),
            ("t.csv", "# a,b\n1,2\n3,4\n5\n"),
            // A title over rows of different widths: nothing can be left out.
            ("t.csv", "Report\na,b\n1,2\n3,4,5\n"),
            ("t.csv", "a,b\n1,2\n3,4\n5,6,7\n"),
            ("t.csv", "a,b\nx,y\n\"z\nz\",w\nq,\"r,r\",7\n8,9,10\n"),
            ("t.csv", "\u{feff}a,b\n1,2\n3,4,5\n6\n"),
        ] {
            let p = d.join(name);
            std::fs::write(&p, text).unwrap();
            let sep = if name.ends_with("tsv") { b'\t' } else { b',' };
            let mut r = text.trim_start_matches('\u{feff}').as_bytes();
            let (mut want, mut cells) = (vec![], vec![]);
            while crate::preview::tables::record(&mut r, sep, Some(&mut cells), None).unwrap() > 0 {
                want.push(cells.iter().map(|c| cell(&String::from_utf8_lossy(c))).collect::<Vec<_>>());
            }
            let width = want.iter().map(Vec::len).max().unwrap();
            let header = want.remove(0);
            want.iter_mut().for_each(|w| w.resize(width, String::new()));
            let got = ask(&p, Format::Csv, "SELECT * FROM data").unwrap();
            let shown = &text[..text.len().min(60)];
            assert_eq!(got.columns[..header.len()], header, "{shown:?}");
            assert_eq!((got.rows, got.above), (want.clone(), 0), "{shown:?}");
            assert_eq!(ask(&p, Format::Csv, "SELECT count(*) FROM data").unwrap().rows, [[want.len().to_string()]], "{shown:?}");
        }
        let p = d.join("t.csv");
        // Its guesses that lose nothing stay: types, no header, blank lines above it.
        for (text, rows) in [("a,b\n1,2\n3,4\n", 2), ("1,2\n3,4\n", 2), ("\n\na,b\n1,2\n", 1), ("\r\ra,b\r1,2\r", 1)] {
            std::fs::write(&p, text).unwrap();
            assert_eq!(ask(&p, Format::Csv, "SELECT typeof(COLUMNS(*)) FROM data").unwrap().rows, vec![["BIGINT", "BIGINT"]; rows], "{text:?}");
        }
        std::fs::remove_dir_all(d).unwrap();
    }

    /// A title or comments above a CSV's table are left out, as the header under them names its
    /// columns, and the answer says how many lines. A `#` line that is a row stays one.
    #[test]
    fn a_title_above_a_csv_is_left_out_and_said() {
        let d = dir("top");
        let p = d.join("t.csv");
        for (text, above, rows) in [
            ("# made by x\n# on Monday\na,b\n1,2\n3,4\n", 2, vec![["1", "2"], ["3", "4"]]),
            ("# made, by, x\r\na,b\r\n1,2\r\n3,4\r\n", 1, vec![["1", "2"], ["3", "4"]]),
            ("Report 2026\n\na,b\n1,2\n", 1, vec![["1", "2"]]),
            ("\u{feff}Report\ra,b\r1,2\r", 1, vec![["1", "2"]]),
            ("# File: x, y\n# Date: 1, 2\n\na,b\n1,2\n# a note\n", 2, vec![["1", "2"], ["# a note", ""]]),
            ("# File: x, y\nKey: value\na,b\n1,2\n", 2, vec![["1", "2"]]),
            ("\"Report\n2026\"\na,b\n\"1\n0\",2\n", 2, vec![["1 0", "2"]]),
            // A quote left open in the title does not run into the table.
            ("\"open title\na,b\n1,2\n3,4\n", 1, vec![["1", "2"], ["3", "4"]]),
            // The title's own comma is not the table's separator.
            ("Sales, 2026\na;b\n1,5;2\n", 1, vec![["1,5", "2"]]),
            ("Report\na,b\n\"x\" y,2\n3,4\n", 1, vec![["\"x\" y", "2"], ["3", "4"]]),
            ("# made by x\na,b\n1,2\n# a note\n#x,4\n", 1, vec![["1", "2"], ["# a note", ""], ["#x", "4"]]),
        ] {
            std::fs::write(&p, text).unwrap();
            let got = ask(&p, Format::Csv, "SELECT * FROM data").unwrap();
            assert_eq!((got.columns, got.above), (vec!["a".to_string(), "b".into()], above), "{text:?}");
            assert_eq!(got.rows, rows, "{text:?}");
        }
        // Wider than what stands above it, `#` lines and Excel's own first line among them.
        for (text, above) in [("# File: x, y\n# Date: 1, 2\n\na,b,c\n1,2,3\n", 2), ("sep=;\na;b;c\n1;2;3\n", 1), ("\"Title\nmore\"\na,b,c\n1,2,3\n", 2), ("# say \"hi\", a, b, c, d\na,b,c\n1,2,3\n1,2,3\n", 1), ("Key: x\nDate: y\n\na\tb\tc\n1\t2\t3\n", 2)] {
            std::fs::write(&p, text).unwrap();
            let got = ask(&p, Format::Csv, "SELECT a, b, c FROM data").unwrap();
            assert_eq!((&got.rows[0], got.above), (&vec!["1".to_string(), "2".into(), "3".into()], above), "{text:?}");
        }
        std::fs::remove_dir_all(d).unwrap();
    }

    /// #2099: the preview and a query take the same line for the header, whatever its `#`.
    #[test]
    fn a_hash_header_names_the_columns_in_the_preview_and_in_a_query() {
        let d = dir("hash");
        let p = d.join("t.csv");
        for (text, names, above, first) in [
            ("#id,a,b\n1,x\n2,y\n", vec!["#id", "a", "b"], 0, vec!["1", "x", ""]),
            ("# id, a, b\n1,x\n2,y\n", vec!["# id", "a", "b"], 0, vec!["1", "x", ""]),
            ("#id,a,b\n1,x,5\n2,y,6\n", vec!["#id", "a", "b"], 0, vec!["1", "x", "5"]),
            ("# id, a, b\n1,x,5\n2,y,6\n", vec!["# id", "a", "b"], 0, vec!["1", "x", "5"]),
            ("#name,x\nRome,a,1\nOslo,c,4\nBern,d,5\n", vec!["#name", "x"], 0, vec!["Rome", "a", "1"]),
            ("#city;n;note\r\nRome;1\r\nOslo;2\r\n", vec!["#city", "n", "note"], 0, vec!["Rome", "1", ""]),
            ("\n#id,a,b\n1,2\n2,3\n", vec!["#id", "a", "b"], 0, vec!["1", "2", ""]),
            ("\r\n\r\nname;n\r\n2;x\r\n3;y\r\n", vec!["name", "n"], 0, vec!["2", "x"]),
            // Comments: under them a line names the columns.
            ("# made, by, me\na,b\n1,2\n3,4\n", vec!["a", "b"], 1, vec!["1", "2"]),
            ("# File: x, y\n# Date: 1, 2\n\na,b\n1,2\n3,4\n", vec!["a", "b"], 2, vec!["1", "2"]),
            ("\n# id,name,qty\n1,Rome\n2,Oslo\n", vec!["# id", "name", "qty"], 0, vec!["1", "Rome", ""]),
            ("#version: 2, build 7\nid,name,qty\n1,a,2\n2,b,3\n", vec!["id", "name", "qty"], 1, vec!["1", "a", "2"]),
            ("#Exported by me, today\nid,name,qty\n1,a,2\n2,b,3\n", vec!["id", "name", "qty"], 1, vec!["1", "a", "2"]),
            ("#generated,2026\nid,name,qty\n1,a,2\n2,b,3\n", vec!["id", "name", "qty"], 1, vec!["1", "a", "2"]),
            ("#a, b\nReport\nid,name,qty\n1,a,2\n2,b,3\n", vec!["id", "name", "qty"], 2, vec!["1", "a", "2"]),
            ("#a,b,c,d,e\nid,name,qty\n1,a,2\n2,b,3\n", vec!["id", "name", "qty"], 1, vec!["1", "a", "2"]),
            ("#by me, today\r\n#again, a, b, c\r\n\r\nid,name,qty\r\n1,a,2\r\n2,b,3\r\n", vec!["id", "name", "qty"], 2, vec!["1", "a", "2"]),
            ("## a, b, c\n# d, e\na,b,c\n1,2,3\n4,5,6\n", vec!["a", "b", "c"], 2, vec!["1", "2", "3"]),
        ] {
            std::fs::write(&p, text).unwrap();
            let got = ask(&p, Format::Csv, "SELECT * FROM data").unwrap();
            assert_eq!(got.columns[..names.len()], names, "{text:?}");
            assert_eq!((got.above, &got.rows[0][..first.len()]), (above, &first.iter().map(|c| c.to_string()).collect::<Vec<_>>()[..]), "{text:?}");
            let said = if above > 0 { crate::t!("sql.above", "lines" => above) } else { String::new() };
            // DuckDB leaves out the blanks around a name.
            let (shown, rows, above) = crate::preview::tables::header(&p);
            assert_eq!((shown.iter().map(|n| n.trim()).collect::<Vec<_>>(), above), (names, said), "{text:?}");
            assert_eq!(got.rows.len(), rows, "{text:?}");
        }
        // Too little for the preview to be sure of: it keeps the line, a query leaves it out.
        for text in ["#version: 2, build 7\nid,name,qty\n1,a,2\n", "#a,b,c,d,e\nid,name,city\nx,Bo,Rome\ny,Al,Oslo\n", "# a, b, c, d\nid,name,city\nx,Bo,Rome\ny,Al,Oslo\n"] {
            std::fs::write(&p, text).unwrap();
            let got = ask(&p, Format::Csv, "SELECT id, name FROM data").unwrap();
            assert_eq!((got.above, got.rows.len()), (1, text.lines().count() - 2), "{text:?}");
        }
        std::fs::remove_dir_all(d).unwrap();
    }

    /// #2113: the preview and a query name the same header and count the same rows, where the first
    /// line holds another separator than the table under it, and in ordinary files.
    #[test]
    fn the_preview_and_a_query_agree_on_the_header() {
        let d = dir("agree");
        let p = d.join("t.csv");
        for (text, names, rows, above) in [
            ("name;note\nx,y\nA,1\nB,2\n", vec!["x", "y"], 2, 1),
            ("Sales, 2026\nname;n\nAda;40\nBo;2\n", vec!["name", "n"], 2, 1),
            ("Sales, 2026\nBy me, today\n\nname;n\nAda;40\nBo;2\n", vec!["name", "n"], 2, 2),
            ("\u{feff}Sales; 2026\r\nname,n,m\r\nAda,40,x\r\nBo,2,y\r\n", vec!["name", "n", "m"], 2, 1),
            ("Sales, 2026\nname\tn\nAda\t40\nBo\t2\n", vec!["name", "n"], 2, 1),
            // Only the last line tells that the first is a title.
            ("Sales, 2026\nproduct, unit;n\nNut, box;4\nBolt, bag;2\nScrew;1\n", vec!["product, unit", "n"], 3, 1),
            // Ordinary files: the first line is the header.
            ("name,n\nAda,40\nBo,2\n", vec!["name", "n"], 2, 0),
            ("name;price\nAda;1,5\nBo;2,5\n", vec!["name", "price"], 2, 0),
            ("name;low;high\nAda;1,5;2,5\nBo;2,5;3,5\n", vec!["name", "low", "high"], 2, 0),
            ("city, country;n;m\nRome, IT;1;a\nOslo, NO;2;b\n", vec!["city, country", "n", "m"], 2, 0),
            ("city;n\nRome,IT;1\nOslo,NO;2\nBern,CH;3\n", vec!["city", "n"], 3, 0),
            ("city;n\nRome,x,IT;1\nOslo,3,NO;2\nBern,4,CH;3\n", vec!["city", "n"], 3, 0),
            ("name,tags\nAda,a;b\nBo,c;d\n", vec!["name", "tags"], 2, 0),
            ("name,\"note; more\"\nAda,\"x, y\"\nBo,z\n", vec!["name", "note; more"], 2, 0),
            ("name\tnote\nAda\ta, b\nBo\tc, d\n", vec!["name", "note"], 2, 0),
        ] {
            std::fs::write(&p, text).unwrap();
            let got = ask(&p, Format::Csv, "SELECT * FROM data").unwrap();
            let said = if above > 0 { crate::t!("sql.above", "lines" => above) } else { String::new() };
            let (shown, count, left) = crate::preview::tables::header(&p);
            assert_eq!((shown, count, left), (names.iter().map(|n| n.to_string()).collect(), rows, said), "the preview: {text:?}");
            assert_eq!((got.columns, got.rows.len(), got.above), (names.iter().map(|n| n.to_string()).collect(), rows, above), "the query: {text:?}");
        }
        std::fs::remove_dir_all(d).unwrap();
    }

    /// A value after the rows DuckDB takes the types from is never changed to fit them: the column
    /// takes a type that holds it, whatever the query does with it.
    #[test]
    fn a_late_value_keeps_its_worth() {
        let d = dir("late");
        let p = d.join("t.csv");
        let long = "n".repeat(300);
        let mut file = |head: &str, row: &str, late: &str| std::fs::write(&p, format!("{head}\n{}{late}\n", format!("{row}\n").repeat(30_000))).unwrap();
        let one = |sql: &str| ask(&p, Format::Csv, sql).unwrap().rows.remove(0);
        for (row, late, kind) in [
            ("2", "2.5", "DOUBLE"),
            ("2", "15e-1", "DOUBLE"),
            ("2", "3.141592653589793", "DOUBLE"),
            ("9007199254740993", "2.5", "VARCHAR"),
            ("-123456789012345", "2.5", "DOUBLE"),
            ("0x1E", "2.5", "VARCHAR"),
            ("20001", "00501", "VARCHAR"),
            ("2026-01-02", "2026-01-03 10:30:00", "TIMESTAMP"),
            ("2026-01-02", "2026-01-03 10:30:00+02", "VARCHAR"),
            ("2026-01-02 10:00:00", "2026-01-03 10:30:00-05", "VARCHAR"),
            ("2026-01-02", "2026-01-03 abc", "VARCHAR"),
            ("2026-01-02", "infinity", "DATE"),
            ("2026-01-02 10:00:00", "infinity", "TIMESTAMP"),
            ("2026-01-02 10:00:00", "2026-01-03 10:30:00 UTC", "VARCHAR"),
            ("2026-01-02 10:00:00", "2026-01-03 10:30:00 Europe/Paris", "VARCHAR"),
            ("10:00:00", "10:30:00+02", "VARCHAR"),
            ("10:00:00", "2026/01/03 10:30:00", "VARCHAR"),
        ] {
            file("k,b", &format!("x,{row}"), &format!("y,{late}"));
            let want = if late == "15e-1" { "1.5" } else { late };
            assert_eq!(one("SELECT b, typeof(b) FROM data WHERE k = 'y'"), [want, kind], "{row} {late}");
            assert_eq!(one("SELECT count(*), count(b) FROM data"), ["30001", "30001"], "{row} {late}");
        }
        // Read as DuckDB reads them: hex, and dates and times in a format of their own.
        std::fs::write(&p, "a,b,c\n0x1E,12-11-10 10:00:00,31/12/2026\n").unwrap();
        assert_eq!(one("SELECT * FROM data"), ["30", "2012-11-10 10:00:00", "2026-12-31"]);
        std::fs::write(&p, "a\n2026-01-02 10:00:00 UTC\n2026-01-03 10:00:00 UTC\n").unwrap();
        assert_eq!(one("SELECT max(a), typeof(max(a)) FROM data"), ["2026-01-03 10:00:00", "TIMESTAMP"]);
        // Kept from the first type: a column all of one kind, and one no late value touches.
        file("a,b", "1,2", "1,2.5");
        assert_eq!(one("SELECT sum(a), typeof(any_value(a)), sum(b) FROM data"), ["30001", "BIGINT", "60002.5"]);
        assert_eq!(one("SELECT sum(TRY(b)) FROM data"), ["60002.5"], "TRY hides no late value");
        assert!(ask(&p, Format::Csv, "SELECT CAST('x' AS BIGINT) FROM data").unwrap_err().contains("Could not convert string 'x'"), "a query's own mistake is said");
        // No header, a title, a wider row, and names a cell would not show whole.
        file("1,2", "1,2", "1,2.5");
        assert_eq!(one("SELECT count(*), sum(column1) FROM data"), ["30002", "60004.5"]);
        file("# made by x\na,b", "1,2", "1,2.5");
        assert_eq!(one("SELECT count(*), sum(b) FROM data"), ["30001", "60002.5"]);
        file("a,b\n1,2,3", "1,2", "1,2.5");
        assert_eq!(one("SELECT count(*), sum(b) FROM data"), ["30002", "60004.5"]);
        file(&format!("a,\"{long}\n\"\"\""), "1,2", "1,2.5");
        assert_eq!(one("SELECT sum(COLUMNS(* EXCLUDE a)) FROM data"), ["60002.5"]);
        // A text among numbers is refused, in DuckDB's words with the line.
        file("a,b", "1,2", "1,x");
        assert!(ask(&p, Format::Csv, "SELECT sum(b) FROM data").unwrap_err().contains("CSV Error on Line: 30002"));
        std::fs::remove_dir_all(d).unwrap();
    }

    /// A child that ends without an answer (DuckDB failing on a crafted file) is a translated
    /// error in the preview, not the end of the app.
    #[test]
    fn a_crash_in_the_child_is_an_error() {
        let d = dir("crash");
        let p = parquet(&d, CRASH, 10);
        let e = ask(&p, Format::Parquet, "SELECT 1").unwrap_err();
        assert_eq!(e, crashed());
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// A path DuckDB would read as another (not UTF-8) is refused before a child starts.
    #[cfg(unix)]
    #[test]
    fn a_name_that_is_not_text_is_refused() {
        use std::os::unix::ffi::OsStrExt;
        let d = dir("odd");
        let p = d.join(std::ffi::OsStr::from_bytes(b"t\xff.csv"));
        let e = ask(&p, Format::Csv, "SELECT 1").unwrap_err();
        assert_eq!(e, crate::t!("sql.odd_name"));
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// Esc stops a query that would run for minutes, at once: its child is killed.
    #[test]
    fn stop_ends_a_long_query() {
        let d = dir("stop");
        let p = parquet(&d, "t.parquet", 10);
        let q = Query::start(&p, Format::Parquet, "SELECT count(*) FROM range(100000000000) a WHERE a.range % 7 = 3");
        // Running: its child started, and no answer.
        let until = Instant::now() + crate::test_limit(Duration::from_secs(30));
        while q.stop.child.lock().unwrap().is_none() {
            assert!(Instant::now() < until && q.done().is_none(), "the child starts");
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(q.done().is_none(), "still running");
        q.stop();
        assert_eq!(wait(&q).unwrap_err(), crate::t!("sql.stopped"));
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// The child run by hand, as anything but the app would: told what it is, it does nothing.
    /// And one whose app is gone (its standard input closed) while its query runs ends by itself.
    #[test]
    fn the_child_refuses_what_is_not_the_app() {
        use std::io::Write as _;
        let d = dir("child");
        let p = parquet(&d, "t.parquet", 10);
        let start = |format: &str, input: Option<&[u8]>| {
            let mut c = child_command();
            c.arg(format).arg(&p).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null());
            let mut child = c.spawn().unwrap();
            let mut stdin = child.stdin.take().unwrap();
            if let Some(input) = input {
                stdin.write_all(input).unwrap();
            }
            (child, stdin)
        };
        let ended = |mut child: Child| {
            let until = Instant::now() + crate::test_limit(Duration::from_secs(60));
            loop {
                if let Some(s) = child.try_wait().unwrap() {
                    return s.code();
                }
                if Instant::now() >= until {
                    let _ = child.kill();
                    let _ = child.wait();
                    panic!("the child ends by itself");
                }
                std::thread::sleep(Duration::from_millis(10));
            }
        };
        let (child, stdin) = start("xlsx", None);
        drop(stdin);
        assert_eq!(ended(child), Some(MISUSED), "an unknown format");
        let (child, stdin) = start("parquet", Some(b"twelve\nSELECT 1"));
        drop(stdin);
        assert_eq!(ended(child), Some(1), "a length that is no number");
        let (child, stdin) = start("parquet", Some(format!("{}\n", MAX_SQL + 1).as_bytes()));
        drop(stdin);
        assert_eq!(ended(child), Some(1), "a query past MAX_SQL");
        // A long query, sent whole, then its app gone.
        let sql = "SELECT count(*) FROM range(100000000000) a WHERE a.range % 7 = 3";
        let (child, stdin) = start("parquet", Some(format!("{}\n{sql}", sql.len()).as_bytes()));
        drop(stdin);
        assert_eq!(ended(child), Some(ORPHAN), "orphaned");
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// A query dropped while it runs (the preview closed) ends too: its child is killed and
    /// waited for.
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
        assert!(stop.child.lock().unwrap().is_none(), "no child left");
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// A workbook as text, a line a row, its cells apart by tabs: Coxswain's reader takes a text
    /// named as a workbook as one sheet of its lines.
    fn sheet_text(dir: &Path, name: &str, text: &str) -> PathBuf {
        let p = dir.join(name);
        std::fs::write(&p, text).unwrap();
        p
    }

    #[test]
    fn a_workbook_is_queried_sheet_by_sheet() {
        let d = dir("book");
        let p = d.join("budget.xlsx");
        crate::extract::sheet::tests::xlsx(&p);
        let before = std::fs::read(&p).unwrap();
        let book = Format::Workbook { header: true };
        let a = ask(&p, book, "SELECT * FROM data").unwrap();
        assert_eq!(a.columns, ["Post", "Beløb", "C", "D", "E"], "named by the first row, a column with none by its letter");
        assert_eq!(a.rows.len(), 3);
        assert_eq!(a.rows[0][..2], ["Café München", "1840"]);
        // Every sheet is a table by its name; the first is `data` too.
        assert_eq!(ask(&p, book, "SELECT count(*) FROM Budget").unwrap().rows, [["3"]]);
        assert!(ask(&p, book, r#"SELECT count(*) FROM "Rejse & æøå""#).is_ok());
        // Without the header the first row is data, the columns A, B, C.
        let a = ask(&p, Format::Workbook { header: false }, "SELECT A FROM data").unwrap();
        assert_eq!((a.columns.as_slice(), a.rows.len(), a.rows[0][0].as_str()), (["A".to_string()].as_slice(), 4, "Post"));
        // Nothing else is read, nothing written.
        let own = literal(&p.to_string_lossy());
        assert!(ask(&p, book, &format!("SELECT * FROM read_csv({own})")).is_err(), "DuckDB opens no file, not even this one");
        assert_eq!(ask(&p, book, "CREATE TABLE x AS SELECT 1").unwrap_err(), crate::t!("sql.only_select"));
        assert_eq!(std::fs::read(&p).unwrap(), before, "the workbook as it was");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_workbooks_columns_take_their_types() {
        let d = dir("types");
        let p = sheet_text(&d, "kinds.xls", "name\tn\tday\tok\tmixed\tempty\nOslo\t3\t2026-03-14\tTRUE\t1\t\nRome\t4.5\t2026-04-01\tFALSE\tx\t\n\n\nBern\t\t2026-05-01\t\t2\t\n");
        let book = Format::Workbook { header: true };
        let a = ask(&p, book, "SELECT typeof(name), typeof(n), typeof(day), typeof(ok), typeof(mixed), typeof(empty) FROM data LIMIT 1").unwrap();
        assert_eq!(a.rows, [["VARCHAR", "DOUBLE", "DATE", "BOOLEAN", "VARCHAR", "VARCHAR"]]);
        let a = ask(&p, book, "SELECT sum(n), max(day), count(*) FROM data").unwrap();
        let stamps = sheet_text(&d, "stamps.xls", "seen\tcode\n2026-03-14 10:30:00\t02134\n2026-03-15 23:59\t7\n");
        assert_eq!(ask(&stamps, book, "SELECT typeof(max(seen)), max(seen), min(code) FROM data").unwrap().rows, [["TIMESTAMP", "2026-03-15 23:59:00", "02134"]], "a time kept, a code's zero too");
        let whole = sheet_text(&d, "whole.xls", "n\n3\n-4\n");
        assert_eq!(ask(&whole, book, "SELECT typeof(n), sum(n) FROM data GROUP BY ALL").unwrap().rows, [["BIGINT", "-1"]]);
        assert_eq!(a.rows, [["7.5", "2026-05-01", "3"]], "empty rows left out, an empty cell NULL");
        // Names made apart, case aside.
        let p = sheet_text(&d, "twice.xls", "a\tA\ta\n1\t2\t3\n");
        assert_eq!(ask(&p, book, "SELECT * FROM data").unwrap().columns, ["a", "A_2", "a_3"]);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_workbook_at_its_bound_loads() {
        let d = dir("at-bound");
        // As many places as may be, every one of them NULL but the last column's.
        let mut text = format!("{}x\n", "\t".repeat(4095));
        text.push_str(&"1\n".repeat(book::PLACES / 4096 - 1));
        let p = sheet_text(&d, "full.xls", &text);
        let a = ask(&p, Format::Workbook { header: false }, "SELECT count(*) FROM data").unwrap();
        assert_eq!(a.rows, [[(book::PLACES / 4096).to_string()]]);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_workbook_too_wide_for_its_rows_is_refused() {
        let d = dir("wide");
        // One row as wide as a sheet may be shown, then rows of one cell: each takes the width.
        let mut text = format!("{}x\n", "\t".repeat(4095));
        text.push_str(&"1\n".repeat(book::PLACES / 4096 + 1));
        let p = sheet_text(&d, "wide.xls", &text);
        let e = ask(&p, Format::Workbook { header: false }, "SELECT 1").unwrap_err();
        assert_eq!(e, crate::t!("sql.book_too_large", "cells" => book::PLACES));
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// A CSV with both line ends, which DuckDB refuses: Coxswain reads it, and says so,
    /// with every row as the preview shows it. A late CRLF, past the rows DuckDB looks at first,
    /// is the same. One that breaks CSV's rules too stays refused, in DuckDB's words.
    #[test]
    fn a_csv_with_mixed_line_ends_is_read_and_a_broken_one_is_not() {
        let d = dir("ends");
        let p = d.join("t.csv");
        let file = |b: &[u8]| std::fs::write(&p, b).unwrap();
        file(b"name,n\nAda,40\r\n\"Bo, \"\"B\"\"\r\nJr\",2\n");
        let a = ask(&p, Format::Csv, "SELECT * FROM data").unwrap();
        assert_eq!((a.columns, a.rows, a.mixed_ends), (vec!["name".into(), "n".into()], vec![vec!["Ada".into(), "40".into()], vec!["Bo, \"B\"  Jr".to_string(), "2".into()]], true));
        assert_eq!(ask(&p, Format::Csv, "SELECT sum(n) FROM data").unwrap().rows, [["42"]], "a number is one");
        let e = ask(&p, Format::Csv, "SELECT nope FROM data").unwrap_err();
        assert!(e.contains("nope"), "the query's own mistake is said: {e}");
        let mut late = b"a,b\n".to_vec();
        (0..60_000).for_each(|i| late.extend(format!("{i},1\n").bytes()));
        late.extend(b"7,1\r\n8,1\n");
        file(&late);
        let a = ask(&p, Format::Csv, "SELECT count(*), sum(b) FROM data").unwrap();
        assert_eq!((a.rows, a.mixed_ends), (vec![vec!["60002".to_string(), "60002".into()]], true));
        // Line ends in values and of both kinds at every place of the reader's buffer.
        let mut quoted = b"a,b\r\n".to_vec();
        (0..20_000).for_each(|i| quoted.extend(format!("\"q\r\n{i}\",{i}\n\r\npp,1\r\n").bytes()));
        file(&quoted);
        let a = ask(&p, Format::Csv, "SELECT count(*), sum(b), sum(length(a)), count(DISTINCT a) FROM data").unwrap();
        let digits: usize = (0..20_000).map(|i: usize| i.to_string().len()).sum();
        assert_eq!((a.rows, a.mixed_ends), (vec![vec!["40000".to_string(), (19_999 * 10_000 + 20_000).to_string(), (digits + 20_000 * 5).to_string(), "20001".into()]], true));
        file(b"a,b\r\n1,2\r\n");
        assert!(!ask(&p, Format::Csv, "SELECT * FROM data").unwrap().mixed_ends, "one kind of line end needs no second reading");
        for broken in [
            &b"a,b\n\"x\"y,2\r\n3,4\n5,6\n"[..], // text after a closed quote: read loosely, `y` is lost
            b"a,b\n\"x,2\r\n3,4\n5,6\n",
            b"a,b\n5\" disk,2\r\n3,4\n",
            b"a,b\n1, \"x\"\r\n3,4\n",
            b"a,b\n1\r\n3,4\n5,6\n",
            b"a,b\n1,2,3\r\n3,4\n5,6\n",
            b"a,b\n1,2\r3,4\n5,6\r\n",
            b"a,b\nx\xe9,2\r\n3,4\n",
            b"a|b\n1|2\r\n3|4\n",
        ] {
            file(broken);
            let got = ask(&p, Format::Csv, "SELECT * FROM data");
            assert!(got.as_ref().is_err_and(|e| e.starts_with("Invalid Input Error")), "refused: {:?}: {got:?}", String::from_utf8_lossy(broken));
        }
        std::fs::remove_dir_all(d).unwrap();
    }

    /// A title or comments above a table whose lines end both ways: left out and said, as where
    /// they end alike, wherever the odd line end is; a quote in the title keeps the file refused.
    #[test]
    fn a_title_over_mixed_line_ends_is_left_out_and_said() {
        let d = dir("ends-title");
        let p = d.join("t.csv");
        for (text, above) in [
            ("Sales 2026\nname,n\nAda,40\nBo,2\n", 1),
            ("Sales 2026\n\nname;n\nAda;40\nBo;2\n", 1),
            ("\u{feff}Sales 2026\nname;n\nAda;40\nBo;2\n", 1),
            ("# by a program\n# on Friday\nname,n\nAda,40\nBo,2\n", 2),
            ("sep=;\nname;n\nAda;40\nBo;2\n", 1),
        ] {
            std::fs::write(&p, text).unwrap();
            let one = ask(&p, Format::Csv, "SELECT * FROM data").unwrap();
            assert_eq!((&one.rows[..], one.above, one.mixed_ends), (&[["Ada", "40"].map(String::from).to_vec(), ["Bo", "2"].map(String::from).to_vec()][..], above, false), "{text:?}");
            let (_, rows, said) = crate::preview::tables::header(&p);
            assert!(rows == 2 && !said.is_empty(), "the preview does the same: {text:?}");
            for odd in 0..text.matches('\n').count() {
                let mut n = 0;
                let both: String = text.split_inclusive('\n').map(|l| { n += 1; if n == odd + 1 { l.replace('\n', "\r\n") } else { l.into() } }).collect();
                std::fs::write(&p, &both).unwrap();
                let got = ask(&p, Format::Csv, "SELECT * FROM data").unwrap_or_else(|e| panic!("{both:?}: {e}"));
                assert_eq!((got.columns, got.rows, got.above), (one.columns.clone(), one.rows.clone(), above), "{both:?}");
            }
        }
        std::fs::write(&p, "\"Sales\n2026\"\nname,n\r\nAda,40\nBo,2\n").unwrap();
        assert!(ask(&p, Format::Csv, "SELECT * FROM data").is_err());
        std::fs::remove_dir_all(d).unwrap();
    }

    /// Whether the first row is a header, and what the columns are called, as DuckDB has it for the
    /// same file with one kind of line end; the values too, an id beside a decimal as text.
    #[test]
    fn mixed_line_ends_keep_the_columns_duckdb_gives() {
        let d = dir("ends-names");
        let p = d.join("t.csv");
        let read = |text: &str| {
            std::fs::write(&p, text).unwrap();
            ask(&p, Format::Csv, "SELECT * FROM data").unwrap()
        };
        for text in [
            "1,2\n3,4\n5,6\n",
            "x,2\ny,3\nz,4\n",
            "1,\n2,3\n4,5\n",
            "2026-01-01,x\n2026-01-02,y\n2026-01-03,z\n",
            "002,5\n001,6\n003,7\n",
            ",A\n0,1\n1,2\n",
            ",A\n0,x\n1,y\n",
            ",\n1,2\n3,4\n",
            " a ,a,A\n1,2,3\n4,5,6\n",
            "a,a_1,a\n1,2,3\n4,5,6\n",
            "column1,\n1,2\n3,4\n",
            "a,a\nb,c\nd,e\n",
            "\"say \"\"hi\"\"\";b\n1;\"2, 3\"\n4;\"5\"\n",
            "2.5\n1\n30\n",
            "true,,7\n,1.5,7\n,2,12\n",
            "abc\n1\n2\n",
            "\n\nx\ny\n\nz\n",
            "\na,b\n1,2\n",
            ",b,c,d,e,f,g,h,i,j,k\n1,2,3,4,5,6,7,8,9,10,11\n1,2,3,4,5,6,7,8,9,10,11\n",
        ] {
            let (one, both) = (read(text), read(&text.replacen('\n', "\r\n", 1)));
            assert!(both.mixed_ends && !one.mixed_ends, "{text:?}");
            assert_eq!((both.columns, both.rows), (one.columns, one.rows), "{text:?}");
        }
        // Values DuckDB gives a type to (an id there loses its last digit) and Coxswain leaves as text.
        for text in [
            "31/12/2026,rent\n01/01/2027,food\n02/01/2027,gas\n",
            "09:00,open\n10:00,closed\n11:00,lunch\n",
            "0x1F,a\n0x1E,b\n0x2A,c\n",
            "9007199254740993,a\n1.5,b\n2.5,c\n",
            "2026-01-01T00:00:00Z,a\n2026-01-02T00:00:00Z,b\n2026-01-03T00:00:00Z,c\n",
        ] {
            let (one, both) = (read(text), read(&text.replacen('\n', "\r\n", 1)));
            assert!(both.mixed_ends && !one.mixed_ends, "{text:?}");
            assert_eq!((both.columns, both.rows.len()), (one.columns, one.rows.len()), "{text:?}");
        }
        std::fs::write(&p, "id\r\n9007199254740993\n1.5\n").unwrap();
        assert_eq!(ask(&p, Format::Csv, "SELECT id FROM data").unwrap().rows, [["9007199254740993"], ["1.5"]]);
        std::fs::remove_dir_all(d).unwrap();
    }

    /// A file another program writes to after its columns were looked at: an error, not a row
    /// without its last field or a number rounded to its column's type.
    #[test]
    fn a_mixed_file_that_changes_while_it_is_read_is_refused() {
        let d = dir("ends-changed");
        let p = d.join("t.csv");
        // More rows than DuckDB looks at, so it finds the two columns still.
        let text = format!("a,b\r\n{}", "1,2\n".repeat(30_000));
        for (late, ok) in [("3,4\n", true), ("3,4,5\n", false), ("3\n", false), ("3,2.5\n", false), ("3,x\n", false), ("3,2026-01-02\n", false)] {
            std::fs::write(&p, &text).unwrap();
            let clean = ends::mixed(&p).unwrap();
            std::fs::write(&p, format!("{text}{late}")).unwrap();
            let got = duck_read(&p, Format::Csv, "SELECT count(*), sum(b) FROM data", true, Some(&clean));
            match got {
                Ok(a) => assert!(ok && a.rows == [["30001", "60004"]], "{late:?}: {:?}", a.rows),
                Err(Refusal::Duck(e)) => assert!(!ok && e.contains("changed meanwhile"), "{late:?}: {e}"),
                Err(_) => panic!("{late:?}"),
            }
        }
        // Every row wider: the columns are no longer those found.
        std::fs::write(&p, &text).unwrap();
        let clean = ends::mixed(&p).unwrap();
        std::fs::write(&p, text.replace("1,2", "1,2,3").replace("a,b", "a,b,c")).unwrap();
        assert!(duck_read(&p, Format::Csv, "SELECT * FROM data", true, Some(&clean)).is_err());
        std::fs::remove_dir_all(d).unwrap();
    }

    /// That reading against the preview's own reader, over small files made at random: the
    /// same names and rows, whatever is quoted, empty or alone in its column.
    #[test]
    fn mixed_line_ends_give_the_previews_rows() {
        let d = dir("ends-random");
        let p = d.join("t.csv");
        let mut seed = 7u64;
        let mut pick = |n: usize| {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (seed >> 33) as usize % n
        };
        const FIELDS: [&str; 14] = ["a", "b c", "\"a\"", "\"a,b\"", "\"a\nb\"", "\"a\r\nb\"", "\"\"", "", "\"x\"\"y\"", "#a", " a ", "'a", "a\\", ";;"];
        let mut read = 0;
        for _ in 0..80 {
            let width = 1 + pick(3);
            let mut text: String = (0..width).map(|i| format!("h{i}")).collect::<Vec<_>>().join(",") + ["\n", "\r\n"][pick(2)];
            for _ in 0..1 + pick(6) {
                text += &((0..width).map(|_| FIELDS[pick(FIELDS.len())]).collect::<Vec<_>>().join(",") + ["\n", "\r\n"][pick(2)]);
                text += ["", "", "", "", "", "", "\n", "\r\n"][pick(8)];
            }
            std::fs::write(&p, &text).unwrap();
            let Some(clean) = ends::mixed(&p) else { continue };
            let mut r = text.as_bytes();
            let (mut want, mut cells) = (vec![], vec![]);
            while crate::preview::tables::record(&mut r, b',', Some(&mut cells), None).unwrap() > 0 {
                want.push(cells.iter().map(|c| cell(&String::from_utf8_lossy(c))).collect::<Vec<_>>());
            }
            // An empty line is a row only where there is one column.
            want.retain(|w| w.len() == width);
            let got = match duck_read(&p, Format::Csv, "SELECT * FROM data", true, Some(&clean)) {
                // DuckDB would part the columns at a `;;`, and the file stays refused.
                Err(Refusal::Duck(e)) if e == ends::UNSURE => continue,
                got => got.unwrap(),
            };
            read += 1;
            assert_eq!(got.columns, want.remove(0), "{text:?}");
            assert_eq!(got.rows, want, "{text:?}");
        }
        assert!(read > 40, "{read} of the files have both ends");
        std::fs::remove_dir_all(d).unwrap();
    }
}

/// SQL over a SQLite database, by SQLite: every build has it.
mod with_sqlite {
    use super::*;
    use std::time::Instant;

    fn db(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("coxswain-sqlite-sql-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let p = d.join("shop.db");
        let c = rusqlite::Connection::open(&p).unwrap();
        c.execute_batch(
            "CREATE TABLE items(id INTEGER PRIMARY KEY, name TEXT, price REAL, pic BLOB);
             INSERT INTO items(name, price, pic) VALUES ('tea', 2.5, x'010203'), ('jam', NULL, NULL), ('bread', 3, NULL);
             CREATE TABLE \"we\"\"ird\"(a); INSERT INTO \"we\"\"ird\" VALUES (1);
             CREATE VIEW cheap AS SELECT name FROM items WHERE price < 3;",
        )
        .unwrap();
        p
    }

    fn ask(path: &Path, sql: &str) -> Result<Answer, String> {
        let q = Query::start(path, Format::Sqlite, sql);
        let until = Instant::now() + crate::test_limit(Duration::from_secs(60));
        loop {
            if let Some(got) = q.done() {
                return got;
            }
            assert!(Instant::now() < until, "the query ends");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    #[test]
    fn a_query_over_a_database_answers() {
        let p = db("answer");
        let a = ask(&p, "SELECT name, price, pic FROM items ORDER BY id;").unwrap();
        assert_eq!(a.columns, ["name", "price", "pic"]);
        assert_eq!(a.rows, [["tea", "2.5", "<3 bytes>"], ["jam", "", ""], ["bread", "3.0", ""]]);
        assert_eq!(ask(&p, "SELECT * FROM cheap").unwrap().rows, [["tea"]], "a view");
        assert_eq!(ask(&p, r#"SELECT a FROM "we""ird""#).unwrap().rows, [["1"]]);
        assert_eq!(ask(&p, &first("we\"ird")).unwrap().rows, [["1"]], "the first query names its table quoted");
        assert_eq!(ask(&p, "WITH RECURSIVE c(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM c LIMIT 5) SELECT sum(x) FROM c").unwrap().rows, [["15"]]);
        assert_eq!(ask(&p, "PRAGMA table_info(items)").unwrap().rows.len(), 4, "a pragma that reads the schema");
        assert_eq!(ask(&p, "SELECT name FROM pragma_table_info('items') ORDER BY cid LIMIT 1").unwrap().rows, [["id"]]);
        assert_eq!(ask(&p, "SELECT name FROM sqlite_schema WHERE type = 'view'").unwrap().rows, [["cheap"]]);
        let long = ask(&p, "SELECT replace(hex(zeroblob(1000)), '00', 'xy')").unwrap();
        assert_eq!(long.rows[0][0].chars().count(), CELL, "a long value cut");
        let a = ask(&p, &format!("WITH RECURSIVE c(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM c LIMIT {}) SELECT x FROM c", MOST_ROWS + 5)).unwrap();
        assert!(a.cut && a.rows.len() == MOST_ROWS, "a large answer cut");
        assert!(ask(&p, "SELECT nothing FROM items").unwrap_err().contains("nothing"));
        assert_eq!(ask(&p, "SELECT 1e300, 0.00001, -2.0").unwrap().rows, [["1.0e+300", "1.0e-05", "-2.0"]], "reals as SQLite writes them");
        assert_eq!(ask(&p, "SELECT 1; -- a note").unwrap().rows, [["1"]], "a comment after the statement");
        assert_eq!(ask(&p, "SELECT * FROM pragma_module_list").unwrap_err(), crate::t!("sql.only_select"));
        std::fs::remove_dir_all(p.parent().unwrap()).unwrap();
    }

    #[test]
    fn a_query_over_a_database_only_reads_it() {
        let p = db("reads");
        let before = std::fs::read(&p).unwrap();
        let other = p.with_file_name("other.db");
        let into = p.with_file_name("copy.db");
        let lit = |q: &Path| literal(&q.to_string_lossy());
        assert_eq!(ask(&p, "SELECT 1; SELECT 2").unwrap_err(), crate::t!("sql.one_statement"));
        assert_eq!(ask(&p, " ; ").unwrap_err(), crate::t!("sql.one_statement"));
        for sql in [
            "INSERT INTO items(name) VALUES ('x')".to_string(),
            "DELETE FROM items".to_string(),
            "UPDATE items SET price = 0".to_string(),
            "CREATE TEMP TABLE t(a)".to_string(),
            "CREATE TEMP VIEW v AS SELECT 1".to_string(),
            "DROP TABLE items".to_string(),
            format!("ATTACH {} AS o", lit(&other)),
            "DETACH main".to_string(),
            format!("VACUUM INTO {}", lit(&into)),
            "VACUUM".to_string(),
            "PRAGMA journal_mode = DELETE".to_string(),
            "PRAGMA query_only = OFF".to_string(),
            "PRAGMA writable_schema = ON".to_string(),
            "BEGIN".to_string(),
            "SAVEPOINT a".to_string(),
            "ANALYZE".to_string(),
            "REINDEX".to_string(),
            "SELECT load_extension('x')".to_string(),
            format!("SELECT * FROM items, (SELECT 1) WHERE 1 IN (SELECT 1 FROM pragma_function_list) AND {} IS NOT NULL", lit(&other)),
        ] {
            assert!(ask(&p, &sql).is_err(), "refused: {sql}");
        }
        assert_eq!(ask(&p, "DELETE FROM items").unwrap_err(), crate::t!("sql.only_select"));
        assert_eq!(ask(&p, &format!("ATTACH {} AS o", lit(&other))).unwrap_err(), crate::t!("sql.only_select"));
        assert!(!other.exists() && !into.exists(), "no file made");
        assert_eq!(std::fs::read(&p).unwrap(), before, "the database as it was");
        let names: Vec<_> = std::fs::read_dir(p.parent().unwrap()).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(names, ["shop.db"], "no journal or log beside it");
        // A file that is no database is an error, not a crash.
        let junk = p.with_file_name("junk.db");
        std::fs::write(&junk, b"not a database at all, just some words that run on for a while").unwrap();
        assert!(ask(&junk, "SELECT 1 FROM sqlite_schema").is_err());
        std::fs::remove_dir_all(p.parent().unwrap()).unwrap();
    }
}
