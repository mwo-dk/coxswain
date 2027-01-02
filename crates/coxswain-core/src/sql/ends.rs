//! A CSV whose lines do not all end alike (LF and CRLF, as when two programs wrote to it), which
//! DuckDB's strict reading refuses. Its loose reading (`strict_mode = false`) takes such a file,
//! and is not to be trusted with it: of `"x"y,2` it keeps `x`, and where a line end falls on the
//! edge of its buffer (32 MB) it loses a row or puts a line end into a value, without a word. So
//! the file is read here, by the preview's own reader, into a table; and only a file with nothing
//! to guess about is.

use super::book::{Kind, column_type, fits, kind};
use super::{VIEW, duck::Db, ident, literal, sniffed};
use crate::preview::tables::{MAX_FIELDS, record, separator};
use std::io::{BufRead, BufReader, Seek, SeekFrom};
use std::path::Path;

/// The size of the rows added before the appender writes them to its table, so its buffer stays
/// small: their bytes, or 16 for each field (its place in the buffer) where most are empty.
const FLUSH: u64 = 16 << 20;

/// A CSV [`mixed`] found clean: its separator, and the type each column takes.
pub(super) struct Clean {
    sep: u8,
    /// With the first row among the values.
    types: Vec<&'static str>,
    /// Where the first row names the columns.
    below: Vec<&'static str>,
}

/// [`load`]'s error where DuckDB does not find the columns found here.
pub(super) const UNSURE: &str = "coxswain: DuckDB finds other columns in this CSV";

/// Where the reading is in a record.
#[derive(Clone, Copy, PartialEq)]
enum At {
    /// At a field's start, the one place a quote opens one.
    Start,
    Field,
    Quoted,
    /// After a quote inside a quoted field: its end, or the first of `""`.
    Closed,
    /// After a carriage return, which must be a line end's.
    Return,
}

/// A CSV with both kinds of line end and nothing else to mind, whose every field the preview's
/// reader gives whole and as text; None for any other file. Reads the file twice, holding none.
pub(super) fn mixed(path: &Path) -> Option<Clean> {
    let sep = both_ends(path)?;
    let mut kinds: Vec<Vec<Kind>> = vec![];
    let mut first: Option<Vec<String>> = None;
    each(path, sep, |cells, _| {
        if first.is_none() {
            first = Some(cells.iter().map(|c| c.to_string()).collect());
            kinds = vec![vec![]; cells.len()];
            return Ok(());
        }
        for (seen, v) in kinds.iter_mut().zip(cells).filter(|(_, v)| !v.is_empty()) {
            let k = kind(v.trim());
            if !seen.contains(&k) {
                seen.push(k);
            }
        }
        Ok(())
    })
    .ok()?;
    let typed = |kinds: &[Vec<Kind>]| kinds.iter().map(|k| column_type(k)).collect::<Vec<_>>();
    let below = typed(&kinds);
    for (seen, v) in kinds.iter_mut().zip(&first?).filter(|(_, v)| !v.is_empty()) {
        seen.push(kind(v.trim()));
    }
    Some(Clean { sep, types: typed(&kinds), below })
}

/// The file as the table `data`: each column of its type, an empty field NULL. Whether the first
/// row is a header, and the columns' names, DuckDB says: its loose reading is good enough to look
/// at the top of the file, and so a query finds what it would in a file with one kind of line end.
pub(super) fn load(db: &Db, path: &Path, c: &Clean) -> Result<(), String> {
    let file = literal(&path.to_string_lossy());
    let loose = "comment = '', strict_mode = false, new_line = '\\r\\n'";
    // Left to itself DuckDB may find another separator (`|`, which the preview does not know).
    if sniffed(db, &file, loose).is_some_and(|cs| cs.len() > 1 && cs[0].delim != c.sep.to_string()) {
        return Err(UNSURE.into());
    }
    let told = format!("{loose}, delim = {}, quote = '\"', escape = '\"'", literal(&char::from(c.sep).to_string()));
    let found = sniffed(db, &file, &told).filter(|cs| cs.len() == c.types.len()).ok_or(UNSURE)?;
    let named = found[0].header == "true";
    let types = if named { &c.below } else { &c.types };
    let names = found.into_iter().map(|f| f.name).collect::<Option<Vec<_>>>().ok_or(UNSURE)?;
    let list: Vec<String> = names.iter().zip(types).map(|(n, t)| format!("{} {t}", ident(n))).collect();
    db.exec(&format!("CREATE TABLE {VIEW} ({})", list.join(", ")))?;
    let mut app = db.appender(VIEW)?;
    let (mut header, mut since) = (named, 0);
    each(path, c.sep, |cells, bytes| {
        // A program may have written to the file since its types were found.
        if cells.len() != types.len() {
            return Err(CHANGED.into());
        }
        if std::mem::take(&mut header) {
            return Ok(());
        }
        // A typed value goes in without the blanks around it, which its type would refuse.
        let row: Vec<Option<&str>> = cells.iter().zip(types).map(|(v, t)| Some(if *t == "VARCHAR" { v } else { v.trim() }).filter(|v| !v.is_empty())).collect();
        if row.iter().zip(types).any(|(v, t)| v.is_some_and(|v| !fits(v, t))) {
            return Err(CHANGED.into());
        }
        app.row(&row)?;
        since += bytes.max(16 * row.len() as u64);
        if since >= FLUSH {
            app.flush()?;
            since = 0;
        }
        Ok(())
    })?;
    app.close()
}

/// The file is not what [`mixed`] found clean.
const CHANGED: &str = "the file cannot be read as it is, or changed meanwhile";

/// Each record of the file as the preview reads it, with its length in bytes. An empty line is left
/// out above the first row, and anywhere where there is more than one column. An error for a field
/// the preview's reader cut (it ends in a zero byte then), that is no text, or a width not the
/// first's.
fn each(path: &Path, sep: u8, mut take: impl FnMut(&[&str], u64) -> Result<(), String>) -> Result<(), String> {
    let mut r = BufReader::with_capacity(1 << 16, std::fs::File::open(path).map_err(|e| e.to_string())?);
    if r.fill_buf().map_err(|e| e.to_string())?.starts_with(&[0xef, 0xbb, 0xbf]) {
        r.consume(3);
    }
    let (mut cells, mut width) = (vec![], None);
    loop {
        let bytes = record(&mut r, sep, Some(&mut cells), None).map_err(|e| e.to_string())?;
        if bytes == 0 {
            return Ok(());
        }
        // A line end alone above the first row.
        if width.is_none() && bytes <= 2 && cells.len() == 1 && cells[0].is_empty() {
            continue;
        }
        let first = *width.get_or_insert(cells.len());
        if first > 1 && cells.len() == 1 && cells[0].is_empty() {
            continue;
        }
        let text: Option<Vec<&str>> = cells.iter().map(|c| std::str::from_utf8(c).ok().filter(|c| !c.ends_with('\0'))).collect();
        match text {
            Some(text) if text.len() == first => take(&text, bytes)?,
            _ => return Err(CHANGED.into()),
        }
    }
}

/// The separator (the preview's) of a CSV whose lines end in both LF and CRLF and which is
/// otherwise clean: every record as wide as the first, quotes only around whole fields, no
/// carriage return alone. None for any other file. Reads the file once, holding none of it.
fn both_ends(path: &Path) -> Option<u8> {
    let mut r = BufReader::new(std::fs::File::open(path).ok()?);
    // As `preview::tables` opens it: the separator by the same first bytes.
    let head = r.fill_buf().ok()?;
    let sep = separator(path, head);
    if head.starts_with(&[0xef, 0xbb, 0xbf]) {
        r.seek(SeekFrom::Start(3)).ok()?;
    }
    let (mut at, mut lf, mut crlf) = (At::Start, false, false);
    // This record's fields before the current one, whether it holds a byte yet, the first's width.
    let (mut fields, mut any, mut width) = (0u64, false, None);
    // An empty line is left out, as DuckDB does, but below the first row of one column it is a row.
    let ends_well = |fields: u64, any: bool, width: &mut Option<u64>| (!any && width.is_none_or(|w| w > 1)) || *width.get_or_insert(fields + 1) == fields + 1;
    loop {
        let buf = r.fill_buf().ok()?;
        if buf.is_empty() {
            let ended = match at {
                At::Quoted | At::Return => false,
                _ => !any || ends_well(fields, any, &mut width),
            };
            // Past MAX_FIELDS the preview's reader leaves fields out.
            return (ended && lf && crlf && width.is_some_and(|w| w <= MAX_FIELDS as u64)).then_some(sep);
        }
        for &b in buf {
            if at == At::Return && b != b'\n' {
                return None;
            }
            match (b, at) {
                // The preview shows a zero byte as a blank.
                (0, _) => return None,
                (b'"', At::Quoted) => at = At::Closed,
                (_, At::Quoted) => {}
                (b'"', At::Start | At::Closed) => (at, any) = (At::Quoted, true),
                (b'\r', _) => at = At::Return,
                (b'\n', _) => {
                    if at == At::Return { crlf = true } else { lf = true }
                    if !ends_well(fields, any, &mut width) {
                        return None;
                    }
                    (at, fields, any) = (At::Start, 0, false);
                }
                _ if b == sep => (at, fields, any) = (At::Start, fields + 1, true),
                // Text after a closed quote, or a quote inside a plain field.
                (_, At::Closed) | (b'"', _) => return None,
                _ => (at, any) = (At::Field, true),
            }
        }
        let n = buf.len();
        r.consume(n);
    }
}
