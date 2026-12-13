//! Tables on the preview blocks (#1355): a SQLite database, a dBase table, a Parquet file, and
//! CSV or TSV text. Each table is a `table` block of its own in `tabs`, its rows fetched by
//! range, sorted by a column and filtered by a query; a `fields` block gives the columns' types.
//!
//! Every row can be reached without reading the file again: a thread counts the rows once
//! (as today's preview counted a database's tables, and the viewer a text file's lines) and keeps
//! where every [`CHECK`]th row starts (a byte offset, a rowid, a record number), so a range
//! is read from the mark before it. Until the count is done a table's count is "at least" and
//! the view is busy.

use std::io::{BufRead, BufReader, Seek, SeekFrom};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use super::{
    Arena, Block, Count, Error, Event, Files, Got, Kind, Next, Offer, Preview, Source, Span, Want,
};

/// Every this many rows a table keeps where the next starts.
const CHECK: u64 = 256;
/// Characters shown of a value.
const CELL: usize = 200;

/// The formats read here, by `viewers` kind and ending.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Format {
    Sqlite,
    Dbf,
    Parquet,
    Csv,
}

impl Format {
    fn of(kind: &str, path: &Path) -> Option<Format> {
        let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
        match (kind, ext.as_str()) {
            ("sqlite", "dbf") => Some(Format::Dbf),
            ("sqlite", _) => Some(Format::Sqlite),
            ("parquet", _) => Some(Format::Parquet),
            ("sheet", "csv" | "tsv") => Some(Format::Csv),
            _ => None,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Format::Sqlite => "SQLite",
            Format::Dbf => "dBase",
            Format::Parquet => "Parquet",
            Format::Csv => "CSV",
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
}

#[derive(Debug)]
struct Table {
    /// The name queries use.
    name: String,
    /// The tab's label: a view says it is one.
    label: String,
    columns: Vec<String>,
    /// The columns' types, where the format has them.
    types: Vec<String>,
    revision: u32,
    sorted: Option<(u32, bool)>,
    query: String,
    /// The rows shown, by number, when sorted or filtered.
    order: Option<Vec<u64>>,
    /// SQLite: whether rows are found by rowid.
    rowid: bool,
}

/// What a session reads its rows with.
enum Data {
    Sqlite(rusqlite::Connection),
    Dbf(std::fs::File, crate::dbf::Table),
    Parquet(parquet::file::reader::SerializedFileReader<std::fs::File>),
    Csv { file: BufReader<super::Reader>, sep: u8, utf8: bool, body: u64 },
}

impl std::fmt::Debug for Data {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Data")
    }
}

/// A session on a file of tables.
#[derive(Debug)]
pub struct Tables {
    format: Format,
    data: Data,
    tables: Vec<Table>,
    index: Arc<Mutex<Vec<Index>>>,
    /// The counts the last view gave, and whether counting goes on: a tick that finds them
    /// grown asks for the view again.
    seen: Vec<(u64, bool)>,
    stop: Arc<AtomicBool>,
    files: Files,
    /// What the last fetch got: rows, or hit numbers.
    rows: Vec<Vec<String>>,
    hits: Option<Vec<u64>>,
    status: String,
}

impl Drop for Tables {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// A value as a cell shows it: on one line, cut to `CELL` characters.
fn cell(s: &str) -> String {
    let mut out: String = s.chars().take(CELL + 1).map(|c| if c.is_control() { ' ' } else { c }).collect();
    if out.chars().count() > CELL {
        out = out.chars().take(CELL - 1).chain(['…']).collect();
    }
    out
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

fn parquet_value(v: &parquet::record::Field) -> String {
    cell(&match v {
        parquet::record::Field::Str(s) => s.clone(),
        v => v.to_string(),
    })
}

fn read_only(path: &Path) -> Result<rusqlite::Connection, Error> {
    use rusqlite::OpenFlags;
    rusqlite::Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX).map_err(|e| Error::Failed(e.to_string()))
}

/// One record of CSV text from `r`: its length in bytes (0 at the end), and its fields into
/// `cells` when given, quotes taken off and `""` inside them made `"`. A line break inside
/// quotes stays in its field.
fn record(r: &mut impl BufRead, sep: u8, mut cells: Option<&mut Vec<Vec<u8>>>) -> std::io::Result<u64> {
    let (mut taken, mut quoted, mut closed) = (0u64, false, false);
    let mut field = Vec::new();
    if let Some(c) = cells.as_deref_mut() {
        c.clear();
    }
    let end = |field: &mut Vec<u8>, cells: &mut Option<&mut Vec<Vec<u8>>>| {
        if let Some(c) = cells.as_deref_mut() {
            c.push(std::mem::take(field));
        }
    };
    loop {
        let buf = r.fill_buf()?;
        if buf.is_empty() {
            if taken > 0 {
                end(&mut field, &mut cells);
            }
            return Ok(taken);
        }
        let (mut used, mut done) = (0, false);
        for &b in buf {
            used += 1;
            if quoted {
                if b == b'"' {
                    (quoted, closed) = (false, true);
                } else if cells.is_some() {
                    field.push(b);
                }
                continue;
            }
            let after_quote = std::mem::take(&mut closed);
            match b {
                // `""` inside quotes: one quote, and still inside.
                b'"' if after_quote => {
                    quoted = true;
                    if cells.is_some() {
                        field.push(b'"');
                    }
                }
                b'"' => quoted = true,
                b'\n' => {
                    done = true;
                    break;
                }
                b'\r' => {}
                _ if b == sep => end(&mut field, &mut cells),
                _ if cells.is_some() => field.push(b),
                _ => {}
            }
        }
        r.consume(used);
        taken += used as u64;
        if done {
            end(&mut field, &mut cells);
            return Ok(taken);
        }
    }
}

/// The separator of CSV text, by its first line: the one of comma, semicolon and tab it holds
/// most of (a semicolon where a comma is the decimal mark); a `.tsv` is tab.
fn separator(path: &Path, head: &[u8]) -> u8 {
    if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("tsv")) {
        return b'\t';
    }
    let line = head.split(|&b| b == b'\n').next().unwrap_or_default();
    [b',', b';', b'\t'].into_iter().max_by_key(|s| (line.iter().filter(|b| *b == s).count(), *s == b',')).unwrap_or(b',')
}

impl Tables {
    /// Whether this session shows a file of `kind`: the formats read here, their module on.
    pub fn reads(kind: &str, path: &Path) -> bool {
        Format::of(kind, path).is_some() && crate::modules::off_for(kind).is_none()
    }

    fn path(files: &Files) -> Result<PathBuf, Error> {
        match files.source(0) {
            Some(Source::Path(p)) => Ok(p),
            None => Err(Error::Failed("no file".into())),
        }
    }

    fn start(files: Files, kind: &str) -> Result<Tables, Error> {
        let path = Tables::path(&files)?;
        let format = Format::of(kind, &path).ok_or_else(|| Error::Failed(kind.into()))?;
        let table = |name: String, columns: Vec<String>, types: Vec<String>, rowid: bool| Table { label: name.clone(), name, columns, types, revision: 0, sorted: None, query: String::new(), order: None, rowid };
        let mut index: Vec<Index> = vec![];
        let (data, tables) = match format {
            Format::Sqlite => {
                let db = read_only(&path)?;
                let listed: Vec<(String, String)> = db
                    .prepare("SELECT name, type FROM sqlite_master WHERE type IN ('table', 'view') AND name NOT LIKE 'sqlite_%' ORDER BY type, name")
                    .and_then(|mut q| q.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect())
                    .map_err(|e| Error::Failed(e.to_string()))?;
                let mut tables = vec![];
                for (name, kind) in listed {
                    let mut columns = vec![];
                    let mut types = vec![];
                    if let Ok(mut q) = db.prepare(&format!("SELECT name, type FROM pragma_table_info({})", quoted_text(&name))) {
                        let _ = q.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))).map(|it| {
                            for (c, t) in it.flatten() {
                                columns.push(c);
                                types.push(t);
                            }
                        });
                    }
                    // A table has a rowid unless it says WITHOUT ROWID; a view has none.
                    let rowid = kind == "table" && db.prepare(&format!("SELECT rowid FROM {} LIMIT 0", quoted(&name))).is_ok();
                    let label = if kind == "view" { crate::t!("preview.view", "name" => name) } else { name.clone() };
                    tables.push(Table { label, ..table(name, columns, types, rowid) });
                    index.push(Index::default());
                }
                (Data::Sqlite(db), tables)
            }
            Format::Dbf => {
                let (f, t) = crate::dbf::open(&path).ok_or_else(|| Error::Failed(crate::t!("dbf.not_a_table")))?;
                let name = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
                let columns = t.fields.iter().map(|f| f.name.clone()).collect();
                let types = t.fields.iter().map(|f| if f.decimals > 0 { format!("{}({},{})", f.kind, f.len, f.decimals) } else { format!("{}({})", f.kind, f.len) }).collect();
                index.push(Index::default());
                (Data::Dbf(f, t), vec![table(name, columns, types, false)])
            }
            Format::Parquet => {
                use parquet::file::reader::{FileReader, SerializedFileReader};
                let r = SerializedFileReader::new(std::fs::File::open(&path)?).map_err(|e| Error::Failed(e.to_string()))?;
                let meta = r.metadata().file_metadata();
                let columns = meta.schema_descr().columns().iter().map(|c| c.path().string()).collect();
                let types = meta.schema_descr().columns().iter().map(|c| c.physical_type().to_string()).collect();
                index.push(Index { rows: meta.num_rows().max(0) as u64, marks: vec![], done: true });
                let name = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
                (Data::Parquet(r), vec![table(name, columns, types, false)])
            }
            Format::Csv => {
                let mut file = BufReader::new(files.open(0)?);
                let head = file.fill_buf()?.to_vec();
                let sep = separator(&path, &head);
                let utf8 = crate::view::is_utf8(&head);
                // A byte order mark is no part of the first column's name.
                if head.starts_with(&[0xef, 0xbb, 0xbf]) {
                    file.consume(3);
                }
                let mut names = vec![];
                let body = record(&mut file, sep, Some(&mut names))? + if head.starts_with(&[0xef, 0xbb, 0xbf]) { 3 } else { 0 };
                let columns = names.iter().map(|n| cell(&crate::view::decode_line(n, utf8))).collect();
                index.push(Index::default());
                let name = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
                (Data::Csv { file, sep, utf8, body }, vec![table(name, columns, vec![], false)])
            }
        };
        let s = Tables {
            format,
            data,
            seen: vec![(0, true); tables.len()],
            tables,
            index: Arc::new(Mutex::new(index)),
            stop: Arc::new(AtomicBool::new(false)),
            files,
            rows: vec![],
            hits: None,
            status: String::new(),
        };
        s.count(path);
        Ok(s)
    }

    /// Counts every table's rows on a thread of its own, keeping the marks.
    fn count(&self, path: PathBuf) {
        let (index, stop, work) = (self.index.clone(), self.stop.clone(), self.files.work().clone());
        let names: Vec<(String, bool)> = self.tables.iter().map(|t| (t.name.clone(), t.rowid)).collect();
        let set = move |t: usize, rows: u64, mark: Option<u64>, done: bool| {
            let mut i = index.lock().unwrap_or_else(|e| e.into_inner());
            let x = &mut i[t];
            if let Some(m) = mark {
                x.marks.push(m);
            }
            x.rows = rows;
            x.done = done;
        };
        let csv = match &self.data {
            Data::Csv { sep, body, .. } => Some((*sep, *body)),
            _ => None,
        };
        let (format, files) = (self.format, self.files.clone());
        std::thread::spawn(move || {
            let alive = || !stop.load(Ordering::Relaxed);
            match format {
                Format::Parquet => {}
                Format::Sqlite => {
                    let Ok(db) = read_only(&path) else { return };
                    for (t, (name, rowid)) in names.iter().enumerate() {
                        let mut n = 0u64;
                        if *rowid {
                            let Ok(mut q) = db.prepare(&format!("SELECT rowid FROM {} ORDER BY rowid", quoted(name))) else { continue };
                            let Ok(mut it) = q.query([]) else { continue };
                            while let Ok(Some(r)) = it.next() {
                                if !alive() {
                                    return;
                                }
                                if n % CHECK == 0 {
                                    set(t, n, Some(r.get::<_, i64>(0).unwrap_or(0) as u64), false);
                                }
                                n += 1;
                            }
                        } else {
                            n = db.query_row(&format!("SELECT count(*) FROM {}", quoted(name)), [], |r| r.get::<_, i64>(0)).unwrap_or(0).max(0) as u64;
                        }
                        work.made(n);
                        set(t, n, None, true);
                    }
                }
                Format::Dbf => {
                    let Some((mut f, table)) = crate::dbf::open(&path) else { return };
                    let mut n = 0u64;
                    table.each_from(&mut f, 0, false, |at, _| {
                        if n % CHECK == 0 {
                            set(0, n, Some(at), false);
                        }
                        n += 1;
                        alive()
                    });
                    work.made(n);
                    set(0, n, None, true);
                }
                Format::Csv => {
                    let Some((sep, body)) = csv else { return };
                    let Ok(mut r) = files.open(0) else { return };
                    let _ = r.seek(SeekFrom::Start(body));
                    let mut r = BufReader::with_capacity(1 << 16, r);
                    let (mut n, mut at) = (0u64, body);
                    while alive() {
                        let Ok(len) = record(&mut r, sep, None) else { break };
                        if len == 0 {
                            break;
                        }
                        if n % CHECK == 0 {
                            set(0, n, Some(at), false);
                        }
                        at += len;
                        n += 1;
                        if n % (CHECK * 64) == 0 {
                            set(0, n, None, false);
                        }
                    }
                    work.made(n);
                    set(0, n, None, true);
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
        let work = self.files.work().clone();
        let before = out.len();
        match &mut self.data {
            Data::Sqlite(db) => {
                let table = &self.tables[t];
                let name = quoted(&table.name);
                // From the mark's rowid, else (a view, a table without rowid) by OFFSET.
                let (sql, at) = match mark {
                    Some(m) if table.rowid => (format!("SELECT * FROM {name} WHERE rowid >= ?1 ORDER BY rowid LIMIT ?2 OFFSET ?3"), m as i64),
                    _ => (format!("SELECT * FROM {name} WHERE ?1 = ?1 LIMIT ?2 OFFSET ?3"), 0),
                };
                let failed = |e: rusqlite::Error| Error::Failed(e.to_string());
                let mut q = db.prepare_cached(&sql).map_err(failed)?;
                let n = q.column_count();
                let mut it = q.query(rusqlite::params![at, take as i64, skip as i64]).map_err(failed)?;
                while let Ok(Some(r)) = it.next() {
                    out.push((0..n).map(|i| r.get_ref(i).map(sqlite_value).unwrap_or_default()).collect());
                }
            }
            Data::Dbf(f, table) => {
                let (start, mut skip) = (mark.unwrap_or(0), if mark.is_some() { skip } else { from });
                table.each_from(f, start, true, |_, row| {
                    if skip > 0 {
                        skip -= 1;
                    } else {
                        out.push(row);
                    }
                    out.len() < want
                });
            }
            Data::Parquet(r) => {
                use parquet::file::reader::FileReader;
                let mut first = 0u64;
                for g in 0..r.num_row_groups() {
                    let rows = r.metadata().row_group(g).num_rows().max(0) as u64;
                    if first + rows > from && out.len() < want {
                        let group = r.get_row_group(g).map_err(|e| Error::Failed(e.to_string()))?;
                        let it = group.get_row_iter(None).map_err(|e| Error::Failed(zstd(e.to_string())))?;
                        for row in it.skip(from.saturating_sub(first) as usize).take(want - out.len()) {
                            let row = row.map_err(|e| Error::Failed(zstd(e.to_string())))?;
                            out.push(row.get_column_iter().map(|(_, v)| parquet_value(v)).collect());
                        }
                    }
                    first += rows;
                    if out.len() >= want {
                        break;
                    }
                }
            }
            Data::Csv { file, sep, utf8, body } => {
                file.seek(SeekFrom::Start(mark.unwrap_or(*body)))?;
                let mut cells = vec![];
                let mut skip = if mark.is_some() { skip } else { from };
                while out.len() < want {
                    if record(file, *sep, (skip == 0).then_some(&mut cells))? == 0 {
                        break;
                    }
                    if skip > 0 {
                        skip -= 1;
                        continue;
                    }
                    out.push(cells.iter().map(|c| cell(&crate::view::decode_line(c, *utf8))).collect());
                }
            }
        }
        work.made((out.len() - before) as u64);
        Ok(())
    }

    /// Rows `range` of table `t` as shown: sorted and filtered, else in the file's order.
    fn shown(&mut self, t: usize, range: Range<u64>) -> Result<Vec<Vec<String>>, Error> {
        let mut out = vec![];
        match self.tables[t].order.as_ref().map(|o| o[(range.start as usize).min(o.len())..(range.end as usize).min(o.len())].to_vec()) {
            None => self.read(t, range.start, range.end - range.start, &mut out)?,
            Some(nums) => {
                for n in nums {
                    self.read(t, n, 1, &mut out)?;
                }
            }
        }
        Ok(out)
    }

    /// Sorts and filters table `t` again, reading every row once.
    fn order(&mut self, t: usize) -> Result<(), Error> {
        let (sorted, query) = (self.tables[t].sorted, self.tables[t].query.to_lowercase());
        self.tables[t].revision += 1;
        if sorted.is_none() && query.is_empty() {
            self.tables[t].order = None;
            return Ok(());
        }
        let rows = self.index.lock().unwrap_or_else(|e| e.into_inner())[t].rows;
        let mut keyed: Vec<(String, u64)> = vec![];
        let mut chunk = vec![];
        let mut at = 0;
        // shortcut: every row is read here, on the event's thread; a table of millions of rows
        // stalls the app a few seconds. Move it to the counting thread when users ask.
        while at < rows {
            chunk.clear();
            self.read(t, at, CHECK * 16, &mut chunk)?;
            if chunk.is_empty() {
                break;
            }
            for (i, row) in chunk.iter_mut().enumerate() {
                if !query.is_empty() && !row.iter().any(|c| c.to_lowercase().contains(&query)) {
                    continue;
                }
                let key = sorted.and_then(|(c, _)| row.get_mut(c as usize)).map(std::mem::take).unwrap_or_default();
                keyed.push((key, at + i as u64));
            }
            at += chunk.len() as u64;
        }
        if let Some((_, desc)) = sorted {
            keyed.sort_by(|a, b| {
                let o = match (a.0.trim().parse::<f64>(), b.0.trim().parse::<f64>()) {
                    (Ok(x), Ok(y)) => x.total_cmp(&y),
                    (Ok(_), Err(_)) => std::cmp::Ordering::Less,
                    (Err(_), Ok(_)) => std::cmp::Ordering::Greater,
                    _ => a.0.to_lowercase().cmp(&b.0.to_lowercase()),
                }
                .then(a.1.cmp(&b.1));
                if desc { o.reverse() } else { o }
            });
        }
        self.tables[t].order = Some(keyed.into_iter().map(|(_, n)| n).collect());
        Ok(())
    }

    /// How many rows table `t` shows, and whether counting goes on.
    fn count_of(&self, t: usize) -> (u64, bool) {
        if let Some(o) = &self.tables[t].order {
            return (o.len() as u64, false);
        }
        let i = self.index.lock().unwrap_or_else(|e| e.into_inner());
        (i[t].rows, !i[t].done)
    }

    /// The table a block id names: block 1 + t.
    fn table_of(&self, block: u32) -> Result<usize, Error> {
        let t = block.checked_sub(1).map(|t| t as usize).filter(|&t| t < self.tables.len());
        t.ok_or_else(|| Error::Failed(format!("no block {block}")))
    }
}

fn zstd(e: String) -> String {
    if e.contains("zstd") || e.contains("ZSTD") { crate::t!("preview.parquet_zstd") } else { e }
}

/// A name as an SQL string literal.
fn quoted_text(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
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
            Event::Tick => {
                let now: Vec<(u64, bool)> = (0..self.tables.len()).map(|t| self.count_of(t)).collect();
                if now == self.seen {
                    return Ok(Next::Same);
                }
                self.seen = now;
                Ok(Next::View)
            }
            Event::Sort(block, column, desc) => {
                let t = self.table_of(block)?;
                if column as usize >= self.tables[t].columns.len() {
                    return Ok(Next::Same);
                }
                self.tables[t].sorted = Some((column, desc));
                self.order(t)?;
                self.seen[t] = self.count_of(t);
                Ok(Next::View)
            }
            Event::Query(block, text) => {
                let which: Vec<usize> = match block {
                    Some(b) => vec![self.table_of(b)?],
                    None => (0..self.tables.len()).collect(),
                };
                for t in which {
                    self.tables[t].query = text.trim().to_string();
                    self.order(t)?;
                    self.seen[t] = self.count_of(t);
                }
                Ok(Next::View)
            }
            _ => Ok(Next::Same),
        }
    }

    fn view<'s>(&'s self, out: &mut Arena<'s>) {
        out.head.title = self.format.name().into();
        out.head.busy = self.seen.iter().any(|s| s.1);
        out.head.status = self.status.as_str().into();
        let n = self.tables.len() as u32;
        let schema = self.tables.iter().any(|t| !t.types.is_empty());
        // Block 0 the tabs, 1 + t table t, 1 + n the columns' types.
        let start = out.texts.len() as u32;
        out.texts(self.tables.iter().map(|t| t.label.as_str()));
        if schema {
            let label = out.make(format_args!("{}", crate::t!("preview.schema")));
            out.text(label);
        }
        let labels = start..out.texts.len() as u32;
        let tabs = out.block(0, 0, Block::Tabs { labels: labels.clone(), children: 0..0, shown: 0 });
        let mut kids = vec![];
        for (t, table) in self.tables.iter().enumerate() {
            let columns = out.texts(table.columns.iter().map(String::as_str));
            let (rows, more) = self.seen[t];
            let rows = if more { Count::AtLeast(rows) } else { Count::Exact(rows) };
            kids.push(out.block(1 + t as u32, table.revision, Block::Table { columns, rows, sorted: table.sorted, query: true }));
        }
        if schema {
            let start = out.pairs.len() as u32;
            for table in &self.tables {
                for (c, ty) in table.columns.iter().zip(&table.types) {
                    let name = if n > 1 { out.make(format_args!("{}.{c}", table.name)) } else { c.as_str().into() };
                    out.pairs.push((name, ty.as_str().into()));
                }
            }
            kids.push(out.block(1 + n, 0, Block::Fields { pairs: start..out.pairs.len() as u32 }));
        }
        let first = out.children.len() as u32;
        out.children.extend(kids);
        out.blocks[tabs as usize].block = Block::Tabs { labels, children: first..out.children.len() as u32, shown: 0 };
    }

    fn fetch(&mut self, block: u32, revision: u32, want: Want) -> Result<(), Error> {
        let t = self.table_of(block)?;
        if revision != self.tables[t].revision {
            return Err(Error::Stale);
        }
        let (count, _) = self.count_of(t);
        match want {
            Want::Rows(r) => {
                let end = r.end.min(r.start.saturating_add(super::MAX_ROWS)).min(count);
                self.hits = None;
                self.rows = if r.start < end { self.shown(t, r.start..end)? } else { vec![] };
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
        let Block::Tabs { labels, .. } = &a.blocks[0].block else { panic!("tabs first") };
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
        assert_eq!(names, ["k", "we\"ird", "v (view)", "Schema"]);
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
        let Block::Table { columns, rows: n, .. } = &a.blocks[1].block else { panic!() };
        assert_eq!(a.texts[columns.start as usize..columns.end as usize].iter().map(|t| a.str(t)).collect::<Vec<_>>(), ["name", "note"]);
        assert_eq!(*n, Count::Exact(702));
        assert_eq!(rows(&mut s, 1, 0..1), [["Ada; L", "said \"hi\"  then left"]], "quotes; a line break in a cell is a space");
        assert_eq!(rows(&mut s, 1, 513..514), [["r512", "188"]]);
        assert_eq!(rows(&mut s, 1, 701..702), [["last", "no newline"]]);
        s.event(Event::Sort(1, 1, false)).unwrap();
        assert_eq!(rows(&mut s, 1, 0..2), [["r699", "1"], ["r698", "2"]], "numbers as numbers");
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
        let p = temp("a.parquet");
        let schema = Arc::new(parquet::schema::parser::parse_message_type("message m { required int64 id; required binary city (UTF8); }").unwrap());
        let props = Arc::new(parquet::file::properties::WriterProperties::builder().set_compression(parquet::basic::Compression::SNAPPY).build());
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
        assert_eq!((names.len(), tables[0].1), (2, Count::Exact(6)), "the table and its schema");
        assert_eq!(rows(&mut s, 1, 1..4), [["1", "Odense"], ["2", "Aarhus"], ["3", "Odense"]]);
        s.event(Event::Sort(1, 0, true)).unwrap();
        assert_eq!(rows(&mut s, 1, 0..1), [["5", "Odense"]]);
        std::fs::remove_dir_all(p.parent().unwrap()).unwrap();
    }
}
