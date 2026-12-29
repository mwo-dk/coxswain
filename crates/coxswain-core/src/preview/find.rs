//! `/` in a text block of a session that has no search of its own
//! ([`Preview::searched_by_host`]): the host takes the query, marks what matches in the lines
//! fetched ([`Role::Match`] and [`Marks::HIT`]) and answers `Want::Hits` by reading the block's
//! lines. A new query is a new revision of the block, so the apps fetch it again.

use std::ops::Range;

use super::{Arena, Block, Error, Got, Marks, Preview, Role, Span, Target, Text, Want};

/// One block's search.
struct Query {
    block: u32,
    /// Lower case ([`lower`]); empty once cleared.
    text: String,
    /// Added to the session's revision of the block: one more for each new query.
    bump: u32,
}

/// The searches of one preview's blocks.
#[derive(Default)]
pub(super) struct Find {
    queries: Vec<Query>,
    /// The text blocks of the pages fetched, which the view does not have: the block, its
    /// pager, its lines.
    pages: Vec<(u32, u32, u64)>,
}

impl Find {
    fn of(&self, block: u32) -> Option<&Query> {
        self.queries.iter().find(|q| q.block == block)
    }

    /// Whether the host searches this block.
    pub(super) fn searches(&self, block: u32) -> bool {
        self.of(block).is_some()
    }

    /// Takes a query for a text block; whether that changed anything.
    pub(super) fn set(&mut self, block: u32, text: &str) -> bool {
        let text = lower(text);
        match self.queries.iter_mut().find(|q| q.block == block) {
            Some(q) if q.text == text => return false,
            Some(q) => (q.text, q.bump) = (text, q.bump.wrapping_add(1)),
            None if text.is_empty() => return false,
            None => self.queries.push(Query { block, text, bump: 1 }),
        }
        // The apps keep a page until its pager has a new revision.
        if let Some(&(_, pager, _)) = self.pages.iter().find(|p| p.0 == block) {
            match self.queries.iter_mut().find(|q| q.block == pager) {
                Some(q) => q.bump = q.bump.wrapping_add(1),
                None => self.queries.push(Query { block: pager, text: String::new(), bump: 1 }),
            }
        }
        true
    }

    /// Takes note of the text blocks of a page of `pager`.
    pub(super) fn page(&mut self, pager: u32, out: &Arena<'_>) {
        for p in &out.blocks {
            if let Block::Text { lines, .. } = p.block {
                self.pages.retain(|q| q.0 != p.id);
                self.pages.push((p.id, pager, lines.get()));
            }
        }
    }

    /// How many lines a page's text block has.
    pub(super) fn page_lines(&self, block: u32) -> Option<u64> {
        self.pages.iter().find(|p| p.0 == block).map(|p| p.2)
    }

    /// The view's revisions, as the apps see them.
    pub(super) fn revise(&self, out: &mut Arena<'_>) {
        for p in &mut out.blocks {
            if let Some(q) = self.of(p.id) {
                p.revision = p.revision.wrapping_add(q.bump);
            }
        }
    }

    /// The session's own revision of a block the app asks for.
    pub(super) fn session_revision(&self, block: u32, revision: u32) -> u32 {
        revision.wrapping_sub(self.of(block).map_or(0, |q| q.bump))
    }

    /// The lines of `block` holding its query, the range `want` of them; none when the host
    /// does not search this block. `count` is how many lines it has.
    pub(super) fn hits<P: Preview>(&self, session: &mut P, block: u32, revision: u32, want: &Want, count: u64) -> Option<Result<Vec<u64>, Error>> {
        let (Want::Hits(r), Some(q)) = (want, self.of(block)) else { return None };
        let most = r.end.saturating_sub(r.start).min(super::MAX_HITS) as usize;
        let (mut at, mut skip, mut found) = (0, r.start, vec![]);
        let mut arena = Arena::default();
        while !q.text.is_empty() && at < count && found.len() < most {
            if let Err(e) = session.fetch(block, revision, Want::Lines(at..count.min(at + super::MAX_LINES))) {
                return Some(Err(e));
            }
            let mut out = arena.recycle();
            session.chunk(&mut out);
            let n = out.lines.len() as u64;
            for (i, line) in out.lines.iter().enumerate() {
                if found.len() < most && !matches(&plain(&out, line), &q.text).is_empty() {
                    match skip {
                        0 => found.push(at + i as u64),
                        _ => skip -= 1,
                    }
                }
            }
            arena = out.recycle();
            if n == 0 {
                break;
            }
            at += n;
        }
        Some(Ok(found))
    }

    /// Marks what matches in a chunk of `block`'s lines, the first of them line `first`.
    pub(super) fn mark(&self, block: u32, first: u64, out: &mut Arena<'_>) {
        let Some(q) = self.of(block).filter(|q| !q.text.is_empty()) else { return };
        if !matches!(out.got, Got::Lines) {
            return;
        }
        for i in 0..out.lines.len() {
            let line = out.lines[i].clone();
            let found = matches(&plain(out, &line), &q.text);
            if found.is_empty() {
                continue;
            }
            let row = Target::Row(first + i as u64);
            match out.marks.iter_mut().find(|m| m.0 == row) {
                Some(m) => m.1 = Marks(m.1.0 | Marks::HIT.0),
                None => out.marks.push((row, Marks::HIT)),
            }
            // A line with parts to pick (a game's moves) keeps its spans: the parts are found
            // by their place, and `Role::Match` there is the move shown. The row is marked.
            if out.marks.iter().any(|m| matches!(m.0, Target::Span(r, _) if r == first + i as u64)) {
                continue;
            }
            let start = out.spans.len() as u32;
            split(out, line, &found);
            out.lines[i] = start..out.spans.len() as u32;
        }
    }
}

/// The blocks of a view that are text: their id and how many lines.
pub(super) fn text_lines(a: &Arena<'_>, block: u32) -> Option<u64> {
    a.blocks.iter().find_map(|p| match p.block {
        Block::Text { lines, .. } if p.id == block => Some(lines.get()),
        _ => None,
    })
}

fn plain(a: &Arena<'_>, line: &Range<u32>) -> String {
    a.spans[line.start as usize..line.end as usize].iter().map(|s| a.str(&s.text)).collect()
}

/// Appends the spans of `line` to the arena again, what is in `found` as [`Role::Match`], across
/// spans too.
fn split(a: &mut Arena<'_>, line: Range<u32>, found: &[Range<usize>]) {
    let mut at = 0;
    for k in line {
        let s = a.spans[k as usize].clone();
        let end = at + a.str(&s.text).len();
        let mut done = at;
        let mut put = |to: usize, role: Role| {
            if to > done {
                let cut = done - at..to - at;
                let text = match &s.text {
                    Text::Borrowed(t) => Text::Borrowed(&t[cut]),
                    Text::Made(r) => Text::Made(r.start + cut.start as u32..r.start + cut.end as u32),
                };
                a.spans.push(Span { text, role, link: s.link.clone() });
                done = to;
            }
        };
        for m in found.iter().filter(|m| m.start < end && m.end > at) {
            put(m.start.max(at), s.role);
            put(m.end.min(end), Role::Match);
        }
        put(end, s.role);
        at = end;
    }
}

fn lower(s: &str) -> String {
    s.chars().flat_map(char::to_lowercase).collect()
}

/// Where `query` ([`lower`], not empty) is in `line`, case aside, as byte ranges of `line`.
fn matches(line: &str, query: &str) -> Vec<Range<usize>> {
    // Each byte of the lower-cased line, and the character of `line` it came from.
    let (mut low, mut from) = (String::with_capacity(line.len()), Vec::with_capacity(line.len()));
    for (i, c) in line.char_indices() {
        low.extend(c.to_lowercase());
        from.resize(low.len(), i..i + c.len_utf8());
    }
    low.match_indices(query).map(|(a, m)| from[a].start..from[a + m.len() - 1].end).collect()
}
