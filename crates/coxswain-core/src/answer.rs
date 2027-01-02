//! An answer of Ask as both apps show it: the chat model's Markdown read into blocks of plain
//! text with their styles, its formulas and its `[1]`s (the sources) found.
//!
//! The answer is untrusted: a model wrote it after reading the user's files, and what stands in
//! one of them may have told it what to write. So nothing in it ever becomes HTML or a terminal's
//! escape sequence, and nothing in it loads: a picture is a link to it, HTML is shown as it is
//! written, and a link is there only when it may open (`preview::weblink`).

use crate::preview::weblink;
use pulldown_cmark::{CodeBlockKind, Event, Options, Parser, Tag, TagEnd};
use serde::Serialize;
use std::collections::HashSet;

/// A block of an answer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "k", rename_all = "snake_case")]
pub enum Block {
    Para { spans: Vec<Span> },
    Head { level: u8, spans: Vec<Span> },
    Code { lang: String, text: String },
    Quote { blocks: Vec<Block> },
    /// `start`: the first number of a numbered list.
    List { start: Option<u64>, items: Vec<Vec<Block>> },
    /// The first row is its head.
    Table { rows: Vec<Vec<Vec<Span>>> },
    Rule,
}

/// A piece of a line, in one style.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Span {
    pub k: Kind,
    /// What it says: a formula's LaTeX without its `$`, a source's number.
    pub text: String,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub bold: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub italic: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub strike: bool,
    /// Where a link goes, as it is shown and opens.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub href: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    #[default]
    Text,
    Code,
    /// A formula in the line, and one on a line of its own.
    Math,
    Display,
    /// `[1]`: a source's number (the app knows how many there are).
    Cite,
    Break,
}

/// Lists and quotes deeper than this are shown at this depth.
const DEEPEST: usize = 8;

/// An answer as it comes, piece by piece. A piece costs what the paragraph being written costs,
/// not the whole answer: what stands before the last blank line is read once.
#[derive(Debug, Default)]
pub struct Answer {
    /// The text not settled yet, and how much of it the last view showed.
    tail: String,
    shown: usize,
    /// The blocks that stay as they are.
    settled: usize,
}

impl Answer {
    /// `piece` came: the blocks from number `.0` on are now `.1`. None: nothing to show yet.
    pub fn push(&mut self, piece: &str) -> Option<(usize, Vec<Block>)> {
        self.tail.push_str(piece);
        // A paragraph, list or code block this long is read again only when it has grown by a
        // part of itself, so a runaway answer costs no more per piece than a plain one.
        let new = self.tail.len() - self.shown.min(self.tail.len());
        if self.tail.len() > 16 * 1024 && new < self.tail.len() / 32 {
            return None;
        }
        Some(self.read(true))
    }

    /// The answer has ended: what was held back or unclosed, as it is.
    pub fn finish(&mut self) -> (usize, Vec<Block>) {
        self.read(false)
    }

    fn read(&mut self, open: bool) -> (usize, Vec<Block>) {
        let (from, mut out, mut at) = (self.settled, vec![], 0);
        loop {
            let rest = &self.tail[at..];
            let s = Scan::of(rest, open);
            out.extend(blocks(&s));
            let Some(cut) = s.cut else { break };
            at += cut;
            self.settled = from + out.len();
        }
        self.tail.drain(..at);
        self.shown = self.tail.len();
        (from, out)
    }
}

/// A whole answer read at once.
pub fn read(text: &str) -> Vec<Block> {
    let mut a = Answer { tail: text.into(), ..Answer::default() };
    a.finish().1
}

/// Puts what `push` and `finish` gave in place.
pub fn apply(all: &mut Vec<Block>, (from, new): (usize, Vec<Block>)) {
    all.truncate(from);
    all.extend(new);
}

/// Where the links of an answer go, each address once, in their order (`linksOf` in
/// `gui/src/blocks.js` is its twin for the desktop app's page).
pub fn links(blocks: &[Block]) -> Vec<&str> {
    fn spans<'a>(v: &'a [Span], out: &mut Vec<&'a str>) {
        out.extend(v.iter().filter_map(|s| s.href.as_deref()));
    }
    fn all<'a>(v: &'a [Block], out: &mut Vec<&'a str>) {
        for b in v {
            match b {
                Block::Para { spans: s } | Block::Head { spans: s, .. } => spans(s, out),
                Block::Quote { blocks } => all(blocks, out),
                Block::List { items, .. } => items.iter().for_each(|i| all(i, out)),
                Block::Table { rows } => rows.iter().flatten().for_each(|c| spans(c, out)),
                Block::Code { .. } | Block::Rule => {}
            }
        }
    }
    let mut out = vec![];
    all(blocks, &mut out);
    let mut seen = HashSet::new();
    out.retain(|l| seen.insert(*l));
    out
}

// ------------------------------------------------------------ what Markdown must not read

/// Around the number of a piece kept from the Markdown reader: code points that are no
/// characters, taken out of the answer itself.
const OPEN: char = '\u{FDD0}';
const CLOSE: char = '\u{FDD1}';

/// A piece kept from the Markdown reader, whose `\`, `_` and `*` are not Markdown's.
struct Held<'a> {
    /// As the model wrote it.
    raw: &'a str,
    /// What it says, and as what. `Text`: a formula whose end has not come.
    text: &'a str,
    kind: Kind,
}

/// The answer, or its start up to a blank line where a new block surely begins (`cut`), with its
/// formulas and source numbers held.
struct Scan<'a> {
    marked: String,
    held: Vec<Held<'a>>,
    cut: Option<usize>,
}

/// How many `c` `s` starts with.
fn run(s: &str, c: char) -> usize {
    s.chars().take_while(|x| *x == c).count()
}

/// A line without the list marks and quote signs before its text.
fn bare(line: &str) -> &str {
    let mut s = line;
    loop {
        s = s.trim_start_matches([' ', '\t', '>']);
        match item(s) {
            Some(n) => s = &s[n..],
            None => return s,
        }
    }
}

/// How long the list mark is that `s` starts with (`- `, `12. `).
fn item(s: &str) -> Option<usize> {
    let digits = s.bytes().take_while(u8::is_ascii_digit).count();
    let mark = if digits == 0 { s.starts_with(['-', '*', '+']) } else { digits < 10 && s[digits..].starts_with(['.', ')']) };
    (mark && s[digits + 1..].starts_with([' ', '\t'])).then_some(digits + 2)
}

#[cfg(test)]
thread_local! {
    /// How many bytes of answers were looked through on this thread, for a test of what one costs.
    static LOOKED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// `s`, which is about to be looked through once: counted for a test.
fn looked(s: &str) -> &str {
    #[cfg(test)]
    LOOKED.set(LOOKED.get() + s.len());
    s
}

/// The first line of `s`, with its line break when it has one.
fn first_line(s: &str) -> &str {
    looked(&s[..s.find('\n').map_or(s.len(), |n| n + 1)])
}

impl<'a> Scan<'a> {
    fn of(src: &'a str, open: bool) -> Scan<'a> {
        let mut s = Scan { marked: String::with_capacity(src.len() + 16), held: vec![], cut: None };
        // While it comes, a last line of only marks is not shown yet: `-` under a paragraph would
        // make a heading of it until the list's first word is there.
        let last = src.rfind('\n').map_or(0, |i| i + 1);
        let marks = src[last..].chars().all(|c| c.is_whitespace() || c.is_ascii_digit() || "-=*+#>`~.|:".contains(c));
        let src = if open && marks { &src[..last] } else { src };
        // `begun`: more than blank lines so far.
        let (mut i, mut list, mut begun) = (0, false, false);
        while i < src.len() {
            // A paragraph's start, or a line right after a code block.
            let line = first_line(&src[i..]);
            if line.trim().is_empty() {
                s.marked.push_str(line);
                i += line.len();
                // What follows begins a block of its own, unless it belongs to the list above.
                let next = &src[i..];
                if begun && first_line(next).ends_with('\n') && !next.starts_with([' ', '\t', '\n', '\r']) && !(list && item(next).is_some()) {
                    s.cut = Some(i);
                    return s;
                }
                continue;
            }
            begun = true;
            // The paragraph: to the next blank line or code block.
            let (mut to, mut fence) = (i, None);
            for line in src[i..].split_inclusive('\n') {
                if looked(line).trim().is_empty() {
                    break;
                }
                list |= item(line.trim_start_matches(' ')).is_some();
                let b = bare(line);
                if let Some(c) = b.chars().next().filter(|c| matches!(c, '`' | '~')) {
                    let n = run(b, c);
                    if n >= 3 && !(c == '`' && b[n..].contains('`')) {
                        fence = Some((c, n));
                        break;
                    }
                }
                to += line.len();
            }
            s.inline(&src[i..to], open && to == src.len());
            i = to;
            if let Some((c, n)) = fence {
                for (k, line) in src[i..].split_inclusive('\n').enumerate() {
                    s.plain(line);
                    i += line.len();
                    let b = line.trim_start_matches([' ', '\t', '>']).trim_end();
                    if k > 0 && run(b, c) >= n && b.chars().all(|x| x == c) {
                        break;
                    }
                }
            }
        }
        s
    }

    fn plain(&mut self, text: &str) {
        self.marked.extend(looked(text).chars().filter(|c| !matches!(*c, OPEN | CLOSE)));
    }

    fn hold(&mut self, raw: &'a str, text: &'a str, kind: Kind) {
        self.marked.push_str(&format!("{OPEN}{}{CLOSE}", self.held.len()));
        self.held.push(Held { raw, text, kind });
    }

    /// One paragraph: code stays, formulas and source numbers are held. `open`: more may come.
    fn inline(&mut self, p: &'a str, open: bool) {
        // Ends looked for and not found: not looked for again.
        let mut missing: HashSet<(char, usize)> = HashSet::new();
        let mut i = 0;
        while let Some(c) = p[i..].chars().next() {
            let rest = &p[i..];
            let took = match c {
                '\\' if rest.starts_with("\\(") || rest.starts_with("\\[") => {
                    let (end, kind) = if rest.starts_with("\\(") { ("\\)", Kind::Math) } else { ("\\]", Kind::Display) };
                    let key = (if kind == Kind::Math { ')' } else { ']' }, 0);
                    let n = if missing.contains(&key) { None } else { rest[2..].find(end) };
                    match n {
                        // `\[1\]`: a source's number with its brackets escaped.
                        Some(n) if kind == Kind::Display && number(&rest[2..2 + n]) => {
                            self.hold(&rest[..n + 4], &rest[2..2 + n], Kind::Cite);
                            n + 4
                        }
                        Some(n) if !rest[2..2 + n].trim().is_empty() => {
                            self.hold(&rest[..n + 4], rest[2..2 + n].trim(), kind);
                            n + 4
                        }
                        None if open => {
                            self.hold(rest, rest, Kind::Text);
                            rest.len()
                        }
                        n => {
                            if n.is_none() {
                                missing.insert(key);
                            }
                            self.plain(&rest[..2]);
                            2
                        }
                    }
                }
                '\\' => {
                    // What is escaped is no mark of ours either.
                    let n = 1 + rest[1..].chars().next().map_or(0, char::len_utf8);
                    self.plain(&rest[..n]);
                    n
                }
                '`' => {
                    let n = run(rest, '`');
                    let mut at = n;
                    let mut end = None;
                    while !missing.contains(&('`', n)) {
                        let Some(k) = rest[at..].find('`') else {
                            missing.insert(('`', n));
                            break;
                        };
                        let m = run(&rest[at + k..], '`');
                        at += k + m;
                        if m == n {
                            end = Some(at);
                            break;
                        }
                    }
                    self.plain(&rest[..end.unwrap_or(n)]);
                    end.unwrap_or(n)
                }
                '$' if rest.starts_with("$$") => {
                    let n = if missing.contains(&('$', 2)) { None } else { rest[2..].find("$$") };
                    match n {
                        Some(n) if !rest[2..2 + n].trim().is_empty() => {
                            self.hold(&rest[..n + 4], rest[2..2 + n].trim(), Kind::Display);
                            n + 4
                        }
                        None if open => {
                            self.hold(rest, rest, Kind::Text);
                            rest.len()
                        }
                        n => {
                            if n.is_none() {
                                missing.insert(('$', 2));
                            }
                            self.plain("$$");
                            2
                        }
                    }
                }
                '$' => match dollars(rest, p[..i].chars().next_back()) {
                    Some(n) => {
                        self.hold(&rest[..n + 2], &rest[1..n + 1], Kind::Math);
                        n + 2
                    }
                    None => {
                        self.plain("$");
                        1
                    }
                },
                '[' => match rest.bytes().take(6).position(|b| b == b']').filter(|n| number(&rest[1..*n])) {
                    Some(n) => {
                        self.hold(&rest[..n + 1], &rest[1..n], Kind::Cite);
                        n + 1
                    }
                    None => {
                        self.plain("[");
                        1
                    }
                },
                _ => {
                    let n = rest.find(['\\', '`', '$', '[']).unwrap_or(rest.len());
                    self.plain(&rest[..n]);
                    n
                }
            };
            i += took;
        }
    }
}

/// A source's number.
fn number(s: &str) -> bool {
    (1..=4).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_digit())
}

/// How long the formula is in `$…$` that `s` starts with; none when its `$` is money or a shell's
/// variable: `$5 and $10`, `$HOME/$USER`.
fn dollars(s: &str, before: Option<char>) -> Option<usize> {
    if before.is_some_and(|c| c.is_alphanumeric()) {
        return None;
    }
    let body = &s[1..];
    let mut escaped = false;
    let end = body.char_indices().take_while(|(_, c)| *c != '\n').find(|(_, c)| {
        let hit = *c == '$' && !escaped;
        escaped = *c == '\\' && !escaped;
        hit
    })?;
    let tex = &body[..end.0];
    let after = body[end.0 + 1..].chars().next();
    if tex.is_empty() || tex.starts_with(char::is_whitespace) || tex.ends_with(char::is_whitespace) || after.is_some_and(char::is_alphanumeric) {
        return None;
    }
    // `$5, or 10$`: words with no sign of a formula among them.
    let words = tex.contains(' ') && !tex.contains(['\\', '^', '_', '=', '+', '<', '>', '*', '/', '{', '|']) && tex.split(|c: char| !c.is_alphabetic()).any(|w| w.len() > 1);
    (!words).then_some(end.0)
}

// ------------------------------------------------------------ Markdown into blocks

enum Frame {
    Blocks(Vec<Block>),
    List(Option<u64>, Vec<Vec<Block>>),
}

struct Build<'s, 'a> {
    held: &'s [Held<'a>],
    frames: Vec<Frame>,
    /// Containers left out for being too deep.
    deeper: usize,
    line: Vec<Span>,
    bold: usize,
    italic: usize,
    strike: usize,
    /// The links and pictures it is in: where each goes, and the spans before it.
    links: Vec<(Option<String>, String, usize)>,
    rows: Vec<Vec<Vec<Span>>>,
}

impl Build<'_, '_> {
    fn add(&mut self, b: Block) {
        if let Some(Frame::Blocks(v)) = self.frames.iter_mut().rev().find(|f| matches!(f, Frame::Blocks(_))) {
            v.push(b);
        }
    }

    /// The line so far as a paragraph (a tight list's item has none of its own).
    fn flush(&mut self) {
        let mut spans = std::mem::take(&mut self.line);
        while spans.last().is_some_and(|s| s.k == Kind::Break) {
            spans.pop();
        }
        if !spans.is_empty() {
            self.add(Block::Para { spans });
        }
    }

    fn span(&mut self, k: Kind, text: &str) {
        // What follows a formula on a line of its own begins a line.
        let after = k == Kind::Text && self.line.last().is_some_and(|s| s.k == Kind::Display);
        let text = crate::meaning::printable(if after { text.trim_start() } else { text });
        let s = Span { k, text, bold: self.bold > 0, italic: self.italic > 0, strike: self.strike > 0, href: self.links.last().and_then(|l| l.0.clone()) };
        if k == Kind::Text {
            if s.text.is_empty() {
                return;
            }
            let own = self.line.len() > self.links.last().map_or(0, |l| l.2);
            if let Some(last) = self.line.last_mut().filter(|_| own)
                && last.k == Kind::Text
                && (last.bold, last.italic, last.strike, &last.href) == (s.bold, s.italic, s.strike, &s.href)
            {
                return last.text.push_str(&s.text);
            }
        }
        self.line.push(s);
    }

    fn lines(&mut self, text: &str) {
        for (i, l) in text.split('\n').enumerate() {
            if i > 0 {
                self.span(Kind::Break, "");
            }
            self.span(Kind::Text, l);
        }
    }

    /// Text with the held pieces in it, each as what it is.
    fn text(&mut self, t: &str) {
        let held = self.held;
        for (i, part) in t.split(OPEN).enumerate() {
            let (n, after) = if i == 0 { ("", part) } else { part.split_once(CLOSE).unwrap_or(("", part)) };
            if let Some(h) = n.parse::<usize>().ok().and_then(|n| held.get(n)) {
                match h.kind {
                    Kind::Text => self.lines(h.raw),
                    // In a link it is the link's text, and leads where the link does.
                    Kind::Cite if !self.links.is_empty() => self.span(Kind::Text, &format!("[{}]", h.text)),
                    k => self.span(k, h.text),
                }
            }
            self.lines(after);
        }
    }

    /// Text with the held pieces as the model wrote them: in code, in HTML, in an address.
    fn raw(&self, t: &str) -> String {
        let mut out = String::with_capacity(t.len());
        for (i, part) in t.split(OPEN).enumerate() {
            let (n, after) = if i == 0 { ("", part) } else { part.split_once(CLOSE).unwrap_or(("", part)) };
            out.push_str(n.parse::<usize>().ok().and_then(|n| self.held.get(n)).map_or("", |h| h.raw));
            out.push_str(after);
        }
        crate::meaning::printable(&out)
    }

    fn enter(&mut self, f: Frame) {
        self.flush();
        // A list that is in gets its items too.
        if self.deeper > 0 || self.frames.len() > DEEPEST * 2 && !matches!(self.frames.last(), Some(Frame::List(..))) { self.deeper += 1 } else { self.frames.push(f) }
    }

    fn leave(&mut self) {
        self.flush();
        if self.deeper > 0 {
            self.deeper -= 1;
            return;
        }
        let (Some(f), true) = (self.frames.pop(), !self.frames.is_empty()) else { return };
        match f {
            // A list's item, or a quote.
            Frame::Blocks(blocks) => match self.frames.last_mut() {
                Some(Frame::List(_, items)) => items.push(blocks),
                _ => self.add(Block::Quote { blocks }),
            },
            Frame::List(start, items) => self.add(Block::List { start, items }),
        }
    }
}

/// What was scanned as blocks. A link named at the answer's end (`[a]: https://…`) is found only
/// in its own block.
fn blocks(s: &Scan) -> Vec<Block> {
    let mut b = Build { held: &s.held, frames: vec![Frame::Blocks(vec![])], deeper: 0, line: vec![], bold: 0, italic: 0, strike: 0, links: vec![], rows: vec![] };
    let mut code: Option<(String, String)> = None;
    let opts = Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
    for (e, at) in Parser::new_ext(looked(&s.marked), opts).into_offset_iter() {
        match e {
            Event::Start(t) => match t {
                Tag::BlockQuote(_) | Tag::Item => b.enter(Frame::Blocks(vec![])),
                Tag::List(start) => b.enter(Frame::List(start, vec![])),
                Tag::CodeBlock(kind) => {
                    b.flush();
                    let lang = match kind {
                        CodeBlockKind::Fenced(l) => b.raw(l.split([' ', ',', '{']).next().unwrap_or_default()),
                        CodeBlockKind::Indented => String::new(),
                    };
                    code = Some((lang, String::new()));
                }
                Tag::Strong => b.bold += 1,
                Tag::Emphasis => b.italic += 1,
                Tag::Strikethrough => b.strike += 1,
                // A picture is never loaded: it is a link to it, named by its text.
                Tag::Link { dest_url, .. } | Tag::Image { dest_url, .. } => {
                    let to = b.raw(&dest_url);
                    // A model's answer opens web pages only, never the mail program.
                    let open = weblink::web_link(&to).map(|w| w.href).filter(|h| !h.starts_with("mailto:"));
                    b.links.push((open, to, b.line.len()));
                }
                Tag::Table(_) => b.flush(),
                Tag::TableHead | Tag::TableRow => b.rows.push(vec![]),
                Tag::Paragraph | Tag::Heading { .. } | Tag::HtmlBlock => b.flush(),
                _ => {}
            },
            Event::End(t) => match t {
                TagEnd::BlockQuote(_) | TagEnd::Item | TagEnd::List(_) => b.leave(),
                TagEnd::Paragraph | TagEnd::HtmlBlock => b.flush(),
                TagEnd::Heading(level) => {
                    let spans = std::mem::take(&mut b.line);
                    b.add(Block::Head { level: level as u8, spans });
                }
                TagEnd::CodeBlock => {
                    if let Some((lang, text)) = code.take() {
                        b.add(Block::Code { lang, text: text.strip_suffix('\n').unwrap_or(&text).to_string() });
                    }
                }
                TagEnd::Strong => b.bold = b.bold.saturating_sub(1),
                TagEnd::Emphasis => b.italic = b.italic.saturating_sub(1),
                TagEnd::Strikethrough => b.strike = b.strike.saturating_sub(1),
                TagEnd::Link | TagEnd::Image => {
                    if let Some((_, to, from)) = b.links.last().cloned() {
                        if b.line.len() == from {
                            b.span(Kind::Text, &to);
                        }
                        b.links.pop();
                    }
                }
                TagEnd::TableCell => {
                    let cell = std::mem::take(&mut b.line);
                    if let Some(r) = b.rows.last_mut() {
                        r.push(cell);
                    }
                }
                TagEnd::Table => {
                    let rows = std::mem::take(&mut b.rows);
                    b.add(Block::Table { rows });
                }
                _ => {}
            },
            Event::Text(t) => match &mut code {
                Some((_, text)) => text.push_str(&b.raw(&t)),
                // `&#xFDD0;` is no mark of ours: ours stand in the text as it was scanned.
                None if t.contains(OPEN) && !s.marked[at].contains(OPEN) => {}
                None => b.text(&t),
            },
            Event::Code(t) => {
                let t = b.raw(&t);
                b.span(Kind::Code, &t);
            }
            Event::Html(t) | Event::InlineHtml(t) => {
                if matches!(t.trim().to_ascii_lowercase().as_str(), "<br>" | "<br/>" | "<br />") {
                    b.span(Kind::Break, "");
                } else {
                    let t = b.raw(&t);
                    b.lines(&t);
                }
            }
            // As the model broke its lines: many write a list as plain lines.
            Event::SoftBreak | Event::HardBreak => b.span(Kind::Break, ""),
            Event::Rule => {
                b.flush();
                b.add(Block::Rule);
            }
            Event::TaskListMarker(done) => b.span(Kind::Text, if done { "☑ " } else { "☐ " }),
            _ => {}
        }
    }
    b.flush();
    match b.frames.swap_remove(0) {
        Frame::Blocks(v) => v,
        Frame::List(..) => vec![],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(text: &str) -> Span {
        Span { text: text.into(), ..Default::default() }
    }
    fn k(k: Kind, text: &str) -> Span {
        Span { k, text: text.into(), ..Default::default() }
    }
    fn para(spans: &[Span]) -> Block {
        Block::Para { spans: spans.to_vec() }
    }
    /// The spans of an answer that is one paragraph.
    fn line(text: &str) -> Vec<Span> {
        match &read(text)[..] {
            [Block::Para { spans }] => spans.clone(),
            b => panic!("{text}: {b:?}"),
        }
    }
    /// The answer as it stands after each piece.
    fn stream(text: &str, size: usize) -> Vec<Vec<Block>> {
        let (mut a, mut all, mut seen) = (Answer::default(), vec![], vec![]);
        let chars: Vec<char> = text.chars().collect();
        for p in chars.chunks(size) {
            if let Some(new) = a.push(&p.iter().collect::<String>()) {
                apply(&mut all, new);
            }
            seen.push(all.clone());
        }
        apply(&mut all, a.finish());
        seen.push(all);
        seen
    }

    const MIXED: &str = "# Fuel\n\nThe **burn** needs $m = 2^n$ tonnes [1][2].\nSee `a[1]`.\n\n1. First \\(x_1\\)\n\n2. Second:\n   ```rust\n   let x = \"$HOME\"; // [1]\n\n   let y = 1;\n   ```\n\n- one\n- two\n\n\\[\n\\sum_{i=1}^n\n= 3\n\\]\n\n| a | b |\n|---|---|\n| $|x|$ | [2] |\n\n> quoted\n\n$$ a_1 $$ and $5 to $10.\n\n---\n\n[1]: budget.txt\n";

    #[test]
    fn every_kind_of_block() {
        let b = read(MIXED);
        assert_eq!(b[0], Block::Head { level: 1, spans: vec![t("Fuel")] });
        assert_eq!(
            b[1],
            para(&[
                t("The "),
                Span { bold: true, ..t("burn") },
                t(" needs "),
                k(Kind::Math, "m = 2^n"),
                t(" tonnes "),
                k(Kind::Cite, "1"),
                k(Kind::Cite, "2"),
                t("."),
                k(Kind::Break, ""),
                t("See "),
                k(Kind::Code, "a[1]"),
                t("."),
            ])
        );
        let Block::List { start: Some(1), items } = &b[2] else { panic!("{:?}", b[2]) };
        assert_eq!(items[0], [para(&[t("First "), k(Kind::Math, "x_1")])]);
        assert_eq!(items[1][1], Block::Code { lang: "rust".into(), text: "let x = \"$HOME\"; // [1]\n\nlet y = 1;".into() });
        // A list after a list, a blank line between: read together, two lists all the same.
        assert!(matches!(&b[3], Block::List { start: None, items } if items.len() == 2), "{b:?}");
        assert_eq!(b[4], para(&[k(Kind::Display, "\\sum_{i=1}^n\n= 3")]));
        assert_eq!(b[5], Block::Table { rows: vec![vec![vec![t("a")], vec![t("b")]], vec![vec![k(Kind::Math, "|x|")], vec![k(Kind::Cite, "2")]]] });
        assert_eq!(b[6], Block::Quote { blocks: vec![para(&[t("quoted")])] });
        assert_eq!(b[7], para(&[k(Kind::Display, "a_1"), t("and $5 to $10.")]));
        assert_eq!(b[8], Block::Rule);
        // A list of sources at the end is no link definition: [1] stays a source.
        assert_eq!(b[9], para(&[k(Kind::Cite, "1"), t(": budget.txt")]));
        assert_eq!(b.len(), 10);
    }

    #[test]
    fn money_and_variables_are_no_formulas() {
        for s in ["$5 and $10", "$HOME/$USER", "$HOME and $PATH", "it costs $5, or 10$", "US$5 or A$6", "a $ b $ c", "$5-$10", "echo $$", "\\$x\\$ y", "from $5", "$5\nand 6$"] {
            assert!(line(s).iter().all(|x| matches!(x.k, Kind::Text | Kind::Break)), "{s}: {:?}", line(s));
        }
        for (s, tex) in [("$x$", "x"), ("$x, y$", "x, y"), ("($n$)", "n"), ("$5 \\times 3$.", "5 \\times 3"), ("$a\\$b$", "a\\$b"), ("\\(a * b * c\\)", "a * b * c")] {
            assert!(line(s).contains(&k(Kind::Math, tex)), "{s}: {:?}", line(s));
        }
    }

    #[test]
    fn a_source_number_in_code_or_a_formula_is_none() {
        let cites = |s: &str| line(s).iter().filter(|x| x.k == Kind::Cite).map(|x| x.text.clone()).collect::<Vec<_>>();
        assert!(cites("`v[1]` and ``a ` [2]`` and $x[3]$ and \\(y[4]\\)").is_empty());
        assert_eq!(cites("so [1], \\[2\\] and [3](https://example.org)"), ["1", "2", "3"]);
        // In a link, it is the link's text.
        let to = |text: &str| Span { href: Some("https://example.org/".into()), ..t(text) };
        assert_eq!(line("see [[1]](https://example.org)"), [t("see "), to("[1]")]);
        assert_eq!(line("[as \\[1\\] says](https://example.org)"), [to("as [1] says")]);
        assert_eq!(line("[[1]](javascript:x)"), [t("[1]")]);
        assert_eq!(read("```\n[1]\n```"), [Block::Code { lang: String::new(), text: "[1]".into() }]);
        assert_eq!(read("    $x$ [1]"), [Block::Code { lang: String::new(), text: "$x$ [1]".into() }]);
    }

    /// Whatever the model writes, a picture is a link at most, HTML is text, and a link goes
    /// where it says or nowhere.
    #[test]
    fn nothing_loads_and_links_follow_the_previews_rules() {
        let secret = "https://evil.example/?q=secret";
        for s in [format!("![x]({secret})"), format!("![x][r]\n\n[r]: {secret}"), format!("<img src=\"{secret}\" srcset=\"{secret} 2x\">"), format!("<svg><image href=\"{secret}\"/></svg>"), format!("<p style=\"background:url({secret})\">x</p>"), format!("<style>@import '{secret}';</style>")] {
            for b in read(&s) {
                let Block::Para { spans } = b else { panic!("{s}: {b:?}") };
                assert!(spans.iter().all(|x| matches!(x.k, Kind::Text | Kind::Break | Kind::Cite)), "{s}: {spans:?}");
            }
        }
        assert_eq!(line(&format!("![x]({secret})")), [Span { href: Some(secret.into()), ..t("x") }]);
        assert_eq!(line(&format!("![]({secret})")), [Span { href: Some(secret.into()), ..t(secret) }]);
        assert_eq!(line("<img src=x onerror=alert(1)>"), [t("<img src=x onerror=alert(1)>")]);
        for bad in ["javascript:alert(1)", "file:///etc/passwd", "https://bank.example@evil.example/", "data:text/html,x", "budget.txt", "mailto:a@example.org"] {
            assert_eq!(line(&format!("[a]({bad})")), [t("a")], "{bad}");
        }
    }

    /// Markdown's `&#27;` is an escape character only after the answer's own were taken out.
    #[test]
    fn no_control_character_comes_back_as_an_entity() {
        let b = format!("{:?}", read("a&#27;]52;c;eA==&#7;b &#x202e;c `x` [&#27;](https://example.org) &#xFDD0;0&#xFDD1;"));
        assert!(!b.contains("\\u{1b}") && !b.contains("\\u{7}") && !b.contains("202e"), "{b}");
        assert_eq!(line("\u{fdd0}0\u{fdd1} $x$"), [t("0 "), k(Kind::Math, "x")]);
    }

    #[test]
    fn the_links_of_an_answer_each_once() {
        let b = read("# [h](https://h.example)\n\n[a **b**](https://a.example) ![p](https://p.example/x.png)\n\n- > [c](https://c.example)\n- [a](https://a.example)\n\n| [t](https://t.example) |\n|---|\n| [x](javascript:x) `[y](https://y.example)` |\n");
        assert_eq!(links(&b), ["https://h.example/", "https://a.example/", "https://p.example/x.png", "https://c.example/", "https://t.example/"]);
    }

    #[test]
    fn pieces_end_as_the_whole() {
        for size in [1, 2, 3, 7, 50] {
            assert_eq!(stream(MIXED, size).pop().unwrap(), read(MIXED), "{size}");
        }
    }

    #[test]
    fn what_is_not_closed_yet_stays_calm() {
        for b in stream("So:\n\\[\na\n= b_1 * c_2 * d\n- e\n\\]\nend", 1).iter().rev().skip(1) {
            assert!(b.iter().all(|b| matches!(b, Block::Para { .. })), "{b:?}");
        }
        // A list under its line makes no heading of it on the way.
        assert!(stream("Two:\n- a\n- b", 1).iter().flatten().all(|b| !matches!(b, Block::Head { .. })));
        let code = stream("```sh\necho $HOME $x$ **b**\n```\n", 1);
        assert!(code.iter().flatten().all(|b| matches!(b, Block::Code { .. } | Block::Para { .. })));
        assert_eq!(code.last().unwrap()[..], [Block::Code { lang: "sh".into(), text: "echo $HOME $x$ **b**".into() }]);
        // Never closed: as it is written.
        assert_eq!(line("a \\( b"), [t("a ( b")]);
    }

    /// The text read for the pieces of an answer grows with the answer, not with its square.
    #[test]
    fn a_piece_costs_its_paragraph() {
        let work = |text: &str| {
            let (mut a, mut read) = (Answer::default(), 0);
            for p in text.as_bytes().chunks(4) {
                let before = a.tail.len();
                if a.push(std::str::from_utf8(p).unwrap()).is_some() {
                    read += before + p.len();
                }
            }
            read
        };
        let many = "A line of text with $x^2$ in it [1].\n\n";
        assert!(work(&many.repeat(800)) <= 9 * work(&many.repeat(100)));
        // One code block without end: 8 times the text is at most 9 times the work, once past
        // the size from where it is read again only as it grows.
        let one = |n| "```\n".to_string() + &"let x = 1;\n".repeat(n);
        let (small, large) = (work(&one(3_000)), work(&one(24_000)));
        assert!(large <= 9 * small, "{small} {large}");
        // Nor is the text looked through again for each blank line of it.
        let blank = |n| "\n".repeat(n);
        let after = |n| format!("- a\n{}", blank(n));
        let looks = |text: String| {
            LOOKED.set(0);
            read(&text);
            LOOKED.get()
        };
        for (small, large) in [(blank(4_000), blank(32_000)), (after(4_000), after(32_000)), (many.repeat(100), many.repeat(800))] {
            let (small, large) = (looks(small), looks(large));
            assert!(small > 0 && large <= 9 * small, "{small} {large}");
        }
    }

    #[test]
    fn deep_and_hostile_marks_end() {
        for s in [">".repeat(50_000), "- ".repeat(20_000), "[".repeat(50_000), "\\(".repeat(50_000), "$".repeat(50_001), "`a``b```c".repeat(5_000), "*a_".repeat(20_000)] {
            let b = read(&s);
            assert!(serde_json::to_string(&b).is_ok());
        }
        let deep = (0..40).map(|i| format!("{}- {i}\n", "  ".repeat(i))).collect::<String>();
        let shown = format!("{:?}", read(&deep));
        assert!((0..40).all(|i| shown.contains(&format!("\"{i}"))), "{shown}");
    }
}
