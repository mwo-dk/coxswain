//! Files whose preview is what they hold, laid out (#1357; `docs/plugins/interactive.md`, rows
//! 4, 7 and 27), in both apps: a calendar's events and an address book's cards as a `table`; a
//! mail or an Outlook message as `fields`, its text and a `table` of its attachments; an EPUB
//! book's title, its first chapter drawn and all its text; the certificates of a file as one
//! scrolling `text` of "name: value" lines (a CA bundle holds hundreds); a property list as XML; and a data file (JSON, YAML, TOML) as a `tree` fetched by
//! parent and range. The readers are `crate::structured` and `crate::extract`, as before.
//!
//! The terminal app gets a *Source* tab with what its viewer showed before (the text, else the
//! bytes). The desktop app keeps its header's Source switch, which shows the text itself.

use std::io::Read as _;
use std::ops::Range;
use std::path::{Path, PathBuf};

use super::html::{self, Line};
use super::{App, Arena, Block, Count, Error, Event, Files, Got, Kind, Next, Node, Offer, Open, Preview, Role, Source, Span, Want};
use crate::structured::{self as read, Value};
use crate::{t, tn};

/// The kinds this session shows (`viewers::detect_any`).
pub const KINDS: &[&str] = &["calendar", "contacts", "mail", "epub", "cert", "plist", "data"];

/// The most of a calendar, an address book or a data file read: what the desktop app read.
const MOST_TEXT: u64 = 512 * 1024;
/// The most of a data file's first level opened when it is shown.
const OPEN_FIRST: usize = 500;
/// The most of a mail file read for its first message.
const MOST_MAIL: u64 = 64 << 20;
/// The most characters of a message's text shown.
const MOST_MAIL_TEXT: usize = 200_000;
/// The most bytes of a file's source the terminal app shows.
const MOST_SOURCE: u64 = 16 * 1024 * 1024;

/// Block ids.
const ROOT: u32 = 1;
const PARTS: u32 = 2;
const FIELDS: u32 = 3;
const TEXT: u32 = 4;
const TABLE: u32 = 5;
const FILES: u32 = 6;
const CHAPTER: u32 = 7;
const BOOK: u32 = 8;
const TREE: u32 = 9;
const NOTE: u32 = 10;
const OTHER: u32 = 11;
const BOOK_TABS: u32 = 12;
/// The certificates' lines.
const CERTS: u32 = 13;

/// Whether `kind` of the file at `path` opens this session: its module is on and the file is on
/// the disk, or a data file inside an archive, read as it is unpacked (the rest come from a copy).
pub fn takes(kind: &str, path: &Path) -> bool {
    KINDS.contains(&kind) && crate::modules::off_for(kind).is_none() && (path.is_file() || (kind == "data" && inside(path))) && !crate::cloud::unasked(path)
}

/// A file inside an archive, not on the disk.
fn inside(path: &Path) -> bool {
    !path.exists() && crate::archive::split(path).is_some()
}

/// What the file holds, read at open.
enum Shown {
    /// Columns and rows; the note said when there are none.
    Table { columns: Vec<String>, rows: Vec<Vec<String>>, none: String },
    Mail { fields: Vec<(String, String)>, text: Vec<String>, files: Vec<[String; 2]> },
    /// The book's text is read when its tab is first fetched, not at open (#1446).
    Book { title: String, chapter: Vec<Line>, text: Option<Vec<String>> },
    /// The certificates' fields as lines, a value in a role (an expired one in red); `None` is
    /// the blank line between two certificates.
    Certs(Vec<Option<(String, String, Role)>>),
    Lines { lines: Vec<String>, language: &'static str },
    Tree(Vec<read::Node>),
    /// It could not be read: why, and its source when it is text.
    Failed { why: String, source: Option<Vec<String>> },
}

/// What the terminal app showed of the file before: its bytes, or its text.
enum Other {
    Bytes,
    Source(Vec<String>),
}

enum Ready {
    Nothing,
    Lines(u32, Range<u64>),
    Rows(u32, Range<u64>),
    Nodes(Option<u64>, Range<u64>),
}

/// A calendar, an address book, a mail, a book, a certificate, a property list or a data file.
pub struct Structured {
    files: Files,
    name: String,
    shown: Shown,
    other: Option<Other>,
    got: Ready,
}

impl std::fmt::Debug for Structured {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Structured").field("name", &self.name).finish_non_exhaustive()
    }
}

fn ending(path: &Path) -> String {
    path.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default()
}

fn lines_of(text: &str) -> Vec<String> {
    text.lines().map(str::to_string).collect()
}

/// The first `most` bytes of file 0, as text (lossy).
fn text_of(files: &Files, most: u64) -> std::io::Result<String> {
    let mut b = vec![];
    files.open(0)?.take(most).read_to_end(&mut b)?;
    Ok(String::from_utf8_lossy(&b).into_owned())
}

fn days(secs: i64) -> u64 {
    ((secs.unsigned_abs() as f64) / 86400.0).round() as u64
}

/// What the file holds, read as its kind.
fn read(kind: &str, path: &Path, files: &Files) -> Shown {
    let failed = |why: String| Shown::Failed { why, source: None };
    match kind {
        "calendar" | "contacts" => {
            let src = match text_of(files, MOST_TEXT) {
                Ok(s) => s,
                Err(e) => return failed(e.to_string()),
            };
            if kind == "calendar" {
                let rows = read::calendar(&src).into_iter().map(|e| vec![e.title, e.start, e.end, e.place, e.note]).collect();
                let columns = vec![t!("facts.title"), t!("preview.col_starts"), t!("preview.col_ends"), t!("preview.col_where"), t!("preview.col_note")];
                Shown::Table { columns, rows, none: t!("preview.no_events") }
            } else {
                let rows = read::contacts(&src)
                    .into_iter()
                    .map(|c| {
                        let org = [c.title, c.org].into_iter().flatten().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(", ");
                        vec![c.name.unwrap_or_else(|| t!("preview.no_name")), org, c.email.join("\n"), c.tel.join("\n")]
                    })
                    .collect();
                let columns = vec![t!("details.col.name"), t!("preview.col_organisation"), t!("preview.col_email"), t!("preview.col_phone")];
                Shown::Table { columns, rows, none: t!("preview.no_contacts") }
            }
        }
        "mail" => match crate::extract::mail::summary(path, MOST_MAIL) {
            None => failed(t!("err.not_email")),
            Some(m) => Shown::Mail {
                fields: vec![(t!("preview.subject"), m.subject), (t!("preview.from"), m.from), (t!("preview.to"), m.to), (t!("preview.date"), m.date)],
                text: lines_of(&m.text.chars().take(MOST_MAIL_TEXT).collect::<String>()),
                files: m.attachments.into_iter().map(|(n, size)| [n.unwrap_or_else(|| t!("facts.unnamed")), crate::settings::human(size as u64)]).collect(),
            },
        },
        "epub" => match crate::extract::book::first_chapter(path) {
            None => failed(t!("err.epub_no_rootfile")),
            Some((title, html)) => {
                // A chapter that trips the scanner is left out, never the app.
                let chapter = html.as_deref().and_then(|h| std::panic::catch_unwind(|| html::lines(h)).ok()).unwrap_or_default();
                Shown::Book { title, chapter, text: None }
            }
        },
        "cert" => match read::certs(path) {
            Err(e) => failed(e),
            Ok(cs) => Shown::Certs(
                cs.into_iter()
                    .map(|c| {
                        let issuer = if c.is_ca { t!("preview.ca", "name" => c.issuer) } else { c.issuer };
                        let (expires, role) = if c.expires_in < 0 {
                            (tn!("preview.expired_ago", days(c.expires_in)), Role::Error)
                        } else {
                            (tn!("preview.expires_in", days(c.expires_in)), if c.expires_in < 30 * 86400 { Role::Warning } else { Role::Plain })
                        };
                        let mut f = vec![
                            (t!("preview.subject"), c.subject, Role::Plain),
                            (t!("preview.issuer"), issuer, Role::Plain),
                            (t!("preview.valid"), format!("{} – {}", c.not_before, c.not_after), Role::Plain),
                            (t!("preview.expires"), expires, role),
                        ];
                        if !c.names.is_empty() {
                            f.push((t!("preview.names"), c.names.join(", "), Role::Plain));
                        }
                        f.push((t!("preview.serial"), c.serial, Role::Code));
                        f
                    })
                    .enumerate()
                    .flat_map(|(i, f)| (i > 0).then_some(None).into_iter().chain(f.into_iter().map(Some)))
                    .collect(),
            ),
        },
        "plist" => match read::plist_xml(path) {
            Ok(x) => Shown::Lines { lines: lines_of(&x), language: "xml" },
            Err(e) => failed(e),
        },
        _ => {
            // A data file: its tree, else its source, as before (a file larger than is read
            // does not parse whole).
            // Inside an archive: its head, as it is unpacked (a locked one fails, and the app asks
            // for its password).
            let read = if inside(path) {
                crate::archive::head(path, MOST_TEXT + 1).map(|(b, _)| b)
            } else {
                let mut b = vec![];
                files.open(0).and_then(|f| f.take(MOST_TEXT + 1).read_to_end(&mut b)).map(|_| b)
            };
            let mut b = match read {
                Ok(b) => b,
                Err(e) => return failed(e.to_string()),
            };
            let cut = b.len() as u64 > MOST_TEXT;
            b.truncate(MOST_TEXT as usize);
            let src = String::from_utf8_lossy(&b);
            let parsed = if cut { Err(t!("preview.showing_first", "size" => crate::settings::human(MOST_TEXT))) } else { read::tree(&src, &ending(path)) };
            match parsed {
                Ok(nodes) => Shown::Tree(nodes),
                Err(why) => Shown::Failed { why, source: Some(lines_of(&src)) },
            }
        }
    }
}

impl Structured {
    fn fields<'s>(out: &mut Arena<'s>, id: u32, pairs: impl IntoIterator<Item = (&'s str, &'s str)>) -> u32 {
        let start = out.pairs.len() as u32;
        out.pairs.extend(pairs.into_iter().map(|(k, v)| (k.into(), v.into())));
        let end = out.pairs.len() as u32;
        out.block(id, 0, Block::Fields { pairs: start..end, roles: 0..0 })
    }

    fn note<'s>(out: &mut Arena<'s>, id: u32, lines: &[(&'s str, Role)]) -> u32 {
        let start = out.lines.len() as u32;
        for (l, role) in lines {
            out.line([Span { text: (*l).into(), role: *role, link: None }]);
        }
        let end = out.lines.len() as u32;
        out.block(id, 0, Block::Note { lines: start..end })
    }

    fn text<'s>(out: &mut Arena<'s>, id: u32, n: usize, language: &'s str) -> u32 {
        let language = out.text(language);
        out.block(id, 0, Block::Text { lines: Count::Exact(n as u64), language, wrap: true, header: None })
    }

    fn table<'s>(out: &mut Arena<'s>, id: u32, columns: impl IntoIterator<Item = &'s str>, n: usize) -> u32 {
        let columns = out.texts(columns);
        out.block(id, 0, Block::Table { columns, rows: Count::Exact(n as u64), sorted: None, query: None })
    }

    /// A container of `parts`, as (block, share), at block index `at`.
    fn split(out: &mut Arena<'_>, at: usize, parts: &[(u32, u8)]) {
        let total: u32 = parts.iter().map(|p| u32::from(p.1)).sum();
        let children = out.children.len() as u32;
        out.children.extend(parts.iter().map(|p| p.0));
        let shares = out.shares.len() as u32;
        out.shares.extend(parts.iter().enumerate().map(|(i, p)| if i + 1 == parts.len() { (100 - (total - u32::from(p.1)).min(100)) as u8 } else { p.1 }));
        out.blocks[at].block = Block::Split { across: false, children: children..out.children.len() as u32, shares: shares..out.shares.len() as u32 };
    }

    /// The view's parts, onto `parts`.
    fn parts<'s>(&'s self, out: &mut Arena<'s>, parts: &mut Vec<(u32, u8)>) {
        match &self.shown {
            Shown::Table { rows, none, .. } if rows.is_empty() => parts.push((Self::note(out, NOTE, &[(none.as_str(), Role::Dim)]), 100)),
            Shown::Table { columns, rows, .. } => parts.push((Self::table(out, TABLE, columns.iter().map(String::as_str), rows.len()), 100)),
            Shown::Mail { fields, text, files } => {
                parts.push((Self::fields(out, FIELDS, fields.iter().map(|(k, v)| (k.as_str(), v.as_str()))), 15));
                parts.push((Self::text(out, TEXT, text.len(), super::PROSE), 70));
                if !files.is_empty() {
                    let (name, size) = (out.make(format_args!("{}", t!("preview.attachments"))), out.make(format_args!("{}", t!("app.col.size"))));
                    let columns = out.texts([name, size]);
                    parts.push((out.block(FILES, 0, Block::Table { columns, rows: Count::Exact(files.len() as u64), sorted: None, query: None }), 15));
                }
            }
            Shown::Book { title, chapter, text } => {
                if !title.is_empty() {
                    let k = out.make(format_args!("{}", t!("facts.title")));
                    let start = out.pairs.len() as u32;
                    out.pairs.push((k, title.as_str().into()));
                    parts.push((out.block(FIELDS, 0, Block::Fields { pairs: start..start + 1, roles: 0..0 }), 10));
                }
                // The tabs come before their children (the apps draw only later blocks as children).
                let tabs = out.block(BOOK_TABS, 0, Block::Tabs { labels: 0..0, children: 0..0, shown: 0 });
                let ch = if chapter.is_empty() {
                    let none = out.make(format_args!("{}", t!("err.no_readable_chapter")));
                    let at = out.lines.len() as u32;
                    out.line([Span { text: none, role: Role::Dim, link: None }]);
                    out.block(CHAPTER, 0, Block::Note { lines: at..at + 1 })
                } else {
                    Self::text(out, CHAPTER, chapter.len(), super::PROSE)
                };
                // Not read yet: a line at least; the first fetch reads it and a new revision says
                // how many.
                let (revision, lines) = text.as_ref().map_or((0, Count::AtLeast(1)), |t| (1, Count::Exact(t.len() as u64)));
                let language = out.text(super::PROSE);
                let all = out.block(BOOK, revision, Block::Text { lines, language, wrap: true, header: None });
                let (a, b) = (out.make(format_args!("{}", t!("preview.chapter"))), out.make(format_args!("{}", t!("preview.book_text"))));
                let labels = out.texts([a, b]);
                let at = out.children.len() as u32;
                out.children.extend([ch, all]);
                out.blocks[tabs as usize].block = Block::Tabs { labels, children: at..at + 2, shown: 0 };
                parts.push((tabs, 90));
            }
            Shown::Certs(lines) => parts.push((Self::text(out, CERTS, lines.len(), ""), 100)),
            Shown::Lines { lines, language } => parts.push((Self::text(out, TEXT, lines.len(), language), 100)),
            Shown::Tree(nodes) => {
                let roots = nodes.first().map_or(0, |n| if n.kids.is_empty() && !matches!(n.value, Value::List | Value::Map) { 1 } else { n.kids.len() });
                parts.push((out.block(TREE, 0, Block::Tree { columns: 0..0, roots: Count::Exact(roots as u64), sorted: None }), 100));
                // The first level opens, as 2.40 showed a data file: the top's lists and maps
                // open, theirs closed (#1573).
                if let Some(top) = nodes.first().filter(|n| matches!(n.value, Value::List | Value::Map)) {
                    for (i, &k) in top.kids.iter().enumerate().take(OPEN_FIRST) {
                        let n = nodes[k as usize].kids.len() as u64;
                        if n > 0 {
                            out.opens.push(Open { block: TREE, parent: None, index: i as u64, node: u64::from(k), children: n });
                        }
                    }
                }
            }
            Shown::Failed { why, source } => {
                parts.push((Self::note(out, NOTE, &[(why.as_str(), Role::Error)]), 5));
                if let Some(s) = source {
                    parts.push((Self::text(out, TEXT, s.len(), ""), 95));
                }
            }
        }
    }

    /// The tree's node `i` as a fetched node: its key, its value in its colour.
    fn node<'s>(nodes: &'s [read::Node], i: u32, out: &mut Arena<'s>) {
        let Some(n) = nodes.get(i as usize) else { return };
        let start = out.spans.len() as u32;
        if let Some(k) = &n.key {
            out.spans.push(Span { text: k.as_str().into(), role: Role::Keyword, link: None });
            out.spans.push(Span { text: if matches!(n.value, Value::List | Value::Map) { " ".into() } else { ": ".into() }, role: Role::Plain, link: None });
        }
        let role = match n.value {
            Value::String => Role::String,
            Value::Number => Role::Number,
            Value::Bool => Role::Keyword,
            Value::Null | Value::List | Value::Map => Role::Dim,
        };
        out.spans.push(Span { text: n.text.as_str().into(), role, link: None });
        let end = out.spans.len() as u32;
        out.nodes.push(Node { id: u64::from(i), label: start..end, cells: 0..0, children: Count::Exact(n.kids.len() as u64) });
    }
}

impl Preview for Structured {
    fn open(files: Files, kind: &str, offer: &Offer, _: Option<&[u8]>) -> Result<(Self, Kind), Error> {
        let Some(Source::Path(path)) = files.source(0) else { return Err(Error::Failed("not on the disk".into())) };
        if !KINDS.contains(&kind) {
            return Err(Error::Failed("not of this kind".into()));
        }
        let path: PathBuf = path;
        files.work().made(1);
        let shown = read(kind, &path, &files);
        // A locked archive: the app asks for the password, then opens the session again.
        if inside(&path)
            && let Shown::Failed { why, source: None } = &shown
        {
            return Err(Error::Failed(why.clone()));
        }
        // What the terminal app's viewer showed: the text of a text file, else its bytes.
        let other = if offer.app == App::Terminal && !inside(&path) {
            let mut head = vec![];
            files.open(0)?.take(MOST_SOURCE).read_to_end(&mut head)?;
            let text = !head.is_empty() && !head[..head.len().min(8192)].contains(&0) && std::str::from_utf8(&head[..head.len().min(8192)]).map_or_else(|e| e.error_len().is_none(), |_| true);
            Some(if text { Other::Source(lines_of(&String::from_utf8_lossy(&head))) } else { Other::Bytes })
        } else {
            None
        };
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        Ok((Structured { files, name, shown, other, got: Ready::Nothing }, offer.choose(&[Kind::Blocks]).ok_or_else(|| Error::Failed(super::Label::DesktopOnly.text()))?))
    }

    fn open_text(_: Files, _: &str) -> Result<Self, Error> {
        // Search keeps its own readers (owner's answer 9).
        Err(Error::Failed("not of this kind".into()))
    }

    fn event(&mut self, _: Event<'_>) -> Result<Next, Error> {
        Ok(Next::Same)
    }

    fn view<'s>(&'s self, out: &mut Arena<'s>) {
        out.head.title = self.name.as_str().into();
        let root = match &self.other {
            Some(_) => {
                out.block(ROOT, 0, Block::Tabs { labels: 0..0, children: 0..0, shown: 0 });
                out.block(PARTS, 0, Block::Split { across: false, children: 0..0, shares: 0..0 })
            }
            None => out.block(ROOT, 0, Block::Split { across: false, children: 0..0, shares: 0..0 }),
        } as usize;
        let mut parts = vec![];
        self.parts(out, &mut parts);
        Self::split(out, root, &parts);
        let Some(other) = &self.other else { return };
        let (label, b) = match other {
            Other::Bytes => (t!("preview.bytes"), out.block(OTHER, 0, Block::Bytes { file: 0, range: 0..self.files.size(0).unwrap_or(0) })),
            Other::Source(lines) => (t!("preview.source"), Self::text(out, OTHER, lines.len(), "")),
        };
        let first = if matches!(self.shown, Shown::Tree(_)) { t!("preview.tree") } else { t!("preview.rendered") };
        let (a, c) = (out.make(format_args!("{first}")), out.make(format_args!("{label}")));
        let labels = out.texts([a, c]);
        let at = out.children.len() as u32;
        out.children.extend([root as u32, b]);
        out.blocks[0].block = Block::Tabs { labels, children: at..at + 2, shown: 0 };
    }

    fn fetch(&mut self, block: u32, revision: u32, want: Want) -> Result<(), Error> {
        if let (BOOK, Shown::Book { text: text @ None, .. }) = (block, &mut self.shown) {
            let Some(Source::Path(path)) = self.files.source(0) else { return Err(Error::Failed("not on the disk".into())) };
            self.files.work().made(1);
            *text = Some(lines_of(&crate::extract::book::text(&path, u64::MAX).unwrap_or_default()));
            // The block's count is known now: the app takes the view again.
            return Err(Error::Stale);
        }
        let book_read = matches!(self.shown, Shown::Book { text: Some(_), .. });
        if revision != u32::from(block == BOOK && book_read) {
            return Err(Error::Stale);
        }
        let clamp = |r: Range<u64>, n: usize, most: u64| r.start.min(n as u64)..r.end.min(n as u64).min(r.start.saturating_add(most));
        self.got = match (want, block, &self.shown, &self.other) {
            (Want::Lines(r), OTHER, _, Some(Other::Source(l))) => Ready::Lines(OTHER, clamp(r, l.len(), super::MAX_LINES)),
            (Want::Lines(r), TEXT, Shown::Mail { text: l, .. } | Shown::Lines { lines: l, .. } | Shown::Failed { source: Some(l), .. }, _) => Ready::Lines(TEXT, clamp(r, l.len(), super::MAX_LINES)),
            (Want::Lines(r), CHAPTER, Shown::Book { chapter, .. }, _) => Ready::Lines(CHAPTER, clamp(r, chapter.len(), super::MAX_LINES)),
            (Want::Lines(r), BOOK, Shown::Book { text: Some(text), .. }, _) => Ready::Lines(BOOK, clamp(r, text.len(), super::MAX_LINES)),
            (Want::Lines(r), CERTS, Shown::Certs(lines), _) => Ready::Lines(CERTS, clamp(r, lines.len(), super::MAX_LINES)),
            (Want::Rows(r), TABLE, Shown::Table { rows, .. }, _) => Ready::Rows(TABLE, clamp(r, rows.len(), super::MAX_ROWS)),
            (Want::Rows(r), FILES, Shown::Mail { files, .. }, _) => Ready::Rows(FILES, clamp(r, files.len(), super::MAX_ROWS)),
            (Want::Children(parent, r), TREE, Shown::Tree(nodes), _) => {
                let n = match parent {
                    None => nodes.first().map_or(0, |n| if matches!(n.value, Value::List | Value::Map) { n.kids.len() } else { 1 }),
                    Some(p) => nodes.get(p as usize).map_or(0, |n| n.kids.len()),
                };
                Ready::Nodes(parent, clamp(r, n, super::MAX_NODES))
            }
            _ => return Err(Error::Failed("nothing to fetch".into())),
        };
        Ok(())
    }

    fn chunk<'s>(&'s self, out: &mut Arena<'s>) {
        let plain = |out: &mut Arena<'s>, s: &'s str| {
            out.line([Span { text: s.into(), ..Default::default() }]);
        };
        match &self.got {
            Ready::Nothing => {}
            Ready::Lines(block, r) => {
                out.got = Got::Lines;
                for i in r.clone() {
                    let i = i as usize;
                    match (*block, &self.shown, &self.other) {
                        (OTHER, _, Some(Other::Source(l))) => plain(out, &l[i]),
                        (TEXT, Shown::Mail { text: l, .. } | Shown::Lines { lines: l, .. } | Shown::Failed { source: Some(l), .. }, _) => plain(out, &l[i]),
                        (CHAPTER, Shown::Book { chapter, .. }, _) => {
                            out.line(chapter[i].iter().map(|r| Span { text: r.text.as_str().into(), role: r.role, link: r.link.as_deref().map(Into::into) }));
                        }
                        (BOOK, Shown::Book { text: Some(text), .. }, _) => plain(out, &text[i]),
                        // How long it is still valid, in its colour: expired red, near the end yellow.
                        (CERTS, Shown::Certs(lines), _) => {
                            match &lines[i] {
                                Some((k, v, role)) => out.line([Span { text: k.as_str().into(), role: Role::Keyword, link: None }, Span { text: ": ".into(), role: Role::Plain, link: None }, Span { text: v.as_str().into(), role: *role, link: None }]),
                                None => out.line([Span::default()]),
                            };
                        }
                        _ => {}
                    }
                }
            }
            Ready::Rows(block, r) => {
                out.got = Got::Rows;
                for i in r.clone() {
                    let start = out.lines.len() as u32;
                    match (*block, &self.shown) {
                        (TABLE, Shown::Table { rows, .. }) => rows[i as usize].iter().for_each(|c| plain(out, c)),
                        (FILES, Shown::Mail { files, .. }) => files[i as usize].iter().for_each(|c| plain(out, c)),
                        _ => {}
                    }
                    out.rows.push(start..out.lines.len() as u32);
                }
            }
            Ready::Nodes(parent, r) => {
                out.got = Got::Nodes;
                let Shown::Tree(nodes) = &self.shown else { return };
                match parent {
                    // The top's children are the roots; a top that holds no more is the one root.
                    None if nodes.first().is_some_and(|n| !matches!(n.value, Value::List | Value::Map)) => Self::node(nodes, 0, out),
                    None => {
                        for &k in nodes[0].kids.get(r.start as usize..r.end as usize).unwrap_or(&[]) {
                            Self::node(nodes, k, out);
                        }
                    }
                    Some(p) => {
                        let kids = nodes.get(*p as usize).map(|n| n.kids.as_slice()).unwrap_or(&[]);
                        for &k in kids.get(r.start as usize..r.end as usize).unwrap_or(&[]) {
                            Self::node(nodes, k, out);
                        }
                    }
                }
            }
        }
    }

    fn text(&mut self, _: u64, _: &mut String) -> Result<Option<u64>, Error> {
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::preview::{Host, Session};
    use std::time::Instant;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("coxswain-structured-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn open(path: &Path, kind: &str, offer: Offer) -> Host<Session> {
        let h = Host::<Session>::open(Files::path(path), kind, offer, Instant::now()).unwrap();
        assert!(matches!(h.session(), Some(Session::Structured(_))), "{kind}");
        h
    }

    fn blocks(h: &mut Host<Session>) -> Vec<(u32, Block)> {
        h.view(|a| a.blocks.iter().map(|p| (p.id, p.block.clone())).collect()).unwrap()
    }

    /// A text block's language.
    fn language(h: &mut Host<Session>, id: u32) -> String {
        h.view(|a| {
            a.blocks.iter().find_map(|p| match p.block {
                Block::Text { language, .. } if p.id == id => Some(a.str(&a.texts[language as usize]).to_string()),
                _ => None,
            })
        })
        .unwrap()
        .unwrap()
    }

    /// The texts of a chunk: each line's spans joined, a row's lines joined by `|`.
    fn fetched(h: &mut Host<Session>, block: u32, want: Want) -> Vec<String> {
        h.fetch(block, 0, want, Instant::now(), |a| {
            let line = |r: &Range<u32>| a.lines[r.start as usize..r.end as usize].iter().map(|l| a.spans[l.start as usize..l.end as usize].iter().map(|s| a.str(&s.text)).collect::<String>()).collect::<Vec<_>>();
            match a.got {
                Got::Rows => a.rows.iter().map(|r| line(r).join("|")).collect(),
                Got::Lines => line(&(0..a.lines.len() as u32)),
                Got::Nodes => a.nodes.iter().map(|n| format!("{}#{}:{}", a.spans[n.label.start as usize..n.label.end as usize].iter().map(|s| a.str(&s.text)).collect::<String>(), n.id, n.children.get())).collect(),
                _ => vec![],
            }
        })
        .unwrap()
    }

    #[test]
    fn a_calendar_an_address_book_and_a_mail_in_both_apps() {
        let d = dir("cards");
        let ics = d.join("launch.ics");
        std::fs::write(&ics, "BEGIN:VCALENDAR\nBEGIN:VEVENT\nSUMMARY:Launch\nDTSTART:20260928\nEND:VEVENT\nEND:VCALENDAR\n").unwrap();
        let mut h = open(&ics, "calendar", Offer::desktop("en-GB", 800, 600));
        assert!(blocks(&mut h).iter().any(|(id, b)| *id == TABLE && matches!(b, Block::Table { rows: Count::Exact(1), .. })));
        assert_eq!(fetched(&mut h, TABLE, Want::Rows(0..50)), ["Launch|2026-09-28|||"]);
        // The terminal app: the table, and its source a tab away.
        let mut h = open(&ics, "calendar", Offer::terminal("en-GB", 80, 24));
        let b = blocks(&mut h);
        assert!(matches!(b[0].1, Block::Tabs { .. }) && b.iter().any(|(id, b)| *id == OTHER && matches!(b, Block::Text { lines: Count::Exact(6), .. })), "{b:?}");
        assert_eq!(fetched(&mut h, OTHER, Want::Lines(0..2)), ["BEGIN:VCALENDAR", "BEGIN:VEVENT"]);
        assert_eq!(language(&mut h, OTHER), "", "a source is no prose: the code font");
        assert!(!crate::preview::host::searched(&mut h).is_empty());

        let vcf = d.join("crew.vcf");
        std::fs::write(&vcf, "nothing here").unwrap();
        let mut h = open(&vcf, "contacts", Offer::desktop("en-GB", 800, 600));
        assert!(blocks(&mut h).iter().any(|(id, b)| *id == NOTE && matches!(b, Block::Note { .. })), "no cards: said so");

        let eml = d.join("m.eml");
        std::fs::write(&eml, "From: Ada <ada@example.com>\r\nTo: bob@example.com\r\nSubject: Launch\r\nDate: Mon, 28 Sep 2026 10:00:00 +0000\r\n\r\nGo for launch.\r\n").unwrap();
        let mut h = open(&eml, "mail", Offer::desktop("en-GB", 800, 600));
        let fields = h.view(|a| a.pairs.iter().map(|(k, v)| (a.str(k).to_string(), a.str(v).to_string())).collect::<Vec<_>>()).unwrap();
        assert!(fields.contains(&(t!("preview.subject"), "Launch".into())) && fields.contains(&(t!("preview.from"), "Ada <ada@example.com>".into())), "{fields:?}");
        assert!(fetched(&mut h, TEXT, Want::Lines(0..10)).iter().any(|l| l.contains("Go for launch")));
        assert_eq!(language(&mut h, TEXT), crate::preview::PROSE, "a mail's body is prose, in the app's font (#1573)");
        assert!(!crate::preview::host::searched(&mut open(&eml, "mail", Offer::terminal("en-GB", 80, 24))).is_empty());
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn a_data_file_is_a_tree_and_one_that_does_not_parse_its_source() {
        let d = dir("tree");
        let json = d.join("a.json");
        std::fs::write(&json, r#"{"name": "rocket", "stages": [1, 2]}"#).unwrap();
        let mut h = open(&json, "data", Offer::desktop("en-GB", 800, 600));
        assert!(blocks(&mut h).iter().any(|(id, b)| *id == TREE && matches!(b, Block::Tree { roots: Count::Exact(2), .. })));
        let roots = fetched(&mut h, TREE, Want::Children(None, 0..50));
        assert_eq!(roots, ["name: \"rocket\"#1:0", "stages [2]#2:2"]);
        assert_eq!(fetched(&mut h, TREE, Want::Children(Some(2), 0..50)), ["1#3:0", "2#4:0"]);
        assert_eq!(fetched(&mut h, TREE, Want::Children(Some(2), 1..50)), ["2#4:0"], "children by range");
        let opens = h.view(|a| a.opens.iter().map(|o| (o.parent, o.index, o.node, o.children)).collect::<Vec<_>>()).unwrap();
        assert_eq!(opens, [(None, 1, 2, 2)], "the first level open, as 2.40 showed it");
        let bad = d.join("b.yaml");
        std::fs::write(&bad, "a: [1\n").unwrap();
        let mut h = open(&bad, "data", Offer::desktop("en-GB", 800, 600));
        let b = blocks(&mut h);
        assert!(b.iter().any(|(id, _)| *id == NOTE) && b.iter().any(|(id, _)| *id == TEXT), "{b:?}");
        assert_eq!(fetched(&mut h, TEXT, Want::Lines(0..5)), ["a: [1"]);
        assert_eq!(language(&mut h, TEXT), "", "the source under a failed parse keeps the code font");
        assert!(!crate::preview::host::searched(&mut open(&bad, "data", Offer::terminal("en-GB", 80, 24))).is_empty());
        // A stale revision is refused.
        assert!(matches!(h.fetch(TEXT, 3, Want::Lines(0..1), Instant::now(), |_| ()), Err(Error::Stale)));
        std::fs::remove_dir_all(d).unwrap();
    }

    /// A book's text is read when its tab is first fetched, not when the preview opens (#1446).
    #[test]
    fn a_books_text_is_read_when_its_tab_is_fetched() {
        let d = dir("book");
        let epub = d.join("a.epub");
        let container = r#"<?xml version="1.0"?><container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="c.opf" media-type="application/oebps-package+xml"/></rootfiles></container>"#;
        let opf = r#"<?xml version="1.0"?><package xmlns="http://www.idpf.org/2007/opf" version="3.0"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>Launch</dc:title></metadata><manifest><item id="a" href="a.xhtml" media-type="application/xhtml+xml"/><item id="b" href="b.xhtml" media-type="application/xhtml+xml"/></manifest><spine><itemref idref="a"/><itemref idref="b"/></spine></package>"#;
        // A chapter is one of more than 60 words.
        let words = |w: &str| format!("<html><body><p>{}</p></body></html>", vec![w; 70].join(" "));
        let (a, b) = (words("Ignition"), words("Orbit"));
        crate::extract::tests::zip_file(
            &epub,
            &[
                ("mimetype", b"application/epub+zip"),
                ("META-INF/container.xml", container.as_bytes()),
                ("c.opf", opf.as_bytes()),
                ("a.xhtml", a.as_bytes()),
                ("b.xhtml", b.as_bytes()),
            ],
        );
        let mut h = open(&epub, "epub", Offer::desktop("en-GB", 800, 600));
        let book = |h: &mut Host<Session>| blocks(h).into_iter().find(|(id, _)| *id == BOOK).map(|(_, b)| b).unwrap();
        let rev = |h: &mut Host<Session>| h.view(|a| a.blocks.iter().find(|p| p.id == BOOK).unwrap().revision).unwrap();
        // Open: the chapter, and the book's text not read (`made` counts the one read).
        let made = h.files().work().items();
        assert!(matches!(book(&mut h), Block::Text { lines: Count::AtLeast(1), .. }));
        assert!(fetched(&mut h, CHAPTER, Want::Lines(0..10)).concat().starts_with("Ignition"));
        assert_eq!(h.files().work().items(), made, "nothing of the book read for its chapter");
        // Its tab's first fetch reads it, and the app takes the view again for its count.
        assert!(matches!(h.fetch(BOOK, 0, Want::Lines(0..10), Instant::now(), |_| ()), Err(Error::Stale)));
        assert_eq!(h.files().work().items(), made + 1);
        assert!(matches!(book(&mut h), Block::Text { lines: Count::Exact(n), .. } if n >= 2));
        let r = rev(&mut h);
        let all = h.fetch(BOOK, r, Want::Lines(0..10), Instant::now(), |a| a.lines.iter().map(|l| a.spans[l.start as usize..l.end as usize].iter().map(|s| a.str(&s.text)).collect::<String>()).collect::<Vec<_>>()).unwrap();
        assert!(all.iter().any(|l| l.contains("Ignition")) && all.iter().any(|l| l.contains("Orbit")), "{all:?}");
        // Read once.
        h.fetch(BOOK, r, Want::Lines(0..10), Instant::now(), |_| ()).unwrap();
        assert_eq!(h.files().work().items(), made + 1);
        assert!(!crate::preview::host::searched(&mut open(&epub, "epub", Offer::terminal("en-GB", 80, 24))).is_empty());
        std::fs::remove_dir_all(d).unwrap();
    }

    /// An Outlook message: its headers, its text and its attachments, as a mail's; its bytes a
    /// tab away in the terminal app.
    #[test]
    #[cfg(feature = "documents")]
    fn an_outlook_message() {
        let d = dir("msg");
        let msg = d.join("launch.msg");
        crate::extract::msg::tests::message(&msg);
        let mut h = open(&msg, "mail", Offer::terminal("en-GB", 80, 24));
        let b = blocks(&mut h);
        assert!(b.iter().any(|(id, _)| *id == FIELDS) && matches!(b.last().unwrap().1, Block::Bytes { .. }), "{b:?}");
        assert!(fetched(&mut h, FILES, Want::Rows(0..10)).iter().any(|r| r.starts_with("trajectory.pdf|")));
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    #[cfg(feature = "data")]
    fn certificates_and_property_lists() {
        let d = dir("cert");
        let pem = d.join("bad.pem");
        std::fs::write(&pem, "-----BEGIN CERTIFICATE-----\nnot one\n-----END CERTIFICATE-----\n").unwrap();
        let mut h = open(&pem, "cert", Offer::desktop("en-GB", 800, 600));
        let note = h.view(|a| a.lines.iter().flat_map(|l| a.spans[l.start as usize..l.end as usize].iter().map(|s| a.str(&s.text).to_string())).collect::<String>()).unwrap();
        assert_eq!(note, t!("err.no_certificate"));
        // A bundle of many: one scrolling block of every certificate's lines (#1437).
        const CA: &str = "-----BEGIN CERTIFICATE-----
MIIBaTCCAQ6gAwIBAgIUXx4+Xmj8Po8iIfV5og5IEnZlEpowCgYIKoZIzj0EAwIw
GTEXMBUGA1UEAwwOUm9ja2V0IFRlc3QgQ0EwIBcNMjYxMjE3MTA0MTIyWhgPMjEy
NjExMjMxMDQxMjJaMBkxFzAVBgNVBAMMDlJvY2tldCBUZXN0IENBMFkwEwYHKoZI
zj0CAQYIKoZIzj0DAQcDQgAEX+VZmCxQmzdJa+t+enLd7ZbgvVrdz/oHfiS19l4g
IRJtzEBtMIloqhHQOGSQUTq2UY819nhRt53adPXjl2zfDKMyMDAwHQYDVR0OBBYE
FCBh3w26YfvdNkXVsByWrfrZvKckMA8GA1UdEwEB/wQFMAMBAf8wCgYIKoZIzj0E
AwIDSQAwRgIhAJHyg9iqAY3Jn01jKcmuIZ/HkObXL+pbHXlNAYu8ksU3AiEAsyxQ
G+u30px4E8M+vzOe4/hwpGrEj45OBKftH9I7MvM=
-----END CERTIFICATE-----
";
        let bundle = d.join("bundle.pem");
        std::fs::write(&bundle, CA.repeat(140)).unwrap();
        for offer in [Offer::desktop("en-GB", 800, 600), Offer::terminal("en-GB", 80, 24)] {
            let mut h = open(&bundle, "cert", offer);
            let b = blocks(&mut h);
            // Five fields each (no names), a blank line between two.
            assert!(!b.iter().any(|(_, b)| matches!(b, Block::Fields { .. })) && b.iter().any(|(id, b)| *id == CERTS && matches!(b, Block::Text { lines: Count::Exact(839), .. })), "{b:?}");
            let last = fetched(&mut h, CERTS, Want::Lines(834..839));
            assert_eq!(last.len(), 5);
            assert_eq!(last[0], format!("{}: CN=Rocket Test CA", t!("preview.subject")));
            assert_eq!(fetched(&mut h, CERTS, Want::Lines(5..6)), [""], "the blank line between two");
            assert!(!crate::preview::host::searched(&mut h).is_empty());
        }
        let mut dict = plist::Dictionary::new();
        dict.insert("Name".into(), "Coxswain".into());
        let pl = d.join("i.plist");
        plist::Value::Dictionary(dict).to_file_binary(&pl).unwrap();
        let mut h = open(&pl, "plist", Offer::terminal("en-GB", 80, 24));
        let b = blocks(&mut h);
        assert!(b.iter().any(|(id, _)| *id == OTHER) && matches!(b.last().unwrap().1, Block::Bytes { .. }), "a binary list: its bytes a tab away");
        assert!(fetched(&mut h, TEXT, Want::Lines(0..50)).iter().any(|l| l.contains("<string>Coxswain</string>")));
        std::fs::remove_dir_all(d).unwrap();
    }
}
