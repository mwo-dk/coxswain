//! `/` in a text block of a session that has no search of its own
//! ([`Preview::searched_by_host`]): the host takes the query, marks what matches in the lines
//! fetched ([`Role::Hit`] and [`Marks::HIT`]) and answers `Want::Hits` by reading the block's
//! lines. A new query is a new revision of the block, so the apps fetch it again.

use std::ops::Range;

use super::{Arena, Block, Error, Files, Got, Marks, Preview, Role, Span, Target, Text, Want};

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
    /// does not search this block. `count` is how many lines it has. [`Files::interrupt`] ends it
    /// with [`Error::Stopped`].
    #[allow(clippy::too_many_arguments)]
    pub(super) fn hits<P: Preview>(&self, session: &mut P, files: &Files, block: u32, revision: u32, want: &Want, count: u64) -> Option<Result<Vec<u64>, Error>> {
        // shortcut: read here, not where the app asked, so a fetch still queued behind a newer
        // query runs to its end (only a wait); pass the count with the fetch if that is ever felt.
        let asked = files.interrupts();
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
                if files.interrupts() != asked {
                    return Some(Err(Error::Stopped));
                }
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
            // A line with parts to pick (a game's moves) is not cut, its parts being found by
            // their place: the parts holding a hit are marked whole.
            if out.marks.iter().any(|m| matches!(m.0, Target::Span(r, _) if r == first + i as u64)) {
                let mut at = 0;
                for k in line {
                    let end = at + out.str(&out.spans[k as usize].text).len();
                    let span = &mut out.spans[k as usize];
                    // The move shown stays so: the apps follow it.
                    if span.role != Role::Match && found.iter().any(|m| m.start < end && m.end > at) {
                        span.role = Role::Hit;
                    }
                    at = end;
                }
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

/// Appends the spans of `line` to the arena again, what is in `found` as [`Role::Hit`], across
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
            put(m.end.min(end), Role::Hit);
        }
        put(end, s.role);
        at = end;
    }
}

/// Line `i` of the arena with what matches `query` in spans of its own ([`Role::Hit`]), which an
/// app cuts each for itself: so what lies past the cut of a long line is shown too.
pub(super) fn split_line(out: &mut Arena<'_>, i: usize, query: &str) {
    let line = out.lines[i].clone();
    let mut found = matches(&plain(out, &line), &lower(query));
    // shortcut: the first hits of one line; past them it is cut as any line.
    found.truncate(1000);
    let start = out.spans.len() as u32;
    split(out, line, &found);
    out.lines[i] = start..out.spans.len() as u32;
}

/// `text`, too long to be shown whole, as its start, the stretch round the first match of `query`
/// past the cut, and `…` where text is left out: for a span that must stay one, its place picked.
pub(super) fn round_hit(text: &str, query: &str) -> Option<String> {
    const ROUND: usize = 2048;
    if text.len() <= super::LONGEST {
        return None;
    }
    let hit = matches(text, &lower(query)).into_iter().next().filter(|m| m.end > super::LONGEST)?;
    let head = &text[..text.floor_char_boundary(super::LONGEST - 4 * ROUND)];
    let from = text.floor_char_boundary(hit.start.saturating_sub(ROUND));
    let to = text.floor_char_boundary(hit.end.min(hit.start + ROUND) + ROUND);
    Some(format!("{head}…{}{}", &text[from..to], if to < text.len() { "…" } else { "" }))
}

fn lower(s: &str) -> String {
    s.chars().flat_map(char::to_lowercase).collect()
}

/// Where `query` ([`lower`], not empty) is in `line`, case aside, as byte ranges of `line`. A
/// line may be a whole large file: only its lower-cased copy is kept beside it.
fn matches(line: &str, query: &str) -> Vec<Range<usize>> {
    let low = lower(line);
    // Each character of `line`, and where its lower case ends in `low`.
    let mut chars = line.char_indices().scan(0, |end, (i, c)| {
        *end += c.to_lowercase().map(char::len_utf8).sum::<usize>();
        Some((i, i + c.len_utf8(), *end))
    });
    let mut at = chars.next();
    // The character of `line` holding byte `to` of `low`; `to` only grows.
    let mut holding = |to: usize| {
        while at.is_some_and(|a| a.2 <= to) {
            at = chars.next();
        }
        at.map_or((line.len(), line.len()), |a| (a.0, a.1))
    };
    low.match_indices(query).map(|(a, m)| (holding(a).0)..(holding(a + m.len() - 1).1)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::preview::{Event, Kind, Next, Offer};

    #[test]
    fn a_text_kept_whole_shows_the_stretch_round_a_hit_past_the_cut() {
        let long = format!("{}BOOM{}", "æ".repeat(100_000), "x".repeat(100_000));
        let s = round_hit(&long, "boom").unwrap();
        assert!(s.len() <= super::super::LONGEST && s.contains("æ…æ") && s.contains("æBOOMx") && s.ends_with("x…"), "{}", s.len());
        assert_eq!(round_hit(&long, "æ"), None, "seen in the start");
        assert_eq!(round_hit("boom", "boom"), None, "short");
        let end = round_hit(&format!("{}BOOM", "x".repeat(100_000)), "boom").unwrap();
        assert!(end.ends_with("xBOOM"));
    }

    #[test]
    fn a_match_is_found_where_lower_casing_changes_the_length() {
        assert_eq!(matches("İzebra ZEBRA", "zebra"), [2..7, 8..13]);
        assert_eq!(matches("İ", "i"), [0..2]);
        assert_eq!(matches("aaaa", "aa"), [0..2, 2..4]);
        assert_eq!(matches("ΟΔΟΣ", &lower("ΟΔΟΣ")), [0..8]);
    }

    /// A session whose first fetch is interrupted, as by a newer query or a close.
    struct Interrupted(Files);
    impl Preview for Interrupted {
        fn open(files: Files, _: &str, _: &Offer, _: Option<&[u8]>) -> Result<(Self, Kind), Error> {
            Ok((Interrupted(files), Kind::Blocks))
        }
        fn open_text(files: Files, _: &str) -> Result<Self, Error> {
            Ok(Interrupted(files))
        }
        fn event(&mut self, _: Event<'_>) -> Result<Next, Error> {
            Ok(Next::Same)
        }
        fn view<'s>(&'s self, _: &mut Arena<'s>) {}
        fn fetch(&mut self, _: u32, _: u32, _: Want) -> Result<(), Error> {
            self.0.interrupt();
            Ok(())
        }
        fn chunk<'s>(&'s self, out: &mut Arena<'s>) {
            out.line([Span { text: "zebra".into(), role: Role::Plain, link: None }]);
        }
        fn text(&mut self, _: u64, _: &mut String) -> Result<Option<u64>, Error> {
            Ok(None)
        }
    }

    #[test]
    fn a_search_ends_when_interrupted() {
        let files = Files::default();
        let mut find = Find::default();
        find.set(1, "zebra");
        let mut session = Interrupted(files.clone());
        assert!(matches!(find.hits(&mut session, &files, 1, 0, &Want::Hits(0..10), 1), Some(Err(Error::Stopped))));
    }
}
