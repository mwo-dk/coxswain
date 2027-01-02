//! Tables on the preview blocks (#1355): a SQLite database, a dBase table, a Parquet file, and
//! CSV or TSV text. Each table is a `table` block of its own in `tabs`, its rows fetched by
//! range, sorted by a column and filtered by a query; a `fields` block gives the columns' types.
//!
//! Every row can be reached without reading the file again: a thread counts the rows once
//! (as today's preview counted a database's tables, and the viewer a text file's lines) and keeps
//! where every [`CHECK`]th row starts (a byte offset, a rowid, a record number), so a range
//! is read from the mark before it. Until the count is done a table's count is "at least" and
//! the view is busy.

use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::sql::{CELL, cell, literal};

use super::{
    Arena, Block, Button, Count, Error, Event, Files, Got, Kind, Next, Offer, Preview, Role, Source, Span, Want,
};

/// The buttons of SQL over the file: ask for a query and run it, and stop the one running.
const SQL: &str = "sql";
const SQL_STOP: &str = "sql_stop";

/// Every this many rows a table keeps where the next starts.
const CHECK: u64 = 256;
/// How long one query of the session may run (today's preview gave a whole database as long),
/// and one sort or filter in all.
const QUERY: Duration = Duration::from_millis(2500);
const ORDER: Duration = Duration::from_secs(20);
/// How long the counting thread may count one table; past it the count stays "at least".
const COUNTING: Duration = Duration::from_secs(120);
/// CSV: bytes kept of a field (the rest is passed over and the cell shown cut), fields kept of
/// a record, and the longest record: past it an open quote is taken as closed, so a stray
/// quote cannot swallow the rest of the file.
const MAX_FIELD: usize = 4096;
pub(crate) const MAX_FIELDS: usize = 4096;
/// CSV: the bytes kept of a line of its text.
const TEXT_LINE: usize = 64 << 10;
/// CSV: how much of the top is read for the lines above the table.
const TOP: u64 = 1 << 16;
/// The most tables of a database shown, each a tab.
const MAX_TABLES: usize = 1000;
const MAX_RECORD: u64 = if cfg!(test) { 1 << 16 } else { 64 << 20 };
/// SQLite: the bytes of cells a sort or filter of a table read by OFFSET (a view, a table without
/// rowid) keeps of the rows it shows, so a screen of them needs no query.
const KEPT: usize = if cfg!(test) { 1 << 16 } else { 64 << 20 };

#[cfg(test)]
thread_local! {
    /// The SQLite queries run on this thread, for the tests.
    static QUERIES: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Counts a SQLite query run for a screen or a sort (the tests count them).
fn queried() {
    #[cfg(test)]
    QUERIES.with(|q| q.set(q.get() + 1));
}

/// The formats read here, by `viewers` kind and ending.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Format {
    Sqlite,
    Dbf,
    Parquet,
    Csv,
    /// A workbook: Excel's `.xlsx`, `.xlsm`, `.xlsb`, `.xls`, or OpenDocument's `.ods`.
    Workbook,
}

impl Format {
    fn of(kind: &str, path: &Path) -> Option<Format> {
        let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
        match (kind, ext.as_str()) {
            ("sqlite", "dbf") => Some(Format::Dbf),
            ("sqlite", _) => Some(Format::Sqlite),
            ("parquet", _) => Some(Format::Parquet),
            ("sheet", "csv" | "tsv") => Some(Format::Csv),
            ("sheet", "xlsx" | "xlsm" | "xlsb" | "xls" | "ods") => Some(Format::Workbook),
            _ => None,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Format::Sqlite => "SQLite",
            Format::Dbf => "dBase",
            Format::Parquet => "Parquet",
            Format::Csv => "CSV",
            Format::Workbook => "Excel",
        }
    }
}

/// What the counting thread found of one table.
#[derive(Debug, Default)]
struct Index {
    rows: u64,
    /// Where every `CHECK`th row starts; empty when a row is found by its number (Parquet, a
    /// SQLite view).
    marks: Vec<u64>,
    done: bool,
    /// Counting stopped short (its time ran out, the database refused): the count stays
    /// "at least".
    cut: bool,
}

#[derive(Debug)]
struct Table {
    /// The name queries use.
    name: String,
    /// The tab's label: a view says it is one.
    label: String,
    columns: Vec<String>,
    /// The schema's lines: the table's `CREATE` statement, or its columns and their types.
    schema: Vec<String>,
    revision: u32,
    sorted: Option<(u32, bool)>,
    query: String,
    /// The rows shown, by number, when sorted or filtered.
    order: Option<Vec<u64>>,
    /// SQLite, a table read by OFFSET: the cells of `order`'s rows, in its order, read by the
    /// sort or filter when they fit in [`KEPT`].
    kept: Option<Vec<Vec<String>>>,
    /// SQLite: the name rows are found by (`rowid`, or `_rowid_` or `oid` when a column has
    /// that name); none for a view or a table without rowid, read by OFFSET.
    rowid: Option<&'static str>,
    /// A workbook's sheet: its first row's cells, the column names while that row is the
    /// header (a column with none keeps its letter).
    first_row: Vec<String>,
    /// The rows counted when `order` was made: a sort made while counting is made again
    /// once the count is done.
    ordered_from: u64,
}

/// What a session reads its rows with.
enum Data {
    /// One connection, shared with the counting thread, so the pages it read are in its cache.
    Sqlite(Arc<Mutex<Db>>),
    Dbf(std::fs::File, crate::dbf::Table),
    Parquet(parquet::file::metadata::ParquetMetaData, Arc<std::fs::File>),
    /// A workbook's sheets, read whole at open: each its cells (row, column, text) in order.
    Workbook(Vec<Vec<(u32, u32, String)>>),
    /// `start`: where the text starts, past a byte order mark. `heads`: the records before the
    /// first row, at `body`: the header, and the title or comments above it. `next`: the row the
    /// reader is at and its offset, so the next screen reads on.
    Csv { file: BufReader<super::Reader>, sep: u8, utf8: bool, start: u64, heads: u64, body: u64, next: Option<(u64, u64)> },
}

impl std::fmt::Debug for Data {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Data")
    }
}

/// SQL over the file (#1563, #1900): a Parquet or CSV file is the view `data` of a DuckDB opened
/// on it alone, a workbook's sheets DuckDB tables (the first also `data`), a database queried by
/// SQLite (`sql`). The answer is a tab of its own, kept in memory.
struct Sql {
    path: PathBuf,
    format: crate::sql::Format,
    /// The last query typed: the prompt starts with it.
    typed: String,
    running: Option<crate::sql::Query>,
    answer: Option<crate::sql::Answer>,
    /// The last query's error, shown in the tab in the answer's place.
    error: Option<String>,
    /// The answer's rows as shown, when sorted.
    order: Option<Vec<usize>>,
    sorted: Option<(u32, bool)>,
    /// Bumped with every answer and sort: the tab's and the table's revision.
    revision: u32,
}

impl std::fmt::Debug for Sql {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Sql")
    }
}

/// A session on a file of tables.
#[derive(Debug)]
pub struct Tables {
    format: Format,
    /// A workbook's first row is drawn as the header, as the desktop app's table did; the
    /// user can name the columns A, B, C instead (the choice in the view).
    header: bool,
    /// The format as the preview's title says it.
    title: &'static str,
    data: Data,
    tables: Vec<Table>,
    index: Arc<Mutex<Vec<Index>>>,
    /// The counts the last view gave, and whether counting goes on: a tick that finds them
    /// grown asks for the view again.
    seen: Vec<(Count, bool)>,
    stop: Arc<AtomicBool>,
    files: Files,
    /// What the last fetch got: rows, or hit numbers.
    rows: Vec<Vec<String>>,
    hits: Option<Vec<u64>>,
    /// CSV: lines of its text tab, the last fetched; and the lines its query found.
    lines: Option<Vec<String>>,
    text_hits: Vec<u64>,
    status: String,
    /// What the status says of the lines above a CSV's table, if any are left out.
    left_out: String,
    /// SQL over the file, in a build that runs it for its format.
    sql: Option<Sql>,
}

impl Drop for Tables {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

fn quoted(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

fn sqlite_value(v: rusqlite::types::ValueRef<'_>) -> String {
    use rusqlite::types::ValueRef;
    match v {
        ValueRef::Null => String::new(),
        ValueRef::Integer(v) => v.to_string(),
        ValueRef::Real(v) => v.to_string(),
        ValueRef::Text(v) => cell(&String::from_utf8_lossy(v)),
        ValueRef::Blob(v) => format!("<{} bytes>", v.len()),
    }
}

fn parquet_cells(file: &Arc<std::fs::File>, group: &parquet::file::metadata::RowGroupMetaData, rows: &[u64]) -> Result<Vec<Vec<String>>, Error> {
    use super::parquet_rows::{MOST, cells};
    let rows = cells(file, group, rows, CELL + 1, MOST).map_err(Error::Failed)?;
    Ok(rows.iter().map(|row| row.iter().map(|c| cell(c)).collect()).collect())
}

/// A database opened as any file from anywhere is (`wc::untrusted_sqlite`), whose queries stop
/// when the session ends or their time runs out.
struct Db {
    conn: rusqlite::Connection,
    until: Arc<Mutex<Instant>>,
}

impl Db {
    fn open(path: &Path, stop: Arc<AtomicBool>) -> Result<Db, Error> {
        let mut conn = crate::wc::untrusted_sqlite(path).ok_or_else(|| Error::Failed(crate::t!("preview.not_a_database")))?;
        let until = Arc::new(Mutex::new(Instant::now() + QUERY));
        let u = until.clone();
        conn.progress_handler(10_000, Some(move || stop.load(Ordering::Relaxed) || Instant::now() > *u.lock().unwrap_or_else(|e| e.into_inner())))
            .map_err(|e| Error::Failed(e.to_string()))?;
        // Room for a large table's pages: the count reads them all, a screen then reads none again.
        conn.execute_batch("PRAGMA cache_size = -65536").map_err(failed)?;
        Ok(Db { conn, until })
    }

    /// The conn, for a query that may run `budget` from now.
    fn arm(&self, budget: Duration) -> &rusqlite::Connection {
        *self.until.lock().unwrap_or_else(|e| e.into_inner()) = Instant::now() + budget;
        &self.conn
    }
}

/// A query's error as the user reads it: one stopped by its time, said so.
fn failed(e: rusqlite::Error) -> Error {
    match e.sqlite_error_code() {
        Some(rusqlite::ErrorCode::OperationInterrupted) => Error::Failed(crate::t!("oserr.timed_out")),
        _ => Error::Failed(e.to_string()),
    }
}

/// A CSV field as a cell shows it: a field cut while read ends in a zero byte and is shown cut.
fn csv_cell(bytes: &[u8], utf8: bool) -> String {
    match bytes.strip_suffix(&[0]) {
        Some(kept) => cell(&format!("{}…", crate::view::decode_line(kept, utf8))),
        None => cell(&crate::view::decode_line(bytes, utf8)),
    }
}

/// One record of CSV text from `r`: its length in bytes (0 at the end), and its fields into
/// `cells` when given, quotes taken off and `""` inside them made `"`. A line break inside
/// quotes stays in its field.
pub(crate) fn record(r: &mut impl BufRead, sep: u8, mut cells: Option<&mut Vec<Vec<u8>>>, mut raw: Option<&mut Vec<u8>>) -> std::io::Result<u64> {
    // `start`: at a field's start, the one place a quote opens one (a stray `5" disk` is text).
    // `closed`: a quote just closed, so a second one is a quote inside. `cut`: the field is
    // past what is kept; it ends with a zero byte, which no kept byte is.
    let (mut taken, mut quoted, mut closed, mut start, mut cut) = (0u64, false, false, true, false);
    let keeping = cells.is_some();
    let mut field = Vec::new();
    if let Some(c) = cells.as_deref_mut() {
        c.clear();
    }
    let end = |field: &mut Vec<u8>, cut: &mut bool, cells: &mut Option<&mut Vec<Vec<u8>>>| {
        if std::mem::take(cut) {
            field.push(0);
        }
        if let Some(c) = cells.as_deref_mut().filter(|c| c.len() < MAX_FIELDS) {
            c.push(std::mem::take(field));
        }
        field.clear();
    };
    let keep = |field: &mut Vec<u8>, cut: &mut bool, b: u8| {
        if keeping && !*cut {
            if field.len() < MAX_FIELD {
                field.push(if b == 0 { b' ' } else { b });
            } else {
                *cut = true;
            }
        }
    };
    loop {
        let buf = r.fill_buf()?;
        if buf.is_empty() {
            if taken > 0 {
                end(&mut field, &mut cut, &mut cells);
            }
            return Ok(taken);
        }
        let (mut used, mut done, mut cr) = (0, false, false);
        for &b in buf {
            used += 1;
            if taken + used as u64 > MAX_RECORD {
                if quoted {
                    // A quote open this long is a stray one: taken as closed, its field shown cut.
                    quoted = false;
                    cut = keeping;
                } else {
                    // A record this long ends here, its field shown cut: the byte starts the next.
                    used -= 1;
                    cut = keeping;
                    done = true;
                    break;
                }
            }
            if quoted {
                if b == b'"' {
                    (quoted, closed) = (false, true);
                } else {
                    keep(&mut field, &mut cut, b);
                }
                continue;
            }
            let (after_quote, at_start) = (std::mem::take(&mut closed), std::mem::replace(&mut start, false));
            match b {
                // `""` inside quotes: one quote, and still inside.
                b'"' if after_quote => {
                    quoted = true;
                    keep(&mut field, &mut cut, b'"');
                }
                b'"' if at_start => quoted = true,
                b'\n' => {
                    done = true;
                    break;
                }
                // A line ends at CR LF, LF, or a CR alone (old Mac text).
                b'\r' => {
                    (done, cr) = (true, true);
                    break;
                }
                _ if b == sep => {
                    end(&mut field, &mut cut, &mut cells);
                    start = true;
                }
                _ => keep(&mut field, &mut cut, b),
            }
        }
        if let Some(raw) = raw.as_deref_mut() {
            let room = TEXT_LINE.saturating_sub(raw.len());
            raw.extend_from_slice(&buf[..used.min(room)]);
        }
        r.consume(used);
        taken += used as u64;
        // CR LF, and the CR CR LF some programs write, end one line, not two.
        while cr && let Some(&next) = r.fill_buf()?.first() {
            if next != b'\r' && next != b'\n' {
                break;
            }
            r.consume(1);
            taken += 1;
            if let Some(raw) = raw.as_deref_mut().filter(|raw| raw.len() < TEXT_LINE) {
                raw.push(next);
            }
            cr = next == b'\r';
        }
        if done {
            end(&mut field, &mut cut, &mut cells);
            return Ok(taken);
        }
    }
}

/// The separator of CSV text, by its first line that is not blank: the one of comma, semicolon and
/// tab it holds most of (a semicolon where a comma is the decimal mark); a `.tsv` is tab.
pub(crate) fn separator(path: &Path, head: &[u8]) -> u8 {
    if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("tsv")) {
        return b'\t';
    }
    let line = head.split(|&b| b == b'\n' || b == b'\r').find(|l| !l.is_empty()).unwrap_or_default();
    b",;\t".iter().copied().max_by_key(|s| (line.iter().filter(|b| *b == s).count(), *s == b',')).unwrap_or(b',')
}

/// Whether the first line of CSV text has more fields than one by `sep`, and every record of `top`
/// (`whole`: all of the text) as many: then it is the header, whatever other separators it holds.
pub(crate) fn even(top: &[u8], sep: u8, whole: bool) -> bool {
    let (mut at, mut width, mut cells) = (0, None, vec![]);
    while let Ok(len @ 1..) = record(&mut &top[at..], sep, Some(&mut cells), None) {
        at += len as usize;
        // One cut off by the end of `top` says nothing.
        if at == top.len() && !whole && width.is_some() {
            break;
        }
        let blank = cells.len() == 1 && cells[0].is_empty();
        if !blank && *width.get_or_insert(cells.len()) != cells.len() {
            return false;
        }
    }
    width.is_some_and(|w| w > 1)
}

/// The title or comments above the table of a CSV whose text starts with `top` (`whole`: that is
/// all of it): their bytes, their records, and the table's separator. None unless the lines can be
/// nothing else, since a header or a row left out is worse than a title that stays: a first line
/// `sep=;`, blank lines, or lines that [`titles`] finds above a table by one separator and no other,
/// which the first line's own separator does not part evenly ([`even`]).
pub(crate) fn above(path: &Path, top: &[u8], whole: bool) -> Option<(usize, usize, u8)> {
    let seps: &[u8] = if separator(path, b"") == b'\t' { b"\t" } else { b",;\t" };
    let first = top.iter().position(|b| matches!(b, b'\r' | b'\n')).unwrap_or(top.len());
    // Excel's line names the separator; what is under it may still be a title.
    if let [rest @ .., sep] = &top[..first]
        && rest.eq_ignore_ascii_case(b"sep=")
        && seps.contains(sep)
    {
        let (mut bytes, mut records) = (record(&mut &top[..], *sep, None, None).ok()? as usize, 1);
        if let Some((more, n)) = titles(&top[bytes..], *sep, whole) {
            return Some((bytes + more, records + n, *sep));
        }
        // No header is blank.
        while matches!(top.get(bytes)?, b'\r' | b'\n') {
            bytes += record(&mut &top[bytes..], *sep, None, None).ok()? as usize;
            records += 1;
        }
        return Some((bytes, records, *sep));
    }
    // A `#` line may be a comment as wide as the table.
    let hash = top.iter().find(|b| !matches!(b, b'\r' | b'\n')) == Some(&b'#');
    if hash || !even(top, separator(path, top), whole) {
        let mut found = seps.iter().filter_map(|&sep| titles(top, sep, whole).map(|(bytes, records)| (bytes, records, sep)));
        if let Some(one) = found.next().filter(|_| found.next().is_none()) {
            return Some(one);
        }
    }
    // No header is blank: the first line with text is it, and names the separator.
    let (mut bytes, mut records) = (0, 0);
    while matches!(top.get(bytes)?, b'\r' | b'\n') {
        bytes += record(&mut &top[bytes..], b',', None, None).ok()? as usize;
        records += 1;
    }
    (records > 0).then(|| (bytes, records, separator(path, &top[bytes..])))
}

/// The bytes and the records of `top` above a table with this separator, when they are surely a
/// title or comments: each blank, of one field, or a `#` line that is no header ([`comment`]); and
/// under them a table that is surely one: every record as wide, no fewer rows than title lines and two at
/// least, every name in its header starting with a letter, and over a column of numbers. A file of
/// one column whose texts hold commas is none of that.
fn titles(top: &[u8], sep: u8, whole: bool) -> Option<(usize, usize)> {
    // Each record's fields, and where it ends; one cut off by the end of `top` says nothing.
    let (mut records, mut at) = (vec![], 0);
    let mut cells = vec![];
    while let Ok(len @ 1..) = record(&mut &top[at..], sep, Some(&mut cells), None) {
        let from = at;
        at += len as usize;
        if at == top.len() && !whole {
            break;
        }
        let blank = top[from..at].iter().all(|b| matches!(b, b'\r' | b'\n'));
        records.push((at, blank, top[from..at].starts_with(b"#"), std::mem::take(&mut cells)));
    }
    let width = records.iter().rev().find(|r| !r.1)?.3.len();
    let wide = |at: usize| records.get(at).map_or(0, |r| if r.2 { 0 } else { r.3.len() });
    // The first plain line below (blank ones and titles of one field aside), looked for once for all the `#` lines above it.
    let mut below = (0, false);
    let n = (0..records.len()).find(|&at| {
        let (_, blank, hash, r) = &records[at];
        if *hash && below.0 <= at {
            let plain = (at + 1..records.len()).find(|&i| !records[i].1 && !records[i].2 && records[i].3.len() > 1);
            below = plain.map_or((records.len(), false), |i| (i, names(&records[i].3, width)));
        }
        !(*blank || r.len() == 1 || *hash && comment(&r[0], r.len(), width, wide(at + 1), below.1))
    })?;
    let named = records[..n].iter().filter(|(_, blank, hash, _)| !blank && !hash).count();
    let mut table = records[n..].iter().filter(|r| !r.1).map(|r| &r.3);
    let header = table.next()?;
    let rows: Vec<_> = table.collect();
    let letter = |c: &Vec<u8>| String::from_utf8_lossy(c).chars().next().is_some_and(char::is_alphabetic);
    // A blank after a comma is a sentence's.
    let text = |r: &[Vec<u8>]| sep == b',' && r[1..].iter().any(|c| c.starts_with(b" "));
    let number = |c: &[u8]| c.iter().any(u8::is_ascii_digit) && c.iter().all(|b| b.is_ascii_digit() || b" +-.,:/%".contains(b));
    let sure = n > 0
        && rows.len() >= named.max(2)
        && header.iter().all(letter)
        && !text(header)
        && rows.iter().all(|r| r.len() == header.len() && !text(r))
        && (0..header.len()).any(|c| rows.iter().all(|r| number(&r[c])));
    sure.then(|| (records[n - 1].0, n))
}

/// Whether a `#` line of `n` fields above a table `width` wide may be a comment: its first field is
/// given, the fields of the plain line right under it, and whether the first plain line below it
/// [`names`] the columns. `# ` and `##` start a comment; but as wide as the table and right above a
/// line as wide, it may be the header. One wider than the table may be a header over short rows too:
/// the table under it tells ([`titles`]). `#id` is a name, unless another line names the columns
/// (`#version: 2, build 7` over `id,name,qty`).
pub(crate) fn comment(first: &[u8], n: usize, width: usize, under: usize, named: bool) -> bool {
    if matches!(first, [b'#', b' ' | b'#', ..]) { n != width || under != n } else { n != width && named }
}

/// Whether a line of these fields looks like the header of a table `width` wide: as wide, and every
/// field starts with a letter.
pub(crate) fn names(cells: &[Vec<u8>], width: usize) -> bool {
    cells.len() == width && cells.iter().all(|c| String::from_utf8_lossy(c).trim_start().starts_with(char::is_alphabetic))
}

/// The columns of a CSV as the preview names them, its rows, and what it says of the lines above.
#[cfg(test)]
pub(crate) fn header(path: &Path) -> (Vec<String>, usize, String) {
    let s = Tables::start(Files::path(path), "sheet").unwrap();
    let until = Instant::now() + crate::test_limit(Duration::from_secs(10));
    let rows = loop {
        if let (Count::Exact(rows), false) = s.count_of(0) {
            break rows;
        }
        assert!(Instant::now() < until, "the count ends");
        std::thread::sleep(Duration::from_millis(2));
    };
    (s.tables[0].columns.clone(), rows as usize, s.left_out.clone())
}

impl Tables {
    /// Whether this session shows a file of `kind` in `app`: the formats read here, their module
    /// on.
    pub fn reads(kind: &str, path: &Path) -> bool {
        Format::of(kind, path).is_some() && crate::modules::off_for(kind).is_none()
    }

    fn path(files: &Files) -> Result<PathBuf, Error> {
        match files.source(0) {
            Some(Source::Path(p)) => Ok(p),
            _ => Err(Error::Failed("no file".into())),
        }
    }

    fn start(files: Files, kind: &str) -> Result<Tables, Error> {
        let path = Tables::path(&files)?;
        let format = Format::of(kind, &path).ok_or_else(|| Error::Failed(kind.into()))?;
        let table = |name: String, columns: Vec<String>, schema: Vec<String>, rowid: Option<&'static str>| Table { label: name.clone(), name, columns, schema, revision: 0, sorted: None, query: String::new(), order: None, kept: None, rowid, ordered_from: 0, first_row: vec![] };
        let mut index: Vec<Index> = vec![];
        let stop = Arc::new(AtomicBool::new(false));
        // The lines above a CSV's table, which the status line says.
        let mut left_out = String::new();
        let (data, tables) = match format {
            Format::Sqlite => {
                let db = Db::open(&path, stop.clone())?;
                let conn = db.arm(QUERY);
                let listed: Vec<(String, String, String)> = conn
                    .prepare("SELECT name, type, coalesce(sql, '') FROM sqlite_master WHERE type IN ('table', 'view') AND name NOT LIKE 'sqlite_%' ORDER BY type, name")
                    .and_then(|mut q| q.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect())
                    .map_err(failed)?;
                // Coxswain's own search store is shown by what it holds (`disk::describe`), as
                // today: told by its tables, which this list read already.
                const STORE: [&str; 7] = ["files", "text", "chunks", "meta", "hashes", "skipped", "roots"];
                if STORE.iter().all(|t| listed.iter().any(|(n, k, _)| n == t && k == "table")) {
                    return Err(Error::Failed("the search store".into()));
                }
                let mut tables = vec![];
                for (name, kind, sql) in listed.into_iter().take(MAX_TABLES) {
                    let mut columns = vec![];
                    if let Ok(mut q) = conn.prepare(&format!("SELECT name FROM pragma_table_info({})", literal(&name))) {
                        let _ = q.query_map([], |r| r.get::<_, String>(0)).map(|it| columns.extend(it.flatten()));
                    }
                    // Its statement as written, as today's preview showed it.
                    let types = sql.lines().map(|l| l.chars().map(|c| if c.is_control() { ' ' } else { c }).collect()).collect();
                    // A table has a rowid unless it says WITHOUT ROWID; a view has none. A column
                    // may take one of its names, never all three.
                    let free = ["rowid", "_rowid_", "oid"].into_iter().find(|a| !columns.iter().any(|c: &String| c.eq_ignore_ascii_case(a)));
                    let rowid = free.filter(|a| kind == "table" && conn.prepare(&format!("SELECT {a} FROM {} LIMIT 0", quoted(&name))).is_ok());
                    let label = if kind == "view" { crate::t!("preview.view", "name" => name) } else { name.clone() };
                    tables.push(Table { label, ..table(name, columns, types, rowid) });
                    index.push(Index::default());
                }
                (Data::Sqlite(Arc::new(Mutex::new(db))), tables)
            }
            Format::Dbf => {
                let (f, t) = crate::dbf::open(&path).ok_or_else(|| Error::Failed(crate::t!("dbf.not_a_table")))?;
                let name = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
                let columns = t.fields.iter().map(|f| f.name.clone()).collect();
                let types = t.fields.iter().map(|f| if f.decimals > 0 { format!("{} {}({},{})", f.name, f.kind, f.len, f.decimals) } else { format!("{} {}({})", f.name, f.kind, f.len) }).collect();
                index.push(Index::default());
                (Data::Dbf(f, t), vec![table(name, columns, types, None)])
            }
            Format::Parquet => {
                let file = Arc::new(std::fs::File::open(&path)?);
                let all = super::parquet_rows::open(&file).map_err(Error::Failed)?;
                let meta = all.file_metadata();
                // A row gives the top-level fields: a nested one is one column.
                let fields = meta.schema_descr().root_schema().get_fields();
                let columns = fields.iter().map(|f| f.name().to_string()).collect();
                // The schema as today's: every leaf column's path and type, nested ones too.
                let types = meta.schema_descr().columns().iter().map(|c| format!("{} {}", c.path().string(), c.physical_type())).collect();
                index.push(Index { rows: meta.num_rows().max(0) as u64, done: true, ..Index::default() });
                let name = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
                (Data::Parquet(all, file), vec![table(name, columns, types, None)])
            }
            Format::Workbook => {
                // shortcut: a workbook is read whole at open, as today's preview read it (cell
                // text up to `Grid::BYTES`); read by range when one is too large for that.
                let grid = crate::extract::sheet::grid(&path).ok_or_else(|| Error::Failed("not a workbook".into()))?;
                files.work().made(grid.sheets.iter().map(|s| s.cells.len() as u64).sum());
                let (mut sheets, mut tables) = (vec![], vec![]);
                for (i, mut g) in grid.sheets.into_iter().enumerate() {
                    g.cells.sort_unstable_by_key(|c| (c.0, c.1));
                    let rows = g.cells.last().map_or(0, |c| u64::from(c.0) + 1);
                    let width = g.cells.iter().map(|c| c.1 + 1).max().unwrap_or(0).min(MAX_FIELDS as u32);
                    let name = if g.name.is_empty() { format!("{} {}", crate::t!("preview.sheet"), i + 1) } else { g.name };
                    // Columns as a spreadsheet names them: A, B, … Z, AA.
                    let columns: Vec<String> = (0..width).map(letters).collect();
                    let mut first_row = columns.clone();
                    for (_, c, text) in g.cells.iter().take_while(|c| c.0 == 0).filter(|c| c.1 < width) {
                        first_row[*c as usize] = cell(text);
                    }
                    tables.push(Table { first_row, ..table(name, columns, vec![], None) });
                    index.push(Index { rows, done: true, ..Index::default() });
                    sheets.push(g.cells);
                }
                (Data::Workbook(sheets), tables)
            }
            Format::Csv => {
                let mut file = BufReader::new(files.open(0)?);
                let head = file.fill_buf()?.to_vec();
                let mut sep = separator(&path, &head);
                let utf8 = crate::view::is_utf8(&head);
                // A byte order mark is no part of the first column's name.
                let mut start = 0;
                if head.starts_with(&[0xef, 0xbb, 0xbf]) {
                    start = 3;
                    file.consume(3);
                }
                let mut names = vec![];
                let mut body = start + record(&mut file, sep, Some(&mut names), None)?;
                let mut heads = 1;
                // One field, Excel's `sep=;`, a `#`, or lines its separator does not part as it parts
                // the first: maybe a title or comments above the table.
                let text = &head[start as usize..];
                let whole = files.size(0)? == head.len() as u64;
                if names.len() == 1 || !even(text, sep, whole) || text.starts_with(b"#") || text.get(..4).is_some_and(|t| t.eq_ignore_ascii_case(b"sep=")) {
                    let mut top = vec![];
                    file.seek(SeekFrom::Start(start))?;
                    file.by_ref().take(TOP).read_to_end(&mut top)?;
                    if let Some((bytes, records, by)) = above(&path, &top, (top.len() as u64) < TOP) {
                        file.seek(SeekFrom::Start(start + bytes as u64))?;
                        sep = by;
                        body = start + bytes as u64 + record(&mut file, sep, Some(&mut names), None)?;
                        heads += records as u64;
                        let lines = top[..bytes].split(|b| matches!(b, b'\r' | b'\n')).filter(|l| !l.is_empty()).count();
                        if lines > 0 {
                            left_out = crate::t!("sql.above", "lines" => lines);
                        }
                    } else {
                        file.seek(SeekFrom::Start(body))?;
                    }
                }
                let columns = names.iter().map(|n| csv_cell(n, utf8)).collect();
                index.push(Index::default());
                let name = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
                (Data::Csv { file, sep, utf8, start, heads, body, next: Some((0, body)) }, vec![table(name, columns, vec![], None)])
            }
        };
        let ods = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("ods"));
        let mut s = Tables {
            format,
            header: format == Format::Workbook,
            title: if ods { "OpenDocument" } else { format.name() },
            data,
            seen: vec![],
            tables,
            index: Arc::new(Mutex::new(index)),
            stop,
            files,
            rows: vec![],
            hits: None,
            lines: None,
            text_hits: vec![],
            status: left_out.clone(),
            left_out,
            sql: None,
        };
        let sql_format = match format {
            Format::Parquet => Some(crate::sql::Format::Parquet),
            Format::Csv => Some(crate::sql::Format::Csv),
            Format::Sqlite => Some(crate::sql::Format::Sqlite),
            // Its header as the preview's choice is when the query runs (`event`).
            Format::Workbook => Some(crate::sql::Format::Workbook { header: true }),
            Format::Dbf => None,
        };
        if sql_format.is_some_and(|f| !f.runs()) {
            crate::sql::MISSING.store(true, Ordering::Relaxed);
        }
        if let Some(format) = sql_format.filter(|f| f.runs()) {
            // A database's first query reads its first table; the others' the view `data`.
            let typed = match (format, s.tables.first()) {
                (crate::sql::Format::Sqlite, Some(t)) => crate::sql::first(&t.name),
                (crate::sql::Format::Sqlite, None) => "SELECT * FROM sqlite_schema".to_string(),
                _ => crate::sql::FIRST.to_string(),
            };
            s.sql = Some(Sql { path: path.clone(), format, typed, running: None, answer: None, error: None, order: None, sorted: None, revision: 0 });
        }
        s.seen = (0..s.tables.len()).map(|t| s.count_of(t)).collect();
        // Opened as unchanging, a database leaves out what its write-ahead log holds.
        let wal = PathBuf::from(format!("{}-wal", path.display()));
        if format == Format::Sqlite && std::fs::metadata(wal).is_ok_and(|m| m.len() > 0) {
            s.status = crate::t!("preview.sqlite_wal");
        }
        s.count(path);
        Ok(s)
    }

    /// Counts every table's rows on a thread of its own, keeping the marks.
    fn count(&self, path: PathBuf) {
        let (index, stop, work) = (self.index.clone(), self.stop.clone(), self.files.work().clone());
        let names: Vec<(String, Option<&'static str>)> = self.tables.iter().map(|t| (t.name.clone(), t.rowid)).collect();
        let set = move |t: usize, rows: u64, mark: Option<u64>, done: bool, cut: bool| {
            let mut i = index.lock().unwrap_or_else(|e| e.into_inner());
            let x = &mut i[t];
            if let Some(m) = mark {
                x.marks.push(m);
            }
            x.rows = rows;
            x.done = done;
            x.cut = cut;
        };
        let csv = match &self.data {
            Data::Csv { sep, body, .. } => Some((*sep, *body)),
            _ => None,
        };
        let shared = match &self.data {
            Data::Sqlite(db) => Some(db.clone()),
            _ => None,
        };
        let (format, files) = (self.format, self.files.clone());
        std::thread::spawn(move || {
            let alive = || !stop.load(Ordering::Relaxed);
            match format {
                Format::Parquet | Format::Workbook => {}
                Format::Sqlite => {
                    let Some(db) = shared else { return };
                    let lock = || db.lock().unwrap_or_else(|e| e.into_inner());
                    for (t, (name, rowid)) in names.iter().enumerate() {
                        let (mut n, mut cut) = (0u64, false);
                        let until = Instant::now() + COUNTING;
                        if let Some(id) = rowid {
                            // In batches, the connection free between them for the screen's rows;
                            // the first from the start (a rowid may be i64::MIN).
                            // Two statements: an `OR` in one would keep SQLite from seeking by rowid,
                            // and every batch would read the table from its start.
                            let batch = CHECK * 64;
                            let (from_start, on) = (format!("SELECT {id} FROM {} ORDER BY {id} LIMIT {batch}", quoted(name)), format!("SELECT {id} FROM {} WHERE {id} > ?1 ORDER BY {id} LIMIT {batch}", quoted(name)));
                            let (mut last, mut first) = (i64::MIN, true);
                            loop {
                                if !alive() {
                                    return;
                                }
                                if Instant::now() > until {
                                    cut = true;
                                    break;
                                }
                                let got: Result<Vec<i64>, _> = {
                                    let db = lock();
                                    if first {
                                        db.arm(QUERY).prepare_cached(&from_start).and_then(|mut q| q.query_map([], |r| r.get(0))?.collect())
                                    } else {
                                        db.arm(QUERY).prepare_cached(&on).and_then(|mut q| q.query_map([last], |r| r.get(0))?.collect())
                                    }
                                };
                                let Ok(got) = got else {
                                    cut = true;
                                    break;
                                };
                                for (i, id) in got.iter().enumerate() {
                                    if (n + i as u64).is_multiple_of(CHECK) {
                                        set(t, n + i as u64, Some(*id as u64), false, false);
                                    }
                                }
                                n += got.len() as u64;
                                set(t, n, None, false, false);
                                match got.last() {
                                    Some(&id) if got.len() as u64 == CHECK * 64 => (last, first) = (id, false),
                                    _ => break,
                                }
                            }
                        } else {
                            // A connection of its own: a view's count may take its whole time,
                            // and the screen must not wait for it.
                            let Ok(own) = Db::open(&path, stop.clone()) else { return };
                            match own.arm(COUNTING).query_row(&format!("SELECT count(*) FROM {}", quoted(name)), [], |r| r.get::<_, i64>(0)) {
                                Ok(c) => n = c.max(0) as u64,
                                Err(_) => cut = true,
                            }
                        }
                        if !alive() {
                            return;
                        }
                        work.made(n);
                        set(t, n, None, true, cut);
                    }
                }
                Format::Dbf => {
                    let Some((mut f, table)) = crate::dbf::open(&path) else { return };
                    let mut n = 0u64;
                    table.each_from(&mut f, 0, false, |at, _| {
                        if n.is_multiple_of(CHECK) {
                            set(0, n, Some(at), false, false);
                        }
                        n += 1;
                        alive()
                    });
                    work.made(n);
                    set(0, n, None, true, false);
                }
                Format::Csv => {
                    let Some((sep, body)) = csv else { return };
                    let Ok(mut r) = files.open(0) else { return };
                    let _ = r.seek(SeekFrom::Start(body));
                    let mut r = BufReader::with_capacity(1 << 16, r);
                    let (mut n, mut at) = (0u64, body);
                    while alive() {
                        let Ok(len) = record(&mut r, sep, None, None) else { break };
                        if len == 0 {
                            break;
                        }
                        if n.is_multiple_of(CHECK) {
                            set(0, n, Some(at), false, false);
                        }
                        at += len;
                        n += 1;
                        if n.is_multiple_of(CHECK * 64) {
                            set(0, n, None, false, false);
                        }
                    }
                    work.made(n);
                    set(0, n, None, true, false);
                }
            }
        });
    }

    /// Reads `take` rows of table `t` in the file's order from row `from` into `out`.
    fn read(&mut self, t: usize, from: u64, take: u64, out: &mut Vec<Vec<String>>) -> Result<(), Error> {
        let (mark, skip) = {
            let i = self.index.lock().unwrap_or_else(|e| e.into_inner());
            match i[t].marks.get((from / CHECK) as usize) {
                Some(&m) if !i[t].marks.is_empty() => (Some(m), from % CHECK),
                _ => (None, from),
            }
        };
        let want = out.len() + take as usize;
        let before = out.len();
        match &mut self.data {
            Data::Sqlite(db) => {
                let table = &self.tables[t];
                let name = quoted(&table.name);
                // From the mark's rowid, else (a view, a table without rowid) by OFFSET.
                let (sql, at) = match (mark, table.rowid) {
                    (Some(m), Some(id)) => (format!("SELECT * FROM {name} WHERE {id} >= ?1 ORDER BY {id} LIMIT ?2 OFFSET ?3"), m as i64),
                    _ => (format!("SELECT * FROM {name} WHERE ?1 = ?1 LIMIT ?2 OFFSET ?3"), 0),
                };
                let db = db.lock().unwrap_or_else(|e| e.into_inner());
                let mut q = db.arm(QUERY).prepare_cached(&sql).map_err(failed)?;
                let n = q.column_count();
                queried();
                let mut it = q.query(rusqlite::params![at, take as i64, skip as i64]).map_err(failed)?;
                while let Some(r) = it.next().map_err(failed)? {
                    out.push((0..n).map(|i| r.get_ref(i).map(sqlite_value).unwrap_or_default()).collect());
                }
            }
            Data::Dbf(f, table) => {
                let (start, mut skip) = (mark.unwrap_or(0), if mark.is_some() { skip } else { from });
                table.each_from(f, start, true, |_, row| {
                    if skip > 0 {
                        skip -= 1;
                    } else {
                        // A FoxPro text field may hold 65,535 bytes: cut as every other format's.
                        out.push(row.iter().map(|v| cell(v)).collect());
                    }
                    out.len() < want
                });
            }
            Data::Workbook(sheets) => {
                let cells = &sheets[t];
                let first = from.saturating_add(u64::from(self.header));
                for row in first..first.saturating_add(take) {
                    let Ok(row) = u32::try_from(row) else { break };
                    let a = cells.partition_point(|c| c.0 < row);
                    let b = cells.partition_point(|c| c.0 <= row);
                    if a == cells.len() && row > cells.last().map_or(0, |c| c.0) {
                        break;
                    }
                    let mut shown = vec![];
                    for (_, column, text) in &cells[a..b] {
                        let c = *column as usize;
                        if c >= MAX_FIELDS {
                            break;
                        }
                        shown.resize(c, String::new());
                        shown.push(cell(text));
                    }
                    out.push(shown);
                }
            }
            Data::Parquet(all, file) => {
                let mut first = 0u64;
                for g in 0..all.num_row_groups() {
                    let rows = all.row_group(g).num_rows().max(0) as u64;
                    if first.saturating_add(rows) > from && out.len() < want {
                        let start = from.saturating_sub(first);
                        let of: Vec<u64> = (start..rows.min(start.saturating_add((want - out.len()) as u64))).collect();
                        out.extend(parquet_cells(file, all.row_group(g), &of)?);
                    }
                    first = first.saturating_add(rows);
                    if out.len() >= want {
                        break;
                    }
                }
            }
            Data::Csv { file, sep, utf8, body, next, .. } => {
                // From where the last read stopped when that is nearer than the mark.
                let (mut row, mut at) = (from - skip, mark.unwrap_or(*body));
                match *next {
                    Some((r, o)) if r <= from && r >= row => (row, at) = (r, o),
                    _ => _ = file.seek(SeekFrom::Start(at))?,
                }
                // Unknown until this read ends well.
                *next = None;
                let mut cells = vec![];
                while out.len() < want {
                    let len = record(file, *sep, (row >= from).then_some(&mut cells), None)?;
                    if len == 0 {
                        break;
                    }
                    (row, at) = (row + 1, at + len);
                    if row > from {
                        out.push(cells.iter().map(|c| csv_cell(c, *utf8)).collect());
                    }
                }
                *next = Some((row, at));
            }
        }
        self.files.work().made((out.len() - before) as u64);
        Ok(())
    }

    /// Rows `range` of table `t` as shown: sorted and filtered, else in the file's order.
    fn shown(&mut self, t: usize, range: Range<u64>) -> Result<Vec<Vec<String>>, Error> {
        let mut out = vec![];
        if let Some(kept) = &self.tables[t].kept {
            let n = kept.len();
            return Ok(kept[(range.start as usize).min(n)..(range.end as usize).min(n)].to_vec());
        }
        match self.tables[t].order.as_ref().map(|o| o[(range.start as usize).min(o.len())..(range.end as usize).min(o.len())].to_vec()) {
            None => self.read(t, range.start, range.end - range.start, &mut out)?,
            Some(nums) => {
                // Read in the file's order, a run of neighbours at a time (a Parquet row group
                // once), then put back in the order shown.
                let mut by: Vec<(u64, usize)> = nums.iter().enumerate().map(|(i, &n)| (n, i)).collect();
                by.sort_unstable();
                let mut got: Vec<Vec<String>> = vec![vec![]; by.len()];
                if let Data::Parquet(all, file) = &self.data {
                    let (mut first, mut k) = (0u64, 0);
                    for g in 0..all.num_row_groups() {
                        let rows = all.row_group(g).num_rows().max(0) as u64;
                        let end = first.saturating_add(rows);
                        if k < by.len() && by[k].0 < end {
                            let j = k + by[k..].partition_point(|&(n, _)| n < end);
                            let of: Vec<u64> = by[k..j].iter().map(|&(n, _)| n - first).collect();
                            for (row, &(_, i)) in parquet_cells(file, all.row_group(g), &of)?.into_iter().zip(&by[k..j]) {
                                got[i] = row;
                            }
                            k = j;
                        }
                        first = end;
                    }
                    self.files.work().made(by.len() as u64);
                } else if !by.is_empty() && self.by_offset(t) {
                    // Rows found only by OFFSET: the screen's span in one query, not a query a run.
                    let (first, last) = (by[0].0, by[by.len() - 1].0);
                    let mut k = 0;
                    self.scan(t, first, last - first + 1, QUERY, |n| {
                        while k < by.len() && by[k].0 < n {
                            k += 1;
                        }
                        (k < by.len() && by[k].0 == n).then_some(by[k].1)
                    }, |i, row| got[i] = row)?;
                } else {
                    let mut k = 0;
                    while k < by.len() {
                        let mut j = k + 1;
                        while j < by.len() && by[j].0 == by[j - 1].0 + 1 {
                            j += 1;
                        }
                        let mut run = vec![];
                        self.read(t, by[k].0, (j - k) as u64, &mut run)?;
                        for (row, &(_, i)) in run.into_iter().zip(&by[k..j]) {
                            got[i] = row;
                        }
                        k = j;
                    }
                }
                out = got;
            }
        }
        Ok(out)
    }

    /// Table `t` sorted by `sorted` and filtered by `query`, reading every row once; as it was
    /// when that takes longer than [`ORDER`].
    fn order(&mut self, t: usize, sorted: Option<(u32, bool)>, query: &str) -> Result<(), Error> {
        let (order, kept) = self.ordered(t, sorted, &query.to_lowercase())?;
        // One table's rows kept at a time: [`KEPT`] holds for the session, not for each table.
        if kept.is_some() {
            self.tables.iter_mut().for_each(|t| t.kept = None);
        }
        let table = &mut self.tables[t];
        (table.sorted, table.query, table.order, table.kept) = (sorted, query.to_string(), order, kept);
        table.revision += 1;
        Ok(())
    }

    /// The rows shown, by number, and for a table read by OFFSET their cells when they fit in
    /// [`KEPT`].
    #[allow(clippy::type_complexity)]
    fn ordered(&mut self, t: usize, sorted: Option<(u32, bool)>, query: &str) -> Result<(Option<Vec<u64>>, Option<Vec<Vec<String>>>), Error> {
        if sorted.is_none() && query.is_empty() {
            return Ok((None, None));
        }
        let until = Instant::now() + ORDER;
        let rows = self.index.lock().unwrap_or_else(|e| e.into_inner())[t].rows;
        self.tables[t].ordered_from = rows;
        /// A sort key, made once a row: numbers before text, text without case.
        #[derive(PartialEq, PartialOrd)]
        enum Key {
            Number(f64),
            Text(String),
        }
        // A table read by OFFSET is read in one query, its shown rows' cells kept while they fit.
        let by_offset = self.by_offset(t);
        let (mut keyed, mut bytes, mut keeping): (Vec<(Key, u64, Option<Vec<String>>)>, usize, bool) = (vec![], 0, by_offset);
        let mut take = |n: u64, row: Vec<String>| {
            if !query.is_empty() && !row.iter().any(|c| c.to_lowercase().contains(query)) {
                return;
            }
            let key = sorted.and_then(|(c, _)| row.get(c as usize)).map_or(Key::Text(String::new()), |v| match v.trim().parse::<f64>() {
                Ok(x) if x.is_finite() => Key::Number(x),
                _ => Key::Text(v.to_lowercase()),
            });
            if keeping {
                bytes += 24 + row.iter().map(|c| c.len() + 24).sum::<usize>();
                if bytes > KEPT {
                    keeping = false;
                    keyed.iter_mut().for_each(|k| k.2 = None);
                }
            }
            keyed.push((key, n, keeping.then_some(row)));
        };
        if by_offset {
            self.scan(t, 0, rows, until.saturating_duration_since(Instant::now()), |n| Some(n as usize), |n, row| take(n as u64, row))?;
        } else {
            let mut chunk = vec![];
            let mut at = 0;
            // shortcut: every row is read here, on the event's thread; a table of millions of rows
            // stalls the app a few seconds. Move it to the counting thread when users ask.
            while at < rows {
                if Instant::now() > until {
                    return Err(Error::Failed(crate::t!("oserr.timed_out")));
                }
                chunk.clear();
                self.read(t, at, CHECK * 16, &mut chunk)?;
                if chunk.is_empty() {
                    break;
                }
                let got = chunk.len() as u64;
                for (i, row) in chunk.drain(..).enumerate() {
                    take(at + i as u64, row);
                }
                at += got;
            }
        }
        if let Some((_, desc)) = sorted {
            keyed.sort_by(|a, b| {
                let o = a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal).then(a.1.cmp(&b.1));
                if desc { o.reverse() } else { o }
            });
        }
        let kept = keeping.then(|| keyed.iter_mut().map(|k| k.2.take().unwrap_or_default()).collect());
        Ok((Some(keyed.into_iter().map(|(_, n, _)| n).collect()), kept))
    }

    /// Whether table `t` is a SQLite view or table without rowid, whose rows are found by OFFSET.
    fn by_offset(&self, t: usize) -> bool {
        matches!(self.data, Data::Sqlite(_)) && self.tables[t].rowid.is_none()
    }

    /// SQLite: rows `from..from + take` of table `t` in the file's order, in one query that may
    /// run `budget`. `pick` says by a row's number where it goes, if anywhere; only those rows'
    /// cells are made, each handed to `each`.
    fn scan(&mut self, t: usize, from: u64, take: u64, budget: Duration, mut pick: impl FnMut(u64) -> Option<usize>, mut each: impl FnMut(usize, Vec<String>)) -> Result<(), Error> {
        let Data::Sqlite(db) = &self.data else { return Ok(()) };
        // As `read` asks, so a row's number is the same in both.
        let sql = format!("SELECT * FROM {} WHERE ?1 = ?1 LIMIT ?2 OFFSET ?3", quoted(&self.tables[t].name));
        let db = db.lock().unwrap_or_else(|e| e.into_inner());
        let mut q = db.arm(budget).prepare_cached(&sql).map_err(failed)?;
        let n = q.column_count();
        queried();
        let mut it = q.query(rusqlite::params![0, take.min(i64::MAX as u64) as i64, from.min(i64::MAX as u64) as i64]).map_err(failed)?;
        let (mut at, mut made) = (from, 0u64);
        while let Some(r) = it.next().map_err(failed)? {
            if let Some(i) = pick(at) {
                each(i, (0..n).map(|c| r.get_ref(c).map(sqlite_value).unwrap_or_default()).collect());
                made += 1;
            }
            at += 1;
        }
        self.files.work().made(made);
        Ok(())
    }

    /// The block id of a CSV file's text tab: after the tables and the schema.
    fn text_block(&self) -> Option<u32> {
        matches!(self.data, Data::Csv { .. }).then_some(self.tables.len() as u32 + 2)
    }

    /// Lines `from..` (at most `take`) of a CSV file's text: the title or comments above
    /// the table, its header, then the rows, a line a record (a line break inside quotes stays in its line), each to `each`, until it says stop.
    fn text_lines(&mut self, from: u64, take: u64, mut each: impl FnMut(u64, &[u8]) -> bool) -> Result<(), Error> {
        let Data::Csv { sep, start, heads, body, .. } = &self.data else { return Ok(()) };
        let (sep, start, heads, body) = (*sep, *start, *heads, *body);
        // The lines to the header from the file's start; line `heads` + r, row r, from the mark
        // before it.
        let (start, mut line) = match from.checked_sub(heads) {
            None => (start, 0),
            Some(row) => {
                let i = self.index.lock().unwrap_or_else(|e| e.into_inner());
                match i[0].marks.get((row / CHECK) as usize) {
                    Some(&m) => (m, row / CHECK * CHECK + heads),
                    None => (body, heads),
                }
            }
        };
        let mut r = BufReader::new(self.files.open(0)?);
        r.seek(SeekFrom::Start(start))?;
        let mut raw = vec![];
        while line < from + take {
            raw.clear();
            if record(&mut r, sep, None, Some(&mut raw))? == 0 {
                break;
            }
            if line >= from && !each(line, &raw) {
                break;
            }
            line += 1;
        }
        Ok(())
    }

    /// How many rows table `t` shows, and whether counting goes on.
    fn count_of(&self, t: usize) -> (Count, bool) {
        let i = self.index.lock().unwrap_or_else(|e| e.into_inner());
        let x = &i[t];
        // A first row drawn as the header is no row of the table.
        let rows = x.rows.saturating_sub(u64::from(self.header));
        match &self.tables[t].order {
            // Sorted or filtered from rows counted so far: as many as there were.
            Some(o) if x.done && !x.cut => (Count::Exact(o.len() as u64), false),
            // Still counted: busy, so the apps tick and the sort or filter is done again.
            Some(o) => (Count::AtLeast(o.len() as u64), !x.done),
            None if x.done && !x.cut => (Count::Exact(rows), false),
            None => (Count::AtLeast(rows), !x.done),
        }
    }

    /// Takes the running query's answer once it has ended: whether it has.
    fn sql_answered(&mut self) -> bool {
        let Some(q) = self.sql.as_mut() else { return false };
        let Some(got) = q.running.as_ref().and_then(|r| r.done()) else { return false };
        q.running = None;
        q.revision += 1;
        (q.order, q.sorted) = (None, None);
        match got {
            Ok(a) => {
                self.status = if a.cut { crate::t!("sql.cut", "rows" => a.rows.len()) } else { crate::t!("sql.done", "rows" => a.rows.len()) };
                if a.mixed_ends {
                    self.status = format!("{} · {}", self.status, crate::t!("sql.mixed_ends"));
                }
                if a.above > 0 {
                    self.status = format!("{} · {}", self.status, crate::t!("sql.above", "lines" => a.above));
                }
                (q.answer, q.error) = (Some(a), None);
            }
            Err(e) => {
                self.status = e.clone();
                (q.answer, q.error) = (None, Some(e));
            }
        }
        true
    }

    /// The block id of the SQL answer's table: past every other block (`view`).
    fn sql_block(&self) -> Option<u32> {
        self.sql.as_ref().map(|_| self.tables.len() as u32 + 5)
    }

    /// The table a block id names: block 1 + t.
    fn table_of(&self, block: u32) -> Result<usize, Error> {
        let t = block.checked_sub(1).map(|t| t as usize).filter(|&t| t < self.tables.len());
        t.ok_or_else(|| Error::Failed(format!("no block {block}")))
    }
}

/// A spreadsheet's name of column `n` (from 0): A, B, … Z, AA, AB.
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

impl Preview for Tables {
    fn open(files: Files, kind: &str, offer: &Offer, _: Option<&[u8]>) -> Result<(Self, Kind), Error> {
        let _ = offer;
        Ok((Tables::start(files, kind)?, Kind::Blocks))
    }

    fn open_text(files: Files, kind: &str) -> Result<Self, Error> {
        Tables::start(files, kind)
    }

    fn event(&mut self, event: Event<'_>) -> Result<Next, Error> {
        match event {
            Event::Press(SQL, Some(text)) if self.sql.as_ref().is_some_and(|q| q.running.is_none()) => {
                let Some(q) = self.sql.as_mut() else { return Ok(Next::Same) };
                if text.trim().is_empty() {
                    return Ok(Next::Same);
                }
                q.typed = text.to_string();
                // A workbook's columns are named as the preview shows them: by the first row, or
                // A, B, C.
                let format = match q.format {
                    crate::sql::Format::Workbook { .. } => crate::sql::Format::Workbook { header: self.header },
                    f => f,
                };
                q.running = Some(crate::sql::Query::start(&q.path, format, text));
                self.status = crate::t!("sql.running");
                Ok(Next::View)
            }
            Event::Press(SQL_STOP, _) => {
                if let Some(r) = self.sql.as_ref().and_then(|q| q.running.as_ref()) {
                    r.stop();
                }
                Ok(Next::Same)
            }
            Event::Sort(block, column, desc) if Some(block) == self.sql_block() => {
                let Some(q) = self.sql.as_mut() else { return Ok(Next::Same) };
                let Some(a) = &q.answer else { return Ok(Next::Same) };
                let c = column as usize;
                if c >= a.columns.len() {
                    return Ok(Next::Same);
                }
                let mut order: Vec<usize> = (0..a.rows.len()).collect();
                // Numbers before text, text without case, as the file's own tables sort.
                let key = |r: usize| match a.rows[r][c].trim().parse::<f64>() {
                    Ok(x) if x.is_finite() => (0, x, String::new()),
                    _ => (1, 0.0, a.rows[r][c].to_lowercase()),
                };
                let keys: Vec<_> = order.iter().map(|&r| key(r)).collect();
                order.sort_by(|&x, &y| {
                    let o = keys[x].partial_cmp(&keys[y]).unwrap_or(std::cmp::Ordering::Equal).then(x.cmp(&y));
                    if desc { o.reverse() } else { o }
                });
                (q.order, q.sorted) = (Some(order), Some((column, desc)));
                q.revision += 1;
                Ok(Next::View)
            }
            Event::Tick => {
                let answered = self.sql_answered();
                // A sort or filter made while counting is made again once the count is done.
                for t in 0..self.tables.len() {
                    let (rows, done) = {
                        let i = self.index.lock().unwrap_or_else(|e| e.into_inner());
                        (i[t].rows, i[t].done)
                    };
                    if done && self.tables[t].order.is_some() && self.tables[t].ordered_from != rows {
                        let (sorted, query) = (self.tables[t].sorted, self.tables[t].query.clone());
                        if let Err(e) = self.order(t, sorted, &query) {
                            self.status = e.to_string();
                            self.tables[t].ordered_from = rows;
                        }
                    }
                }
                // A count cut short says why it stays "at least".
                if self.index.lock().unwrap_or_else(|e| e.into_inner()).iter().any(|x| x.cut) && self.status == self.left_out {
                    let why = crate::t!("preview.count_stopped");
                    self.status = if self.left_out.is_empty() { why } else { format!("{why} · {}", self.left_out) };
                }
                let now: Vec<(Count, bool)> = (0..self.tables.len()).map(|t| self.count_of(t)).collect();
                if now == self.seen && !answered {
                    return Ok(Next::Same);
                }
                self.seen = now;
                Ok(Next::View)
            }
            Event::Press("header", _) if self.format == Format::Workbook => {
                self.header = !self.header;
                // The rows move by one: every table read again, sorted and filtered as it was.
                for t in 0..self.tables.len() {
                    let (sorted, query) = (self.tables[t].sorted, self.tables[t].query.clone());
                    self.order(t, sorted, &query)?;
                    self.seen[t] = self.count_of(t);
                }
                Ok(Next::View)
            }
            Event::Sort(block, column, desc) => {
                let t = self.table_of(block)?;
                if column as usize >= self.tables[t].columns.len() {
                    return Ok(Next::Same);
                }
                let query = self.tables[t].query.clone();
                self.order(t, Some((column, desc)), &query)?;
                self.seen[t] = self.count_of(t);
                Ok(Next::View)
            }
            Event::Query(Some(block), text) if Some(block) == self.text_block() => {
                // The lines holding the text, case aside, for N and Shift+N.
                let (query, utf8) = (text.trim().to_lowercase(), matches!(self.data, Data::Csv { utf8: true, .. }));
                let (mut hits, until) = (vec![], Instant::now() + ORDER);
                if !query.is_empty() {
                    let mut late = false;
                    self.text_lines(0, u64::MAX, |n, raw| {
                        if crate::view::decode_line(raw, utf8).to_lowercase().contains(&query) {
                            hits.push(n);
                        }
                        late = Instant::now() > until;
                        !late && hits.len() < super::MAX_HITS as usize
                    })?;
                    if late {
                        return Err(Error::Failed(crate::t!("oserr.timed_out")));
                    }
                }
                self.text_hits = hits;
                Ok(Next::Same)
            }
            Event::Query(block, text) => {
                let which: Vec<usize> = match block {
                    Some(b) => vec![self.table_of(b)?],
                    None => (0..self.tables.len()).collect(),
                };
                for t in which {
                    self.order(t, self.tables[t].sorted, text.trim())?;
                    self.seen[t] = self.count_of(t);
                }
                Ok(Next::View)
            }
            _ => Ok(Next::Same),
        }
    }

    fn view<'s>(&'s self, out: &mut Arena<'s>) {
        out.head.title = self.title.into();
        out.head.busy = self.seen.iter().any(|s| s.1) || self.sql.as_ref().is_some_and(|q| q.running.is_some());
        out.head.status = self.status.as_str().into();
        let n = self.tables.len() as u32;
        let schema = self.tables.iter().any(|t| !t.schema.is_empty());
        let text = self.text_block();
        // Block 0 the tabs (a workbook's: a split of its header choice and the tabs), 1 + t table
        // t, 1 + n the schema, 2 + n a CSV file's text, 3 + n and 4 + n a workbook's split and choice
        // (or SQL's split and buttons), 5 + n SQL's answer and 6 + n its note. A tab
        // says its table's count, as today's list of tables did.
        let start = out.texts.len() as u32;
        for (t, table) in self.tables.iter().enumerate() {
            let label = out.make(format_args!("{} · {}", table.label, self.seen[t].0.label()));
            out.text(label);
        }
        for (on, key) in [(schema, "preview.schema"), (text.is_some(), "preview.source")] {
            if on {
                let label = out.make(format_args!("{}", crate::t!(key)));
                out.text(label);
            }
        }
        if let Some(q) = &self.sql {
            let label = match &q.answer {
                Some(a) => out.make(format_args!("{} · {}", crate::t!("sql.tab"), a.rows.len())),
                None => out.make(format_args!("{}", crate::t!("sql.tab"))),
            };
            out.text(label);
        }
        let labels = start..out.texts.len() as u32;
        // A workbook: the header choice above its sheets, the two in a split.
        let workbook = self.format == Format::Workbook;
        // Above the tabs, in a split with them: SQL's button, and a workbook's header choice.
        if workbook || self.sql.is_some() {
            out.block(n + 3, 0, Block::Split { across: false, children: 0..0, shares: 0..0 });
            let first = out.buttons.len() as u32;
            if let Some(q) = &self.sql {
                if q.running.is_some() {
                    let label = out.make(format_args!("{}", crate::t!("sql.stop")));
                    let tip = out.make(format_args!("{}", crate::t!("sql.stop_tip")));
                    out.buttons.push(Button { id: SQL_STOP.into(), label, key: "esc".into(), enabled: true, tip, ..Default::default() });
                } else {
                    let label = out.make(format_args!("{}", crate::t!("sql.button")));
                    let (tip, prompt) = match q.format {
                        crate::sql::Format::Sqlite => (crate::t!("sql.tip_db"), crate::t!("sql.prompt_db")),
                        crate::sql::Format::Workbook { .. } => (crate::t!("sql.tip_book", "table" => crate::sql::VIEW), crate::t!("sql.prompt", "table" => crate::sql::VIEW)),
                        _ => (crate::t!("sql.tip", "table" => crate::sql::VIEW), crate::t!("sql.prompt", "table" => crate::sql::VIEW)),
                    };
                    let tip = out.make(format_args!("{tip}"));
                    let prompt = out.make(format_args!("{prompt}"));
                    out.buttons.push(Button { id: SQL.into(), label, key: "q".into(), enabled: true, prompt, value: q.typed.as_str().into(), tip });
                }
            }
            if workbook {
                // One button that switches: what it would make of the first row.
                let key = if self.header { "preview.columns_letters" } else { "preview.first_row_header" };
                let label = out.make(format_args!("{}", crate::t!(key)));
                out.buttons.push(Button { id: "header".into(), label, key: "h".into(), enabled: true, ..Default::default() });
            }
            let running = self.sql.as_ref().is_some_and(|q| q.running.is_some());
            out.block(n + 4, u32::from(running) | u32::from(self.header) << 1, Block::Buttons { buttons: first..out.buttons.len() as u32 });
        }
        let tabs = out.block(0, 0, Block::Tabs { labels: labels.clone(), children: 0..0, shown: 0 });
        let mut kids = vec![];
        for (t, table) in self.tables.iter().enumerate() {
            let names = if self.header && workbook { &table.first_row } else { &table.columns };
            let columns = out.texts(names.iter().map(String::as_str));
            let rows = self.seen[t].0;
            let query = Some(out.text(table.query.as_str()));
            kids.push(out.block(1 + t as u32, table.revision, Block::Table { columns, rows, sorted: table.sorted, query }));
        }
        if schema {
            let first = out.lines.len() as u32;
            for (i, table) in self.tables.iter().enumerate() {
                if n > 1 {
                    if i > 0 {
                        out.line([]);
                    }
                    out.line([Span { text: table.label.as_str().into(), role: Role::Heading, link: None }]);
                }
                for l in &table.schema {
                    out.line([Span { text: l.as_str().into(), role: Role::Code, link: None }]);
                }
            }
            kids.push(out.block(1 + n, 0, Block::Note { lines: first..out.lines.len() as u32 }));
        }
        if let Some(id) = text {
            let heads = if let Data::Csv { heads, .. } = &self.data { *heads } else { 0 };
            let lines = match self.seen[0].0 {
                Count::Exact(r) => Count::Exact(r + heads),
                Count::AtLeast(r) => Count::AtLeast(r + heads),
            };
            let language = out.text("");
            kids.push(out.block(id, 0, Block::Text { lines, language, wrap: false, header: None }));
        }
        let mut shown = 0;
        if let Some(q) = &self.sql {
            match &q.answer {
                Some(a) => {
                    let columns = out.texts(a.columns.iter().map(String::as_str));
                    kids.push(out.block(n + 5, q.revision, Block::Table { columns, rows: Count::Exact(a.rows.len() as u64), sorted: q.sorted, query: None }));
                }
                None => {
                    let first = out.lines.len() as u32;
                    let (text, role) = match &q.error {
                        Some(e) => (out.make(format_args!("{e}")), Role::Error),
                        None => {
                            let hint = match (q.format, self.tables.first()) {
                                (crate::sql::Format::Sqlite, Some(t)) => crate::t!("sql.hint_db", "table" => crate::sql::ident(&t.name)),
                                (crate::sql::Format::Sqlite, None) => crate::t!("sql.hint_db", "table" => "sqlite_schema"),
                                (crate::sql::Format::Workbook { .. }, _) => crate::t!("sql.hint_book", "table" => crate::sql::VIEW),
                                _ => crate::t!("sql.hint", "table" => crate::sql::VIEW),
                            };
                            (out.make(format_args!("{hint}")), Role::Plain)
                        }
                    };
                    out.line([Span { text, role, link: None }]);
                    kids.push(out.block(n + 6, q.revision, Block::Note { lines: first..out.lines.len() as u32 }));
                }
            }
            // A query's answer or error is shown at once.
            if q.revision > 0 {
                shown = kids.len() as u32 - 1;
            }
        }
        let first = out.children.len() as u32;
        out.children.extend(kids);
        let revision = self.sql.as_ref().map_or(0, |q| q.revision);
        out.blocks[tabs as usize] = super::Placed { id: 0, revision, block: Block::Tabs { labels, children: first..out.children.len() as u32, shown } };
        if workbook || self.sql.is_some() {
            // Block 0 the split: the choice (block 1) a line, the tabs (block 2) the rest.
            let first = out.children.len() as u32;
            out.children.extend([1, tabs]);
            let shares = out.shares.len() as u32;
            out.shares.extend([6, 94]);
            out.blocks[0].block = Block::Split { across: false, children: first..first + 2, shares: shares..shares + 2 };
        }
    }

    fn fetch(&mut self, block: u32, revision: u32, want: Want) -> Result<(), Error> {
        if Some(block) == self.text_block() {
            self.hits = None;
            self.lines = None;
            match want {
                Want::Lines(r) => {
                    let utf8 = matches!(self.data, Data::Csv { utf8: true, .. });
                    let mut got = vec![];
                    let take = r.end.saturating_sub(r.start).min(super::MAX_LINES);
                    self.text_lines(r.start, take, |_, raw| {
                        let mut line = raw.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(raw);
                        while let Some(rest) = line.strip_suffix(b"\n").or_else(|| line.strip_suffix(b"\r")) {
                            line = rest;
                        }
                        let mut text: String = crate::view::decode_line(line, utf8).chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
                        if raw.len() >= TEXT_LINE {
                            text.push('…');
                        }
                        got.push(text);
                        true
                    })?;
                    self.lines = Some(got);
                }
                Want::Hits(r) => {
                    let (a, b) = ((r.start as usize).min(self.text_hits.len()), (r.end as usize).min(self.text_hits.len()));
                    self.hits = Some(self.text_hits[a..b.max(a)].iter().take(super::MAX_HITS as usize).copied().collect());
                }
                _ => return Err(Error::Failed("a text gives lines".into())),
            }
            return Ok(());
        }
        self.lines = None;
        if Some(block) == self.sql_block() {
            let Some(q) = &self.sql else { return Err(Error::Stale) };
            let Some(a) = q.answer.as_ref().filter(|_| revision == q.revision) else { return Err(Error::Stale) };
            match want {
                Want::Rows(r) => {
                    let n = a.rows.len() as u64;
                    let (from, to) = (r.start.min(n), r.end.min(n).min(r.start.saturating_add(super::MAX_ROWS)));
                    self.hits = None;
                    self.rows = (from..to.max(from)).map(|i| q.order.as_ref().map_or(i as usize, |o| o[i as usize])).map(|i| a.rows[i].clone()).collect();
                    self.rows.iter_mut().for_each(|r| r.resize(a.columns.len(), String::new()));
                    return Ok(());
                }
                Want::Hits(_) => {
                    self.hits = Some(vec![]);
                    return Ok(());
                }
                _ => return Err(Error::Failed("a table gives rows".into())),
            }
        }
        let t = self.table_of(block)?;
        if revision != self.tables[t].revision {
            return Err(Error::Stale);
        }
        // An "at least" count cut short does not hold back the rows past it.
        let count = match self.count_of(t) {
            (Count::AtLeast(_), false) if self.tables[t].order.is_none() => u64::MAX,
            (c, _) => c.get(),
        };
        match want {
            Want::Rows(r) => {
                let end = r.end.min(r.start.saturating_add(super::MAX_ROWS)).min(count);
                self.hits = None;
                self.rows = if r.start < end { self.shown(t, r.start..end)? } else { vec![] };
                // A cell a column each: a CSV record may have more or fewer.
                let width = self.tables[t].columns.len();
                self.rows.iter_mut().for_each(|r| r.resize(width, String::new()));
                Ok(())
            }
            // Filtered: every row shown matches.
            Want::Hits(r) => {
                let end = r.end.min(r.start.saturating_add(super::MAX_HITS)).min(count);
                self.hits = Some(if self.tables[t].query.is_empty() { vec![] } else { (r.start..end.max(r.start)).collect() });
                Ok(())
            }
            _ => Err(Error::Failed("a table gives rows".into())),
        }
    }

    fn chunk<'s>(&'s self, out: &mut Arena<'s>) {
        if let Some(lines) = &self.lines {
            for l in lines {
                out.line([Span { text: l.as_str().into(), ..Span::default() }]);
            }
            out.got = Got::Lines;
            return;
        }
        if let Some(h) = &self.hits {
            out.hits.extend_from_slice(h);
            out.got = Got::Hits;
            return;
        }
        for row in &self.rows {
            let start = out.lines.len() as u32;
            for c in row {
                out.line([Span { text: c.as_str().into(), ..Span::default() }]);
            }
            out.rows.push(start..out.lines.len() as u32);
        }
        out.got = Got::Rows;
    }

    fn text(&mut self, _: u64, _: &mut String) -> Result<Option<u64>, Error> {
        // Find and Ask keep today's readers (`extract`); the session gives no text.
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::preview::Session;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("coxswain-tables-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir.join(name)
    }

    /// Opens `path` as `kind` and waits for the count.
    fn open(path: &Path, kind: &str) -> Tables {
        let (s, _) = Tables::open(Files::path(path), kind, &Offer::terminal("en-GB", 80, 24), None).unwrap();
        let until = std::time::Instant::now() + crate::test_limit(std::time::Duration::from_secs(10));
        while (0..s.tables.len()).any(|t| s.count_of(t).1) {
            assert!(std::time::Instant::now() < until, "the count ends");
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        s
    }

    fn rows(s: &mut Tables, block: u32, r: Range<u64>) -> Vec<Vec<String>> {
        let rev = s.tables[block as usize - 1].revision;
        s.fetch(block, rev, Want::Rows(r)).unwrap();
        let mut a = Arena::default();
        s.chunk(&mut a);
        a.rows.iter().map(|r| a.lines[r.start as usize..r.end as usize].iter().map(|l| a.str(&a.spans[l.start as usize].text).to_string()).collect()).collect()
    }

    fn labels(s: &mut Tables) -> (Vec<String>, Vec<(u32, Count)>) {
        let mut a = Arena::default();
        s.event(Event::Tick).unwrap();
        s.view(&mut a);
        let Some(Block::Tabs { labels, .. }) = a.blocks.iter().map(|b| &b.block).find(|b| matches!(b, Block::Tabs { .. })) else { panic!("tabs") };
        let names = a.texts[labels.start as usize..labels.end as usize].iter().map(|t| a.str(t).to_string()).collect();
        let tables = a.blocks.iter().filter_map(|b| if let Block::Table { rows, .. } = b.block { Some((b.id, rows)) } else { None }).collect();
        (names, tables)
    }

    #[test]
    fn a_database_gives_every_row_by_range_sorted_and_filtered() {
        let p = temp("big.db");
        let db = rusqlite::Connection::open(&p).unwrap();
        db.execute_batch("CREATE TABLE \"we\"\"ird\"(id INTEGER PRIMARY KEY, name TEXT, pic BLOB); CREATE VIEW v AS SELECT name FROM \"we\"\"ird\" WHERE id % 2 = 0; CREATE TABLE k(a TEXT PRIMARY KEY, b) WITHOUT ROWID; INSERT INTO k VALUES ('x', 1), ('y', 2);").unwrap();
        let tx = db.unchecked_transaction().unwrap();
        for i in 1..=1000 {
            // Gaps in the rowids: the marks are rowids, not numbers.
            tx.execute("INSERT INTO \"we\"\"ird\" VALUES (?1, ?2, x'0102')", rusqlite::params![i * 3, format!("n{:04}", 1000 - i)]).unwrap();
        }
        tx.commit().unwrap();
        drop(db);
        let mut s = open(&p, "sqlite");
        let (names, tables) = labels(&mut s);
        assert_eq!(names, ["k · 2", "we\"ird · 1000", "v (view) · 500", "Schema", "SQL"], "each with its count, as today's list");
        // The schema as written: each table's CREATE statement under its name.
        let mut a = Arena::default();
        s.view(&mut a);
        let note: Vec<String> = a.blocks.iter().find_map(|b| if let Block::Note { lines } = &b.block { Some(lines.clone()) } else { None }).unwrap()
            .map(|l| a.spans[a.lines[l as usize].start as usize..a.lines[l as usize].end as usize].iter().map(|sp| a.str(&sp.text)).collect()).collect();
        assert!(note.iter().any(|l| l.starts_with("CREATE TABLE \"we\"\"ird\"(id INTEGER PRIMARY KEY")), "{note:?}");
        assert!(note.iter().any(|l| l.starts_with("CREATE VIEW v")), "{note:?}");
        assert_eq!(tables.iter().map(|t| t.1).collect::<Vec<_>>(), [Count::Exact(2), Count::Exact(1000), Count::Exact(500)]);
        assert_eq!(rows(&mut s, 2, 0..1), [["3", "n0999", "<2 bytes>"]]);
        assert_eq!(rows(&mut s, 2, 600..602), [["1803", "n0399", "<2 bytes>"], ["1806", "n0398", "<2 bytes>"]], "past a mark");
        assert_eq!(rows(&mut s, 2, 999..2000).len(), 1, "cut at the count");
        assert_eq!(rows(&mut s, 3, 499..500), [["n0000"]], "a view by OFFSET");
        assert_eq!(rows(&mut s, 1, 0..5), [["x", "1"], ["y", "2"]], "without rowid");
        assert_eq!(s.fetch(2, 99, Want::Rows(0..1)).unwrap_err().to_string(), "stale revision");

        assert_eq!(s.event(Event::Sort(2, 1, false)).unwrap(), Next::View);
        assert_eq!(rows(&mut s, 2, 0..1)[0][1], "n0000");
        s.event(Event::Query(Some(2), "N012")).unwrap();
        let (_, tables) = labels(&mut s);
        assert_eq!(tables[1].1, Count::Exact(10), "n0120..n0129");
        assert_eq!(rows(&mut s, 2, 0..2).iter().map(|r| r[1].as_str()).collect::<Vec<_>>(), ["n0120", "n0121"], "filtered, still sorted");
        s.event(Event::Sort(2, 0, false)).unwrap();
        assert_eq!(rows(&mut s, 2, 0..1)[0][1], "n0129", "by id: the names run the other way");
        s.event(Event::Query(Some(2), "")).unwrap();
        assert_eq!(labels(&mut s).1[1].1, Count::Exact(1000));
        drop(s); // Windows will not delete a database that is still open
        std::fs::remove_dir_all(p.parent().unwrap()).unwrap();
    }

    #[test]
    fn csv_reads_quotes_line_breaks_and_its_separator() {
        let p = temp("a.csv");
        let mut text = String::from("\u{feff}name;note\n");
        text += "\"Ada; L\";\"said \"\"hi\"\"\r\nthen left\"\r\n";
        for i in 0..700 {
            text += &format!("r{i};{}\n", 700 - i);
        }
        text += "last;no newline";
        std::fs::write(&p, &text).unwrap();
        let mut s = open(&p, "sheet");
        assert_eq!(s.event(Event::Tick).unwrap(), Next::View, "the count grew");
        let mut a = Arena::default();
        s.view(&mut a);
        let Some(Block::Table { columns, rows: n, .. }) = a.blocks.iter().find(|b| b.id == 1).map(|b| &b.block) else { panic!() };
        assert_eq!(a.texts[columns.start as usize..columns.end as usize].iter().map(|t| a.str(t)).collect::<Vec<_>>(), ["name", "note"]);
        assert_eq!(*n, Count::Exact(702));
        assert_eq!(rows(&mut s, 1, 0..1), [["Ada; L", "said \"hi\"  then left"]], "quotes; a line break in a cell is a space");
        assert_eq!(rows(&mut s, 1, 513..514), [["r512", "188"]]);
        assert_eq!(rows(&mut s, 1, 701..702), [["last", "no newline"]]);
        s.event(Event::Sort(1, 1, false)).unwrap();
        assert_eq!(rows(&mut s, 1, 0..2), [["r699", "1"], ["r698", "2"]], "numbers as numbers");
        std::fs::remove_dir_all(p.parent().unwrap()).unwrap();
    }

    /// SQL over a CSV file: the button asks for a query, the answer is a tab of its own, shown
    /// at once and sortable; a mistake is said in its place; Esc's button stops a long one.
    #[test]
    fn sql_answers_in_a_tab_of_its_own() {
        if !crate::sql::BUILT {
            return;
        }
        let p = temp("sql.csv");
        std::fs::write(&p, "city,people\nAarhus,370000\nOdense,210000\nAalborg,220000\n").unwrap();
        let mut s = open(&p, "sheet");
        let mut a = Arena::default();
        s.view(&mut a);
        let b = a.buttons.iter().find(|b| a.str(&b.id) == SQL).expect("the SQL button");
        assert_eq!((a.str(&b.key), a.str(&b.value)), ("q", crate::sql::FIRST));
        let ask = |s: &mut Tables, sql: &str| {
            assert_eq!(s.event(Event::Press(SQL, Some(sql))).unwrap(), Next::View);
            let until = std::time::Instant::now() + crate::test_limit(std::time::Duration::from_secs(30));
            while s.sql.as_ref().unwrap().running.is_some() {
                s.event(Event::Tick).unwrap();
                assert!(std::time::Instant::now() < until, "the query ends");
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
        };
        ask(&mut s, "SELECT city, people FROM data WHERE people > 215000 ORDER BY city");
        let block = s.sql_block().unwrap();
        let mut a = Arena::default();
        s.view(&mut a);
        let Block::Tabs { labels, children, shown } = &a.blocks.iter().find(|b| b.id == 0).unwrap().block else { panic!() };
        assert_eq!(a.str(&a.texts[labels.end as usize - 1]), "SQL · 2");
        assert_eq!(a.blocks[a.children[(children.start + shown) as usize] as usize].id, block, "the answer shown");
        let rev = s.sql.as_ref().unwrap().revision;
        let got = |s: &mut Tables, rev: u32| {
            s.fetch(block, rev, Want::Rows(0..10)).unwrap();
            let mut a = Arena::default();
            s.chunk(&mut a);
            a.rows.iter().map(|r| a.lines[r.start as usize..r.end as usize].iter().map(|l| a.str(&a.spans[l.start as usize].text).to_string()).collect::<Vec<_>>()).collect::<Vec<_>>()
        };
        assert_eq!(got(&mut s, rev), [["Aalborg", "220000"], ["Aarhus", "370000"]]);
        s.event(Event::Sort(block, 1, true)).unwrap();
        assert_eq!(got(&mut s, rev + 1)[0][0], "Aarhus", "sorted by people, most first");
        // A line above the table is left out, and the status line says it.
        std::fs::write(&p, "# made by x\ncity,people\nAarhus,370000\n").unwrap();
        ask(&mut s, "SELECT * FROM data");
        assert_eq!(s.status, format!("{} · {}", crate::t!("sql.done", "rows" => 1), crate::t!("sql.above", "lines" => 1)));
        // Lines ending both ways: the answer comes, and the status line says it.
        std::fs::write(&p, "city,people\nAarhus,370000\r\nOdense,210000\n").unwrap();
        ask(&mut s, "SELECT * FROM data");
        assert_eq!(s.status, format!("{} · {}", crate::t!("sql.done", "rows" => 2), crate::t!("sql.mixed_ends")));
        // A mistake: said in the tab, in the answer's place.
        ask(&mut s, "SELECT nope FROM data");
        assert!(s.sql.as_ref().unwrap().error.as_ref().unwrap().contains("nope"));
        // Esc's button while a long query runs: stopped, said so.
        assert_eq!(s.event(Event::Press(SQL, Some("SELECT count(*) FROM range(100000000000) a WHERE a.range % 7 = 3"))).unwrap(), Next::View);
        let mut a = Arena::default();
        s.view(&mut a);
        assert!(a.head.busy);
        assert!(a.buttons.iter().any(|b| a.str(&b.id) == SQL_STOP && a.str(&b.key) == "esc"));
        s.event(Event::Press(SQL_STOP, None)).unwrap();
        let until = std::time::Instant::now() + crate::test_limit(std::time::Duration::from_secs(30));
        while s.sql.as_ref().unwrap().running.is_some() {
            s.event(Event::Tick).unwrap();
            assert!(std::time::Instant::now() < until, "the query stops");
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        assert_eq!(s.status, crate::t!("sql.stopped"));
        std::fs::remove_dir_all(p.parent().unwrap()).unwrap();
    }

    #[test]
    fn dbase_leaves_out_deleted_records() {
        let p = temp("t.dbf");
        let mut rows_in: Vec<(&[u8], &str, &str, bool)> = vec![];
        let names: Vec<String> = (0..600).map(|i| format!("N{i}")).collect();
        for n in &names {
            rows_in.push((n.as_bytes(), "1.00", "20261019", true));
        }
        std::fs::write(&p, crate::dbf::tests::table(&rows_in)).unwrap();
        let mut s = open(&p, "sqlite");
        assert_eq!(labels(&mut s).1[0].1, Count::Exact(599), "record 1 is deleted");
        assert_eq!(rows(&mut s, 1, 0..2).iter().map(|r| r[0].as_str()).collect::<Vec<_>>(), ["N0", "N2"]);
        assert_eq!(rows(&mut s, 1, 598..599)[0][0], "N599");
        assert_eq!(rows(&mut s, 1, 300..301)[0][0], "N301", "past a mark");
        std::fs::remove_dir_all(p.parent().unwrap()).unwrap();
    }

    #[test]
    fn parquet_gives_rows_across_row_groups() {
        use parquet::data_type::{ByteArray, ByteArrayType, Int64Type};
        use parquet::file::writer::SerializedFileWriter;
        // Zstandard too: read with ruzstd, in the workspace's copy of parquet.
        for compression in [parquet::basic::Compression::SNAPPY, parquet::basic::Compression::ZSTD(Default::default())] {
            let p = temp("a.parquet");
            let schema = Arc::new(parquet::schema::parser::parse_message_type("message m { required int64 id; required binary city (UTF8); }").unwrap());
            let props = Arc::new(parquet::file::properties::WriterProperties::builder().set_compression(compression).build());
            let mut w = SerializedFileWriter::new(std::fs::File::create(&p).unwrap(), schema, props).unwrap();
            for g in 0..3i64 {
                let mut rg = w.next_row_group().unwrap();
                let mut c = rg.next_column().unwrap().unwrap();
                c.typed::<Int64Type>().write_batch(&[g * 2, g * 2 + 1], None, None).unwrap();
                c.close().unwrap();
                let mut c = rg.next_column().unwrap().unwrap();
                c.typed::<ByteArrayType>().write_batch(&[ByteArray::from("Aarhus"), ByteArray::from("Odense")], None, None).unwrap();
                c.close().unwrap();
                rg.close().unwrap();
            }
            w.close().unwrap();
            let mut s = open(&p, "parquet");
            let (names, tables) = labels(&mut s);
            assert_eq!((names.len(), tables[0].1), (2 + usize::from(crate::sql::BUILT), Count::Exact(6)), "the table and its schema, and SQL");
            assert_eq!(rows(&mut s, 1, 1..4), [["1", "Odense"], ["2", "Aarhus"], ["3", "Odense"]]);
            s.event(Event::Sort(1, 0, true)).unwrap();
            assert_eq!(rows(&mut s, 1, 0..1), [["5", "Odense"]]);
            std::fs::remove_dir_all(p.parent().unwrap()).unwrap();
        }
    }

    /// A file as others write it: by C zstd, not by the ruzstd that reads it here.
    #[test]
    fn a_zstd_parquet_file_of_another_program_is_read() {
        // 100 rows (id, city) written by pyarrow with zstd.
        let p = temp("z.parquet");
        std::fs::write(&p, include_bytes!("testdata/zstd.parquet")).unwrap();
        let mut s = open(&p, "parquet");
        let (_, tables) = labels(&mut s);
        assert_eq!(tables[0].1, Count::Exact(100));
        assert_eq!(rows(&mut s, 1, 98..100), [["98", "Aarhus"], ["99", "Odense"]]);
        std::fs::remove_dir_all(p.parent().unwrap()).unwrap();
    }

    /// A zstd page that unpacks to more than it says is refused, read no further than that.
    #[test]
    fn a_zstd_parquet_page_larger_than_it_says_is_not_unpacked_whole() {
        use parquet::data_type::Int64Type;
        use parquet::file::writer::SerializedFileWriter;
        let p = temp("bomb.parquet");
        let schema = Arc::new(parquet::schema::parser::parse_message_type("message m { required int64 id; }").unwrap());
        let props = Arc::new(parquet::file::properties::WriterProperties::builder().set_compression(parquet::basic::Compression::ZSTD(Default::default())).set_dictionary_enabled(false).set_data_page_row_count_limit(usize::MAX).set_data_page_size_limit(4 << 20).build());
        let mut w = SerializedFileWriter::new(std::fs::File::create(&p).unwrap(), schema, props).unwrap();
        let mut rg = w.next_row_group().unwrap();
        let mut c = rg.next_column().unwrap().unwrap();
        c.typed::<Int64Type>().write_batch(&[0; 200_000], None, None).unwrap();
        c.close().unwrap();
        rg.close().unwrap();
        w.close().unwrap();
        let mut file = std::fs::read(&p).unwrap();
        // The first page's header after `PAR1`: its type (a data page), then its unpacked size
        // as a varint of four bytes (over a megabyte). Made to say 100 bytes.
        assert!(file[4..7] == [0x15, 0x00, 0x15] && file[7..10].iter().all(|b| b & 0x80 != 0) && file[10] & 0x80 == 0);
        file[7..11].copy_from_slice(&[0xc8, 0x81, 0x80, 0x00]);
        std::fs::write(&p, file).unwrap();
        let s = open(&p, "parquet");
        let Data::Parquet(all, file) = &s.data else { panic!("not Parquet") };
        let e = super::super::parquet_rows::cells(file, all.row_group(0), &[0], 9, 1 << 30).unwrap_err().to_string();
        assert_eq!(e, crate::t!("preview.parquet_damaged"));
        // The same file through SQL: DuckDB, in its child, refuses it or reads it within its
        // bounds, and the app goes on.
        if crate::sql::BUILT {
            let q = crate::sql::Query::start(&p, crate::sql::Format::Parquet, "SELECT count(*), sum(id) FROM data");
            let until = std::time::Instant::now() + crate::test_limit(std::time::Duration::from_secs(60));
            let got = loop {
                if let Some(got) = q.done() {
                    break got;
                }
                assert!(std::time::Instant::now() < until, "the query ends");
                std::thread::sleep(std::time::Duration::from_millis(5));
            };
            match got {
                Ok(a) => assert_eq!(a.columns.len(), 2),
                Err(e) => assert!(!e.is_empty()),
            }
        }
        std::fs::remove_dir_all(p.parent().unwrap()).unwrap();
    }

    /// SQL over a database, in every build: the button starts with its first table, the answer
    /// in the SQL tab; over a workbook the columns are named as the preview's header choice.
    #[test]
    fn sql_reaches_databases_and_workbooks() {
        let p = temp("sql.db");
        rusqlite::Connection::open(&p).unwrap().execute_batch("CREATE TABLE \"my orders\"(id, total); INSERT INTO \"my orders\" VALUES (1, 9.5), (2, 20);").unwrap();
        let mut s = open(&p, "sqlite");
        let mut a = Arena::default();
        s.view(&mut a);
        let b = a.buttons.iter().find(|b| a.str(&b.id) == SQL).expect("the SQL button, in every build");
        assert_eq!(a.str(&b.value), r#"SELECT * FROM "my orders" LIMIT 100"#);
        assert_eq!(a.str(&b.prompt), crate::t!("sql.prompt_db"));
        let run = |s: &mut Tables, sql: &str| {
            assert_eq!(s.event(Event::Press(SQL, Some(sql))).unwrap(), Next::View);
            let until = std::time::Instant::now() + crate::test_limit(std::time::Duration::from_secs(30));
            while s.sql.as_ref().unwrap().running.is_some() {
                s.event(Event::Tick).unwrap();
                assert!(std::time::Instant::now() < until, "the query ends");
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
            let q = s.sql.as_ref().unwrap();
            q.answer.clone().ok_or_else(|| q.error.clone().unwrap_or_default())
        };
        assert_eq!(run(&mut s, r#"SELECT sum(total) FROM "my orders""#).unwrap().rows, [["29.5"]]);
        assert_eq!(run(&mut s, r#"DELETE FROM "my orders""#).unwrap_err(), crate::t!("sql.only_select"));
        // The preview's own connection closed first: Windows keeps an open file.
        drop(s);
        std::fs::remove_dir_all(p.parent().unwrap()).unwrap();
        if crate::sql::BUILT {
            let p = temp("sql.xlsx");
            crate::extract::sheet::tests::xlsx(&p);
            let mut s = open(&p, "sheet");
            assert_eq!(run(&mut s, "SELECT Post FROM data LIMIT 1").unwrap().rows, [["Café München"]]);
            s.event(Event::Press("header", None)).unwrap();
            assert_eq!(run(&mut s, "SELECT A FROM data LIMIT 1").unwrap().rows, [["Post"]], "named A, B, C as the preview now shows");
            drop(s);
            std::fs::remove_dir_all(p.parent().unwrap()).unwrap();
        }
    }

    #[test]
    fn a_database_is_opened_as_untrusted_and_its_queries_stop() {
        let p = temp("slow.db");
        rusqlite::Connection::open(&p).unwrap().execute_batch("CREATE TABLE t(a); INSERT INTO t VALUES (1);").unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let db = Db::open(&p, stop.clone()).unwrap();
        assert!(db.arm(QUERY).execute("INSERT INTO t VALUES (2)", []).is_err(), "nothing written");
        let endless = "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n) SELECT count(*) FROM n";
        let e = db.arm(Duration::ZERO).query_row(endless, [], |r| r.get::<_, i64>(0)).unwrap_err();
        assert_eq!(failed(e).to_string(), crate::t!("oserr.timed_out"), "a query past its time stops");
        stop.store(true, Ordering::Relaxed);
        assert!(db.arm(QUERY).query_row(endless, [], |r| r.get::<_, i64>(0)).is_err(), "a closed session's query stops");
        drop(db);
        let beside: Vec<_> = std::fs::read_dir(p.parent().unwrap()).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(beside, ["slow.db"], "no journal or WAL beside it");
        std::fs::remove_dir_all(p.parent().unwrap()).unwrap();
    }

    #[test]
    fn csv_keeps_fields_records_and_rows_within_bounds() {
        let p = temp("wide.csv");
        let mut text = (0..MAX_FIELDS + 10).map(|i| format!("c{i}")).collect::<Vec<_>>().join(",");
        text += &format!("\n{},short\n", "x".repeat(MAX_FIELD * 3));
        // A stray quote: the record ends past MAX_RECORD, and the rows after it are read.
        text += &format!("\"open,{}\nafter,1\n", "y\n".repeat(MAX_RECORD as usize));
        std::fs::write(&p, &text).unwrap();
        let mut s = open(&p, "sheet");
        assert_eq!(s.tables[0].columns.len(), MAX_FIELDS);
        let row = &rows(&mut s, 1, 0..1)[0];
        assert!(row[0].ends_with('…') && row[0].chars().count() <= CELL, "a long field shown cut");
        assert_eq!(row[1], "short");
        let cut = &rows(&mut s, 1, 1..2)[0];
        assert!(cut[0].ends_with('…'), "the runaway quote's field shown cut: {:?}", &cut[0][..20]);
        let n = s.count_of(0).0.get();
        assert_eq!(rows(&mut s, 1, n - 1..n)[0][..2], ["after", "1"], "rows after it read");
        std::fs::remove_dir_all(p.parent().unwrap()).unwrap();
    }

    #[test]
    fn the_review_cases_read_right() {
        // A stray quote inside a field is text, not the start of a quoted field.
        let p = temp("inch.csv");
        std::fs::write(&p, "id,what\n12,5\" disk\n13,3\" disk\n").unwrap();
        let mut s = open(&p, "sheet");
        s.event(Event::Tick).unwrap();
        assert_eq!(s.count_of(0).0, Count::Exact(2));
        assert_eq!(rows(&mut s, 1, 0..2), [["12", "5\" disk"], ["13", "3\" disk"]]);
        // A sort made while counting is made again once the count is done.
        s.event(Event::Sort(1, 0, true)).unwrap();
        s.tables[0].ordered_from = 1;
        let rev = s.tables[0].revision;
        s.event(Event::Tick).unwrap();
        assert_eq!(s.tables[0].revision, rev + 1, "ordered again");
        // A column named rowid, a rowid of i64::MIN, a database with a write-ahead log.
        let p = temp("rowid.db");
        let db = rusqlite::Connection::open(&p).unwrap();
        db.execute_batch("PRAGMA journal_mode = WAL; CREATE TABLE t(rowid TEXT, x); INSERT INTO t VALUES ('a', 1), ('b', 2); CREATE TABLE m(k INTEGER PRIMARY KEY, v); INSERT INTO m VALUES (-9223372036854775808, 'least'), (5, 'five');").unwrap();
        // Checked in, then one row more that stays in the log.
        db.execute_batch("PRAGMA wal_checkpoint(TRUNCATE); INSERT INTO m VALUES (6, 'six');").unwrap();
        let mut s = open(&p, "sqlite");
        assert_eq!(s.tables[1].rowid, Some("_rowid_"));
        assert_eq!(labels(&mut s).1.iter().map(|t| t.1).collect::<Vec<_>>(), [Count::Exact(2), Count::Exact(2)]);
        assert_eq!(rows(&mut s, 2, 0..2), [["a", "1"], ["b", "2"]]);
        assert_eq!(rows(&mut s, 1, 0..1), [["-9223372036854775808", "least"]], "the least rowid counted and read");
        assert_eq!(s.status, crate::t!("preview.sqlite_wal"), "said while the log is not checked in");
        drop(db);
        // A file named .db that is no database: its bytes.
        let p = temp("Thumbs.db");
        std::fs::write(&p, b"not a database at all").unwrap();
        let (s, _) = Session::open(Files::path(&p), "sqlite", &Offer::terminal("en-GB", 80, 24), None).unwrap();
        assert!(matches!(s, Session::Text(_)));
        // Coxswain's own search store keeps its own preview.
        let p = temp("search.db");
        rusqlite::Connection::open(&p).unwrap().execute_batch("CREATE TABLE files(a); CREATE TABLE text(a); CREATE TABLE chunks(a); CREATE TABLE meta(a); CREATE TABLE hashes(a); CREATE TABLE skipped(a); CREATE TABLE roots(a);").unwrap();
        let (s, _) = Session::open(Files::path(&p), "sqlite", &Offer::terminal("en-GB", 80, 24), None).unwrap();
        assert!(matches!(s, Session::Text(_)), "the store");
        for p in ["inch.csv", "rowid.db", "Thumbs.db", "search.db"] {
            let _ = std::fs::remove_dir_all(temp(p).parent().unwrap());
        }
    }

    #[test]
    fn csv_keeps_its_text_with_search() {
        let p = temp("text.csv");
        std::fs::write(&p, "\u{feff}a,b\n1,\"two\nlines\"\n3,Four\n").unwrap();
        let mut s = open(&p, "sheet");
        s.event(Event::Tick).unwrap();
        let (names, _) = labels(&mut s);
        // The SQL tab, when built in, comes after it.
        assert_eq!(names[names.len() - 1 - usize::from(crate::sql::BUILT)], crate::t!("preview.source"), "the text a tab of its own");
        let id = s.text_block().unwrap();
        s.fetch(id, 0, Want::Lines(0..10)).unwrap();
        let mut a = Arena::default();
        s.chunk(&mut a);
        let lines: Vec<&str> = a.lines.iter().map(|l| a.str(&a.spans[l.start as usize].text)).collect();
        assert_eq!(lines, ["a,b", "1,\"two lines\"", "3,Four"], "a record a line, as written");
        s.fetch(id, 0, Want::Lines(2..3)).unwrap();
        let mut a = Arena::default();
        s.chunk(&mut a);
        assert_eq!(a.lines.len(), 1);
        assert_eq!(s.event(Event::Query(Some(id), "four")).unwrap(), Next::Same);
        s.fetch(id, 0, Want::Hits(0..10)).unwrap();
        let mut a = Arena::default();
        s.chunk(&mut a);
        assert_eq!(a.hits, [2], "the line found, case aside");
        std::fs::remove_dir_all(p.parent().unwrap()).unwrap();
    }

    #[test]
    fn a_workbook_gives_each_sheet_with_its_cells_in_place() {
        let p = temp("budget.xlsx");
        crate::extract::sheet::tests::xlsx(&p);
        let mut s = open(&p, "sheet");
        assert_eq!(s.title, "Excel");
        // As the desktop app drew it: the first row is the header.
        let (names, tables) = labels(&mut s);
        assert_eq!(names[..2], ["Budget · 3", "Rejse & æøå · 1048575"], "a tab a sheet, each with its rows");
        assert_eq!(names.len(), 2 + usize::from(crate::sql::BUILT), "and SQL, where DuckDB is");
        assert_eq!(tables[0].1, Count::Exact(3));
        let mut a = Arena::default();
        s.view(&mut a);
        assert!(matches!(a.blocks[0].block, Block::Split { .. }), "the header choice above the sheets");
        let header = a.buttons.iter().find(|b| a.str(&b.id) == "header").expect("the header choice");
        assert_eq!(a.str(&header.label), crate::t!("preview.columns_letters"), "the button that names the columns instead");
        assert_eq!(a.buttons.iter().any(|b| a.str(&b.id) == SQL), crate::sql::BUILT, "SQL beside it, where DuckDB is");
        let Some((_, Block::Table { columns, .. })) = a.blocks.iter().map(|b| (b.id, &b.block)).find(|(id, _)| *id == 1) else { panic!() };
        assert_eq!(a.texts[columns.start as usize..columns.end as usize].iter().map(|t| a.str(t)).collect::<Vec<_>>(), ["Post", "Beløb", "C", "D", "E"], "a column with no name keeps its letter");
        assert_eq!(rows(&mut s, 1, 0..2), [["Café München", "1840", "2026-03-14", "12.5%", ""], ["שלום", "你好世界", "", "TRUE", ""]], "an empty cell keeps its place");
        // The columns named A, B, C: the first row is a row again.
        assert_eq!(s.event(Event::Press("header", None)).unwrap(), Next::View);
        assert_eq!(labels(&mut s).0[0], "Budget · 4");
        assert_eq!(s.tables[0].columns, ["A", "B", "C", "D", "E"], "columns named as the sheet names them");
        assert_eq!(rows(&mut s, 1, 0..1), [["Post", "Beløb", "", "", ""]]);
        assert_eq!(rows(&mut s, 2, 1048575..1048576)[0].len(), MAX_FIELDS, "a row as wide as is shown");
        s.event(Event::Sort(1, 1, false)).unwrap();
        let firsts: Vec<String> = rows(&mut s, 1, 0..4).into_iter().map(|r| r[1].clone()).collect();
        assert_eq!(firsts, ["1840", "1852.5", "Beløb", "你好世界"], "numbers as numbers, before text, as a spreadsheet sorts");
        // Back to the header: sorted as it was, the first row out of it.
        s.event(Event::Press("header", None)).unwrap();
        let firsts: Vec<String> = rows(&mut s, 1, 0..3).into_iter().map(|r| r[1].clone()).collect();
        assert_eq!(firsts, ["1840", "1852.5", "你好世界"]);
        assert_eq!((letters(0), letters(25), letters(26), letters(16383)), ("A".into(), "Z".into(), "AA".into(), "XFD".into()));
        std::fs::remove_dir_all(p.parent().unwrap()).unwrap();
    }

    /// #2091: a title or comments above the table are left out of it when they can be nothing else,
    /// and the status line says so; the text tab keeps them.
    #[test]
    fn csv_leaves_a_title_above_its_table_out_and_says_so() {
        let p = temp("title.csv");
        let said = |n: usize| if n > 0 { crate::t!("sql.above", "lines" => n) } else { String::new() };
        for (text, columns, count, lines) in [
            ("Sales 2026\ncity,amount\nRome,30\nOslo,20\n", vec!["city", "amount"], 2, 1),
            ("\u{feff}\"Sales\n2026, all\"\r\n\r\ncity;amount\r\nRome;1,5\r\nOslo;2,5", vec!["city", "amount"], 2, 2),
            ("# made by x, y\n# again\ncity\tamount\tkind\nRome\t1\ta\nOslo\t2\t\n", vec!["city", "amount", "kind"], 2, 2),
            ("# made by x, y\ncity,amount,kind\nRome,1,a\nOslo,2,b\n", vec!["city", "amount", "kind"], 2, 1),
            ("\ncity,amount\nRome,30\nOslo,20\n", vec!["city", "amount"], 2, 0),
            ("\ncity;kind\nRome;a\n", vec!["city", "kind"], 1, 0),
            ("\r\n\r\ncity\r\nRome\r\n", vec!["city"], 1, 0),
            ("# say \"hi\", a, b\ncity,amount\nRome,30\nOslo,20\n", vec!["city", "amount"], 2, 1),
            ("sep=;\ncity;kind\nRome;a\n", vec!["city", "kind"], 1, 1),
            ("sep=;\n\ncity;kind\nRome;a\n", vec!["city", "kind"], 1, 1),
            ("sep=;\r\r\ncity;kind\r\r\nRome;a\r\r\n", vec!["city", "kind"], 1, 1),
            ("sep=;\nSales\ncity;amount\nRome;1\nOslo;2\n", vec!["city", "amount"], 2, 2),
            // The first line is the header, or may be: one column, its texts with commas or not.
            ("city\nRome\nOslo\n", vec!["city"], 2, 0),
            ("note\nhello, world\nfoo, bar\nbaz\n", vec!["note"], 3, 0),
            ("note\nhello, world\nfoo, bar\n", vec!["note"], 2, 0),
            ("note\nred,green\nblue,black\n", vec!["note"], 2, 0),
            ("street\nMain St, Springfield\nElm St, 12\nOak St, 5\n", vec!["street"], 3, 0),
            ("name\nRome\nOslo\nParis\nParis,France\nBerlin,3\nBern,4\n", vec!["name"], 6, 0),
            ("price\n1,5\n2,5\n3,5\n", vec!["price"], 3, 0),
            ("city\nRome,\nOslo,30\nBern,20\n", vec!["city"], 3, 0),
            ("city\nRome,10\nOslo,30\n", vec!["city"], 2, 0),
            ("Sales 2026\ncity,amount\nRome,30\nOslo,20\n50\n", vec!["Sales 2026"], 4, 0),
            // A header that starts with `#`, as wide as the rows, wider or narrower.
            ("#id,city\n1,Rome\n2,Oslo\n", vec!["#id", "city"], 2, 0),
            ("# id, city\n1,Rome\n", vec!["# id", " city"], 1, 0),
            ("#id,a,b\n1,x\n2,y\n", vec!["#id", "a", "b"], 2, 0),
            ("#name,x\nRome,a,1\nOslo,c,4\nBern,d,5\n", vec!["#name", "x"], 3, 0),
            ("#version: 2, build 7\nid,name,qty\n1,a,2\n2,b,3\n", vec!["id", "name", "qty"], 2, 1),
            ("#a, b\nReport\nid,name,qty\n1,a,2\n2,b,3\n", vec!["id", "name", "qty"], 2, 2),
            ("Sales, 2026\na,b,c\nx,2,3\ny,2,3\n", vec!["Sales", " 2026"], 3, 0),
            // #2113: a title that holds another separator than the table.
            ("name;note\nx,y\nA,1\nB,2\n", vec!["x", "y"], 2, 1),
            ("Sales, 2026\nname;n\nAda;40\nBo;2\n", vec!["name", "n"], 2, 1),
            ("Sales, 2026\nBy me, today\n\nname;n\nAda;40\nBo;2\n", vec!["name", "n"], 2, 2),
            // A header whose rows hold another separator too.
            ("city;n\nRome,x,IT;1\nOslo,3,NO;2\nBern,4,CH;3\n", vec!["city", "n"], 3, 0),
            ("city, country;n;m\nRome,IT;1,5;a\nOslo,NO;2,5;b\n", vec!["city, country", "n", "m"], 2, 0),
            ("name;note\nAda;a,b\nBo\nCy;c,d\n", vec!["name", "note"], 3, 0),
            ("title\ncity,amount\n", vec!["title"], 1, 0),
            ("sep=;\n", vec!["sep=", ""], 0, 0),
        ] {
            std::fs::write(&p, text).unwrap();
            let mut s = open(&p, "sheet");
            s.event(Event::Tick).unwrap();
            assert_eq!(s.tables[0].columns, columns, "{text:?}");
            assert_eq!((s.count_of(0).0, &s.status), (Count::Exact(count), &said(lines)), "{text:?}");
            assert_eq!(rows(&mut s, 1, 0..count).len() as u64, count, "{text:?}");
        }
        // An empty cell at a line's end is a cell.
        let tsv = temp("title.tsv");
        for (text, columns) in [("Report\nname\t\nRome\t30\nOslo\t20\n", vec!["Report"]), ("Report\nname\tn\tnote\nRome\t30\t\nOslo\t20\t\n", vec!["name", "n", "note"])] {
            std::fs::write(&tsv, text).unwrap();
            assert_eq!(open(&tsv, "sheet").tables[0].columns, columns, "{text:?}");
        }
        std::fs::remove_dir_all(tsv.parent().unwrap()).unwrap();
        // More rows than one mark: each found, in the table and as a line of the text.
        let many: String = (0..700).map(|i| format!("r{i};{i}\n")).collect();
        std::fs::write(&p, format!("Title\n\n# by x\nname;n\n{many}")).unwrap();
        let mut s = open(&p, "sheet");
        s.event(Event::Tick).unwrap();
        assert_eq!(s.status, said(2), "blank lines are not counted");
        assert_eq!(rows(&mut s, 1, 600..601), [["r600", "600"]]);
        let id = s.text_block().unwrap();
        let mut a = Arena::default();
        s.view(&mut a);
        assert!(a.blocks.iter().any(|b| matches!(b.block, Block::Text { lines: Count::Exact(704), .. })), "every line of the text");
        for (from, want) in [(0, ["Title", ""]), (2, ["# by x", "name;n"]), (3, ["name;n", "r0;0"]), (604, ["r600;600", "r601;601"])] {
            s.fetch(id, 0, Want::Lines(from..from + 2)).unwrap();
            let mut a = Arena::default();
            s.chunk(&mut a);
            let lines: Vec<&str> = a.lines.iter().map(|l| if l.is_empty() { "" } else { a.str(&a.spans[l.start as usize].text) }).collect();
            assert_eq!(lines, want, "from {from}");
        }
        s.index.lock().unwrap()[0].cut = true;
        for _ in 0..2 {
            s.event(Event::Tick).unwrap();
            assert_eq!(s.status, format!("{} · {}", crate::t!("preview.count_stopped"), said(2)), "both are said");
        }
        drop(s);
        std::fs::remove_dir_all(p.parent().unwrap()).unwrap();
    }

    /// #1801: a CR alone ends a line (old Mac text), CR LF stays one line end, and a record
    /// without any line end stops at `MAX_RECORD` instead of running to the file's end.
    #[test]
    fn csv_ends_lines_at_a_lone_cr_and_records_at_their_bound() {
        let p = temp("mac.csv");
        std::fs::write(&p, "city;people\rAarhus;370000\rOdense;210000\r\nAalborg;220000\r").unwrap();
        let mut s = open(&p, "sheet");
        s.event(Event::Tick).unwrap();
        assert_eq!(s.tables[0].columns, ["city", "people"], "the header alone, its separator found on its own line");
        assert_eq!(s.count_of(0).0, Count::Exact(3));
        assert_eq!(rows(&mut s, 1, 0..3), [["Aarhus", "370000"], ["Odense", "210000"], ["Aalborg", "220000"]]);
        let id = s.text_block().unwrap();
        s.fetch(id, 0, Want::Lines(0..10)).unwrap();
        let mut a = Arena::default();
        s.chunk(&mut a);
        let lines: Vec<&str> = a.lines.iter().map(|l| a.str(&a.spans[l.start as usize].text)).collect();
        assert_eq!(lines, ["city;people", "Aarhus;370000", "Odense;210000", "Aalborg;220000"]);
        drop(s);
        std::fs::remove_dir_all(p.parent().unwrap()).unwrap();
        // CR CR LF, as some programs write: one line end, not a blank row after each.
        let p = temp("crcrlf.csv");
        std::fs::write(&p, "a,b\r\r\n1,2\r\r\n3,4\r\r\n").unwrap();
        let mut s = open(&p, "sheet");
        s.event(Event::Tick).unwrap();
        assert_eq!(s.count_of(0).0, Count::Exact(2));
        assert_eq!(rows(&mut s, 1, 0..2), [["1", "2"], ["3", "4"]]);
        drop(s);
        std::fs::remove_dir_all(p.parent().unwrap()).unwrap();
        // No line end at all: each record is read to the bound, and the next goes on from there.
        let text = "x".repeat(MAX_RECORD as usize * 3 + 5);
        let mut r = std::io::BufReader::with_capacity(4096, std::io::Cursor::new(text.as_bytes()));
        let mut cells = vec![];
        let mut lens = vec![];
        loop {
            let n = record(&mut r, b',', Some(&mut cells), None).unwrap();
            if n == 0 {
                break;
            }
            assert_eq!(cells.len(), 1);
            assert_eq!(cells[0].ends_with(&[0]), n == MAX_RECORD, "a record cut at the bound shows its field cut");
            lens.push(n);
        }
        assert_eq!(lens, [MAX_RECORD, MAX_RECORD, MAX_RECORD, 5], "no record past the bound, no byte lost");
    }

    /// #1801: a view or a table without rowid is sorted and filtered in one query, its shown rows'
    /// cells kept, so a screen of them runs none; past `KEPT` a screen is one query, not one a run.
    #[test]
    fn a_view_is_sorted_in_one_query_and_shown_from_it() {
        let queries = || QUERIES.with(|q| q.get());
        let p = temp("views.db");
        let db = rusqlite::Connection::open(&p).unwrap();
        db.execute_batch("CREATE TABLE t(id INTEGER PRIMARY KEY, name TEXT, pad TEXT); CREATE VIEW small AS SELECT id, name FROM t WHERE id <= 300; CREATE VIEW big AS SELECT id, name, pad FROM t; CREATE TABLE w(k INTEGER PRIMARY KEY, name TEXT) WITHOUT ROWID;").unwrap();
        let tx = db.unchecked_transaction().unwrap();
        for i in 1..=3000i64 {
            // Sorted by name, neighbours in the file are far apart on screen.
            let name = format!("n{:05}", (i * 7919) % 3001);
            tx.execute("INSERT INTO t VALUES (?1, ?2, ?3)", rusqlite::params![i, name, "p".repeat(40)]).unwrap();
            tx.execute("INSERT INTO w VALUES (?1, ?2)", rusqlite::params![i, name]).unwrap();
        }
        tx.commit().unwrap();
        drop(db);
        let mut s = open(&p, "sqlite");
        let names: Vec<&str> = s.tables.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(names, ["t", "w", "big", "small"]);
        let block = |s: &Tables, name: &str| s.tables.iter().position(|t| t.name == name).unwrap() as u32 + 1;
        let expect = |ids: Range<i64>| {
            let mut all: Vec<String> = ids.map(|i| format!("n{:05}", (i * 7919) % 3001)).collect();
            all.sort();
            all
        };
        for (name, ids, fits) in [("small", 1..301, true), ("w", 1..3001, false), ("big", 1..3001, false)] {
            let b = block(&s, name);
            let before = queries();
            s.event(Event::Sort(b, 1, false)).unwrap();
            assert_eq!(queries() - before, 1, "{name}: sorted in one query");
            assert_eq!(s.tables[b as usize - 1].kept.is_some(), fits, "{name}: its cells kept while they fit");
            let before = queries();
            let got: Vec<String> = rows(&mut s, b, 0..50).into_iter().map(|r| r[1].clone()).collect();
            assert_eq!(queries() - before, u64::from(!fits), "{name}: a screen in at most one query");
            assert_eq!(got, expect(ids.clone())[..50], "{name}: in order");
            // Filtered, still sorted, still one query.
            let before = queries();
            s.event(Event::Query(Some(b), "N000")).unwrap();
            assert_eq!(queries() - before, 1);
            let want: Vec<String> = expect(ids).into_iter().filter(|n| n.starts_with("n000")).collect();
            let shown = s.count_of(b as usize - 1).0.get();
            assert_eq!(shown, want.len() as u64);
            let got: Vec<String> = rows(&mut s, b, 0..shown).into_iter().map(|r| r[1].clone()).collect();
            assert_eq!(got, want);
            s.event(Event::Query(Some(b), "")).unwrap();
        }
        drop(s);
        std::fs::remove_dir_all(p.parent().unwrap()).unwrap();
    }

    /// #1801: a dBase text field as long as FoxPro allows is cut as every other format's cell, and
    /// a DOS code page's characters come from its table.
    #[test]
    fn dbase_cells_are_cut() {
        let p = temp("long.dbf");
        let len = 4000usize;
        let mut b = vec![0u8; 32];
        b[0] = 0x03;
        b[1..4].copy_from_slice(&[126, 10, 19]);
        b[4..8].copy_from_slice(&2u32.to_le_bytes());
        b[8..10].copy_from_slice(&(32u16 + 32 + 1).to_le_bytes());
        b[10..12].copy_from_slice(&(len as u16 + 1).to_le_bytes());
        b[29] = 0x01;
        let mut desc = [0u8; 32];
        desc[..4].copy_from_slice(b"LONG");
        desc[11] = b'C';
        desc[16] = (len & 0xff) as u8;
        desc[17] = (len >> 8) as u8;
        b.extend(desc);
        b.push(0x0d);
        for fill in [b'y', 0x81] {
            b.push(b' ');
            b.extend(std::iter::repeat_n(fill, len));
        }
        b.push(0x1a);
        std::fs::write(&p, b).unwrap();
        let mut s = open(&p, "sqlite");
        let got = rows(&mut s, 1, 0..2);
        for row in &got {
            assert!(row[0].ends_with('…') && row[0].chars().count() == CELL, "cut to a cell: {}", row[0].chars().count());
        }
        assert!(got[1][0].starts_with("üüü"), "code page 437 from its table");
        drop(s);
        std::fs::remove_dir_all(p.parent().unwrap()).unwrap();
    }
}
