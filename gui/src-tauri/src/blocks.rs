//! The preview pane's blocks (Blocks.svelte): one session of `coxswain_core::preview` for each
//! preview open, its views and the parts of its large blocks turned into JSON for the page
//! (`docs/plugins/interactive.md`). The page asks only for what is on screen. Every text a view
//! holds may come from a plugin: it goes to the page as text (Svelte never reads it as HTML),
//! with control characters and direction overrides replaced, and every index is checked here,
//! so a wrong view draws less, never panics.

use coxswain_core::preview::{
    self as p, Arena, Block, Count, Error, Event, Files, GridKeys, GridOn, Host, Kind, Next, Offer, PictureSource, Preview, Session, Step,
    Stop, Target, Text, Want,
};
use coxswain_core::config::Key;
use coxswain_core::preview::{place, propose};
use coxswain_core::preview_keys;
use coxswain_core::t;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::io::{Read, Seek, SeekFrom};
use std::ops::Range;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Once};
use std::time::{Duration, Instant};

type Res<T> = Result<T, String>;

/// The most bytes of a file one fetch reads for the page (hex, a picture, media): 64 MiB.
const MAX_READ: u64 = 64 << 20;
/// The most cells of a grid (64 x 64).
const MAX_CELLS: u32 = 64 * 64;
/// The most items of a list a view sends whole (note lines, fields, buttons, regions, labels,
/// options, columns, arrows) and the most spans of a line: a page draws these all at once.
const MAX_WHOLE: usize = 2000;
/// The deepest containers (tabs and splits) nest.
const MAX_DEPTH: u32 = 16;

/// One preview open: its host, and the file ranges its last view lets the page read, by block id.
struct Open<P: Preview> {
    host: Host<P>,
    files: Files,
    /// Kept across views (a page the page keeps names its own), dropped with the generation.
    ranges: HashMap<u32, (u32, Range<u64>)>,
    /// The generation `ranges` belong to.
    generation: u32,
    /// The session asked for a file (`pick_file`): only then is one handed in.
    picking: bool,
    /// File 0 as the session read it: what a proposed change is checked against at Save.
    seen: Option<propose::Seen>,
    /// A proposed change kept aside, shown in Compare until Save or Discard.
    staged: Option<(u64, propose::Staged)>,
    /// The number of the last proposal staged: `preview_decide` must name it.
    nonce: u64,
    /// The sealed web view of a `web` view, by its token: closed with the preview.
    web: Option<String>,
}

impl<P: Preview> Drop for Open<P> {
    /// Closed with a change still proposed: what was kept aside for it goes; a sealed web view
    /// closes with it.
    fn drop(&mut self) {
        if let Some((_, s)) = self.staged.take() {
            s.discard();
        }
        if let Some(token) = &self.web {
            crate::sealed::close(token);
        }
    }
}

impl<P: Preview> Open<P> {
    fn new(host: Host<P>) -> Self {
        let files = host.files().clone();
        let seen = propose::Seen::of(&files);
        Open { generation: host.generation(), host, files, ranges: HashMap::new(), picking: false, seen, staged: None, nonce: 0, web: None }
    }
}

type Shared = Arc<Mutex<Open<Session>>>;
static OPEN: Mutex<Option<HashMap<u64, Shared>>> = Mutex::new(None);
static NEXT: AtomicU64 = AtomicU64::new(1);

/// Each preview's files, outside its lock: a search at work ends for a new query or a close.
static FILES: Mutex<Option<HashMap<u64, Files>>> = Mutex::new(None);

fn keep(id: u64, o: Open<Session>) {
    FILES.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_default().insert(id, o.files.clone());
    OPEN.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_default().insert(id, Arc::new(Mutex::new(o)));
}

fn interrupt(id: u64) {
    if let Some(files) = FILES.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|m| m.get(&id)) {
        files.interrupt();
    }
}

fn get(id: u64) -> Res<Shared> {
    let open = OPEN.lock().unwrap_or_else(|e| e.into_inner());
    open.as_ref().and_then(|m| m.get(&id).cloned()).ok_or_else(|| "no such preview".to_string())
}

/// Settings were saved: each open games session takes them, so its notation and engine follow
/// the save as the old games window's did. A session reopened later reads them itself.
pub fn config_saved(cfg: &coxswain_core::config::Config) {
    let all: Vec<Shared> = OPEN.lock().unwrap_or_else(|e| e.into_inner()).iter().flat_map(|m| m.values().cloned()).collect();
    for o in all {
        #[cfg(feature = "games")]
        if let Some(Session::Games(g)) = o.lock().unwrap_or_else(|e| e.into_inner()).host.session_mut() {
            g.set_config(cfg);
        }
        #[cfg(not(feature = "games"))]
        let _ = (o, cfg);
    }
}

/// Stops the sessions the user left alone for `preview::IDLE`, once a minute; the next input
/// reopens each where it was.
fn sweep_idle() {
    static START: Once = Once::new();
    START.call_once(|| {
        std::thread::spawn(|| {
            loop {
                std::thread::sleep(Duration::from_secs(60));
                let all: Vec<Shared> = OPEN.lock().unwrap_or_else(|e| e.into_inner()).iter().flat_map(|m| m.values().cloned()).collect();
                sweep(&all, Instant::now());
            }
        });
    });
}

/// Stops each of `all` that idled; how many. A session in a call is passed over, never waited
/// for: it is busy, so not idle, and a slow one must not hold the others.
fn sweep<P: Preview>(all: &[Arc<Mutex<Open<P>>>], now: Instant) -> usize {
    all.iter()
        .filter(|o| match o.try_lock() {
            Ok(mut o) => o.host.idle(now),
            Err(std::sync::TryLockError::Poisoned(e)) => e.into_inner().host.idle(now),
            Err(std::sync::TryLockError::WouldBlock) => false,
        })
        .count()
}

/// A text as the page shows it: control characters (but tab) and direction overrides replaced,
/// so a plugin cannot make one text read as another.
fn shown(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            '\t' => c,
            c if c.is_control() || matches!(c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{200E}' | '\u{200F}' | '\u{061C}') => '\u{FFFD}',
            c => c,
        })
        .collect()
}

/// The items of `v` a range names; none when it is out of bounds.
fn part<'v, T>(v: &'v [T], r: &Range<u32>) -> &'v [T] {
    v.get(r.start as usize..r.end as usize).unwrap_or(&[])
}

struct Out<'a, 'b> {
    a: &'a Arena<'b>,
    /// A built-in session's view: a button may have Esc (`preview_keys::usable`).
    built_in: bool,
    /// Drawing a pager's page: a pager inside it is dropped, as the contract says, so pages
    /// never nest.
    page: bool,
    ranges: &'a mut HashMap<u32, (u32, Range<u64>)>,
    files: &'a Files,
    /// What this view or chunk may send, as in the terminal app: a line cut at
    /// `p::LONGEST`, nothing more past `p::BUDGET` (#1823).
    budget: p::Budget,
}

impl Out<'_, '_> {
    /// The path of file `file` when `start..end` is the whole of it, on disk: for built-in code
    /// alone (`built_in`); a plugin's files reach the page by ranges.
    fn whole(&self, file: u32, start: u64, end: u64) -> Option<String> {
        if !self.built_in {
            return None;
        }
        match self.files.source(file)? {
            p::Source::Path(path) if start == 0 && self.files.size(file).ok() == Some(end) => Some(path.to_string_lossy().into_owned()),
            _ => None,
        }
    }

    fn text(&self, t: &Text<'_>) -> String {
        // `Arena::str` slices `made`; a range out of it is a wrong view, drawn empty.
        let s = match t {
            Text::Borrowed(s) => s,
            Text::Made(r) => self.a.made.get(r.start as usize..r.end as usize).unwrap_or_default(),
        };
        shown(&self.budget.text(s, p::LONGEST))
    }
    fn texted(&self, i: u32) -> String {
        self.a.texts.get(i as usize).map(|t| self.text(t)).unwrap_or_default()
    }
    fn texts(&self, r: &Range<u32>) -> Vec<String> {
        part(&self.a.texts, r).iter().take(MAX_WHOLE).map(|t| self.text(t)).collect()
    }
    /// A line: its spans, each `{t, r}` (text, role), a link with `l`.
    fn spans(&self, r: &Range<u32>) -> Value {
        part(&self.a.spans, r)
            .iter()
            .take(MAX_WHOLE)
            .map(|s| {
                let mut o = json!({ "t": self.text(&s.text), "r": role(s.role) });
                // A link longer than a link may be is left out, not cut.
                if let Some(l) = s.link.as_ref().filter(|l| self.a.str(l).len() <= p::LONGEST_LINK) {
                    // Past the budget none, not a link to nowhere.
                    let l = self.a.str(l);
                    if !l.is_empty() && self.budget.take(l.len()) {
                        o["l"] = shown(l).into();
                    }
                }
                o
            })
            .collect()
    }
    fn lines(&self, r: &Range<u32>) -> Vec<Value> {
        self.lines_at_most(r, MAX_WHOLE)
    }
    fn lines_at_most(&self, r: &Range<u32>, most: usize) -> Vec<Value> {
        part(&self.a.lines, r).iter().take(most).map(|l| self.spans(l)).collect()
    }

    /// A file range the page may read, clamped to the file; none for a file not handed in.
    fn range(&mut self, id: u32, file: u32, r: &Range<u64>) -> Option<(u64, u64)> {
        let size = self.files.size(file).ok()?;
        let (start, end) = (r.start.min(size), r.end.min(size).max(r.start.min(size)));
        self.ranges.insert(id, (file, start..end));
        Some((start, end))
    }

    /// The view: head and blocks. Only blocks reachable from block 0 through children at later
    /// indexes are sent, each once.
    fn view(&mut self) -> Value {
        let a = self.a;
        let h = &a.head;
        let mut reach = vec![false; a.blocks.len()];
        if !reach.is_empty() {
            reach[0] = true;
        }
        let mut owned = HashSet::new();
        let mut children: Vec<Vec<u32>> = vec![vec![]; a.blocks.len()];
        let mut depth = vec![0u32; a.blocks.len()];
        for i in 0..a.blocks.len() {
            if !reach[i] || depth[i] >= MAX_DEPTH {
                continue;
            }
            if let Block::Tabs { children: r, .. } | Block::Split { children: r, .. } = &a.blocks[i].block {
                for &c in part(&a.children, r).iter().take(MAX_WHOLE) {
                    if (c as usize) > i && (c as usize) < reach.len() && owned.insert(c) {
                        reach[c as usize] = true;
                        depth[c as usize] = depth[i] + 1;
                        children[i].push(c);
                    }
                }
            }
        }
        let blocks: Vec<Value> = (0..a.blocks.len()).map(|i| if reach[i] { self.block(i, &children[i]) } else { Value::Null }).collect();
        let ask = h.ask.as_ref().map(|q| json!({ "question": self.text(&q.question), "options": self.texts(&q.options) }));
        json!({
            "title": self.text(&h.title),
            "status": self.text(&h.status),
            "busy": h.busy,
            // A view's focus names a block by its index: one not drawn is no focus.
            "focus": h.focus.filter(|(b, _)| reach.get(*b as usize) == Some(&true)).map(|(b, t)| json!({ "block": b, "target": target(t) })),
            "ask": ask,
            "blocks": blocks,
            // Trees open what the session names, and a tree's cursor goes where it says, when
            // `reveal` changes (#1358); `follow`: the page tells it where the cursor rests.
            "reveal": h.reveal,
            // Node ids as strings, as the nodes themselves go to the page (no u64 is cut to a float).
            "opens": a.opens.iter().take(MAX_WHOLE).map(|o| json!({ "block": o.block, "parent": o.parent.map(|p| p.to_string()), "index": o.index, "node": o.node.to_string(), "children": o.children })).collect::<Vec<_>>(),
            "cursor": h.cursor.map(|(b, p, i)| json!({ "block": b, "parent": p.map(|p| p.to_string()), "index": i })),
            "follow": h.follow,
        })
    }

    fn block(&mut self, i: usize, children: &[u32]) -> Value {
        let a = self.a;
        let pl = &a.blocks[i];
        let id = pl.id;
        let mut o = match &pl.block {
            Block::Note { lines } => json!({ "type": "note", "lines": self.lines(lines) }),
            Block::Fields { pairs, roles } => {
                let roles = part(&a.roles, roles);
                json!({
                    "type": "fields",
                    // A value's role, when the block gives one a pair: plain otherwise.
                    "pairs": part(&a.pairs, pairs).iter().take(MAX_WHOLE).enumerate().map(|(i, (k, v))| json!([self.text(k), self.text(v), role(roles.get(i).copied().unwrap_or_default())])).collect::<Vec<_>>(),
                })
            }
            Block::Text { lines, language, wrap, header } => json!({
                "type": "text", "count": count(*lines), "language": self.texted(*language), "wrap": wrap,
                "header": header.map(|h| self.texted(h)),
            }),
            Block::Bytes { file, range } => match self.range(id, *file, range) {
                Some((start, end)) => json!({ "type": "bytes", "start": start, "end": end }),
                None => Value::Null,
            },
            Block::Table { columns, rows, sorted, query } => json!({
                "type": "table", "columns": self.texts(columns), "count": count(*rows), "sorted": sorted.map(|(c, d)| json!([c, d])), "query": query.is_some(),
                "typed": query.map(|q| self.texted(q)).unwrap_or_default(),
            }),
            Block::Tree { columns, roots, sorted } => json!({
                "type": "tree", "columns": self.texts(columns), "count": count(*roots), "sorted": sorted.map(|(c, d)| json!([c, d])),
            }),
            Block::Picture { width, height, source, alt, regions } => {
                let source = match source {
                    PictureSource::Tiles(n) => json!({ "tiles": n }),
                    PictureSource::File { file, range, mime } => {
                        let mime = self.texted(*mime);
                        let range = self.range(id, *file, range);
                        // A whole file on disk is shown by its path, as the panels show it: in an
                        // `img`, where an SVG runs nothing, so SVG, BMP and icons too.
                        match (range, range.and_then(|(start, end)| self.whole(*file, start, end))) {
                            // `made`: a picture a program drew (a diagram, a map), not the user's file.
                            (Some((start, end)), Some(path)) if picture_type(&mime) || matches!(mime.as_str(), "image/svg+xml" | "image/bmp" | "image/x-icon") => {
                                json!({ "file": [start, end], "mime": mime, "path": path, "made": *file > 0 })
                            }
                            (Some((start, end)), _) if picture_type(&mime) => json!({ "file": [start, end], "mime": mime, "made": *file > 0 }),
                            _ => Value::Null,
                        }
                    }
                };
                json!({
                    "type": "picture", "width": width, "height": height, "source": source, "alt": self.texted(*alt),
                    "regions": part(&a.regions, regions).iter().take(MAX_WHOLE).map(|r| json!([r.x, r.y, r.width, r.height, self.text(&r.tip)])).collect::<Vec<_>>(),
                })
            }
            Block::Pager { .. } if self.page => Value::Null,
            Block::Pager { pages, current } => json!({ "type": "pager", "count": count(*pages), "current": current }),
            Block::Timeline { steps, current } => json!({ "type": "timeline", "count": count(*steps), "current": current }),
            Block::Grid { on, keys, columns, rows, cells, column_labels, row_labels, arrows } => {
                let (columns, rows) = (*columns.min(&64), *rows.min(&64));
                let cells: Vec<Value> = part(&a.cells, cells).iter().take((columns * rows).min(MAX_CELLS) as usize).map(|c| json!([self.text(&c.symbol), c.marks.0, tint(c.tint)])).collect();
                let labels = |r: &Range<u32>, n: u32| if r.len() == n as usize { self.texts(r) } else { vec![] };
                json!({
                    "type": "grid", "points": *on == GridOn::Points, "steps": *keys == GridKeys::Step, "columns": columns, "rows": rows, "cells": cells,
                    "column_labels": labels(column_labels, columns), "row_labels": labels(row_labels, rows),
                    "arrows": part(&a.arrows, arrows).iter().take(MAX_WHOLE).filter(|w| w.from.0.max(w.to.0) < columns && w.from.1.max(w.to.1) < rows).map(|w| json!([w.from.0, w.from.1, w.to.0, w.to.1, tint(w.tint)])).collect::<Vec<_>>(),
                })
            }
            Block::Buttons { buttons } => json!({
                "type": "buttons",
                // Only Coxswain's own previews ask the app to act (`AppAction`, ids `app:…`): a
                // plugin's such button is not drawn.
                "buttons": part(&a.buttons, buttons).iter().take(MAX_WHOLE).filter(|b| self.built_in || !self.text(&b.id).starts_with("app:")).map(|b| json!({
                    "id": self.text(&b.id), "label": self.text(&b.label), "key": usable(&self.text(&b.key), self.built_in), "enabled": b.enabled, "prompt": self.text(&b.prompt),
                    "value": self.text(&b.value), "tip": self.text(&b.tip),
                })).collect::<Vec<_>>(),
            }),
            Block::Choice { id: cid, label, options, chosen } => json!({
                "type": "choice", "choice": self.texted(*cid), "label": self.texted(*label), "options": self.texts(options), "chosen": chosen,
            }),
            Block::Media { file, range, mime, alt, poster } => {
                let mime = self.texted(*mime);
                match self.range(id, *file, range) {
                    Some((start, end)) if media_type(&mime) => {
                        let mut o = json!({ "type": "media", "start": start, "end": end, "mime": mime, "alt": self.texted(*alt) });
                        // A whole file on disk goes to the app's own viewer as the panels' files do,
                        // by its path, read by ranges: never copied into the page (a PDF of 1 GB).
                        // The PDF viewer's frame is not sandboxed: only for a file that is a PDF.
                        if let Some(p::Source::Path(path)) = self.files.source(*file).filter(|_| self.built_in && start == 0 && self.files.size(*file).ok() == Some(end))
                            && let Some(name) = path.to_str()
                            && (mime != "application/pdf" || coxswain_core::viewers::detect_any(&path) == "pdf")
                        {
                            o["path"] = name.into();
                        }
                        // A poster is a PNG file of the session's own (a video's frame): by path.
                        if let Some(p::Source::Path(path)) = poster.and_then(|n| self.files.source(n)) {
                            o["poster"] = path.to_string_lossy().into();
                        }
                        o
                    }
                    _ => json!({ "type": "note", "lines": [[{ "t": self.texted(*alt), "r": "dim" }]] }),
                }
            }
            Block::Tabs { labels, shown, .. } => json!({ "type": "tabs", "labels": self.texts(labels), "children": children, "shown": shown }),
            Block::Split { across, shares, .. } => json!({
                "type": "split", "across": across, "children": children, "shares": part(&a.shares, shares).iter().take(MAX_WHOLE).collect::<Vec<_>>(),
            }),
            // The sealed web view (#1348) mounts where the page meets this block.
            Block::Web { entry, .. } => json!({ "type": "web", "entry": self.texted(*entry) }),
        };
        if o.is_object() {
            o["id"] = id.into();
            o["revision"] = pl.revision.into();
            // What each key does while it has the focus (`preview_keys::act`), and those of them it
            // leaves to a button that has the key (`preview_keys::taken_by`). Buttons and a choice
            // are the page's own controls, with keys of their own.
            if !matches!(pl.block, Block::Buttons { .. } | Block::Choice { .. }) {
                let acts = preview_keys::acts(&pl.block);
                if !acts.is_empty() {
                    o["free"] = acts.iter().map(|a| a.0).filter(|k| k.parse::<Key>().is_ok_and(|k| !preview_keys::taken_by(&pl.block, &k))).collect::<Vec<_>>().into();
                    o["keys"] = acts.into_iter().map(|(k, a)| (k.to_string(), json!(a))).collect::<serde_json::Map<_, _>>().into();
                }
            }
        }
        o
    }

    /// A chunk: what `fetch` got ready, with the marks on fetched things.
    fn chunk(&mut self) -> Value {
        let a = self.a;
        let marks: Vec<Value> = a.marks.iter().take(p::MAX_HITS as usize).map(|(t, m)| json!([target(*t), m.0])).collect();
        let mut o = match a.got {
            p::Got::None => json!({}),
            // No more than one fetch may ask for, whatever the session wrote.
            // Each line's own number when the session gives one for every line.
            p::Got::Lines => json!({
                "lines": self.lines_at_most(&(0..a.lines.len() as u32), p::MAX_LINES as usize),
                "numbers": if a.numbers.len() == a.lines.len() { a.numbers.iter().take(p::MAX_LINES as usize).collect::<Vec<_>>() } else { vec![] },
            }),
            p::Got::Rows => json!({ "rows": a.rows.iter().take(p::MAX_ROWS as usize).map(|r| self.lines(r)).collect::<Vec<_>>() }),
            p::Got::Nodes => json!({
                "nodes": a.nodes.iter().take(p::MAX_NODES as usize).map(|n| json!({ "id": n.id.to_string(), "label": self.spans(&n.label), "cells": self.texts(&n.cells), "count": count(n.children) })).collect::<Vec<_>>(),
            }),
            p::Got::Tile(png) => json!({ "tile": base64(png) }),
            p::Got::Page => {
                self.page = true;
                json!({ "page": self.view() })
            }
            p::Got::Hits => json!({ "hits": a.hits.iter().take(p::MAX_HITS as usize).collect::<Vec<_>>() }),
        };
        o["marks"] = marks.into();
        o
    }
}

/// Pictures the page decodes itself (no SVG: a plugin's SVG could carry scripts and links).
fn picture_type(m: &str) -> bool {
    matches!(m, "image/png" | "image/jpeg" | "image/webp" | "image/gif" | "image/avif")
}

/// Media the app's own viewers show.
fn media_type(m: &str) -> bool {
    picture_type(m) || m == "application/pdf" || ["audio/", "video/", "font/"].iter().any(|p| m.starts_with(p) && m.len() > p.len() && m.bytes().all(|b| b.is_ascii_alphanumeric() || b"/+-.".contains(&b)))
}

/// A tint by its name, as the page's `tintClass` reads it; none for no colour.
fn tint(t: p::Tint) -> Value {
    match t {
        p::Tint::None => Value::Null,
        p::Tint::Green => "green".into(),
        p::Tint::Red => "red".into(),
        p::Tint::Yellow => "yellow".into(),
        p::Tint::Blue => "blue".into(),
    }
}

fn role(r: p::Role) -> String {
    format!("{r:?}").to_lowercase()
}

fn count(c: Count) -> Value {
    json!({ "n": c.get(), "exact": matches!(c, Count::Exact(_)) })
}

fn target(t: Target) -> Value {
    match t {
        Target::Row(n) => json!({ "row": n }),
        Target::Node(n) => json!({ "node": n.to_string() }),
        Target::Cell(c, r) => json!({ "cell": [c, r] }),
        Target::Item(n) => json!({ "item": n }),
        Target::Region(n) => json!({ "region": n }),
        Target::Span(r, k) => json!({ "span": [r, k] }),
    }
}

fn base64(b: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut s = String::with_capacity(b.len().div_ceil(3) * 4);
    for c in b.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            s.push(if i <= c.len() { A[(n >> (18 - 6 * i) & 63) as usize] as char } else { '=' });
        }
    }
    s
}

/// A thing the page names, as JSON sends it: a node's id as a string (a u64 is no JS number).
#[derive(Deserialize, Debug, Clone, Copy, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum To {
    Row(u64),
    Node(#[serde(with = "id")] u64),
    Cell(u32, u32),
    Item(u64),
    Region(u32),
    /// A span of a text line: its row, its index in the line.
    Span(u64, u32),
}

mod id {
    use serde::{Deserialize, Deserializer};
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<u64, D::Error> {
        String::deserialize(d)?.parse().map_err(serde::de::Error::custom)
    }
}

impl From<To> for Target {
    fn from(t: To) -> Target {
        match t {
            To::Row(n) => Target::Row(n),
            To::Node(n) => Target::Node(n),
            To::Cell(c, r) => Target::Cell(c, r),
            To::Item(n) => Target::Item(n),
            To::Region(n) => Target::Region(n),
            To::Span(r, k) => Target::Span(r, k),
        }
    }
}

#[derive(Deserialize, Debug, Clone, Copy, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Move {
    By(i64),
    First,
    Last,
    Aside(i64),
}

/// An event from the page (`preview::Event`, owned), or `view` (the view again: after a stale
/// fetch) and `open_again` (after a cap).
#[derive(Deserialize, Debug, Clone, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Ev {
    Pick(u32, To),
    /// The cursor rests on a thing of a tree, table or text (`follow`).
    Point(u32, To),
    Press(String, Option<String>),
    Choose(String, u32),
    Answer(Option<u32>),
    Step(u32, Move),
    Sort(u32, u32, bool),
    Query(Option<u32>, String),
    Follow(String),
    /// The file the user picked after `pick_file`, or none.
    Picked(Option<PathBuf>),
    Tick,
    Message(String),
    /// A message from the web frame while the user is not in it (`Event::Heard`).
    Heard(String),
    /// The page's player could not play the media block with this id.
    Unplayable(u32),
    View,
    OpenAgain,
}

/// What the page asks a large block for (`preview::Want`), or `bytes` of a block whose file
/// range the view named (hex, a picture from a file, media).
#[derive(Deserialize, Debug, Clone, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Wants {
    Lines(u64, u64),
    Rows(u64, u64),
    Children(Option<String>, u64, u64),
    Tile(u32, u32, u32),
    Page(u64),
    Hits(u64, u64),
    Bytes(u64, u64),
}

/// `a..b` no longer than `max`.
fn at_most(a: u64, b: u64, max: u64) -> Range<u64> {
    a..b.max(a).min(a.saturating_add(max))
}

impl<P: Preview> Open<P> {
    fn view(&mut self) -> Value {
        let Open { host, files, ranges, generation: was, .. } = self;
        if let Some(Stop::Capped(why)) = host.stopped() {
            return json!({ "stopped": shown(why) });
        }
        let generation = host.generation();
        if generation != *was {
            ranges.clear();
            *was = generation;
        }
        let built_in = host.session().is_some_and(Preview::built_in);
        let v = host.view(|a| Out { a, built_in, page: false, ranges, files, budget: p::Budget::new() }.view());
        let mut v = v.unwrap_or_else(|| json!({ "blocks": [] }));
        v["generation"] = generation.into();
        // The archive the file is read out of, when it stopped for want of a password: the
        // page asks for it and opens the preview again.
        if let Some(locked) = host.locked() {
            v["locked"] = json!(locked);
        }
        // The kind of view: a session may switch it (`Next::Switch`), and the page follows.
        v["kind"] = if host.view_kind() == Kind::Web { "web" } else { "blocks" }.into();
        v
    }

    fn event(&mut self, ev: Ev, now: Instant) -> Res<Value> {
        // A session stopped while idle wakes only for the user: a tick, or the page asking for
        // the view again (after a redraw found it stopped), keeps the view it has.
        if matches!(ev, Ev::Tick | Ev::View) && self.host.stopped() == Some(&Stop::Idle) {
            return Ok(json!({ "next": "same", "asleep": true }));
        }
        let r = match &ev {
            Ev::View => Ok(Next::View),
            Ev::OpenAgain => self.host.open_again(now).map(|()| Next::View),
            Ev::Picked(_) if !self.picking => return Err("no file was asked for".into()),
            Ev::Picked(typed) => {
                // As typed, read as the terminal app reads it (`Files::typed`); not a file, the
                // question stays and the page asks again.
                let path = match typed {
                    Some(t) => Some(self.files.typed(&t.to_string_lossy()).ok_or_else(|| t!("preview.no_file", "path" => t.display()))?),
                    None => None,
                };
                if let Some(p) = &path {
                    crate::here(p)?;
                }
                self.picking = false;
                self.host.picked(path.map(p::Source::Path), now)
            }
            ev => self.host.event(event(ev), now),
        };
        if let Ok(Next::PickFile(_)) = &r {
            self.picking = true;
        }
        self.answered(r, now)
    }

    fn answered(&mut self, r: Result<Next, Error>, now: Instant) -> Res<Value> {
        Ok(match r {
            // The host took a switch of kind as a new view (`Host::answer`): the view says its kind.
            Ok(Next::View | Next::Switch(_)) => json!({ "next": "view", "view": self.view() }),
            Ok(Next::Same) => json!({ "next": "same" }),
            Ok(Next::Propose(pr)) => self.propose(&pr, now),
            Ok(Next::PickFile(prompt)) => json!({ "next": "pick_file", "prompt": shown(&prompt) }),
            Ok(Next::Reply(text)) => json!({ "next": "reply", "text": text }),
            // Another file's preview at a place in it: the page opens it in a window of its own.
            Ok(Next::Open(path, state)) => json!({ "next": "open", "path": path, "state": String::from_utf8_lossy(&state) }),
            // Only what is there, and not only in the cloud; the page shows it in a pane.
            Ok(Next::Show(path)) if path.exists() && crate::here(&path).is_ok() && path.to_str().is_some() => {
                json!({ "next": "show", "path": path.to_str(), "dir": path.is_dir() })
            }
            Ok(Next::Show(_)) => json!({ "next": "same" }),
            Err(Error::Capped(_) | Error::Stopped) => json!({ "next": "view", "view": self.view() }),
            Err(e) => return Err(e.to_string()),
        })
    }

    /// A proposed change fetched and kept aside: `{ next: "propose", summary, old, new, name,
    /// new_file }` for Compare; refused, the session hears it was not saved and the page gets
    /// `{ next, said }`.
    fn propose(&mut self, pr: &p::Proposal, now: Instant) -> Value {
        if let Some((_, old)) = self.staged.take() {
            old.discard();
        }
        let host = &mut self.host;
        let staged = match &self.seen {
            Some(seen) => propose::stage(seen, pr, &Default::default(), |at, out| host.proposed(at, out)),
            None => Err(coxswain_core::t!("propose.gone")),
        };
        match staged {
            Ok(s) => {
                self.nonce += 1;
                // A new file from a file inside an archive: Save asks where it goes.
                let archived = s.archived().filter(|_| s.is_new()).map(|a| json!({ "archive": shown(&a.archive.file_name().unwrap_or_default().to_string_lossy()), "writable": a.writable }));
                let v = json!({ "next": "propose", "nonce": self.nonce, "summary": shown(&pr.summary), "old": s.old, "new": s.new, "name": shown(&s.name()), "new_file": s.is_new(), "archived": archived });
                self.staged = Some((self.nonce, s));
                v
            }
            Err(why) => {
                let mut v = self.decided(false, now);
                v["said"] = shown(&why).into();
                v
            }
        }
    }

    /// The session told what the user decided, and what it answers.
    fn decided(&mut self, saved: bool, now: Instant) -> Value {
        match self.host.decided(saved, now) {
            Ok(Next::View) | Err(Error::Capped(_) | Error::Stopped) => json!({ "next": "view", "view": self.view() }),
            _ => json!({ "next": "same" }),
        }
    }

    /// Save or Discard of the change proposed: `{ next, view?, said }`, and the record for Undo.
    /// `nonce`: the proposal the user was shown; another one is never saved in its place.
    fn decide(&mut self, save: bool, nonce: u64, to: &place::Place, now: Instant) -> (Value, Option<coxswain_core::undo::Record>) {
        if self.staged.as_ref().is_none_or(|(n, _)| *n != nonce) {
            return (json!({ "next": "same", "said": coxswain_core::t!("propose.gone") }), None);
        }
        let Some((_, s)) = self.staged.take() else { return (json!({ "next": "same" }), None) };
        let (said, record) = if save {
            match s.save_to(to, &Default::default()) {
                Ok(done) => {
                    // The session's own change is what it reads from now on.
                    if let Some(seen) = done.seen {
                        self.seen = Some(seen);
                    }
                    (Ok(done.said), Some(done.record))
                }
                Err(why) => (Err(why), None),
            }
        } else {
            s.discard();
            (Ok(coxswain_core::t!("propose.discarded")), None)
        };
        let mut v = self.decided(save && said.is_ok(), now);
        v["said"] = shown(&said.unwrap_or_else(|e| e)).into();
        (v, record)
    }

    /// `redraw`: no user asked (a count grown while busy): it neither keeps the session alive
    /// nor wakes it.
    fn fetch(&mut self, block: u32, revision: u32, want: Wants, redraw: bool, now: Instant) -> Res<Value> {
        let want = match want {
            Wants::Bytes(a, b) => return self.bytes(block, at_most(a, b, MAX_READ)),
            Wants::Lines(a, b) => Want::Lines(at_most(a, b, p::MAX_LINES)),
            Wants::Rows(a, b) => Want::Rows(at_most(a, b, p::MAX_ROWS)),
            Wants::Children(parent, a, b) => {
                let parent = parent.map(|s| s.parse::<u64>()).transpose().map_err(|e| e.to_string())?;
                Want::Children(parent, at_most(a, b, p::MAX_NODES))
            }
            Wants::Tile(l, c, r) => Want::Tile(l, c, r),
            Wants::Page(n) => Want::Page(n),
            Wants::Hits(a, b) => Want::Hits(at_most(a, b, p::MAX_HITS)),
        };
        let Open { host, files, ranges, .. } = self;
        // A page's view may name file ranges too: they add to the view's.
        let built_in = host.session().is_some_and(Preview::built_in);
        let draw = |a: &Arena<'_>| Out { a, built_in, page: false, ranges, files, budget: p::Budget::new() }.chunk();
        let r = if redraw { host.refetch(block, revision, want, draw) } else { host.fetch(block, revision, want, now, draw) };
        r.map_err(|e| match e {
            Error::Stale => "stale".to_string(),
            e => e.to_string(),
        })
    }

    /// Bytes `r` of the file range block `block` named, at most `MAX_READ`.
    fn bytes(&mut self, block: u32, r: Range<u64>) -> Res<Value> {
        let Some((file, range)) = self.ranges.get(&block).cloned() else { return Err("stale".into()) };
        let (start, end) = (r.start.clamp(range.start, range.end), r.end.clamp(range.start, range.end));
        let mut f = self.files.open(file).map_err(|e| e.to_string())?;
        f.seek(SeekFrom::Start(start)).map_err(|e| e.to_string())?;
        let mut buf = Vec::new();
        f.take(end.saturating_sub(start)).read_to_end(&mut buf).map_err(|e| e.to_string())?;
        Ok(json!({ "bytes": base64(&buf), "start": start }))
    }
}

fn event(ev: &Ev) -> Event<'_> {
    match ev {
        Ev::Pick(b, t) => Event::Pick(*b, (*t).into()),
        Ev::Point(b, t) => Event::Point(*b, (*t).into()),
        Ev::Press(id, text) => Event::Press(id, text.as_deref()),
        Ev::Choose(id, o) => Event::Choose(id, *o),
        Ev::Answer(o) => Event::Answer(*o),
        Ev::Step(b, by) => Event::Step(
            *b,
            match by {
                Move::By(n) => Step::By(*n),
                Move::First => Step::First,
                Move::Last => Step::Last,
                Move::Aside(n) => Step::Aside(*n),
            },
        ),
        Ev::Sort(b, c, d) => Event::Sort(*b, *c, *d),
        Ev::Query(b, q) => Event::Query(*b, q),
        Ev::Follow(l) => Event::Follow(l),
        Ev::Message(m) => Event::Message(m),
        Ev::Heard(m) => Event::Heard(m),
        Ev::Unplayable(b) => Event::Unplayable(*b),
        Ev::Tick | Ev::View | Ev::OpenAgain | Ev::Picked(_) => Event::Tick,
    }
}

/// A key a button suggests, written as the apps write keys, when a button may have it
/// (`preview_keys::usable`: none the preview always keeps, Esc in a built-in session's view).
fn usable(suggested: &str, built_in: bool) -> Option<String> {
    let k: Key = suggested.parse().ok()?;
    preview_keys::usable(&k, built_in).then(|| k.to_string())
}

/// The one door of the preview (#1325): opens a session on `path` (at `state`, when given), read as `kind`
/// (`viewers::detect_any`), for a pane of `width` x `height` CSS pixels, and names its arm:
/// `{ arm: "blocks" | "web", text, id, view, help }` (`text`: shown as text or bytes; `help`: the
/// keys F1 lists).
#[tauri::command]
pub async fn preview_open(path: PathBuf, kind: String, width: Option<u32>, height: Option<u32>, state: Option<String>, beside: Option<PathBuf>, ctx: tauri::State<'_, crate::Ctx>) -> Res<Value> {
    crate::here(&path)?;
    let (index, picking) = (ctx.index.clone(), ctx.pick.is_some());
    crate::blocking(move || {
        let files = Files::path(path);
        let offer = Offer::desktop(coxswain_core::i18n::language(), width.unwrap_or(0), height.unwrap_or(0)).beside(beside.filter(|d| d.is_dir() && crate::here(d).is_ok()));
        // A plugin's file, by the plugin that claims it now: a reopen goes to it or to none.
        #[cfg(feature = "plugins")]
        let kind = match (kind.as_str(), files.source(0)) {
            (coxswain_core::plugins::KIND, Some(coxswain_core::preview::Source::Path(p))) => {
                coxswain_core::plugins::registry::claim(&p).map_or(kind, |c| coxswain_core::plugins::kind_of(&c.manifest.id))
            }
            _ => kind,
        };
        // A plugin is offered its web view only where it is sealed for plugins (`PLUGIN_WEB`).
        #[cfg(feature = "plugins")]
        let offer = if coxswain_core::plugins::plugin_kind(&kind).is_some() { Offer::desktop_plugin(offer.language.clone(), offer.width, offer.height) } else { offer };
        // `state`: a place in the file to open at (a Find hit's game, a game another preview found).
        let mut host = Host::<Session>::open_at(files, &kind, offer, state.as_deref().map(str::as_bytes), Instant::now()).map_err(|e| e.to_string())?;
        // A games session: the search helper for Find this position; nothing saved while picking.
        #[cfg(feature = "games")]
        if let Some(Session::Games(g)) = host.session_mut() {
            g.set_finder(index);
            g.set_read_only(picking);
        }
        #[cfg(not(feature = "games"))]
        let _ = (index, picking);
        let arm = if host.view_kind() == Kind::Web { "web" } else { "blocks" };
        // Shown as text or bytes, whatever its kind: a disk image that is none, say.
        let text = matches!(host.session(), Some(Session::Text(_)));
        // A plugin's name, put before its buttons in the menus and its links' question, so none
        // passes for Coxswain's own.
        let plugin = plugin_name(&host);
        // A web view that does not open says why, where it would have shown (Netron's line).
        let web = (arm == "web").then(|| sealed(&mut host));
        let mut o = Open::new(host);
        o.web = web.as_ref().and_then(|w| w.as_ref().ok()).map(|(token, _)| token.clone());
        let view = o.view();
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        keep(id, o);
        sweep_idle();
        let help = help();
        let web = web.map(|w| match w {
            Ok((token, url)) => json!({ "token": token, "url": url }),
            Err(e) => json!({ "error": shown(&e) }),
        });
        Ok(json!({ "arm": arm, "text": text, "id": id, "view": view, "help": help, "web": web, "plugin": plugin }))
    })
    .await
}

impl Open<Session> {
    /// An event, and a plugin's sealed web view opened anew or closed (as `web`) when the kind
    /// of view changed: a switch, or a reopen that chose another kind, even one answered with
    /// an error (#1434).
    fn event_web(&mut self, ev: Ev, now: Instant) -> Res<Value> {
        let before = self.host.view_kind();
        let r = self.event(ev, now);
        let after = self.host.view_kind();
        let web = if after != before { self.switched_web(after) } else { None };
        let mut r = r?;
        if let Some(web) = web {
            r["web"] = web;
        }
        Ok(r)
    }

    /// After a plugin's switch to `k`: the old sealed web view closed, and for `web` a new one
    /// opened on the new view's page, as `preview_open` gives it (`{token, url}` or `{error}`).
    /// None for a built-in, whose page opens its own (`preview_web`).
    fn switched_web(&mut self, k: Kind) -> Option<Value> {
        if self.host.session().is_none_or(Preview::built_in) {
            return None;
        }
        if let Some(token) = self.web.take() {
            crate::sealed::close(&token);
        }
        if k != Kind::Web {
            return Some(Value::Null);
        }
        Some(match sealed(&mut self.host) {
            Ok((token, url)) => {
                self.web = Some(token.clone());
                json!({ "token": token, "url": url })
            }
            Err(e) => json!({ "error": shown(&e) }),
        })
    }
}

/// The name of the plugin whose session `host` holds, as the page shows it; none for a built-in.
fn plugin_name(host: &Host<Session>) -> Option<String> {
    match host.session() {
        #[cfg(feature = "plugins")]
        Some(Session::Plugin(l)) => Some(shown(l.plugin())),
        _ => None,
    }
}

/// Opens the sealed web view a `web` view's root names (`sealed::open`): its entry page among
/// the session's own files, the ranges it serves. A built-in viewer's files are the app's; only a
/// model's folder may add files beside it (Netron's weights). A plugin's page comes from its
/// package's `web/` folder and nothing outside it (`sealed::Root::Folder`: no `..`, no link out);
/// it may add no file beside the ones handed in. Its token and address.
fn sealed(host: &mut Host<Session>) -> Res<(String, String)> {
    let (root, beside) = match host.session() {
        Some(Session::Models(m)) => (crate::sealed::Root::Bundled("vendor/netron"), Some(m.folder().to_path_buf())),
        #[cfg(feature = "plugins")]
        Some(Session::Plugin(l)) => {
            // The package's own web/ folder, never a link to another (install writes none).
            let web = l.web_folder();
            if !std::fs::symlink_metadata(web).is_ok_and(|m| m.is_dir()) {
                return Err("the plugin's web/ folder is not a folder of its own".into());
            }
            (crate::sealed::Root::Folder(web.to_path_buf()), None)
        }
        _ => return Err("no web view for this preview".into()),
    };
    let files = host.files().clone();
    let (entry, serves) = host
        .view(|a| match a.blocks.first().map(|b| &b.block) {
            Some(Block::Web { entry, serves }) => Some((a.texts.get(*entry as usize).map(|t| a.str(t).to_string())?, part(&a.serves, serves).to_vec())),
            _ => None,
        })
        .flatten()
        .ok_or("the web view names no page")?;
    crate::sealed::open(root, &entry, &files, serves, beside)
}

/// A command's output in the preview pane, as a text preview (`preview::text`, kind `output`):
/// `{ arm: "blocks", id, view, help }`, like `preview_open`.
#[tauri::command]
pub async fn preview_output(text: String, width: Option<u32>, height: Option<u32>) -> Res<Value> {
    crate::blocking(move || {
        let files = Files::new([p::Source::Memory(std::sync::Arc::from(text.into_bytes()))]);
        let offer = Offer::desktop(coxswain_core::i18n::language(), width.unwrap_or(0), height.unwrap_or(0));
        let host = Host::<Session>::open(files, "output", offer, Instant::now()).map_err(|e| e.to_string())?;
        let mut o = Open::new(host);
        let view = o.view();
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        keep(id, o);
        sweep_idle();
        let help = help();
        Ok(json!({ "arm": "blocks", "id": id, "view": view, "help": help }))
    })
    .await
}

/// F1's "This preview" keys: every preview's, then the text keys the desktop app has (#1571,
/// #1576): all but P, the pager, which needs a terminal to run in.
fn help() -> Vec<[String; 2]> {
    let text = preview_keys::text_keys().into_iter().filter(|(k, _)| matches!(*k, "G" | "L" | "W" | "← →"));
    preview_keys::keys().into_iter().chain(text).map(|(k, w)| [k.to_string(), w]).collect()
}

/// The sealed web view of a `web` block of the session's view (#1357): its viewer opened over the
/// file ranges the block serves, and files beside file 0 may be added from its folder
/// (`sealed_beside`: a page's pictures and style sheets). A built-in names its viewer as the
/// entry's first part (`docs/index.html#markdown`); a plugin's web folder comes with its host.
#[tauri::command]
pub async fn preview_web(id: u64, block: u32) -> Res<crate::sealed::Opened> {
    let o = get(id)?;
    crate::blocking(move || {
        let mut o = o.lock().unwrap_or_else(|e| e.into_inner());
        if !o.host.session().is_some_and(Preview::built_in) {
            return Err("a plugin's web view is not drawn yet".into());
        }
        let found = o.host.view(|a| {
            a.blocks.iter().find(|p| p.id == block).and_then(|p| match &p.block {
                Block::Web { entry, serves } => Some((a.texts.get(*entry as usize).map(|t| a.str(t).to_string()).unwrap_or_default(), part(&a.serves, serves).to_vec())),
                _ => None,
            })
        });
        let (entry, serves) = found.flatten().ok_or("no such web view")?;
        let (viewer, page) = entry.split_once('/').ok_or("no such viewer")?;
        let root = crate::sealed::Root::Bundled(crate::sealed::viewer(viewer).ok_or("no such viewer")?);
        let beside = match o.files.source(0) {
            Some(p::Source::Path(path)) => path.parent().map(std::path::Path::to_path_buf),
            _ => None,
        };
        crate::sealed::open(root, page, &o.files, serves, beside).map(|(token, url)| crate::sealed::Opened { token, url })
    })
    .await
}

/// An event: `{ next: "view", view }`, `{ next: "same" }`, `{ next: "propose", summary }`,
/// `{ next: "pick_file", prompt }` or `{ next: "reply", text }`. A view of a session a cap stopped
/// is `{ stopped: why }`.
#[tauri::command]
pub async fn preview_event(id: u64, event: Ev) -> Res<Value> {
    let o = get(id)?;
    if matches!(event, Ev::Query(..)) {
        interrupt(id);
    }
    crate::blocking(move || {
        let mut o = o.lock().unwrap_or_else(|e| e.into_inner());
        o.event_web(event, Instant::now())
    })
    .await
}

/// Part of a large block: `{ lines }`, `{ rows }`, `{ nodes }`, `{ tile }` (PNG, base64),
/// `{ page }` (a view), `{ hits }` or `{ bytes, start }` (base64), each with `marks`. Fails with
/// "stale" when the block has a new revision: the page takes the view again.
#[tauri::command]
pub async fn preview_fetch(id: u64, block: u32, revision: u32, want: Wants, redraw: Option<bool>) -> Res<Value> {
    let o = get(id)?;
    crate::blocking(move || o.lock().unwrap_or_else(|e| e.into_inner()).fetch(block, revision, want, redraw.unwrap_or(false), Instant::now())).await
}

/// Where a new file from a file inside an archive goes: `"beside"`, `{ "folder": path }`
/// (typed: `~` is home) or `"inside"`.
#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Where {
    Beside,
    Folder(String),
    Inside,
}

impl Where {
    fn into_place(self) -> place::Place {
        match self {
            Where::Beside => place::Place::Beside,
            Where::Folder(d) => place::Place::Folder(PathBuf::from(d)),
            Where::Inside => place::Place::Inside,
        }
    }
}

/// Save (`save`) or Discard of the change the session proposed: `{ next, view?, said, undo? }`;
/// a change saved goes into Undo (`undo`: its label).
#[tauri::command]
pub async fn preview_decide(id: u64, save: bool, nonce: u64, place: Option<Where>, ctx: tauri::State<'_, crate::Ctx>) -> Res<Value> {
    // A picker only chooses: Save is refused, Discard (which writes nothing) is not.
    if save && ctx.pick.is_some() {
        return Err(coxswain_core::t!("pick.refused"));
    }
    let o = get(id)?;
    let (mut v, record) = crate::blocking(move || Ok(o.lock().unwrap_or_else(|e| e.into_inner()).decide(save, nonce, &place.map(Where::into_place).unwrap_or(place::Place::Beside), Instant::now()))).await?;
    if let Some(r) = record.filter(|r| !r.is_empty()) {
        v["undo"] = r.label().into();
        ctx.undo.lock().map_err(|e| e.to_string())?.push(r);
    }
    Ok(v)
}

/// Drops the session, off the main thread: a plugin's instance may take a moment to go.
#[tauri::command]
pub async fn preview_close(id: u64) -> Res<()> {
    interrupt(id);
    FILES.lock().unwrap_or_else(|e| e.into_inner()).as_mut().and_then(|files| files.remove(&id));
    let gone = OPEN.lock().unwrap_or_else(|e| e.into_inner()).as_mut().and_then(|open| open.remove(&id));
    crate::blocking(move || {
        drop(gone);
        Ok(())
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use coxswain_core::preview::{Button, Cell, Marks, Span};

    /// F1 lists the text keys the desktop app has, G and L among them, and not P (#1576).
    #[test]
    fn f1_lists_the_text_keys_the_desktop_app_has() {
        let keys: Vec<String> = help().into_iter().map(|[k, _]| k).collect();
        for k in ["G", "L", "W"] {
            assert!(keys.iter().any(|x| x == k), "{k}: {keys:?}");
        }
        assert!(!keys.iter().any(|x| x == "P"), "{keys:?}");
    }

    /// A preview of every block, its state the timeline's step; a press of "cap" passes a cap.
    struct Demo {
        at: u64,
        files: Files,
    }

    impl Preview for Demo {
        fn open(files: Files, _: &str, offer: &Offer, state: Option<&[u8]>) -> Result<(Self, Kind), Error> {
            let at = state.map_or(0, |s| s[0] as u64);
            Ok((Demo { at, files }, offer.choose(&[Kind::Blocks]).unwrap()))
        }
        fn open_text(files: Files, _: &str) -> Result<Self, Error> {
            Ok(Demo { at: 0, files })
        }
        fn idles(&self) -> bool {
            true
        }
        fn event(&mut self, ev: Event<'_>) -> Result<Next, Error> {
            match ev {
                Event::Step(_, Step::By(n)) => self.at = self.at.saturating_add_signed(n),
                Event::Press("cap", _) => return Err(Error::Capped("fuel".into())),
                Event::Press("edit", _) => return Ok(Next::Propose(p::Proposal { summary: "Up\u{202E}".into(), change: p::Change::Splice(0..3, 3) })),
                Event::Press("web", _) => return Ok(Next::Switch(Kind::Web)),
                _ => return Ok(Next::Same),
            }
            Ok(Next::View)
        }
        fn view<'s>(&'s self, out: &mut Arena<'s>) {
            out.head.title = "Demo\u{202E}evil".into();
            let note = out.line([Span { text: "hi".into(), role: p::Role::Heading, link: None }, Span { text: "<b>x</b>".into(), role: p::Role::Link, link: Some("https://example.org".into()) }]);
            let labels = out.texts(["One", "Two"]);
            out.children.extend([1, 2, 3, 4, 5, 6, 7, 0, 1]); // a cycle, a repeat: dropped
            out.block(9, 0, Block::Tabs { labels, children: 0..9, shown: 0 });
            out.block(1, 0, Block::Note { lines: note..note + 1 });
            out.block(2, 3, Block::Timeline { steps: Count::Exact(10), current: self.at });
            out.cells.extend([Cell { symbol: "chess:wN".into(), marks: Marks::SELECTED, tint: p::Tint::Green }, Cell::default()]);
            out.block(3, 0, Block::Grid { on: GridOn::Cells, keys: GridKeys::Cursor, columns: 1, rows: 1, cells: 0..2, column_labels: 0..0, row_labels: 0..0, arrows: 0..0 });
            out.buttons.push(Button { id: "go".into(), label: "Go".into(), key: "Left".into(), enabled: true, tip: "Goes on".into(), ..Button::default() });
            out.block(4, 0, Block::Buttons { buttons: 0..1 });
            let mime = out.text("image/svg+xml");
            out.block(5, 0, Block::Picture { width: 1, height: 1, source: PictureSource::File { file: 0, range: 0..9, mime }, alt: 999, regions: 0..0 });
            out.block(6, 0, Block::Bytes { file: 0, range: 2..1000 });
            out.block(7, 0, Block::Text { lines: Count::AtLeast(5), language: 999, wrap: false, header: Some(999) });
            out.block(8, 0, Block::Note { lines: note..note + 1 }); // no container names it
            out.head.focus = Some((2, Target::Item(self.at)));
            out.head.reveal = 1;
            out.head.cursor = Some((9, Some(1 << 60), 2));
            out.opens.push(p::Open { block: 9, parent: None, index: 0, node: 1 << 60, children: 3 });
            out.state.push(self.at as u8);
            let _ = &self.files;
        }
        fn fetch(&mut self, _: u32, revision: u32, _: Want) -> Result<(), Error> {
            if revision != 0 { Err(Error::Stale) } else { Ok(()) }
        }
        fn chunk<'s>(&'s self, out: &mut Arena<'s>) {
            out.line([Span { text: "a\u{0007}b".into(), ..Span::default() }]);
            out.marks.push((Target::Row(0), Marks::HIT));
            out.got = p::Got::Lines;
        }
        fn text(&mut self, _: u64, _: &mut String) -> Result<Option<u64>, Error> {
            Ok(None)
        }
        fn proposed(&mut self, at: u64, out: &mut Vec<u8>) -> Result<(), Error> {
            out.extend_from_slice(&b"ABC"[(at as usize).min(3)..]);
            Ok(())
        }
    }

    #[test]
    fn a_proposal_is_kept_aside_then_saved_with_an_undo_or_discarded() {
        let (mut o, d) = demo("propose");
        let r = o.event(Ev::Press("edit".into(), None), Instant::now()).unwrap();
        assert_eq!((r["next"].as_str(), r["summary"].as_str()), (Some("propose"), Some("Up\u{FFFD}")), "{r}");
        assert_eq!(std::fs::read(&d.0).unwrap(), b"0123456789", "nothing written before Save");
        assert_eq!(std::fs::read(r["new"].as_str().unwrap()).unwrap(), b"ABC3456789");
        let n = r["nonce"].as_u64().unwrap();
        // A second proposal while the first is shown is refused; a stale number saves nothing.
        assert!(o.event(Ev::Press("edit".into(), None), Instant::now()).is_err());
        let (_, undo) = o.decide(true, n + 1, &place::Place::Beside, Instant::now());
        assert!(undo.is_none());
        assert_eq!(std::fs::read(&d.0).unwrap(), b"0123456789");
        let (r, undo) = o.decide(false, n, &place::Place::Beside, Instant::now());
        assert!(undo.is_none() && r["said"].is_string());
        assert_eq!(std::fs::read(&d.0).unwrap(), b"0123456789");
        let r = o.event(Ev::Press("edit".into(), None), Instant::now()).unwrap();
        let (_, undo) = o.decide(true, r["nonce"].as_u64().unwrap(), &place::Place::Beside, Instant::now());
        assert_eq!(std::fs::read(&d.0).unwrap(), b"ABC3456789");
        // Closed with a change still proposed (after its own change saved): the copy kept aside goes.
        let r = o.event(Ev::Press("edit".into(), None), Instant::now()).unwrap();
        let kept = PathBuf::from(r["new"].as_str().unwrap());
        drop(o);
        assert!(!kept.exists());
        assert_eq!(undo.unwrap().undo(|_| {}).done, 1);
        assert_eq!(std::fs::read(&d.0).unwrap(), b"0123456789");
    }

    /// The games preview's line and annotated game, through the desktop app's proposal path
    /// (#1350 with G's #1378): kept aside, shown, written beside the games file on Save, a free
    /// name the second time; Discard writes nothing.
    #[cfg(feature = "games")]
    #[test]
    fn a_games_line_is_proposed_and_saved_beside_the_games_file() {
        use coxswain_core::chess::review::{Ply, Review};
        coxswain_core::preview::propose::keep_in(std::env::temp_dir().join(format!("coxswain-gui-proposed-{}", std::process::id())));
        let d = std::env::temp_dir().join(format!("coxswain-gui-games-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let p = d.join("one.pgn");
        std::fs::write(&p, "[White \"A\"]\n[Black \"B\"]\n\n1. e4 e5 2. Nf3 *\n").unwrap();
        let kind = coxswain_core::viewers::detect_any(&p);
        let host = Host::<Session>::open(Files::path(&p), kind, Offer::desktop("en-GB", 800, 600), Instant::now()).unwrap();
        let mut o = Open::new(host);
        let limit = Instant::now() + coxswain_core::test_limit(Duration::from_secs(10));
        while o.host.view(|a| a.head.busy || !a.blocks.iter().any(|b| matches!(b.block, Block::Grid { .. }))).unwrap_or(true) {
            assert!(Instant::now() < limit, "the game never showed");
            let _ = o.event(Ev::Tick, Instant::now());
            std::thread::sleep(Duration::from_millis(2));
        }
        o.host.event(Event::Step(2, coxswain_core::preview::Step::By(2)), Instant::now()).unwrap();
        // Discard: nothing written.
        let r = o.event(Ev::Press("save".into(), None), Instant::now()).unwrap();
        assert_eq!(r["next"], "propose", "{r}");
        let (_, undo) = o.decide(false, r["nonce"].as_u64().unwrap(), &place::Place::Beside, Instant::now());
        assert!(undo.is_none() && !d.join("one line.pgn").exists());
        // Save, twice: beside the games file, the second under a free name.
        for name in ["one line.pgn", "one line (2).pgn"] {
            let r = o.event(Ev::Press("save".into(), None), Instant::now()).unwrap();
            o.decide(true, r["nonce"].as_u64().unwrap(), &place::Place::Beside, Instant::now());
            let line = std::fs::read_to_string(d.join(name)).unwrap();
            assert!(line.contains("1. e4 e5") && !line.contains("Nf3"), "{name}: {line}");
        }
        // The annotated game, once a move is reviewed.
        let Some(Session::Games(g)) = o.host.session_mut() else { panic!() };
        let node = g.review_game().unwrap().main_line()[0];
        g.set_review(Some(Review { engine: "Fish".into(), plies: vec![Ply { node, cp: 30, eval: "+0.30".into(), mark: None, best: vec![] }], total: 3, done: true, ..Default::default() }));
        let r = o.event(Ev::Press("annotated".into(), None), Instant::now()).unwrap();
        o.decide(true, r["nonce"].as_u64().unwrap(), &place::Place::Beside, Instant::now());
        assert!(std::fs::read_to_string(d.join("one annotated.pgn")).unwrap().contains("[%eval 0.3"));
        assert!(std::fs::read_to_string(&p).unwrap().ends_with("2. Nf3 *\n"), "the games file as it was");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_page_names_where_a_new_file_goes_as_beside_a_folder_or_inside() {
        let at = |v: Value| serde_json::from_value::<Where>(v).unwrap().into_place();
        assert_eq!(at(json!("beside")), place::Place::Beside);
        assert_eq!(at(json!("inside")), place::Place::Inside);
        assert_eq!(at(json!({ "folder": "~/games" })), place::Place::Folder("~/games".into()));
        assert!(serde_json::from_value::<Where>(json!("over")).is_err());
    }

    /// The file is removed when dropped.
    struct Gone(PathBuf);
    impl Drop for Gone {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }

    fn demo(name: &str) -> (Open<Demo>, Gone) {
        // Proposed changes kept in the temporary folder, never in the user's cache.
        coxswain_core::preview::propose::keep_in(std::env::temp_dir().join(format!("coxswain-gui-proposed-{}", std::process::id())));
        let f = std::env::temp_dir().join(format!("coxswain-blocks-{name}-{}", std::process::id()));
        std::fs::write(&f, b"0123456789").unwrap();
        let host = Host::<Demo>::open(Files::path(&f), "demo", Offer::desktop("en-GB", 800, 600), Instant::now()).unwrap();
        (Open::new(host), Gone(f))
    }

    #[test]
    fn a_view_is_checked_and_its_texts_are_plain() {
        let (mut o, _d) = demo("view");
        let v = o.view();
        assert_eq!(v["title"], "Demo\u{FFFD}evil", "direction overrides replaced");
        let b = v["blocks"].as_array().unwrap();
        assert_eq!(b[0]["type"], "tabs");
        assert_eq!(b[0]["children"], json!([1, 2, 3, 4, 5, 6, 7]), "only later blocks, each once");
        assert_eq!(b[1]["lines"][0][1], json!({ "t": "<b>x</b>", "r": "link", "l": "https://example.org" }));
        assert_eq!(b[3]["cells"].as_array().unwrap().len(), 1, "at most columns x rows");
        assert_eq!(b[3]["cells"][0], json!(["chess:wN", 1, "green"]), "a cell's symbol, marks and tint");
        assert_eq!(b[4]["buttons"][0]["key"], Value::Null, "a key of the preview's own is not the button's");
        assert_eq!(b[5]["source"], Value::Null, "no SVG from a session");
        assert_eq!(b[5]["alt"], "", "a text out of range is empty");
        assert_eq!((b[6]["start"].as_u64(), b[6]["end"].as_u64()), (Some(2), Some(10)), "clamped to the file");
        assert_eq!(b[7]["count"], json!({ "n": 5, "exact": false }));
        assert!(b[8..].iter().all(Value::is_null), "blocks no container names are not drawn");
        assert_eq!(v["focus"], json!({ "block": 2, "target": { "item": 0 } }));
        // Node ids as strings, as nodes go to the page: none cut to a float (#1358).
        assert_eq!(v["opens"][0]["node"], json!((1u64 << 60).to_string()));
        assert_eq!(v["cursor"], json!({ "block": 9, "parent": (1u64 << 60).to_string(), "index": 2 }));
        assert_eq!(v["reveal"], 1);
    }

    #[test]
    fn events_fetches_and_caps() {
        let (mut o, _d) = demo("events");
        o.view();
        let now = Instant::now();
        let e: Ev = serde_json::from_value(json!({ "step": [2, { "by": 3 }] })).unwrap();
        let r = o.event(e, now).unwrap();
        assert_eq!(r["view"]["blocks"][2]["current"], 3);
        assert_eq!(r["view"]["kind"], "blocks");
        assert_eq!(o.event(Ev::Tick, now).unwrap()["next"], "same");
        // A switch to the web view: a view, of that kind.
        let r = o.event(Ev::Press("web".into(), None), now).unwrap();
        assert_eq!((&r["next"], &r["view"]["kind"]), (&json!("view"), &json!("web")));

        let w: Wants = serde_json::from_value(json!({ "lines": [0, 50] })).unwrap();
        let c = o.fetch(7, 0, w.clone(), false, now).unwrap();
        assert_eq!(c["lines"][0][0]["t"], "a\u{FFFD}b");
        assert_eq!(c["marks"], json!([[{ "row": 0 }, 16]]));
        assert_eq!(o.fetch(7, 1, w, true, now).unwrap_err(), "stale");

        let b = o.fetch(6, 0, Wants::Bytes(0, 4), false, now).unwrap();
        assert_eq!((b["bytes"].as_str(), b["start"].as_u64()), (Some(base64(b"23").as_str()), Some(2)), "only the block's range");
        assert_eq!(o.fetch(1, 0, Wants::Bytes(0, 4), false, now).unwrap_err(), "stale", "a block with no file range reads nothing");

        assert!(o.event(Ev::Picked(Some("/etc/passwd".into())), now).is_err(), "no file handed in unasked");

        let e: Ev = serde_json::from_value(json!({ "press": ["cap", null] })).unwrap();
        assert_eq!(o.event(e, now).unwrap()["view"], json!({ "stopped": "fuel" }));
        let r = o.event(Ev::OpenAgain, now).unwrap();
        assert_eq!(r["view"]["blocks"][2]["current"], 3, "back where the user was");
        assert_eq!(r["view"]["generation"], 1);
    }

    #[test]
    fn the_idle_sweep_passes_over_a_session_in_a_call() {
        let (a, _da) = demo("sweep-a");
        let (b, _db) = demo("sweep-b");
        let all = [Arc::new(Mutex::new(a)), Arc::new(Mutex::new(b))];
        let later = Instant::now() + p::IDLE + Duration::from_secs(1);
        let busy = all[0].lock().unwrap();
        // With `lock` this would wait for `busy` for ever (on this very thread).
        assert_eq!(sweep(&all, later), 1, "only the free one is stopped");
        drop(busy);
        assert_eq!(all[0].lock().unwrap().host.stopped(), None);
        assert_eq!(all[1].lock().unwrap().host.stopped(), Some(&Stop::Idle));
    }

    #[test]
    fn a_page_holds_no_pager_and_wide_lists_are_cut() {
        let files = Files::default();
        let mut ranges = HashMap::new();
        let mut a: Arena<'static> = Arena::default();
        a.block(1, 0, Block::Pager { pages: Count::Exact(3), current: 0 });
        let v = Out { a: &a, built_in: false, page: true, ranges: &mut ranges, files: &files, budget: p::Budget::new() }.view();
        assert_eq!(v["blocks"][0], Value::Null, "pages never nest");
        let mut a: Arena<'static> = Arena::default();
        let r = a.texts((0..MAX_WHOLE * 3).map(|_| "x"));
        a.block(1, 0, Block::Choice { id: 0, label: 0, options: r, chosen: 0 });
        a.children.extend((1..10_000).collect::<Vec<u32>>());
        let v = Out { a: &a, built_in: false, page: false, ranges: &mut ranges, files: &files, budget: p::Budget::new() }.view();
        assert_eq!(v["blocks"][0]["options"].as_array().unwrap().len(), MAX_WHOLE);
        assert_eq!(v["blocks"][0]["choice"], "x", "the choice's own id, apart from the block's");
        // What a block's keys do, and which it leaves to a button that has them.
        let mut a: Arena<'static> = Arena::default();
        let cols = a.texts(["Name"]);
        let q = a.text("Ben");
        a.children.extend([1, 2]);
        a.block(0, 0, Block::Split { across: true, children: 0..2, shares: 0..0 });
        a.block(1, 0, Block::Table { columns: cols, rows: Count::Exact(3), sorted: None, query: Some(q) });
        a.block(2, 0, Block::Grid { on: GridOn::Cells, keys: GridKeys::Cursor, columns: 2, rows: 2, cells: 0..0, column_labels: 0..0, row_labels: 0..0, arrows: 0..0 });
        let v = Out { a: &a, built_in: false, page: false, ranges: &mut ranges, files: &files, budget: p::Budget::new() }.view();
        assert_eq!((&v["blocks"][1]["free"], &v["blocks"][1]["keys"]["n"], &v["blocks"][1]["keys"]["g"]), (&json!([]), &json!({ "hit": 1 }), &Value::Null));
        assert_eq!(v["blocks"][0]["keys"], Value::Null, "a split has none");
        assert_eq!((&v["blocks"][1]["query"], &v["blocks"][1]["typed"]), (&json!(true), &json!("Ben")), "the query now, for the box");
        assert_eq!((&v["blocks"][2]["free"], &v["blocks"][2]["keys"]["Left"]), (&json!(["PageUp", "PageDown"]), &json!({ "move": [-1, 0] })));
    }

    /// A chunk of 1 MB lines sends each cut at the terminal app's cap, and no more than the
    /// budget in all, however long the lines (#1823). Counted in bytes sent.
    #[test]
    fn long_lines_are_cut_and_a_chunk_has_a_budget() {
        let files = Files::default();
        let mut ranges = HashMap::new();
        let long = "x".repeat(1 << 20);
        let mut a: Arena<'_> = Arena::default();
        for _ in 0..200 {
            a.line([p::Span { text: long.as_str().into(), ..Default::default() }]);
        }
        a.got = p::Got::Lines;
        let sent = Out { a: &a, built_in: false, page: false, ranges: &mut ranges, files: &files, budget: p::Budget::new() }.chunk().to_string().len();
        assert!(sent <= 200 * (p::LONGEST + 64), "{sent} bytes sent for 200 MB of lines");
        assert!(sent >= 200 * p::LONGEST, "each line its first 64 KiB");
        // More lines than the budget holds: of the rest only the mark of the cut comes.
        let mut a: Arena<'_> = Arena::default();
        for _ in 0..1000 {
            a.line([p::Span { text: long.as_str().into(), ..Default::default() }]);
        }
        a.got = p::Got::Lines;
        let sent = Out { a: &a, built_in: false, page: false, ranges: &mut ranges, files: &files, budget: p::Budget::new() }.chunk().to_string().len();
        assert!(sent <= p::BUDGET + 1000 * 64, "{sent} bytes sent, the budget {}", p::BUDGET);
        assert_eq!(p::Budget::new().text(&long, p::LONGEST).strip_suffix('…').map(str::len), Some(p::LONGEST), "a cut is said");
    }

    #[test]
    fn fields_roles() {
        let files = Files::default();
        let mut ranges = HashMap::new();
        // A field's value in its role; a block without roles is plain, and a short roles range
        // leaves the rest plain.
        let mut a: Arena<'static> = Arena::default();
        a.pairs.extend([("Expires".into(), "expired 3 days ago".into()), ("Serial".into(), "01".into())]);
        a.roles.push(p::Role::Error);
        a.block(1, 0, Block::Fields { pairs: 0..2, roles: 0..1 });
        let v = Out { a: &a, built_in: false, page: false, ranges: &mut ranges, files: &files, budget: p::Budget::new() }.view();
        assert_eq!(v["blocks"][0]["pairs"], json!([["Expires", "expired 3 days ago", "error"], ["Serial", "01", "plain"]]));
    }

    #[test]
    fn json_in_and_out() {
        assert_eq!(usable("m", false).as_deref(), Some("m"));
        assert_eq!(usable("ctrl+right", false).as_deref(), Some("Ctrl+Right"));
        // A key a block takes only where it uses it is a button's elsewhere.
        assert_eq!(usable("s", false).as_deref(), Some("s"));
        assert_eq!(usable("pagedown", false).as_deref(), Some("PageDown"));
        for taken in ["Left", "Enter", "Tab", "F3", "Esc", "", "nonsense"] {
            assert_eq!(usable(taken, false), None, "{taken}");
        }
        // Esc only for a built-in preview's button.
        assert_eq!(usable("esc", true).as_deref(), Some("Esc"));
        assert_eq!(usable("tab", true), None);
        let to: Ev = serde_json::from_value(json!({ "pick": [3, { "node": "18446744073709551615" }] })).unwrap();
        assert_eq!(to, Ev::Pick(3, To::Node(u64::MAX)));
        // A span of a text line, both ways.
        let to: Ev = serde_json::from_value(json!({ "pick": [3, { "span": [7, 2] }] })).unwrap();
        assert_eq!(to, Ev::Pick(3, To::Span(7, 2)));
        assert_eq!(Target::from(To::Span(7, 2)), Target::Span(7, 2));
        assert_eq!(target(Target::Span(7, 2)), json!({ "span": [7, 2] }));
        assert_eq!(base64(b"Man"), "TWFu");
        assert_eq!(base64(b"Ma"), "TWE=");
        assert_eq!(base64(b"M"), "TQ==");
    }

    /// A plugin's session in the desktop app, from the sample plugin (plugins/build.sh, its path in
    /// COXSWAIN_SAMPLE_PLUGIN; the CI job *Plugins* builds it): `plugins::` in its path, so that
    /// job's filter runs it.
    #[cfg(feature = "plugins")]
    mod plugins {
        use super::*;
        use coxswain_core::plugins::{Limits, Live, Plugin, manifest, registry::Claim};

        fn sample(what: &str, offer: Offer) -> Option<(Host<Session>, PathBuf)> {
            let Some(wasm) = std::env::var_os("COXSWAIN_SAMPLE_PLUGIN").map(PathBuf::from) else {
                assert!(std::env::var_os("CI").is_none(), "COXSWAIN_SAMPLE_PLUGIN: build the sample with plugins/build.sh");
                return None;
            };
            let plugin = Plugin::load(&std::fs::read(&wasm).unwrap(), &Limits::default()).unwrap();
            let dir = wasm.with_file_name("sample-plugin");
            let manifest = manifest::parse(&std::fs::read(dir.join("plugin.toml")).unwrap()).unwrap();
            let c = Claim { manifest, dir, read: "sample".into() };
            // A name of its own for each call: tests of the same sample run at once, and each removes its file.
            static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
            let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let f = std::env::temp_dir().join(format!("coxswain-gui-plugin-{what}-{}-{n}.sample", std::process::id()));
            std::fs::write(&f, format!("SAMPLE1 {what}\n")).unwrap();
            let files = Files::path(&f);
            let (live, kind) = Live::start(&plugin, &c, files.clone(), &offer, None, &Limits::default(), None).unwrap();
            Some((Host::with(files, coxswain_core::plugins::KIND, offer, Session::Plugin(Box::new(live)), kind, Instant::now()), f))
        }

        /// The page reads a plugin's files by range through `preview_fetch`, never by a path: a
        /// file it names (whole, as a picture, as media) is never handed to the web view.
        #[test]
        #[ignore = "needs a sample plugin: plugins/build.sh"]
        fn a_plugin_session_hands_the_page_no_path() {
            let Some((host, f)) = sample("files", Offer::desktop("en-GB", 800, 600)) else { return };
            assert_eq!(plugin_name(&host).as_deref(), Some("Sample reader"));
            let mut o = Open::new(host);
            let v = o.view().to_string();
            std::fs::remove_file(&f).unwrap();
            for kind in ["\"bytes\"", "\"picture\"", "\"media\""] {
                assert!(v.contains(kind), "{kind} in {v}");
            }
            let name = f.file_name().unwrap().to_string_lossy().into_owned();
            assert!(!v.contains(&name), "a path in {v}");
        }

        /// A plugin's web view comes from its package's web/ folder, sealed.
        #[test]
        #[ignore = "needs a sample plugin: plugins/build.sh"]
        fn a_plugins_web_view_opens_sealed_from_its_web_folder() {
            let Some((mut host, f)) = sample("web", Offer::desktop("en-GB", 800, 600)) else { return };
            let (token, url) = sealed(&mut host).unwrap();
            std::fs::remove_file(&f).unwrap();
            assert!(url.ends_with(&format!("{token}/web/index.html")), "{url}");
            crate::sealed::close(&token);
            // The same plugin in a built-in's place: no web view for it.
            let Some((mut host, f)) = sample("table", Offer::desktop("en-GB", 800, 600)) else { return };
            std::fs::remove_file(&f).unwrap();
            assert!(sealed(&mut host).is_err(), "a blocks view names no page");
        }

        /// #1434: a switch to blocks closes the sealed web view; one back to web opens a new one.
        #[test]
        #[ignore = "needs a sample plugin: plugins/build.sh"]
        fn a_plugins_switch_opens_or_closes_its_web_view() {
            let Some((host, f)) = sample("web", Offer::desktop("en-GB", 800, 600)) else { return };
            if host.view_kind() != Kind::Web {
                return;
            }
            let mut o = Open::new(host);
            let first = o.switched_web(Kind::Web).unwrap();
            let token = first["token"].as_str().unwrap().to_string();
            let now = Instant::now();
            let r = o.event_web(Ev::Message("blocks".into()), now).unwrap();
            assert_eq!((&r["web"], &r["view"]["kind"]), (&Value::Null, &json!("blocks")));
            assert!(o.web.is_none());
            let r = o.event_web(Ev::Press("to-web".into(), None), now).unwrap();
            assert!(r["web"]["url"].as_str().is_some() && r["web"]["token"] != json!(token), "{r}");
            let r = o.event_web(Ev::Message("hello".into()), now).unwrap();
            assert!(r.get("web").is_none() && o.web.is_some(), "no switch, the web view kept: {r}");
            std::fs::remove_file(&f).unwrap();
        }

        /// #1711: an SDK sample's page switches it back to its table. Each sample's page posts
        /// `{ message: "blocks" }`, which the app's page sends on as the event `{ "message": … }`
        /// (`Preview.svelte`); a switch to web opens a sealed web view from the package's web/
        /// folder. The TinyGo sample (plugins/samples/tinygo/build.sh, its path in
        /// COXSWAIN_TINYGO_PLUGIN; the CI job *Plugins* builds it on Linux) stands for the three:
        /// the page and the app's way are the same for each.
        #[test]
        #[ignore = "needs a sample plugin: plugins/build.sh"]
        fn an_sdk_samples_page_switches_it_back_to_its_table() {
            let samples = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins/samples");
            for sdk in ["python", "js", "tinygo"] {
                let page = std::fs::read_to_string(samples.join(sdk).join("web/main.js")).unwrap();
                assert!(page.contains(r#"parent.postMessage({ message: "blocks" }, "*")"#), "{sdk}'s page");
            }
            let Some(wasm) = std::env::var_os("COXSWAIN_TINYGO_PLUGIN").map(PathBuf::from) else {
                assert!(std::env::var_os("CI").is_none(), "COXSWAIN_TINYGO_PLUGIN: build the sample with plugins/samples/tinygo/build.sh");
                return;
            };
            if !coxswain_core::preview::PLUGIN_WEB {
                return;
            }
            let plugin = Plugin::load(&std::fs::read(&wasm).unwrap(), &Limits::default()).unwrap();
            // The package: plugin.toml and web/ beside the .wasm.
            let dir = wasm.parent().unwrap().to_path_buf();
            let manifest = manifest::parse(&std::fs::read(dir.join("plugin.toml")).unwrap()).unwrap();
            let c = Claim { manifest, dir, read: "tsv".into() };
            let f = std::env::temp_dir().join(format!("coxswain-gui-sdk-sample-{}.tsv", std::process::id()));
            std::fs::write(&f, "name\tsize\na\t1\n").unwrap();
            let files = Files::path(&f);
            let offer = Offer::desktop("en-GB", 800, 600);
            let (live, kind) = Live::start(&plugin, &c, files.clone(), &offer, None, &Limits::default(), None).unwrap();
            let mut o = Open::new(Host::with(files, coxswain_core::plugins::KIND, offer, Session::Plugin(Box::new(live)), kind, Instant::now()));
            let now = Instant::now();
            let r = o.event_web(Ev::Press("web".into(), None), now).unwrap();
            assert_eq!(r["view"]["kind"], "web", "{r}");
            assert!(r["web"]["url"].as_str().is_some_and(|u| u.ends_with("/web/index.html")), "{r}");
            let page: Ev = serde_json::from_value(json!({ "message": "blocks" })).unwrap();
            let r = o.event_web(page, now).unwrap();
            std::fs::remove_file(&f).unwrap();
            assert_eq!((&r["view"]["kind"], &r["web"]), (&json!("blocks"), &Value::Null), "{r}");
            assert!(o.web.is_none());
        }
    }
}
