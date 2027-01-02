//! Text, code, logs, hex and command output on the preview contract (part J of #1325;
//! `docs/plugins/interactive.md`, rows 1-3 and 33 of "Each preview on the blocks").
//!
//! A file is read as the viewers have always read it: a text by its lines, found by a thread and
//! read only where they are shown (`logs::View`), as a log when it is one; UTF-16 decoded whole
//! (its first [`PLAIN_OVER`] bytes); a file that is no text as its bytes, which each app reads by
//! range and draws as hex, the whole file and not only its start. Command output is held whole.
//!
//! The view is one `text` block (or `bytes`), under a row of buttons for what the log keys do:
//! follow (**F**), stop at errors (**E**), the level (**e**), a filter (**&**), columns (**c**)
//! and folded stack traces (**z**). A query on the text block marks its hits. Both apps draw it:
//! the terminal app's viewer (`crates/coxswain/src/viewer.rs`), which also reads the session's
//! rows with their file line numbers, and the desktop app's text block (`Block.svelte`).

use std::io::{Read, Seek, SeekFrom};
use std::ops::Range;
use std::path::{Path, PathBuf};

use super::{
    Arena, Block, Button, Count, Error, Event, Files, Got, Kind, Marks, Next, Offer, Preview, Role,
    Source, Span, Target, Want, find,
};
use crate::logs::{self, Level};
use crate::t;

/// Files bigger than this are shown without colours, and UTF-16 is decoded up to it.
pub const PLAIN_OVER: u64 = 16 << 20;
/// The text block's id, and the buttons' block.
pub const TEXT: u32 = 1;
const BUTTONS: u32 = 2;

/// The kinds the text preview takes (`viewers::detect_any`), and `output` for command output.
pub const KINDS: &[&str] = &["text", "log", "jsonl", "output"];

/// What a preview of text holds.
pub enum Body {
    /// A text read by its lines as they are shown, a log when it is one.
    Lines(Box<logs::View>),
    /// UTF-16, decoded whole, or command output.
    Whole(Vec<String>),
    /// No text: its length; each app reads the bytes it shows.
    Bytes(u64),
}

/// What a pickable span of a row does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Act {
    None,
    /// A log's column value: keep only the lines whose field has it.
    Column(usize),
    /// A field shown as `k=v` after the columns, by its place among them: the same filter.
    Field(usize),
    /// The marker of a folded stack trace: show the traces in full.
    Unfold,
}

/// A row as it is shown: the file's line (from 0), and its spans with their role and what a
/// pick on each does.
struct Row {
    line: usize,
    spans: Vec<(String, Role, Act)>,
}

impl Row {
    /// The row's text, for a search: not a fold's marker, which is no text of the file.
    fn text(&self) -> String {
        self.spans.iter().filter(|s| s.2 != Act::Unfold).map(|(t, ..)| t.as_str()).collect()
    }
}

/// The rows the last fetch got ready.
enum Fetched {
    None,
    /// From row `from`: the rows, and whether they carry the file's own line numbers.
    Lines(u64, Vec<Row>, bool),
    Hits(Vec<u64>),
}

/// A text, a log or a file of bytes, open as a preview.
pub struct TextFile {
    files: Files,
    body: Body,
    language: String,
    /// Source code in a grammar `code::language` knows: named so, and nothing to follow.
    code: bool,
    /// Only the first part is held (UTF-16 over `PLAIN_OVER`).
    cut: bool,
    /// The file's size, and its first 8 KB as text.
    len: u64,
    head: String,
    follow: bool,
    pause: bool,
    /// The lines the pause on errors has looked at.
    followed_to: usize,
    /// A log's fields as columns.
    columns: bool,
    /// Bumped when the rows change other than by growing (columns on or off, a new query).
    bumps: u32,
    /// The search: its hits are marked, and `Want::Hits` gives them.
    query: String,
    /// What the last event said, for the status line.
    said: String,
    /// A row to bring into view: the end while following, an error the pause stopped at, the
    /// cursor's line again after the rows changed.
    focus: Option<u64>,
    /// The file's line (from 0) at the user's cursor, as the app last told it (`Event::Point`).
    at_line: Option<usize>,
    /// A line to bring back into view once the new rows reach it (after a filter, a level, a
    /// fold), so the place in the file is kept (#1452).
    keep: Option<usize>,
    /// The last row following brought into view: a cursor told above it was moved by the user.
    end: u64,
    /// The count when a tick last gave a new view: a tick that finds it the same gives none.
    shown: Count,
    /// The bumps that only said rows came while following: the search's hits found before them
    /// still hold.
    grown: u32,
    scan: Scan,
    got: Fetched,
}

/// The search's hits found so far (#1448), for the query and the rows' shape they were found
/// in: the rows looked through, and the hits among them. Rows that come only add rows to look
/// through; a later fetch goes on where the last one stopped.
#[derive(Default)]
struct Scan {
    key: (String, u32),
    at: usize,
    hits: Vec<u64>,
}

/// The most time one fetch of hits looks for them: a rare word in a log of gigabytes says so
/// then, and the next fetch goes on from there.
const SCAN_TIME: std::time::Duration = std::time::Duration::from_secs(20);

impl std::fmt::Debug for TextFile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TextFile").field("language", &self.language).field("follow", &self.follow).finish_non_exhaustive()
    }
}

/// The path of file 0, when it is one on disk or inside an archive.
fn path_of(files: &Files) -> Option<PathBuf> {
    match files.source(0)? {
        Source::Path(p) => Some(p),
        _ => None,
    }
}

/// Whether the text preview takes file 0 of `files`, read as `kind`: a text, a log or JSON
/// Lines that `viewers::detect_any` does not tell to be something else, any file of a kind whose
/// module is off (shown as text), and command output.
pub fn takes(files: &Files, kind: &str) -> bool {
    if kind == "output" {
        return matches!(files.source(0), Some(Source::Memory(_)));
    }
    let Some(path) = path_of(files) else { return false };
    if !KINDS.contains(&kind) {
        return false;
    }
    // A log is one by its name: nothing in it can make it another kind, so it is not looked at
    // again (the terminal app's door has looked already).
    if kind == "log" {
        return true;
    }
    let real = crate::viewers::detect_any(&path);
    KINDS.contains(&real) || crate::modules::off_for(real).is_some()
}

impl TextFile {
    /// What the preview holds: the terminal app's viewer reads its rows from it.
    pub fn body(&self) -> &Body {
        &self.body
    }

    pub fn body_mut(&mut self) -> &mut Body {
        &mut self.body
    }

    /// The log's view, when the text is read by lines.
    pub fn lines(&self) -> Option<&logs::View> {
        match &self.body {
            Body::Lines(v) => Some(v),
            _ => None,
        }
    }

    pub fn lines_mut(&mut self) -> Option<&mut logs::View> {
        match &mut self.body {
            Body::Lines(v) => Some(v),
            _ => None,
        }
    }

    /// The highlighting's language (highlight.js's names, `code::language`); empty for none.
    pub fn language(&self) -> &str {
        &self.language
    }

    pub fn following(&self) -> bool {
        self.follow
    }

    pub fn pausing(&self) -> bool {
        self.pause
    }

    pub fn in_columns(&self) -> bool {
        self.columns && self.lines().is_some_and(|v| v.log && v.format.has_fields())
    }

    /// Only the start is held.
    pub fn cut(&self) -> bool {
        self.cut
    }

    /// The file's size in bytes (0 inside an archive).
    pub fn len(&self) -> u64 {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// The file's first 8 KB as text, to tell its grammar by.
    pub fn head(&self) -> &str {
        &self.head
    }

    /// Rows `a..b` of a file of bytes as hex, 16 bytes a row, read by range.
    pub fn hex_rows(&self, a: usize, b: usize) -> Vec<String> {
        let Body::Bytes(len) = self.body else { return vec![] };
        let from = (a as u64).saturating_mul(16).min(len);
        let to = (b as u64).saturating_mul(16).clamp(from, len);
        let mut buf = Vec::new();
        let read = self.files.open(0).and_then(|mut r| {
            r.seek(SeekFrom::Start(from))?;
            r.take(to.saturating_sub(from)).read_to_end(&mut buf)
        });
        if read.is_err() {
            return vec![];
        }
        crate::view::hex(&buf, usize::MAX).into_iter().enumerate().map(|(i, l)| {
            // `view::hex` counts offsets from the buffer's start: the file's offset instead.
            let at = from + 16 * i as u64;
            format!("{at:08x}{}", l.get(8..).unwrap_or(""))
        }).collect()
    }

    /// What the last event said.
    pub fn said(&self) -> &str {
        &self.said
    }

    /// The row the session would bring into view (the end while following, an error the pause
    /// stopped at); taken once.
    pub fn take_focus(&mut self) -> Option<u64> {
        self.focus.take()
    }

    /// The text block's revision: new when its rows are another list.
    pub fn revision(&self) -> u32 {
        let era = self.lines().map_or(0, logs::View::era) as u32;
        era.wrapping_add(self.bumps)
    }

    /// Rows known so far, and whether that is all.
    pub fn count(&self) -> Count {
        match &self.body {
            Body::Lines(v) => match v.count() {
                (n, true) => Count::Exact(n as u64),
                (n, false) => Count::AtLeast(n as u64),
            },
            Body::Whole(l) => Count::Exact(l.len() as u64),
            Body::Bytes(len) => Count::Exact(len.div_ceil(16)),
        }
    }

    /// Opens the text of file 0: by lines, whole (UTF-16, command output) or as bytes. None
    /// when it cannot be read so (a file that is no text inside an archive).
    fn read(files: Files) -> Result<Option<TextFile>, Error> {
        let mut head = Vec::with_capacity(8192);
        let len;
        let path = path_of(&files);
        let in_archive = path.as_deref().is_some_and(|p| !p.exists() && crate::archive::split(p).is_some());
        if in_archive {
            // Read as it is unpacked: lines only.
            let path = path.unwrap_or_default();
            return Ok(logs::View::open_in_archive(&path)?.map(|v| TextFile::new(files, Body::Lines(Box::new(v)), "")));
        }
        // Never a pipe or a device, whose read would block.
        if let Some(p) = &path {
            logs::open_file(p)?;
        }
        {
            let mut r = files.open(0)?;
            len = files.size(0)?;
            r.by_ref().take(8192).read_to_end(&mut head)?;
        }
        let utf16 = head.starts_with(&[0xff, 0xfe]) || head.starts_with(&[0xfe, 0xff]);
        let binary = !utf16 && head.contains(&0);
        let name = path.as_deref().and_then(Path::file_name).map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let decoded = crate::view::decode(&head).unwrap_or_default();
        let known = |mut t: TextFile| {
            (t.len, t.head) = (len, decoded.clone());
            t
        };
        if binary {
            return Ok(Some(known(TextFile::new(files, Body::Bytes(len), ""))));
        }
        if utf16 || path.is_none() {
            let mut all = Vec::new();
            files.open(0)?.take(PLAIN_OVER).read_to_end(&mut all)?;
            let text = crate::view::decode(&all).unwrap_or_default();
            let mut t = TextFile::new(files, Body::Whole(text.lines().map(str::to_owned).collect()), "");
            t.cut = len > PLAIN_OVER;
            return Ok(Some(known(t)));
        }
        let path = path.unwrap_or_default();
        let file = logs::open_file(&path)?;
        let utf8 = crate::view::is_utf8(&head);
        let text = crate::view::decode(&head).unwrap_or_default();
        let view = logs::View::new(logs::Lines::new(&path, file, utf8)?, &name, &text, len);
        // A log is coloured by its levels, and a big file is read for its lines: no grammar.
        let grammar = if view.log || len > PLAIN_OVER { None } else { crate::code::language(&path.to_string_lossy(), &text) };
        let language = match grammar {
            Some(g) => g.to_owned(),
            None if view.log || len > PLAIN_OVER => String::new(),
            None => path.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default(),
        };
        let mut t = TextFile::new(files, Body::Lines(Box::new(view)), &language);
        t.code = grammar.is_some_and(|g| g != "plaintext");
        Ok(Some(known(t)))
    }

    fn new(files: Files, body: Body, language: &str) -> TextFile {
        TextFile {
            files,
            body,
            language: language.to_string(),
            code: false,
            cut: false,
            len: 0,
            head: String::new(),
            follow: false,
            pause: false,
            followed_to: 0,
            columns: true,
            bumps: 0,
            query: String::new(),
            said: String::new(),
            focus: None,
            at_line: None,
            keep: None,
            end: 0,
            shown: Count::Exact(0),
            grown: 0,
            scan: Scan::default(),
            got: Fetched::None,
        }
    }

    /// Opens the text preview of file 0, when [`takes`] says it takes it.
    pub fn open_files(files: Files) -> Result<Option<TextFile>, Error> {
        TextFile::read(files)
    }

    /// A file inside an archive, which never grows: nothing to follow.
    fn still(&self) -> bool {
        self.lines().is_none_or(logs::View::is_entry)
    }

    fn reshape(&mut self, f: impl FnOnce(&mut logs::Shape, &logs::Format)) {
        // Following, the end is shown anyway; else the line at the cursor stays in view.
        self.keep = if self.follow { None } else { Some(self.at_line.unwrap_or(0)) };
        if let Some(v) = self.lines_mut() {
            let mut shape = v.shape().clone();
            let format = if v.log { v.format.clone() } else { logs::Format::Plain };
            f(&mut shape, &format);
            v.set_shape(shape);
        }
    }

    /// What follow, the level, the filter and the folding are set to; empty when nothing is.
    pub fn state(&self) -> String {
        let mut out = vec![];
        if self.follow {
            out.push(t!("viewer.state_following"));
        }
        if let Some(v) = self.lines() {
            let shape = v.shape();
            if let Some(l) = shape.level {
                out.push(t!(&format!("viewer.level_{}", l.name())));
            }
            let typed = shape.typed_text();
            if !typed.is_empty() {
                out.push(t!("viewer.state_filter", "filter" => typed));
            }
            if v.log && shape.fold {
                out.push(t!("viewer.state_folded"));
            }
        }
        if self.pause {
            out.push(t!("viewer.state_pause"));
        }
        out.join(" · ")
    }

    /// The lines written since, looked for; the lines known now. Lines that only came keep the
    /// search's hits (`grown`).
    fn grow_lines(&mut self) -> Option<usize> {
        let v = self.lines_mut()?;
        let more = matches!(v.grow(), logs::Grew::More);
        let known = v.reader().count().0;
        if more {
            self.grown = self.grown.wrapping_add(1);
        }
        Some(known)
    }

    /// The line kept over a change of the rows brought into view, once the rows reach it.
    fn place(&mut self) {
        // Following shows the end instead.
        let Some(line) = self.keep.filter(|_| !self.follow) else { return };
        if let Some(row) = self.lines().and_then(|v| v.row_of(line)) {
            self.focus = Some(row as u64);
            self.keep = None;
        }
    }

    /// What the status line says first: the format and how many lines ("JSON Lines · 312 of
    /// 48,210 lines"); the count as the terminal app's viewer says it (`logs::View::counted`).
    fn told(&self) -> Option<String> {
        let v = self.lines()?;
        // Code is named by its language (Python), not as plain text.
        let format = if v.log {
            t!(&format!("logs.format.{}", v.format.id()))
        } else if self.code {
            crate::code::language_name(&self.language).to_owned()
        } else {
            t!("viewer.plain")
        };
        Some(format!("{format} · {}", v.counted()))
    }

    /// Follow on or off: on, the lines written since are looked for and the end shown.
    fn set_follow(&mut self, on: bool) {
        if on && self.still() {
            self.said = t!("viewer.archive_still");
            return;
        }
        self.follow = on;
        if on {
            self.grow_lines();
            self.followed_to = self.lines().map_or(0, |v| v.reader().count().0);
            self.end = self.count().get().saturating_sub(1);
            self.focus = Some(self.end);
            self.said = t!("viewer.following");
        } else {
            self.said = t!("viewer.not_following");
        }
    }

    /// A tick while following: the new lines, the end shown, unless an error came while the
    /// pause on errors is on, which stops there.
    fn grow(&mut self) {
        let Some(known) = self.grow_lines() else { return };
        let hit = if self.pause && known > self.followed_to { self.lines().and_then(|v| v.first_error(self.followed_to)) } else { None };
        if let Some(row) = hit {
            let line = self.lines().and_then(|v| v.rows(row, row + 1).first().map(|r| r.0)).unwrap_or(row);
            self.follow = false;
            self.focus = Some(row as u64);
            self.said = t!("viewer.stopped_at_error", "line" => line + 1);
            return;
        }
        // The end shown again only when lines came; a search's hits are found again over them.
        if known > self.followed_to {
            self.end = self.count().get().saturating_sub(1);
            self.focus = Some(self.end);
            if !self.query.is_empty() {
                self.bumps = self.bumps.wrapping_add(1);
                self.grown = self.grown.wrapping_add(1);
            }
        }
        self.followed_to = known;
    }

    /// The rows `a..b` as they are shown: coloured by level; for a log in columns, each field's
    /// value a span of its own that a pick filters by; a folded trace's marker last, which a pick
    /// unfolds.
    fn rows(&self, a: usize, b: usize) -> Vec<Row> {
        match &self.body {
            Body::Lines(v) => {
                let rows = v.rows(a, b);
                let texts = v.texts(a, b, logs::LONGEST_READ);
                let columns = self.in_columns();
                rows.into_iter()
                    .zip(texts)
                    .map(|((line, level, folded), text)| {
                        let role = role(level);
                        let mut spans = match v.cells(&text).filter(|_| columns) {
                            Some((cells, rest)) => {
                                let mut spans = vec![];
                                for (i, (value, (_, w))) in cells.iter().zip(&v.columns).enumerate() {
                                    let act = if value.trim().is_empty() { Act::None } else { Act::Column(i) };
                                    spans.push((fit(value, *w), role, act));
                                    spans.push(("  ".to_string(), role, Act::None));
                                }
                                if rest.is_empty() {
                                    spans.pop();
                                }
                                for (j, (k, v)) in rest.iter().enumerate() {
                                    if j > 0 {
                                        spans.push((" ".to_string(), role, Act::None));
                                    }
                                    spans.push((format!("{k}={v}"), role, Act::Field(j)));
                                }
                                spans
                            }
                            None => vec![(text, role, Act::None)],
                        };
                        if folded > 0 {
                            let more = crate::tn!("viewer.lines", folded as usize);
                            spans.push((format!("  ▸ +{more}"), Role::Dim, Act::Unfold));
                        }
                        Row { line, spans }
                    })
                    .collect()
            }
            Body::Whole(l) => (a.min(l.len())..b.min(l.len())).map(|i| Row { line: i, spans: vec![(l[i].clone(), Role::Plain, Act::None)] }).collect(),
            Body::Bytes(_) => vec![],
        }
    }

    /// A log's column names, lined up as its rows are, when it is shown in columns.
    fn header(&self) -> Option<String> {
        let v = self.lines().filter(|_| self.in_columns())?;
        let names: Vec<String> = v.columns.iter().map(|(c, w)| fit(c, *w)).collect();
        Some(names.join("  ").trim_end().to_string())
    }

    /// A pick on span `span` of row `row`: filter by a column's value, or unfold the traces.
    fn pick_span(&mut self, row: u64, span: u32) -> bool {
        let Some(r) = self.rows(row as usize, row as usize + 1).pop() else { return false };
        match r.spans.get(span as usize).map(|s| s.2) {
            Some(Act::Unfold) => {
                self.reshape(|s, _| s.fold = false);
                self.said = t!("viewer.fold_off");
                true
            }
            Some(act @ (Act::Column(_) | Act::Field(_))) => {
                let Some(v) = self.lines() else { return false };
                let text = v.texts(row as usize, row as usize + 1, logs::LONGEST_READ).pop().unwrap_or_default();
                let Some((cells, rest)) = v.cells(&text) else { return false };
                let (name, value) = match act {
                    Act::Column(i) => match (v.columns.get(i), cells.get(i)) {
                        (Some((name, _)), value) => (name.clone(), value.map_or("", |c| c.trim()).to_string()),
                        _ => return false,
                    },
                    Act::Field(j) => match rest.get(j) {
                        Some((k, value)) => (k.clone(), value.trim().to_string()),
                        None => return false,
                    },
                    _ => return false,
                };
                // Only a name a typed filter reads as a field's (`Shape::typed`): else it would
                // become a text filter that keeps nothing.
                if name.is_empty() || !name.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'.' | b'-' | b'@')) {
                    return false;
                }
                let typed = format!("{name}={value}");
                self.reshape(|s, f| s.typed(f, &typed));
                let typed = self.lines().map(|v| v.shape().typed_text()).unwrap_or_default();
                self.said = t!("viewer.filtered", "filter" => typed);
                true
            }
            _ => false,
        }
    }

    /// The rows that have the query in them, case aside: hits `want` of them. Rows are looked
    /// through once a query and shape, a batch at a time, only as far as `want` needs (`Scan`);
    /// each row looked through is counted as an item made.
    fn hits(&mut self, want: Range<u64>) -> Result<Vec<u64>, Error> {
        let q = self.query.to_lowercase();
        if q.is_empty() {
            return Ok(vec![]);
        }
        let n = self.count().get() as usize;
        let key = (q, self.revision().wrapping_sub(self.grown));
        if self.scan.key != key {
            self.scan = Scan { key, ..Scan::default() };
        }
        // The last row looked through is looked through again: it may have been a line still
        // being written, or taken new lines in (a folded trace). Rows of the same shape are only
        // added, so a count that dipped (a last line not ended yet) keeps what is before it.
        self.scan.at = self.scan.at.saturating_sub(1).min(n);
        let at = self.scan.at as u64;
        self.scan.hits.retain(|&h| h < at);
        let until = std::time::Instant::now() + SCAN_TIME;
        while self.scan.at < n && (self.scan.hits.len() as u64) < want.end {
            if std::time::Instant::now() > until {
                return Err(Error::Failed(t!("oserr.timed_out")));
            }
            let at = self.scan.at;
            let to = match &self.body {
                Body::Lines(v) => v.batch(at, true, n),
                _ => (at + logs::BATCH_LINES).min(n),
            }
            .max(at + 1);
            let rows = self.rows(at, to);
            self.files.work().made((to - at) as u64);
            for (i, row) in rows.into_iter().enumerate() {
                if row.text().to_lowercase().contains(&self.scan.key.0) {
                    self.scan.hits.push((at + i) as u64);
                }
            }
            self.scan.at = to;
        }
        let h = &self.scan.hits;
        let a = (want.start as usize).min(h.len());
        Ok(h[a..(want.end as usize).min(h.len()).max(a)].to_vec())
    }
}

/// `s` cut with `…` or padded with spaces to `w` characters.
fn fit(s: &str, w: usize) -> String {
    let n = s.chars().count();
    if n > w {
        let mut c: String = s.chars().take(w.saturating_sub(1)).collect();
        c.push('…');
        c
    } else {
        format!("{s}{}", " ".repeat(w - n))
    }
}

/// The role a log line is drawn in, by its level: the colours `Level::slot` gives the terminal
/// viewer (info the git-added green, as `added` is drawn).
fn role(level: Option<Level>) -> Role {
    match level {
        Some(Level::Error) => Role::Error,
        Some(Level::Warn) => Role::Warning,
        Some(Level::Info) => Role::Added,
        Some(Level::Debug) => Role::Dim,
        None => Role::Plain,
    }
}

impl Preview for TextFile {
    fn open(files: Files, _kind: &str, offer: &Offer, _state: Option<&[u8]>) -> Result<(Self, Kind), Error> {
        let t = TextFile::read(files)?.ok_or_else(|| Error::Failed(t!("logs.no_text")))?;
        Ok((t, offer.choose(&[Kind::Blocks]).unwrap_or(Kind::Blocks)))
    }

    fn open_text(files: Files, _kind: &str) -> Result<Self, Error> {
        TextFile::read(files)?.ok_or_else(|| Error::Failed(t!("logs.no_text")))
    }

    fn event(&mut self, event: Event<'_>) -> Result<Next, Error> {
        // A tick is no user's: what was said stays.
        if !matches!(event, Event::Tick | Event::Point(..)) {
            self.said.clear();
        }
        // A row is brought into view once, by the view after the event that moved it.
        self.focus = None;
        let lines = self.lines().is_some();
        let log = self.lines().is_some_and(|v| v.log);
        match event {
            Event::Press("follow", _) if lines => self.set_follow(!self.follow),
            Event::Press("pause", _) if lines => {
                if self.still() {
                    self.said = t!("viewer.archive_still");
                } else {
                    self.pause = !self.pause;
                    self.said = if self.pause { t!("viewer.pause_on") } else { t!("viewer.pause_off") };
                }
            }
            Event::Press("filter", Some(text)) if lines => {
                self.reshape(|s, f| s.typed(f, text));
                let typed = self.lines().map(|v| v.shape().typed_text()).unwrap_or_default();
                self.said = if typed.is_empty() { t!("viewer.filter_off") } else { t!("viewer.filtered", "filter" => typed) };
            }
            Event::Press("level", _) if log => {
                let mut level = None;
                self.reshape(|s, _| {
                    s.level = Level::next_filter(s.level);
                    level = s.level;
                });
                self.said = t!(&format!("viewer.level_{}", level.map_or("all", Level::name)));
            }
            Event::Press("fold", _) if log => {
                let mut fold = false;
                self.reshape(|s, _| {
                    s.fold = !s.fold;
                    fold = s.fold;
                });
                self.said = if fold { t!("viewer.fold_on") } else { t!("viewer.fold_off") };
            }
            Event::Press("columns", _) if log => {
                self.columns = !self.columns;
                self.bumps = self.bumps.wrapping_add(1);
            }
            // The user's cursor rested on a row: its line is the place kept over a filter; moved
            // above the end while following, following stops (Up, PgUp, Home, the wheel; #1457).
            Event::Point(TEXT, Target::Row(row)) if lines => {
                // A row past the rows (an old view's) leaves the place as it was.
                if let Some(line) = self.lines().and_then(|v| v.rows(row as usize, row as usize + 1).first().map(|r| r.0)) {
                    self.at_line = Some(line);
                }
                // Above the end the app was last shown: the user's move, not a view behind.
                if !(self.follow && row < self.end) {
                    return Ok(Next::Same);
                }
                self.set_follow(false);
            }
            Event::Pick(TEXT, Target::Span(row, span)) if lines => {
                if !self.pick_span(row, span) {
                    return Ok(Next::Same);
                }
            }
            Event::Query(_, q) => {
                if q == self.query {
                    return Ok(Next::Same);
                }
                self.query = q.to_string();
                // The marks change: the rows are fetched again with them.
                self.bumps = self.bumps.wrapping_add(1);
            }
            Event::Tick => {
                if self.follow {
                    self.grow();
                }
                self.place();
                let now = self.count();
                if now == self.shown && self.focus.is_none() && self.said.is_empty() {
                    return Ok(Next::Same);
                }
                self.shown = now;
            }
            _ => return Ok(Next::Same),
        }
        self.place();
        Ok(Next::View)
    }

    fn view<'s>(&'s self, out: &mut Arena<'s>) {
        let count = self.count();
        if let Body::Bytes(len) = &self.body {
            out.block(TEXT, 0, Block::Bytes { file: 0, range: 0..*len });
            return;
        }
        let language = out.text(self.language.as_str());
        let header = self.header().map(|h| {
            let h = out.make(format_args!("{h}"));
            out.text(h)
        });
        let text = Block::Text { lines: count, language, wrap: false, header };
        out.head.busy = !matches!(count, Count::Exact(_)) || self.follow;
        let said = if !self.said.is_empty() {
            self.said.clone()
        } else if self.cut {
            t!("viewer.first_part")
        } else {
            self.state()
        };
        let status = match self.told() {
            Some(told) if said.is_empty() => told,
            Some(told) => format!("{told} · {said}"),
            None => said,
        };
        out.head.status = out.make(format_args!("{status}"));
        // The app tells the cursor's row (`Event::Point`): the place kept, follow stopped.
        out.head.follow = self.lines().is_some();
        if let Some(row) = self.focus {
            out.head.focus = Some((2, Target::Row(row)));
        }
        let Some(v) = self.lines() else {
            out.block(TEXT, self.revision(), text);
            return;
        };
        let mut buttons = vec![];
        // A switch that is on says so with a dot before its label, as the old log view did.
        let on = |yes: bool, label: String| if yes { format!("● {label}") } else { label };
        let mut button = |out: &mut Arena<'s>, id: &'static str, label: String, key: &'static str, tip: &str, prompt: Option<(String, String)>| {
            let label = out.make(format_args!("{label}"));
            let tip = out.make(format_args!("{}", t!(tip)));
            let (prompt, value) = prompt.map_or_else(Default::default, |(p, v)| (out.make(format_args!("{p}")), out.make(format_args!("{v}"))));
            buttons.push(Button { id: id.into(), label, key: key.into(), enabled: true, prompt, value, tip, ..Default::default() });
        };
        // Source code is not a log that grows: no Follow, no Stop at errors (as 2.40 showed it).
        if !v.is_entry() && !self.code {
            button(out, "follow", on(self.follow, t!("logs.follow")), "F", "logs.follow_tip", None);
            button(out, "pause", on(self.pause, t!("logs.pause")), "E", "logs.pause_tip", None);
        }
        if v.log {
            let level = v.shape().level.map_or("all", Level::name);
            button(out, "level", format!("{}: {}", t!("logs.level"), t!(&format!("viewer.level_{level}"))), "e", "logs.level_tip", None);
        }
        // The filter's line starts as the filter now, to change.
        button(out, "filter", t!("viewer.filter"), "&", "logs.filter_tip", Some((t!("viewer.filter"), v.shape().typed_text())));
        if v.log && v.format.has_fields() {
            button(out, "columns", on(self.in_columns(), t!("logs.columns")), "c", "logs.columns_tip", None);
        }
        if v.log {
            button(out, "fold", on(v.shape().fold, t!("logs.fold")), "z", "logs.fold_tip", None);
        }
        let start = out.buttons.len() as u32;
        out.buttons.extend(buttons);
        let end = out.buttons.len() as u32;
        // The root: the buttons in a row of their own (share 0: as high as they draw), the
        // text under them.
        let children = out.children.len() as u32;
        out.children.extend([1, 2]);
        let shares = out.shares.len() as u32;
        out.shares.extend([0, 100]);
        out.block(0, 0, Block::Split { across: false, children: children..children + 2, shares: shares..shares + 2 });
        out.block(BUTTONS, 0, Block::Buttons { buttons: start..end });
        out.block(TEXT, self.revision(), text);
    }

    fn fetch(&mut self, block: u32, revision: u32, want: Want) -> Result<(), Error> {
        if block != TEXT || matches!(self.body, Body::Bytes(_)) {
            return Err(Error::Failed("no such block".into()));
        }
        if revision != self.revision() {
            return Err(Error::Stale);
        }
        self.got = match want {
            Want::Lines(r) => {
                let rows = self.rows(r.start as usize, r.end.min(r.start.saturating_add(super::MAX_LINES)) as usize);
                self.files.work().made(rows.len() as u64);
                // A filter or folding leaves lines out: each row keeps its file's number.
                let numbered = self.lines().is_some_and(logs::View::filtered);
                Fetched::Lines(r.start, rows, numbered)
            }
            Want::Hits(r) => Fetched::Hits(self.hits(r.start..r.end.min(r.start.saturating_add(super::MAX_HITS)))?),
            _ => return Err(Error::Failed("no such part".into())),
        };
        Ok(())
    }

    fn chunk<'s>(&'s self, out: &mut Arena<'s>) {
        match &self.got {
            Fetched::None => {}
            Fetched::Hits(h) => {
                out.got = Got::Hits;
                out.hits.extend(h);
            }
            Fetched::Lines(from, rows, numbered) => {
                out.got = Got::Lines;
                let q = self.query.to_lowercase();
                for (i, row) in rows.iter().enumerate() {
                    let at = from + i as u64;
                    let hit = !q.is_empty() && row.text().to_lowercase().contains(&q);
                    // A hit past where the apps cut a line (`LONGEST`) is shown: in a span of its
                    // own, or, a row's parts being picked by their place, within its part.
                    let long = hit && row.spans.iter().any(|s| s.0.len() > super::LONGEST);
                    let parts = row.spans.iter().any(|s| s.2 != Act::None);
                    let shown: Vec<Span> = row
                        .spans
                        .iter()
                        .map(|(t, role, _)| {
                            let round = if long && parts { find::round_hit(t, &q) } else { None };
                            Span { text: round.map_or(t.as_str().into(), |r| out.make(format_args!("{r}"))), role: *role, link: None }
                        })
                        .collect();
                    out.line(shown);
                    if long && !parts {
                        find::split_line(out, i, &q);
                    }
                    if *numbered {
                        out.numbers.push(row.line as u64 + 1);
                    }
                    for (k, _) in row.spans.iter().enumerate().filter(|(_, s)| s.2 != Act::None) {
                        out.marks.push((Target::Span(at, k as u32), Marks::PICKABLE));
                    }
                    if hit {
                        out.marks.push((Target::Row(at), Marks::HIT));
                    }
                }
            }
        }
    }

    /// The text, decoded as it is shown: held lines by line (the cursor a line number), a file
    /// read by lines by byte, each chunk ending on a whole character.
    fn text(&mut self, cursor: u64, out: &mut String) -> Result<Option<u64>, Error> {
        let utf8 = match &self.body {
            Body::Bytes(_) => return Ok(None),
            Body::Whole(lines) => {
                let mut i = cursor as usize;
                while let Some(l) = lines.get(i) {
                    if out.len() + l.len() + 1 > super::MAX_CHUNK && i > cursor as usize {
                        return Ok(Some(i as u64));
                    }
                    out.push_str(l);
                    out.push('\n');
                    i += 1;
                }
                return Ok(None);
            }
            Body::Lines(v) => v.reader().utf8,
        };
        let mut r = self.files.open(0)?;
        r.seek(SeekFrom::Start(cursor))?;
        let mut buf = Vec::new();
        r.take(super::MAX_CHUNK as u64).read_to_end(&mut buf)?;
        let full = buf.len() == super::MAX_CHUNK;
        // A character cut off at the chunk's end goes to the next chunk.
        let keep = match std::str::from_utf8(&buf) {
            Err(e) if utf8 && full && e.error_len().is_none() => e.valid_up_to(),
            _ => buf.len(),
        };
        out.push_str(&crate::view::decode_line(&buf[..keep], utf8));
        Ok(full.then_some(cursor + keep as u64))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::preview::{Host, Session};
    use std::time::Instant;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("coxswain-text-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn settled(h: &mut Host<Session>) {
        let limit = Instant::now() + crate::test_limit(std::time::Duration::from_secs(10));
        while h.view(|a| a.head.busy).unwrap_or(false) {
            assert!(Instant::now() < limit, "never settled");
            let _ = h.event(Event::Tick, Instant::now());
            std::thread::yield_now();
        }
    }

    fn lines(h: &mut Host<Session>, r: Range<u64>) -> Vec<(String, Role)> {
        let rev = h.view(|a| a.blocks.iter().find(|b| b.id == TEXT).unwrap().revision).unwrap();
        h.fetch(TEXT, rev, Want::Lines(r), Instant::now(), |a| {
            a.lines.iter().map(|l| {
                let s = &a.spans[l.start as usize..l.end as usize];
                (s.iter().map(|s| a.str(&s.text).to_string()).collect::<String>(), s[0].role)
            }).collect()
        })
        .unwrap()
    }

    #[test]
    fn a_log_is_given_by_lines_with_levels_filtered_folded_and_searched() {
        let d = dir("log");
        let p = d.join("app.log");
        std::fs::write(&p, "2024-01-01 INFO start\n2024-01-01 ERROR boom\n  at x.y(z)\n2024-01-01 WARN slow\n").unwrap();
        let offer = Offer::desktop("en-GB", 800, 600);
        let mut h = Host::<Session>::open(Files::path(&p), "log", offer, Instant::now()).unwrap();
        assert!(matches!(h.session(), Some(Session::Text(_))));
        settled(&mut h);
        let got = lines(&mut h, 0..10);
        assert_eq!(got[1].1, Role::Error, "{got:?}");
        assert!(got.iter().any(|(t, _)| t.contains('+')), "the trace is folded under its line: {got:?}");
        let ids: Vec<String> = h.view(|a| a.buttons.iter().map(|b| a.str(&b.id).to_string()).collect()).unwrap();
        assert!(["follow", "pause", "level", "filter", "fold"].iter().all(|b| ids.iter().any(|i| i == b)), "{ids:?}");
        h.event(Event::Press("level", None), Instant::now()).unwrap();
        settled(&mut h);
        let got = lines(&mut h, 0..10);
        assert_eq!(got.len(), 2, "warnings and errors only: {got:?}");
        h.event(Event::Press("filter", Some("slow")), Instant::now()).unwrap();
        settled(&mut h);
        assert_eq!(lines(&mut h, 0..10).len(), 1);
        h.event(Event::Press("filter", Some("")), Instant::now()).unwrap();
        h.event(Event::Press("level", None), Instant::now()).unwrap();
        h.event(Event::Press("level", None), Instant::now()).unwrap();
        h.event(Event::Query(Some(TEXT), "BOOM"), Instant::now()).unwrap();
        settled(&mut h);
        let rev = h.view(|a| a.blocks.iter().find(|b| b.id == TEXT).unwrap().revision).unwrap();
        let hits = h.fetch(TEXT, rev, Want::Hits(0..10), Instant::now(), |a| a.hits.clone()).unwrap();
        assert_eq!(hits, vec![1]);
        assert!(matches!(h.fetch(TEXT, rev.wrapping_add(7), Want::Lines(0..1), Instant::now(), |_| ()), Err(Error::Stale)));
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// The cursor's line stays in view over a level change (#1452); the cursor moved above the
    /// end stops following (#1457); the status says the format and the count, the buttons have
    /// tips, and the filter's line starts as the filter now (#1459).
    #[test]
    fn a_log_keeps_its_place_stops_following_and_says_its_count() {
        let d = dir("place");
        let p = d.join("app.log");
        let text: String = (0..10).map(|i| format!("2024-01-01 {} line {i}\n", if i % 2 == 1 { "ERROR" } else { "INFO" })).collect();
        std::fs::write(&p, text).unwrap();
        let mut h = Host::<Session>::open(Files::path(&p), "log", Offer::desktop("en-GB", 800, 600), Instant::now()).unwrap();
        settled(&mut h);
        let status = h.view(|a| a.str(&a.head.status).to_string()).unwrap();
        assert!(status.starts_with("log · 10 lines"), "the format, then the count: {status}");
        assert!(h.view(|a| a.head.follow).unwrap(), "the app tells the cursor");
        // The cursor rests on line 5, an error: after the level keeps only errors, it is row 2.
        assert!(matches!(h.event(Event::Point(TEXT, Target::Row(5)), Instant::now()), Ok(Next::Same)));
        h.event(Event::Press("level", None), Instant::now()).unwrap();
        let limit = Instant::now() + crate::test_limit(std::time::Duration::from_secs(10));
        let mut focus = h.view(|a| a.head.focus).unwrap();
        while focus.is_none() {
            assert!(Instant::now() < limit, "the place was never shown");
            h.event(Event::Tick, Instant::now()).unwrap();
            focus = h.view(|a| a.head.focus).unwrap();
        }
        assert_eq!(focus, Some((2, Target::Row(2))));
        settled(&mut h);
        let status = h.view(|a| a.str(&a.head.status).to_string()).unwrap();
        assert!(status.contains("5 of 10 lines"), "{status}");
        h.event(Event::Press("filter", Some("line")), Instant::now()).unwrap();
        let (tips, value) = h.view(|a| {
            let tips = a.buttons.iter().all(|b| !a.str(&b.tip).is_empty());
            let value = a.buttons.iter().find(|b| a.str(&b.id) == "filter").map(|b| a.str(&b.value).to_string());
            (tips, value)
        }).unwrap();
        assert!(tips, "every button says what it does");
        assert_eq!(value.as_deref(), Some("line"), "& opens with the filter now");
        // Following, the cursor moved above the end stops it; on the end, it goes on.
        h.event(Event::Press("filter", Some("")), Instant::now()).unwrap();
        settled(&mut h);
        h.event(Event::Press("follow", None), Instant::now()).unwrap();
        let following = |h: &Host<Session>| matches!(h.session(), Some(Session::Text(t)) if t.following());
        assert!(following(&h));
        let last = h.view(|a| match a.blocks.iter().find(|b| b.id == TEXT).map(|b| &b.block) { Some(Block::Text { lines, .. }) => lines.get(), _ => 0 }).unwrap();
        h.event(Event::Point(TEXT, Target::Row(last - 1)), Instant::now()).unwrap();
        assert!(following(&h), "on the last row");
        assert!(matches!(h.event(Event::Point(TEXT, Target::Row(0)), Instant::now()), Ok(Next::View)));
        assert!(!following(&h), "moved up: no longer following");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn code_has_its_language_binary_is_bytes_and_a_followed_file_grows() {
        let d = dir("code");
        let code = d.join("main.rs");
        std::fs::write(&code, "fn main() {}\n").unwrap();
        let t = TextFile::open_files(Files::path(&code)).unwrap().unwrap();
        assert_eq!(t.language(), "rust");
        // Code is named by its grammar, with no log buttons; a plain text keeps Follow (#1573).
        let mut h = Host::<Session>::open(Files::path(&code), "text", Offer::desktop("en-GB", 800, 600), Instant::now()).unwrap();
        settled(&mut h);
        let (status, buttons) = h.view(|a| (a.str(&a.head.status).to_string(), a.buttons.iter().map(|b| a.str(&b.id).to_string()).collect::<Vec<_>>())).unwrap();
        assert!(status.starts_with("Rust · "), "{status}");
        assert!(!buttons.iter().any(|b| b == "follow" || b == "pause"), "{buttons:?}");
        let bin = d.join("blob.dat");
        std::fs::write(&bin, [0u8, 1, 2, 3].repeat(100)).unwrap();
        let mut h = Host::<Session>::open(Files::path(&bin), "text", Offer::terminal("en-GB", 80, 24), Instant::now()).unwrap();
        let b = h.view(|a| a.blocks[0].block.clone()).unwrap();
        assert_eq!(b, Block::Bytes { file: 0, range: 0..400 }, "the whole file, read by range");
        let log = d.join("grow.txt");
        std::fs::write(&log, "one\n").unwrap();
        let mut h = Host::<Session>::open(Files::path(&log), "text", Offer::desktop("en-GB", 800, 600), Instant::now()).unwrap();
        settled(&mut h);
        assert!(h.view(|a| a.buttons.iter().any(|b| a.str(&b.id) == "follow")).unwrap(), "a plain text can be followed");
        h.event(Event::Press("follow", None), Instant::now()).unwrap();
        std::fs::OpenOptions::new().append(true).open(&log).unwrap().write_all(b"two\nthree\n").unwrap();
        let limit = Instant::now() + crate::test_limit(std::time::Duration::from_secs(10));
        loop {
            let _ = h.event(Event::Tick, Instant::now());
            if h.view(|a| match a.blocks.iter().find(|b| b.id == TEXT).map(|b| &b.block) {
                Some(Block::Text { lines, .. }) => lines.get() == 3 && matches!(lines, Count::Exact(_)),
                _ => false,
            }) == Some(true)
            {
                break;
            }
            assert!(Instant::now() < limit, "the new lines never came");
            std::thread::yield_now();
        }
        assert_eq!(lines(&mut h, 0..3).into_iter().map(|l| l.0).collect::<Vec<_>>(), ["one", "two", "three"]);
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// A hit past where the apps cut a line reaches them in a span of its own, or within the part
    /// of a log's row it is in, so none is counted and not shown.
    #[test]
    fn a_hit_far_down_a_long_line_is_shown() {
        let d = dir("far-hit");
        let far = "x".repeat(2 * crate::preview::LONGEST);
        let shown = |name: &str, body: String| {
            let file = d.join(name);
            std::fs::write(&file, body).unwrap();
            let mut h = Host::<Session>::open(Files::path(&file), "text", Offer::desktop("en-GB", 800, 600), Instant::now()).unwrap();
            settled(&mut h);
            h.event(Event::Query(Some(TEXT), "boom"), Instant::now()).unwrap();
            let rev = h.view(|a| a.blocks.iter().find(|b| b.id == TEXT).unwrap().revision).unwrap();
            assert_eq!(h.fetch(TEXT, rev, Want::Hits(0..10), Instant::now(), |a| a.hits.clone()).unwrap(), [1], "{name}");
            // As an app copies it: each span cut.
            h.fetch(TEXT, rev, Want::Lines(1..2), Instant::now(), |a| {
                let budget = crate::preview::Budget::new();
                a.spans[a.lines[0].start as usize..a.lines[0].end as usize].iter().map(|s| (budget.text(a.str(&s.text), crate::preview::LONGEST), s.role)).collect::<Vec<_>>()
            })
            .unwrap()
        };
        let plain = shown("far.txt", format!("one\n{far}BOOM{far}\n"));
        assert_eq!(plain.iter().map(|s| s.1).collect::<Vec<_>>(), [Role::Plain, Role::Hit, Role::Plain]);
        assert!(plain[0].0.ends_with("x…") && plain[1].0 == "BOOM" && plain[2].0.ends_with("x…"));
        // Past the twelve fields that get a column, so a part of its own after them.
        let more: String = (0..9).map(|i| format!("\"f{i}\":\"v\",")).collect();
        let log = |n: &str| format!("{{\"level\":\"info\",\"time\":\"2026-12-29T10:00:00Z\",\"msg\":\"m\",{more}\"other\":\"{n}\"}}\n");
        let parts = shown("far.jsonl", format!("{}{}", log("one"), log(&format!("{far}BOOM{far}"))));
        assert!(parts.iter().any(|s| s.0.starts_with("other=x") && s.0.contains("xBOOMx") && s.0.ends_with("x…")), "{:?}", parts.iter().map(|s| s.0.len()).collect::<Vec<_>>());
        std::fs::remove_dir_all(d).unwrap();
    }

    /// Hits are looked for once a query: a second fetch reads no row again, and while following,
    /// only the rows that came are looked through (#1448).
    #[test]
    fn hits_are_found_once_and_following_looks_only_at_new_rows() {
        let d = dir("hits");
        let log = d.join("grow.txt");
        let mut body: String = (0..5000).map(|i| format!("line {i}\n")).collect();
        body.push_str("BOOM\n");
        std::fs::write(&log, &body).unwrap();
        let mut h = Host::<Session>::open(Files::path(&log), "text", Offer::desktop("en-GB", 800, 600), Instant::now()).unwrap();
        settled(&mut h);
        h.event(Event::Query(Some(TEXT), "boom"), Instant::now()).unwrap();
        let rev = |h: &mut Host<Session>| h.view(|a| a.blocks.iter().find(|b| b.id == TEXT).unwrap().revision).unwrap();
        let work = h.files().work().clone();
        let hits = |h: &mut Host<Session>| {
            let r = rev(h);
            h.fetch(TEXT, r, Want::Hits(0..10), Instant::now(), |a| a.hits.clone()).unwrap()
        };
        let before = work.items();
        assert_eq!(hits(&mut h), [5000]);
        assert_eq!(work.items() - before, 5001, "every row looked through once");
        let before = work.items();
        assert_eq!(hits(&mut h), [5000]);
        assert_eq!(work.items() - before, 1, "the second time, only the last row again");
        // Following: rows come, the revision is new, and only they are looked through.
        h.event(Event::Press("follow", None), Instant::now()).unwrap();
        std::fs::OpenOptions::new().append(true).open(&log).unwrap().write_all(b"boom again\nquiet\n").unwrap();
        let limit = Instant::now() + crate::test_limit(std::time::Duration::from_secs(10));
        while h.view(|a| match a.blocks.iter().find(|b| b.id == TEXT).map(|b| &b.block) {
            Some(Block::Text { lines, .. }) => lines.get() == 5003,
            _ => false,
        }) != Some(true)
        {
            let _ = h.event(Event::Tick, Instant::now());
            assert!(Instant::now() < limit, "the new lines never came");
            std::thread::yield_now();
        }
        let before = work.items();
        assert_eq!(hits(&mut h), [5000, 5001]);
        assert_eq!(work.items() - before, 3, "only the two new rows, and the last one again");
        // A new query looks through all of them again.
        h.event(Event::Query(Some(TEXT), "quiet"), Instant::now()).unwrap();
        let before = work.items();
        assert_eq!(hits(&mut h), [5002]);
        assert_eq!(work.items() - before, 5003);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_filtered_log_keeps_its_line_numbers_its_columns_have_a_header_and_picks_filter_and_unfold() {
        let d = dir("pick");
        let p = d.join("app.jsonl");
        std::fs::write(&p, "{\"level\":\"info\",\"msg\":\"start\",\"user\":\"ada\"}\n{\"level\":\"error\",\"msg\":\"boom\",\"user\":\"bob\"}\nnot json, a trace\n{\"level\":\"warn\",\"msg\":\"slow\",\"user\":\"ada\"}\n").unwrap();
        let mut h = Host::<Session>::open(Files::path(&p), "jsonl", Offer::desktop("en-GB", 800, 600), Instant::now()).unwrap();
        settled(&mut h);
        let header = h.view(|a| a.blocks.iter().find_map(|b| match &b.block {
            Block::Text { header: Some(t), .. } => Some(a.str(&a.texts[*t as usize]).to_string()),
            _ => None,
        }));
        let header = header.flatten().expect("a header in columns");
        assert!(header.contains("level") && header.contains("user"), "{header}");
        // The trace folds under the error: its marker is pickable, and a pick unfolds it.
        let rev = |h: &mut Host<Session>| h.view(|a| a.blocks.iter().find(|b| b.id == TEXT).unwrap().revision).unwrap();
        let r = rev(&mut h);
        let (marks, numbers) = h.fetch(TEXT, r, Want::Lines(0..10), Instant::now(), |a| (a.marks.clone(), a.numbers.clone())).unwrap();
        let fold = marks.iter().filter_map(|(t, m)| match t {
            Target::Span(1, k) if m.contains(Marks::PICKABLE) => Some(*k),
            _ => None,
        }).max();
        assert_eq!(numbers, [1, 2, 4], "folded: the file's own numbers");
        let spans = h.fetch(TEXT, r, Want::Lines(1..2), Instant::now(), |a| a.lines[0].len()).unwrap() as u32;
        assert_eq!(fold, Some(spans - 1), "the marker is the last span: {marks:?}");
        h.event(Event::Pick(TEXT, Target::Span(1, spans - 1)), Instant::now()).unwrap();
        settled(&mut h);
        let r = rev(&mut h);
        assert_eq!(lines(&mut h, 0..10).len(), 4, "unfolded");
        assert!(h.fetch(TEXT, r, Want::Lines(0..10), Instant::now(), |a| a.numbers.is_empty()).unwrap(), "every line: numbered by row");
        // A pick on a value filters by its field: user=ada keeps lines 1 and 4.
        let user = h.view(|a| a.blocks.iter().find_map(|b| match &b.block {
            Block::Text { header: Some(t), .. } => a.str(&a.texts[*t as usize]).split_whitespace().position(|c| c == "user"),
            _ => None,
        })).flatten().unwrap() as u32;
        h.event(Event::Pick(TEXT, Target::Span(0, user * 2)), Instant::now()).unwrap();
        settled(&mut h);
        let r = rev(&mut h);
        let numbers = h.fetch(TEXT, r, Want::Lines(0..10), Instant::now(), |a| a.numbers.clone()).unwrap();
        assert_eq!(numbers, [1, 4], "only ada's lines, with their own numbers");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn command_output_is_text_held_whole() {
        let files = Files::new([Source::Memory(std::sync::Arc::from(&b"a\nb\n"[..]))]);
        assert!(takes(&files, "output"));
        let mut h = Host::<Session>::open(files, "output", Offer::desktop("en-GB", 800, 600), Instant::now()).unwrap();
        assert_eq!(lines(&mut h, 0..5).into_iter().map(|l| l.0).collect::<Vec<_>>(), ["a", "b"]);
    }

    use std::io::Write as _;
}
