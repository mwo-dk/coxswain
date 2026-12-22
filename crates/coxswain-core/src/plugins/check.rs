//! What a plugin answers, checked against the contract (`wit/preview.wit`) before anyone sees
//! it: every limit a field states, every index in range, each container's children later in the
//! view and each block but the root with one parent, shares adding up to 100, a grid with its
//! cells, only files handed in, only the media types allowed, a `web` block alone at the root of a
//! `web` view, and no button that would pass for one of the app's own (`app:`). A broken rule
//! fails the call; the problems name each, up to `MAX_PROBLEMS`.
//!
//! The check runs outside the plugin's fuel and deadline. What it walks is already bounded by the
//! answer's budget (64 MiB, counted while it was lifted), and it stops once it has
//! `MAX_PROBLEMS`.

use super::content::MAX_PROBLEMS;
use super::limits::*;
use super::wasm::bindings::coxswain::preview::types as w;

/// The broken rules found so far, at most `MAX_PROBLEMS`.
#[derive(Default, Debug)]
pub(super) struct Problems(pub Vec<String>);

impl Problems {
    fn full(&self) -> bool {
        self.0.len() >= MAX_PROBLEMS
    }
    pub(super) fn add(&mut self, m: impl FnOnce() -> String) {
        if !self.full() {
            self.0.push(m());
        }
    }
    fn len(&mut self, what: &str, s: &str, max: usize) {
        if s.len() > max {
            self.add(|| format!("{what} is longer than {max} bytes"));
        }
    }
    fn count<T>(&mut self, what: &str, v: &[T], max: usize) {
        if v.len() > max {
            self.add(|| format!("more than {max} {what}"));
        }
    }
    pub(super) fn done(self) -> Result<(), Vec<String>> {
        if self.0.is_empty() { Ok(()) } else { Err(self.0) }
    }
}

/// The prefix of a button id the app runs itself (`preview::AppAction`): never a plugin's.
pub const APP: &str = "app:";

/// Pictures a plugin may hand in as a file range, which the apps decode themselves. No SVG here:
/// a plugin's SVG is drawn by the host in a child process (`svg_picture`).
pub fn picture_type(m: &str) -> bool {
    matches!(m, "image/png" | "image/jpeg" | "image/webp" | "image/gif" | "image/avif")
}

/// A plugin's SVG picture: drawn to a PNG in a child process (`svg`), never handed to an app.
pub fn svg_picture(m: &str) -> bool {
    m == "image/svg+xml"
}

/// Media the app's own viewers show: sound, video, PDF, a font's sample.
pub fn media_type(m: &str) -> bool {
    m == "application/pdf"
        || ["audio/", "video/", "font/"].iter().any(|p| {
            m.starts_with(p) && m.len() > p.len() && m.len() <= 128 && m.bytes().all(|b| b.is_ascii_alphanumeric() || b"/+-.".contains(&b))
        })
}

/// What a view is checked against.
pub(super) struct Ctx {
    /// Files handed in: a `file` must be one of them.
    pub files: u32,
    /// The kind of view the session chose.
    pub web: bool,
}

fn count_of(c: &w::Count) -> u64 {
    match c {
        w::Count::Exact(n) | w::Count::AtLeast(n) => *n,
    }
}

fn line(p: &mut Problems, l: &w::Line, max: usize) {
    p.count("spans in a line", l, MAX_SPANS);
    let mut bytes = 0usize;
    for s in l.iter().take(MAX_SPANS + 1) {
        if p.full() {
            return;
        }
        p.len("a span", &s.text, MAX_SPAN);
        bytes = bytes.saturating_add(s.text.len());
        match (&s.link, s.role) {
            (Some(l), w::Role::Link) => {
                p.len("a link", l, MAX_LINK);
                if l.chars().any(super::content::unsafe_char) {
                    p.add(|| "a link with control or direction characters".into());
                }
            }
            (Some(_), _) => p.add(|| "a link on a span whose role is not link".into()),
            (None, _) => {}
        }
    }
    if bytes > max {
        p.add(|| format!("a line is longer than {max} bytes"));
    }
}

fn names(p: &mut Problems, what: &str, v: &[String], max_items: usize) {
    p.count(what, v, max_items);
    for s in v.iter().take(max_items + 1) {
        if p.full() {
            return;
        }
        p.len(what, s, MAX_NAME);
    }
}

fn file(p: &mut Problems, ctx: &Ctx, f: u32, r: &w::Range) {
    if f >= ctx.files {
        p.add(|| format!("file {f} was not handed in ({} were)", ctx.files));
    }
    if r.start > r.end {
        p.add(|| format!("the range {}..{} ends before it starts", r.start, r.end));
    }
}

fn sorted(p: &mut Problems, s: &Option<(u32, bool)>, columns: usize) {
    if let Some((c, _)) = s
        && *c as usize > columns
    {
        p.add(|| format!("sorted by column {c} of {columns}"));
    }
}

fn line_strings(l: &w::Line) -> usize {
    l.len() + l.iter().filter(|s| s.link.is_some()).count()
}

/// Every string a view holds, empty ones too, for the cap on strings. What lifting the answer may
/// allocate is bounded before this, by its bytes (`MAX_RESULT`, a string counted at its record's
/// size at least).
fn strings(v: &w::View) -> usize {
    let mut n = 2 + v.ask.as_ref().map_or(0, |a| 1 + a.options.len());
    for b in &v.blocks {
        n += match &b.block {
            w::Block::Note(ls) => ls.iter().map(line_strings).sum(),
            w::Block::Fields(f) => 2 * f.len(),
            w::Block::Text(t) => 1 + usize::from(t.header.is_some()),
            w::Block::Table(t) => t.columns.len() + usize::from(t.query.is_some()),
            w::Block::Tree(t) => t.columns.len(),
            w::Block::Picture(pic) => 1 + pic.regions.len() + usize::from(matches!(pic.source, w::PictureSource::File(_))),
            w::Block::Grid(g) => g.cells.len() + g.column_labels.len() + g.row_labels.len(),
            w::Block::Buttons(b) => 6 * b.buttons.len(),
            w::Block::Choice(c) => 2 + c.options.len(),
            w::Block::Media(_) => 2,
            w::Block::Tabs(t) => t.labels.len(),
            w::Block::Web(_) => 1,
            w::Block::Bytes(_) | w::Block::Pager(_) | w::Block::Timeline(_) | w::Block::Split(_) => 0,
        };
    }
    n
}

/// Every string a fetch's answer holds; a page's are counted as a view's (`view_into`).
fn chunk_strings(c: &w::Chunk) -> usize {
    match &c.got {
        w::Got::Lines(ls) => ls.iter().map(line_strings).sum(),
        w::Got::Rows(rows) => rows.iter().flatten().map(line_strings).sum(),
        w::Got::Nodes(ns) => ns.iter().map(|n| line_strings(&n.label) + n.cells.len()).sum(),
        w::Got::Tile(_) | w::Got::Page(_) | w::Got::Hits(_) => 0,
    }
}

/// A view (or a page of a pager, `page`), against the contract.
pub(super) fn view(v: &w::View, ctx: &Ctx, page: bool) -> Result<(), Vec<String>> {
    let mut p = Problems::default();
    view_into(&mut p, v, ctx, page);
    p.done()
}

fn view_into(p: &mut Problems, v: &w::View, ctx: &Ctx, page: bool) {
    if strings(v) > MAX_STRINGS {
        p.add(|| format!("more than {MAX_STRINGS} strings"));
    }
    p.len("the title", &v.title, MAX_TITLE);
    p.len("the status line", &v.status, MAX_NAME);
    p.count("bytes of state", &v.state, MAX_STATE);
    p.count("blocks", &v.blocks, MAX_LIST);
    if v.blocks.is_empty() {
        p.add(|| "a view without blocks".into());
    }
    let n = v.blocks.len().min(MAX_LIST + 1);
    if let Some((b, _)) = &v.focus
        && *b as usize >= n
    {
        p.add(|| format!("the focus is on block {b} of {n}"));
    }
    if let Some(a) = &v.ask {
        p.len("the question", &a.question, MAX_NAME);
        names(p, "options of the question", &a.options, MAX_LIST);
        if a.options.is_empty() {
            p.add(|| "a question without options".into());
        }
    }
    // Ids unique in the view; each block but the root a child of exactly one container, at a
    // later index, so the view is a tree; containers nested at most `MAX_DEPTH` deep.
    let mut ids = std::collections::HashSet::new();
    let mut parent: Vec<Option<usize>> = vec![None; n];
    let mut depth = vec![0u32; n];
    for (i, b) in v.blocks.iter().take(n).enumerate() {
        if p.full() {
            return;
        }
        if !ids.insert(b.id) {
            p.add(|| format!("block id {} is used twice", b.id));
        }
        let kids: &[u32] = match &b.block {
            w::Block::Tabs(t) => &t.children,
            w::Block::Split(s) => &s.children,
            _ => &[],
        };
        for &k in kids {
            let k = k as usize;
            if k <= i || k >= n {
                p.add(|| format!("block {i} names child {k}, not a later block of {n}"));
            } else if parent[k].is_some() {
                p.add(|| format!("block {k} has two parents"));
            } else {
                parent[k] = Some(i);
                depth[k] = depth[i] + 1;
                if depth[k] > MAX_DEPTH {
                    p.add(|| format!("containers nested more than {MAX_DEPTH} deep"));
                }
            }
        }
        if ctx.web != matches!(b.block, w::Block::Web(_)) || (ctx.web && (i != 0 || n != 1)) {
            p.add(|| "a web view is one web block, alone at the root, and only a web view has one".into());
        }
        block(p, ctx, i, b, page);
    }
    if let Some(k) = (1..n).find(|&k| parent[k].is_none()) {
        p.add(|| format!("block {k} is no container's child"));
    }
}

fn block(p: &mut Problems, ctx: &Ctx, i: usize, b: &w::Placed, page: bool) {
    match &b.block {
        w::Block::Note(lines) => {
            p.count("lines in a note", lines, MAX_LIST);
            let bytes: usize = lines.iter().take(MAX_LIST + 1).flat_map(|l| l.iter()).map(|s| s.text.len()).sum();
            if bytes > MAX_SPAN {
                p.add(|| format!("a note is longer than {MAX_SPAN} bytes"));
            }
            for l in lines.iter().take(MAX_LIST + 1) {
                line(p, l, MAX_SPAN);
            }
        }
        w::Block::Fields(fields) => {
            p.count("fields", fields, MAX_LIST);
            for f in fields.iter().take(MAX_LIST + 1) {
                p.len("a field's name", &f.name, MAX_NAME);
                p.len("a field's value", &f.value, MAX_SPAN);
            }
        }
        w::Block::Text(t) => {
            p.len("a language", &t.language, MAX_NAME);
            if let Some(h) = &t.header {
                p.len("a header", h, MAX_LINE);
            }
        }
        w::Block::Bytes(by) => file(p, ctx, by.file, &by.range),
        w::Block::Table(t) => {
            names(p, "columns", &t.columns, MAX_LIST);
            if let Some(q) = &t.query {
                p.len("a table's query", q, MAX_NAME);
            }
            sorted(p, &t.sorted, t.columns.len().saturating_sub(1));
        }
        w::Block::Tree(t) => {
            names(p, "tree columns", &t.columns, MAX_TREE_COLUMNS);
            // Column 0 is the label.
            sorted(p, &t.sorted, t.columns.len());
        }
        w::Block::Picture(pic) => {
            if pic.width == 0 || pic.height == 0 || pic.width > MAX_PICTURE_SIDE || pic.height > MAX_PICTURE_SIDE || u64::from(pic.width) * u64::from(pic.height) > MAX_PICTURE_PIXELS {
                p.add(|| format!("a picture of {} by {} pixels, at most {MAX_PICTURE_SIDE} a side and 64 megapixels", pic.width, pic.height));
            }
            p.len("an alt text", &pic.alt, MAX_ALT);
            p.count("regions", &pic.regions, MAX_REGIONS);
            for r in pic.regions.iter().take(MAX_REGIONS + 1) {
                p.len("a region's tip", &r.tip, MAX_NAME);
                if u64::from(r.x) + u64::from(r.width) > u64::from(pic.width) || u64::from(r.y) + u64::from(r.height) > u64::from(pic.height) {
                    p.add(|| "a region outside its picture".into());
                }
            }
            match &pic.source {
                w::PictureSource::Tiles(Some(n)) if *n == 0 || *n > MAX_PICTURE_SIDE => p.add(|| format!("tiles of {n} pixels")),
                w::PictureSource::Tiles(_) => {}
                w::PictureSource::File((f, r, mime)) => {
                    file(p, ctx, *f, r);
                    if !picture_type(mime) && !svg_picture(mime) {
                        p.add(|| format!("a picture of type {:?}: PNG, JPEG, WebP, GIF, AVIF or SVG only", super::content::line(&mime.chars().take(64).collect::<String>())));
                    }
                }
            }
        }
        w::Block::Pager(pg) => {
            if page {
                p.add(|| "a pager in a page".into());
            }
            let n = count_of(&pg.pages);
            if n > 0 && pg.current >= n {
                p.add(|| format!("page {} of {n}", pg.current));
            }
        }
        w::Block::Timeline(t) => {
            let n = count_of(&t.steps);
            if n > 0 && t.current >= n {
                p.add(|| format!("step {} of {n}", t.current));
            }
        }
        w::Block::Grid(g) => {
            if !(1..=MAX_GRID_SIDE).contains(&g.columns) || !(1..=MAX_GRID_SIDE).contains(&g.rows) {
                p.add(|| format!("a grid of {} by {}, each side 1 to {MAX_GRID_SIDE}", g.columns, g.rows));
            }
            let cells = g.columns as usize * g.rows as usize;
            if g.cells.len() != cells {
                p.add(|| format!("a grid with {} cells for {} by {}", g.cells.len(), g.columns, g.rows));
            }
            for c in g.cells.iter().take((MAX_GRID_SIDE * MAX_GRID_SIDE) as usize + 1) {
                p.len("a symbol", &c.symbol, MAX_SYMBOL);
            }
            for (labels, n, what) in [(&g.column_labels, g.columns, "column labels"), (&g.row_labels, g.rows, "row labels")] {
                if !labels.is_empty() && labels.len() != n as usize {
                    p.add(|| format!("{} {what} for {n}", labels.len()));
                }
                names(p, what, labels, MAX_GRID_SIDE as usize);
            }
            p.count("arrows", &g.arrows, MAX_ARROWS);
            if g.arrows.iter().take(MAX_ARROWS + 1).any(|((c0, r0), (c1, r1))| *c0.max(c1) >= g.columns || *r0.max(r1) >= g.rows) {
                p.add(|| "an arrow outside its grid".into());
            }
        }
        w::Block::Buttons(b) => {
            p.count("buttons", &b.buttons, MAX_LIST);
            for x in b.buttons.iter().take(MAX_LIST + 1) {
                if x.id.is_empty() || x.id.starts_with(APP) {
                    p.add(|| format!("a button id {:?}: not empty, and not starting with {APP:?}", super::content::line(&x.id.chars().take(64).collect::<String>())));
                }
                p.len("a button's id", &x.id, MAX_NAME);
                p.len("a button's label", &x.label, MAX_NAME);
                p.len("a button's key", &x.key, MAX_NAME);
                if x.key.parse().is_ok_and(|k| crate::preview_keys::saves(&k)) {
                    p.add(|| "a button's key is Ctrl+S, which is Coxswain's: it saves a proposed change".into());
                }
                p.len("a button's prompt", &x.prompt, MAX_NAME);
                p.len("a button's value", &x.value, MAX_NAME);
                p.len("a button's tip", &x.tip, MAX_NAME);
            }
        }
        w::Block::Choice(c) => {
            p.len("a choice's id", &c.id, MAX_NAME);
            p.len("a choice's label", &c.label, MAX_NAME);
            names(p, "options", &c.options, MAX_LIST);
            if c.chosen as usize >= c.options.len() {
                p.add(|| format!("option {} chosen of {}", c.chosen, c.options.len()));
            }
        }
        w::Block::Media(m) => {
            file(p, ctx, m.file, &m.range);
            if !media_type(&m.mime) {
                p.add(|| "a media type that is not audio, video, PDF or a font".into());
            }
            p.len("an alt text", &m.alt, MAX_ALT);
        }
        w::Block::Tabs(t) => {
            names(p, "tabs", &t.labels, MAX_LIST);
            if t.labels.len() != t.children.len() {
                p.add(|| format!("{} tab labels for {} tabs", t.labels.len(), t.children.len()));
            }
            if t.shown as usize >= t.children.len() {
                p.add(|| format!("tab {} shown of {}", t.shown, t.children.len()));
            }
        }
        w::Block::Split(s) => {
            p.count("parts of a split", &s.children, MAX_SPLIT);
            if s.shares.len() != s.children.len() || s.shares.iter().map(|&x| u32::from(x)).sum::<u32>() != 100 {
                p.add(|| "a split's shares are not one a part, adding up to 100".into());
            }
        }
        w::Block::Web(web) => {
            if !web_entry(&web.entry) {
                p.add(|| "the web page's entry is not a path inside the package's web/ folder".into());
            }
            p.count("files served", &web.serves, MAX_SERVES);
            for (f, r) in web.serves.iter().take(MAX_SERVES + 1) {
                file(p, ctx, *f, r);
            }
        }
    }
    let _ = i;
}

/// A path inside the package's `web/` folder: relative, no `..`, no empty part, no separator
/// but `/`, no drive.
pub fn web_entry(e: &str) -> bool {
    !e.is_empty() && e.len() <= MAX_NAME && !e.chars().any(super::content::unsafe_char) && e.split('/').all(|p| !p.is_empty() && p != "." && p != ".." && !p.contains(['\\', ':', '\0']))
}

/// A fetch's answer for `want` of `block` (none: a block the last view does not have).
pub(super) fn chunk(c: &w::Chunk, want: &w::Want, block: Option<&w::Block>, ctx: &Ctx) -> Result<(), Vec<String>> {
    let mut p = Problems::default();
    if chunk_strings(c) > MAX_STRINGS {
        p.add(|| format!("more than {MAX_STRINGS} strings"));
    }
    p.count("marks", &c.marks, MAX_MARKS);
    if !c.numbers.is_empty() && !matches!(c.got, w::Got::Lines(_)) {
        p.add(|| "line numbers for what are no lines".into());
    }
    let asked = |r: &w::Range| r.end.saturating_sub(r.start) as usize;
    match (want, &c.got, block) {
        (w::Want::Lines(r), w::Got::Lines(lines), Some(w::Block::Text(_) | w::Block::Timeline(_))) => {
            p.count("lines", lines, asked(r).min(MAX_FETCH_LINES));
            for l in lines.iter().take(MAX_FETCH_LINES + 1) {
                line(&mut p, l, MAX_LINE);
            }
            // A line's own number: one for each line, from 1, or none at all.
            if !c.numbers.is_empty() && (c.numbers.len() != lines.len() || c.numbers.contains(&0)) {
                p.add(|| format!("{} line numbers for {} lines, or a number 0", c.numbers.len(), lines.len()));
            }
        }
        (w::Want::Rows(r), w::Got::Rows(rows), Some(w::Block::Table(t))) => {
            p.count("rows", rows, asked(r).min(MAX_FETCH_ROWS));
            for (i, row) in rows.iter().take(MAX_FETCH_ROWS + 1).enumerate() {
                if p.full() {
                    break;
                }
                if row.len() != t.columns.len() {
                    p.add(|| format!("row {i} has {} cells for {} columns", row.len(), t.columns.len()));
                }
                for cell in row.iter().take(MAX_LIST + 1) {
                    line(&mut p, cell, MAX_SPAN);
                }
            }
        }
        (w::Want::Children((parent, r)), w::Got::Nodes(nodes), Some(w::Block::Tree(t))) => {
            p.count("nodes", nodes, asked(r).min(MAX_FETCH_NODES));
            let mut ids = std::collections::HashSet::new();
            for n in nodes.iter().take(MAX_FETCH_NODES + 1) {
                if p.full() {
                    break;
                }
                // A node its own child: a tree with a cycle, opened for ever.
                if !ids.insert(n.id) || Some(n.id) == *parent {
                    p.add(|| format!("node id {} twice, or a child of itself", n.id));
                }
                line(&mut p, &n.label, MAX_SPAN);
                if n.cells.len() != t.columns.len() {
                    p.add(|| format!("a node with {} cells for {} columns", n.cells.len(), t.columns.len()));
                }
                for c in n.cells.iter().take(MAX_TREE_COLUMNS + 1) {
                    p.len("a node's cell", c, MAX_SPAN);
                }
            }
        }
        (w::Want::Tile(_), w::Got::Tile(png), Some(w::Block::Picture(pic))) if matches!(pic.source, w::PictureSource::Tiles(_)) => {
            let size = tile(&mut p, png);
            // No larger than a tile of this picture can be: its side, or the whole picture.
            let (most_w, most_h) = match pic.source {
                w::PictureSource::Tiles(Some(n)) => (n, n),
                _ => (pic.width, pic.height),
            };
            if let Some((wd, ht)) = size
                && (wd > most_w || ht > most_h)
            {
                p.add(|| format!("a tile of {wd} by {ht} for tiles of {most_w} by {most_h}"));
            }
        }
        (w::Want::Page(_), w::Got::Page(v), Some(w::Block::Pager(_))) => view_into(&mut p, v, ctx, true),
        (w::Want::Hits(r), w::Got::Hits(h), Some(w::Block::Text(_) | w::Block::Table(_))) => p.count("hits", h, asked(r).min(MAX_FETCH_HITS)),
        _ => p.add(|| "the answer is not what was asked for, or for no such block".into()),
    }
    p.done()
}

const PNG: &[u8] = b"\x89PNG\r\n\x1a\n";

/// A tile's width and height, as its PNG header says them; an error when it is no PNG. PNG only
/// (#1510): what decodes it, the desktop app's web view among them, is handed no other format, and
/// its size is known before it is.
pub(super) fn tile_size(d: &[u8]) -> Result<(u32, u32), &'static str> {
    if !d.starts_with(PNG) {
        return Err("a tile that is no PNG");
    }
    if d.len() < 24 || d.get(12..16) != Some(b"IHDR") {
        return Err("a PNG tile without its header");
    }
    // An animation would play in the web view for as long as it is shown, outside the ticks and
    // the fuel. Its chunk is looked for chunk by chunk: the word may stand in another's bytes.
    let mut at = PNG.len();
    while let Some(&[a, b, c, e, ref name @ ..]) = d.get(at..at + 8) {
        if name == b"acTL" {
            return Err("a tile that is an animated PNG");
        }
        at = at.saturating_add(12).saturating_add(u32::from_be_bytes([a, b, c, e]) as usize);
        if at > d.len() {
            break;
        }
    }
    let side = |at: usize| u32::from_be_bytes([d[at], d[at + 1], d[at + 2], d[at + 3]]);
    Ok((side(16), side(20)))
}

/// A tile: a PNG within the limits its header shows, no larger than its pixels can need.
fn tile(p: &mut Problems, d: &[u8]) -> Option<(u32, u32)> {
    if d.len() > MAX_TILE {
        p.add(|| format!("a tile is larger than {} MiB", MAX_TILE / MIB));
    }
    let (wd, ht) = match tile_size(d) {
        Ok(s) => s,
        Err(why) => {
            p.add(|| why.into());
            return None;
        }
    };
    if wd == 0 || ht == 0 || wd > MAX_PICTURE_SIDE || ht > MAX_PICTURE_SIDE || u64::from(wd) * u64::from(ht) > MAX_PICTURE_PIXELS {
        p.add(|| format!("a tile of {wd} by {ht} pixels, at most {MAX_PICTURE_SIDE} a side and 64 megapixels"));
    }
    // More bytes than its pixels can need, at 16 bits a channel of four channels and with what
    // compression can add: padding the apps would keep for nothing.
    let need = u64::from(ht).saturating_mul(1 + 8 * u64::from(wd)).saturating_mul(101) / 100 + 64 * 1024;
    if d.len() as u64 > need {
        p.add(|| format!("a tile of {} bytes for {wd} by {ht} pixels", d.len()));
    }
    Some((wd, ht))
}

/// The PNG the SVG child drew, held to a plugin tile's rules and to the size it was asked for:
/// the child is the app's own, but it drew what a plugin wrote.
pub(super) fn drawn_tile(d: &[u8], size: (u32, u32)) -> Result<(), Vec<String>> {
    let mut p = Problems::default();
    if let Some(got) = tile(&mut p, d)
        && got != size
    {
        p.add(|| format!("the SVG was drawn at {} by {}, not {} by {}", got.0, got.1, size.0, size.1));
    }
    p.done()
}

/// A proposed change: its summary, and a new file's name plain (no separator, `..` or nothing).
pub(super) fn proposal(pr: &w::Proposal) -> Result<(), Vec<String>> {
    let mut p = Problems::default();
    p.len("the summary", &pr.summary, MAX_NAME);
    if let w::Change::NewFile((name, _)) = &pr.change
        && (name.is_empty() || name == "." || name == ".." || name.len() > 255 || name.contains(['/', '\\', ':', '\0']) || name.chars().any(super::manifest::disguising))
    {
        p.add(|| "a new file's name is not a plain name".into());
    }
    if let w::Change::Splice((r, _)) = &pr.change
        && r.start > r.end
    {
        p.add(|| "a replaced range ends before it starts".into());
    }
    p.done()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn placed(id: u32, block: w::Block) -> w::Placed {
        w::Placed { id, revision: 0, block }
    }

    fn view(blocks: Vec<w::Placed>) -> w::View {
        w::View { title: "t".into(), blocks, focus: None, busy: false, ask: None, status: String::new(), state: vec![] }
    }

    fn note(s: &str) -> w::Block {
        w::Block::Note(vec![vec![w::Span { text: s.into(), role: w::Role::Plain, link: None }]])
    }

    const CTX: Ctx = Ctx { files: 1, web: false };

    fn broken(v: &w::View) -> Vec<String> {
        super::view(v, &CTX, false).unwrap_err()
    }

    #[test]
    fn a_plain_view_passes() {
        let v = view(vec![
            placed(1, w::Block::Split(w::SplitBlock { across: true, children: vec![1, 2], shares: vec![30, 70] })),
            placed(2, note("a")),
            placed(3, w::Block::Bytes(w::BytesBlock { file: 0, range: w::Range { start: 0, end: 10 } })),
        ]);
        super::view(&v, &CTX, false).unwrap();
    }

    #[test]
    fn a_view_must_be_a_tree_of_blocks() {
        let split = |children: Vec<u32>| placed(1, w::Block::Split(w::SplitBlock { across: true, shares: vec![50; children.len()], children }));
        // A child before its container: a cycle in the making.
        assert!(broken(&view(vec![placed(0, note("a")), split(vec![0, 0])]))[0].contains("not a later block"));
        // Two parents.
        let e = broken(&view(vec![split(vec![1, 2]), split(vec![2, 2]), placed(3, note("a"))]));
        assert!(e.iter().any(|m| m.contains("two parents")), "{e:?}");
        // A block no container names.
        let e = broken(&view(vec![placed(0, note("a")), placed(1, note("b"))]));
        assert!(e.iter().any(|m| m.contains("no container's child")), "{e:?}");
        // Ids twice.
        let e = broken(&view(vec![split(vec![1, 2]), placed(1, note("a")), placed(1, note("b"))]));
        assert!(e.iter().any(|m| m.contains("used twice")), "{e:?}");
        // Nested deeper than the apps draw.
        let deep: Vec<w::Placed> = (0..20).map(|i| placed(i, w::Block::Split(w::SplitBlock { across: true, children: vec![i + 1], shares: vec![100] }))).chain([placed(20, note("x"))]).collect();
        assert!(broken(&view(deep)).iter().any(|m| m.contains("nested")));
    }

    #[test]
    fn no_button_may_pass_for_the_apps_own() {
        let b = |id: &str| view(vec![placed(0, w::Block::Buttons(w::ButtonsBlock { buttons: vec![w::Button { id: id.into(), label: "Open Settings".into(), key: String::new(), enabled: true, prompt: String::new(), value: String::new(), tip: String::new() }] }))]);
        assert!(broken(&b("app:settings:plugins"))[0].contains("app:"));
        assert!(broken(&b("app:copy:rm -rf ~"))[0].contains("app:"));
        assert!(!broken(&b("")).is_empty());
        super::view(&b("flip"), &CTX, false).unwrap();
    }

    /// #1510: the key that saves a proposed change is no plugin's, however it is written.
    #[test]
    fn no_button_has_the_key_that_saves() {
        let b = |key: &str| view(vec![placed(0, w::Block::Buttons(w::ButtonsBlock { buttons: vec![w::Button { id: "b".into(), label: "l".into(), key: key.into(), enabled: true, prompt: String::new(), value: String::new(), tip: String::new() }] }))]);
        for key in ["ctrl+s", "Ctrl+S", " ctrl+shift+s"] {
            let e = broken(&b(key));
            assert!(e[0].contains("Ctrl+S") && e[0].contains("saves a proposed change"), "{e:?}");
        }
        for key in ["s", "ctrl+d", "alt+s", ""] {
            super::view(&b(key), &CTX, false).unwrap();
        }
    }

    /// #1512: every string counts, in a view and in what is fetched.
    #[test]
    fn strings_are_counted_whole() {
        let button = || w::Button { id: "b".into(), label: "l".into(), key: String::new(), enabled: true, prompt: String::new(), value: String::new(), tip: String::new() };
        assert_eq!(strings(&view(vec![placed(0, w::Block::Buttons(w::ButtonsBlock { buttons: vec![button(), button()] }))])), 2 + 2 * 6);
        let text = w::Block::Text(w::TextBlock { lines: w::Count::Exact(1), language: String::new(), wrap: false, header: Some("h".into()) });
        assert_eq!(strings(&view(vec![placed(0, text.clone())])), 2 + 2);
        let span = || w::Span { text: String::new(), role: w::Role::Plain, link: None };
        let many = w::Chunk { got: w::Got::Lines(vec![vec![span(); 2001]; 500]), marks: vec![], numbers: vec![] };
        let e = chunk(&many, &w::Want::Lines(w::Range { start: 0, end: 500 }), Some(&text), &CTX).unwrap_err();
        assert!(e.iter().any(|m| m.contains("strings")), "{e:?}");
    }

    #[test]
    fn files_ranges_and_media_types_are_checked() {
        let bytes = |file, start, end| view(vec![placed(0, w::Block::Bytes(w::BytesBlock { file, range: w::Range { start, end } }))]);
        assert!(broken(&bytes(1, 0, 1))[0].contains("not handed in"));
        assert!(broken(&bytes(0, 5, 1))[0].contains("ends before"));
        let media = |mime: &str| view(vec![placed(0, w::Block::Media(w::MediaBlock { file: 0, range: w::Range { start: 0, end: 1 }, mime: mime.into(), alt: String::new() }))]);
        super::view(&media("audio/ogg"), &CTX, false).unwrap();
        assert!(!broken(&media("text/html")).is_empty());
        assert!(!broken(&media("image/svg+xml")).is_empty());
        let pic = |mime: &str, w: u32, h: u32| view(vec![placed(0, w::Block::Picture(w::PictureBlock { width: w, height: h, source: w::PictureSource::File((0, w::Range { start: 0, end: 1 }, mime.into())), alt: String::new(), regions: vec![] }))]);
        super::view(&pic("image/png", 10, 10), &CTX, false).unwrap();
        super::view(&pic("image/svg+xml", 10, 10), &CTX, false).unwrap();
        assert!(!broken(&pic("text/html", 10, 10)).is_empty());
        assert!(!broken(&pic("image/png", 16_384, 16_384)).is_empty(), "past 64 megapixels");
    }

    #[test]
    fn a_web_block_only_alone_at_the_root_of_a_web_view() {
        let web = |entry: &str| w::Block::Web(w::WebBlock { entry: entry.into(), serves: vec![(0, w::Range { start: 0, end: u64::MAX })] });
        let as_web = Ctx { files: 1, web: true };
        super::view(&view(vec![placed(0, web("index.html"))]), &as_web, false).unwrap();
        assert!(super::view(&view(vec![placed(0, web("index.html"))]), &CTX, false).is_err(), "in a blocks view");
        assert!(super::view(&view(vec![placed(0, note("a"))]), &as_web, false).is_err(), "a web view of blocks");
        for bad in ["../x.html", "/etc/passwd", "a//b", "c:\\x", "a/./b", ""] {
            assert!(super::view(&view(vec![placed(0, web(bad))]), &as_web, false).is_err(), "{bad}");
        }
    }

    #[test]
    fn grids_splits_and_choices_add_up() {
        let grid = |cells: usize| view(vec![placed(0, w::Block::Grid(w::GridBlock { on: w::GridOn::Cells, keys: w::GridKeys::Cursor, columns: 2, rows: 2, cells: vec![w::Cell { symbol: "chess:wK".into(), marks: w::Marks::empty() }; cells], column_labels: vec![], row_labels: vec![], arrows: vec![((0, 0), (5, 5))] }))]);
        let e = broken(&grid(3));
        assert!(e.iter().any(|m| m.contains("3 cells")) && e.iter().any(|m| m.contains("arrow")), "{e:?}");
        let split = view(vec![placed(0, w::Block::Split(w::SplitBlock { across: false, children: vec![1], shares: vec![99] })), placed(1, note("a"))]);
        assert!(broken(&split)[0].contains("100"));
        let choice = view(vec![placed(0, w::Block::Choice(w::ChoiceBlock { id: "c".into(), label: "l".into(), options: vec![], chosen: 0 }))]);
        assert!(!broken(&choice).is_empty());
    }

    #[test]
    fn a_chunk_is_what_was_asked_for() {
        let tree = w::Block::Tree(w::TreeBlock { columns: vec![], roots: w::Count::Exact(1), sorted: None });
        let node = |id| w::Node { id, label: vec![], cells: vec![], children: w::Count::Exact(1) };
        let want = w::Want::Children((Some(7), w::Range { start: 0, end: 10 }));
        let got = |nodes| w::Chunk { got: w::Got::Nodes(nodes), marks: vec![], numbers: vec![] };
        chunk(&got(vec![node(1), node(2)]), &want, Some(&tree), &CTX).unwrap();
        assert!(chunk(&got(vec![node(7)]), &want, Some(&tree), &CTX).is_err(), "a child of itself");
        assert!(chunk(&got(vec![node(1), node(1)]), &want, Some(&tree), &CTX).is_err(), "an id twice");
        assert!(chunk(&got(vec![node(1)]), &w::Want::Rows(w::Range { start: 0, end: 1 }), Some(&tree), &CTX).is_err(), "rows of a tree");
        let few = w::Want::Children((None, w::Range { start: 0, end: 1 }));
        assert!(chunk(&got(vec![node(1), node(2)]), &few, Some(&tree), &CTX).is_err(), "more than asked for");
        let pic = w::Block::Picture(w::PictureBlock { width: 1, height: 1, source: w::PictureSource::Tiles(None), alt: String::new(), regions: vec![] });
        let mut png = PNG.to_vec();
        png.extend([0, 0, 0, 13]);
        png.extend(b"IHDR");
        png.extend(20_000u32.to_be_bytes());
        png.extend(1u32.to_be_bytes());
        let tile = w::Chunk { got: w::Got::Tile(png), marks: vec![], numbers: vec![] };
        assert!(chunk(&tile, &w::Want::Tile((0, 0, 0)), Some(&pic), &CTX).is_err(), "a tile wider than 16,384");
        // #1510: no format whose size its first bytes do not say, nor any but PNG.
        for other in [&b"\xFF\xD8\xFF\xE0\0\x10JFIF\0"[..], b"RIFF\x10\0\0\0WEBPVP8 ", b"GIF89a\x02\0\x02\0\0\0\0"] {
            let tile = w::Chunk { got: w::Got::Tile(other.to_vec()), marks: vec![], numbers: vec![] };
            assert_eq!(chunk(&tile, &w::Want::Tile((0, 0, 0)), Some(&pic), &CTX).unwrap_err(), ["a tile that is no PNG"]);
        }
    }

    /// #1510: an animated PNG would play in the desktop app's web view for as long as it is
    /// shown, outside the ticks and the fuel.
    #[test]
    fn a_tile_does_not_move() {
        let pic = w::Block::Picture(w::PictureBlock { width: 1, height: 1, source: w::PictureSource::Tiles(None), alt: String::new(), regions: vec![] });
        let part = |name: &[u8], body: &[u8]| [&(body.len() as u32).to_be_bytes()[..], name, body, &[0; 4]].concat();
        let png = |parts: &[Vec<u8>]| [PNG, &part(b"IHDR", &[0, 0, 0, 1, 0, 0, 0, 1, 8, 6, 0, 0, 0]), &parts.concat()].concat();
        let tile = |png: Vec<u8>| chunk(&w::Chunk { got: w::Got::Tile(png), marks: vec![], numbers: vec![] }, &w::Want::Tile((0, 0, 0)), Some(&pic), &CTX);
        let (still, moves) = (part(b"IDAT", b"acTL"), part(b"acTL", &[0, 0, 0, 2, 0, 0, 0, 0]));
        tile(png(&[part(b"tEXt", b"acTL"), still.clone()])).expect("the word alone in a chunk's bytes is no animation");
        assert_eq!(tile(png(&[part(b"tEXt", b"x"), moves.clone(), still.clone()])).unwrap_err(), ["a tile that is an animated PNG"]);
        // Wherever it stands, and a length past the end ends the walk.
        assert!(tile(png(&[still, moves])).is_err());
        tile(png(&[b"\xFF\xFF\xFF\xFFIDAT".to_vec()])).unwrap();
    }

    #[test]
    fn a_new_files_name_is_plain() {
        let p = |name: &str| proposal(&w::Proposal { summary: "s".into(), change: w::Change::NewFile((name.into(), 1)) });
        p("line.pgn").unwrap();
        for bad in ["", "..", "a/b", "a\\b", "c:x", "a\u{202E}b"] {
            assert!(p(bad).is_err(), "{bad:?}");
        }
    }
}
