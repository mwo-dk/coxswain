//! A web page or a book's chapter as lines of styled text, for the preview blocks: headings,
//! paragraphs, lists, quotes, tables, code and links, each a [`Role`]. The terminal app draws a
//! rendered document so, and the desktop app a book's chapter.
//!
//! Read by a scanner that builds no tree, as `extract::book` reads pages: real pages leave tags
//! open and attributes unquoted, and nothing in a scanner can nest without end. Scripts, styles
//! and templates are left out; nothing a page names (a picture, a style sheet) is read.

use super::Role;

/// The most lines made of one page.
pub const MOST_LINES: usize = 200_000;
/// The most bytes of text made of one page.
pub const MOST_TEXT: usize = 16 << 20;

/// A run of text in one role; a link with its target.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Run {
    pub text: String,
    pub role: Role,
    pub link: Option<String>,
}

/// A line of runs.
pub type Line = Vec<Run>;

/// Elements that end the line they are in and start a new one.
const BLOCKS: &[&str] = &[
    "p", "div", "br", "li", "tr", "h1", "h2", "h3", "h4", "h5", "h6", "pre", "blockquote", "ul", "ol", "table", "dl", "dt", "dd",
    "section", "article", "header", "footer", "aside", "nav", "figure", "figcaption", "hr", "main", "address", "details", "summary",
    "caption", "thead", "tbody", "tfoot", "form", "fieldset", "legend", "center",
];
/// Elements whose inside is no text of the page.
const LEFT_OUT: &[&str] = &["script", "style", "template", "head", "title", "noscript", "svg", "math", "iframe", "object"];

/// The lines of `html`.
pub fn lines(html: &str) -> Vec<Line> {
    lines_counted(html, &mut 0)
}

/// `lines`, with the bytes the look for end tags went through added to `scanned`.
fn lines_counted(html: &str, scanned: &mut u64) -> Vec<Line> {
    let mut w = Writer::default();
    let mut rest = html;
    // Where each end looked for is next, from where it was looked for (none: nowhere after it):
    // looked for again only once the page has gone past it, so the page is gone through once
    // for each kind of end, however many elements never end (#1441).
    let mut ends: std::collections::HashMap<String, Option<usize>> = std::collections::HashMap::new();
    let mut next = |needle: String, from: usize, scanned: &mut u64| -> Option<usize> {
        match ends.get(&needle) {
            Some(None) => return None,
            Some(Some(at)) if *at >= from => return Some(*at),
            _ => {}
        }
        let at = find_ci(&html[from..], &needle).map(|a| a + from);
        *scanned += (at.map_or(html.len(), |a| a + needle.len()) - from) as u64;
        ends.insert(needle, at);
        at
    };
    while !rest.is_empty() && !w.full() {
        let Some(lt) = rest.find('<') else {
            w.text(rest);
            break;
        };
        w.text(&rest[..lt]);
        rest = &rest[lt..];
        if let Some(r) = rest.strip_prefix("<!--") {
            rest = r.find("-->").map_or("", |e| &r[e + 3..]);
            continue;
        }
        let end = tag_end(rest);
        // The `>` only when the tag has one: an unended tag runs to the end of the page.
        let tag = rest[1..end].strip_suffix('>').unwrap_or(&rest[1..end]);
        rest = &rest[end..];
        let (closing, name, attrs) = parse(tag);
        if name.is_empty() {
            continue;
        }
        if !closing && LEFT_OUT.contains(&name.as_str()) && !tag.ends_with('/') {
            // Its inside, to its own end tag; a head's also to the body, whose start ends it
            // when `</head>` is left out, as it may be. No end at all: only the tag is left
            // out, never the rest of the page.
            let from = html.len() - rest.len();
            let close = next(format!("</{name}"), from, scanned);
            let body = if name == "head" { next("<body".into(), from, scanned) } else { None };
            match (close, body) {
                (Some(c), Some(b)) if b < c => rest = &html[b..],
                (Some(c), _) => {
                    let after = &html[c..];
                    rest = &after[after.find('>').map_or(after.len(), |e| e + 1)..];
                }
                (None, Some(b)) => rest = &html[b..],
                (None, None) => {}
            }
            continue;
        }
        w.tag(closing, &name, attrs);
    }
    w.end()
}

/// Where a tag that starts `s` (at a `<`) ends: after its `>`, quotes inside it skipped.
fn tag_end(s: &str) -> usize {
    let mut quote = None;
    for (i, c) in s.char_indices().skip(1) {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (None, '"' | '\'') => quote = Some(c),
            (None, '>') => return i + 1,
            _ => {}
        }
    }
    s.len()
}

/// A tag's inside: whether it closes, its name in small letters, and its attributes.
fn parse(tag: &str) -> (bool, String, &str) {
    let (closing, tag) = match tag.strip_prefix('/') {
        Some(t) => (true, t),
        None => (false, tag),
    };
    let end = tag.find(|c: char| c.is_whitespace() || c == '/').unwrap_or(tag.len());
    let name = &tag[..end];
    if !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == ':') {
        return (closing, String::new(), "");
    }
    (closing, name.to_ascii_lowercase(), &tag[end..])
}

fn find_ci(hay: &str, needle: &str) -> Option<usize> {
    let n = needle.len();
    (0..=hay.len().saturating_sub(n)).find(|&i| hay.is_char_boundary(i) && hay.is_char_boundary(i + n) && hay[i..i + n].eq_ignore_ascii_case(needle))
}

/// The value of attribute `name` in `attrs`, its entities read.
fn attr(attrs: &str, name: &str) -> Option<String> {
    let mut rest = attrs;
    loop {
        rest = rest.trim_start_matches(|c: char| c.is_whitespace() || c == '/');
        if rest.is_empty() {
            return None;
        }
        let end = rest.find(|c: char| c == '=' || c.is_whitespace()).unwrap_or(rest.len());
        let key = &rest[..end];
        rest = rest[end..].trim_start();
        let value = if let Some(r) = rest.strip_prefix('=') {
            let r = r.trim_start();
            let (v, after) = match r.chars().next() {
                Some(q @ ('"' | '\'')) => {
                    let close = r[1..].find(q).map_or(r.len(), |e| e + 1);
                    (&r[1..close], r.get(close + 1..).unwrap_or(""))
                }
                _ => {
                    let e = r.find(char::is_whitespace).unwrap_or(r.len());
                    (&r[..e], &r[e..])
                }
            };
            rest = after;
            v
        } else {
            ""
        };
        if key.eq_ignore_ascii_case(name) {
            return Some(entities(value));
        }
    }
}

/// Text with its character references read: the common names and every number.
pub fn entities(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        // Bytes, not a slice: the twelfth byte may be inside a letter.
        let semi = rest.as_bytes()[..rest.len().min(12)].iter().position(|&b| b == b';');
        let named = semi.and_then(|e| {
            let name = &rest[1..e];
            let c = match name {
                "amp" => '&',
                "lt" => '<',
                "gt" => '>',
                "quot" => '"',
                "apos" => '\'',
                "nbsp" => '\u{a0}',
                "shy" => '\u{ad}',
                "ndash" => '–',
                "mdash" => '—',
                "hellip" => '…',
                "lsquo" => '‘',
                "rsquo" => '’',
                "ldquo" => '“',
                "rdquo" => '”',
                "laquo" => '«',
                "raquo" => '»',
                "copy" => '©',
                "reg" => '®',
                "trade" => '™',
                "deg" => '°',
                "times" => '×',
                "middot" => '·',
                "bull" => '•',
                "euro" => '€',
                "pound" => '£',
                "eacute" => 'é',
                "egrave" => 'è',
                "aacute" => 'á',
                "agrave" => 'à',
                "auml" => 'ä',
                "ouml" => 'ö',
                "uuml" => 'ü',
                "Auml" => 'Ä',
                "Ouml" => 'Ö',
                "Uuml" => 'Ü',
                "szlig" => 'ß',
                "aring" => 'å',
                "Aring" => 'Å',
                "aelig" => 'æ',
                "AElig" => 'Æ',
                "oslash" => 'ø',
                "Oslash" => 'Ø',
                "ccedil" => 'ç',
                "ntilde" => 'ñ',
                n if n.starts_with("#x") || n.starts_with("#X") => u32::from_str_radix(&n[2..], 16).ok().and_then(char::from_u32)?,
                n if n.starts_with('#') => n[1..].parse().ok().and_then(char::from_u32)?,
                _ => return None,
            };
            Some((c, e + 1))
        });
        match named {
            Some((c, len)) => {
                out.push(c);
                rest = &rest[len..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

#[derive(Default)]
struct Writer {
    lines: Vec<Line>,
    line: Line,
    bytes: usize,
    /// Open inline styles, innermost last.
    roles: Vec<(String, Role)>,
    link: Option<String>,
    /// Inside `<pre>`: whitespace kept, a line a line.
    pre: usize,
    /// Open lists: their kind and the next number of an ordered one.
    lists: Vec<Option<u64>>,
    quote: usize,
    /// The cell of a table row the next text is in.
    cell: usize,
    /// A space is owed before the next word.
    space: bool,
    heading: bool,
}

impl Writer {
    fn full(&self) -> bool {
        self.lines.len() >= MOST_LINES || self.bytes >= MOST_TEXT
    }

    fn role(&self) -> Role {
        if self.heading {
            return Role::Heading;
        }
        if self.link.is_some() {
            return Role::Link;
        }
        self.roles.last().map_or(if self.pre > 0 { Role::Code } else { Role::Plain }, |r| r.1)
    }

    fn push(&mut self, text: &str) {
        if text.is_empty() || self.full() {
            return;
        }
        self.bytes += text.len();
        let (role, link) = (self.role(), self.link.clone());
        match self.line.last_mut() {
            Some(r) if r.role == role && r.link == link => r.text.push_str(text),
            _ => {
                // A link's target is copied into each run of it: counted too, and the run itself,
                // so `<b>a</b>a` over and over makes no more runs than its bytes allow (#1823).
                self.bytes += link.as_ref().map_or(0, String::len) + std::mem::size_of::<Run>();
                self.line.push(Run { text: text.to_string(), role, link });
            }
        }
    }

    /// The start of a line: a quote's bar and a list's indent.
    fn indent(&mut self) {
        if !self.line.is_empty() {
            return;
        }
        let lead = format!("{}{}", "│ ".repeat(self.quote), "  ".repeat(self.lists.len().saturating_sub(1)));
        if !lead.is_empty() {
            self.bytes += lead.len() + std::mem::size_of::<Run>();
            self.line.push(Run { text: lead, role: Role::Dim, link: None });
        }
    }

    fn text(&mut self, raw: &str) {
        if raw.is_empty() {
            return;
        }
        let text = entities(raw);
        if self.pre > 0 {
            let mut first = true;
            for part in text.split('\n') {
                if !first {
                    self.newline(true);
                }
                first = false;
                self.indent();
                self.push(&part.replace('\t', "    "));
            }
            return;
        }
        for (i, word) in text.split(|c: char| c.is_whitespace() && c != '\u{a0}').enumerate() {
            if i > 0 {
                self.space = true;
            }
            if word.is_empty() {
                continue;
            }
            let has_text = self.line.iter().any(|r| r.role != Role::Dim || r.text.trim() != "");
            self.indent();
            if self.space && has_text {
                // A plain space between words: a bold word or a link starts and ends at its word.
                match self.line.last_mut() {
                    Some(r) if r.role == Role::Plain && r.link.is_none() => r.text.push(' '),
                    _ => self.line.push(Run { text: " ".into(), role: Role::Plain, link: None }),
                }
                self.bytes += 1;
            }
            self.space = false;
            self.push(word);
        }
    }

    /// Ends the line; `keep` keeps an empty one (a blank line in `<pre>`).
    fn newline(&mut self, keep: bool) {
        self.space = false;
        self.cell = 0;
        if self.line.is_empty() && !keep {
            return;
        }
        let line = std::mem::take(&mut self.line);
        if !self.full() {
            self.lines.push(line);
        }
    }

    /// A blank line between blocks, never two.
    fn gap(&mut self) {
        self.newline(false);
        if self.lines.last().is_some_and(|l| !l.is_empty()) {
            self.lines.push(vec![]);
        }
    }

    fn tag(&mut self, closing: bool, name: &str, attrs: &str) {
        let inline = |r: Role| Some(r);
        let style = match name {
            "b" | "strong" => inline(Role::Strong),
            "i" | "em" | "cite" | "dfn" | "var" => inline(Role::Emphasis),
            "code" | "tt" | "kbd" | "samp" => inline(Role::Code),
            "del" | "s" | "strike" => inline(Role::Removed),
            "ins" => inline(Role::Added),
            "mark" => inline(Role::Match),
            _ => None,
        };
        if let Some(role) = style {
            if closing {
                if let Some(at) = self.roles.iter().rposition(|(n, _)| n == name) {
                    self.roles.truncate(at);
                }
            } else if self.roles.len() < 64 {
                self.roles.push((name.to_string(), role));
            }
            return;
        }
        match (name, closing) {
            ("a", false) => self.link = attr(attrs, "href").filter(|h| !h.is_empty() && h.len() <= 2048),
            ("a", true) => self.link = None,
            ("img", false) => {
                if let Some(alt) = attr(attrs, "alt").filter(|a| !a.trim().is_empty()) {
                    self.indent();
                    let link = self.link.take();
                    self.roles.push((String::new(), Role::Dim));
                    self.push(&format!("[{}]", alt.trim()));
                    self.roles.pop();
                    self.link = link;
                }
            }
            ("h1" | "h2" | "h3" | "h4" | "h5" | "h6", false) => {
                self.gap();
                self.heading = true;
                let level = name[1..].parse::<usize>().unwrap_or(1);
                if level > 1 {
                    self.push(&format!("{} ", "#".repeat(level)));
                }
            }
            ("h1" | "h2" | "h3" | "h4" | "h5" | "h6", true) => {
                self.heading = false;
                self.gap();
            }
            ("pre", false) => {
                self.gap();
                self.pre += 1;
            }
            ("pre", true) => {
                self.pre = self.pre.saturating_sub(1);
                self.gap();
            }
            ("ul", false) if self.lists.len() < 32 => {
                self.newline(false);
                self.lists.push(None);
            }
            ("ol", false) if self.lists.len() < 32 => {
                self.newline(false);
                let start = attr(attrs, "start").and_then(|s| s.trim().parse().ok()).unwrap_or(1);
                self.lists.push(Some(start));
            }
            ("ul" | "ol", true) => {
                self.lists.pop();
                if self.lists.is_empty() {
                    self.gap();
                } else {
                    self.newline(false);
                }
            }
            ("li", false) => {
                self.newline(false);
                self.indent();
                let mark = match self.lists.last_mut() {
                    Some(Some(n)) => {
                        let at = *n;
                        *n = n.saturating_add(1);
                        format!("{at}. ")
                    }
                    _ => "• ".to_string(),
                };
                self.roles.push((String::new(), Role::Dim));
                self.push(&mark);
                self.roles.pop();
            }
            ("blockquote", false) => {
                self.gap();
                // Deeper quotes draw no more bars: a page cannot make every line long.
                if self.quote < 16 {
                    self.quote += 1;
                }
            }
            ("blockquote", true) => {
                self.quote = self.quote.saturating_sub(1);
                self.gap();
            }
            ("td" | "th", false) => {
                if self.cell > 0 {
                    self.roles.push((String::new(), Role::Dim));
                    self.push(" │ ");
                    self.roles.pop();
                } else {
                    self.indent();
                }
                self.cell += 1;
                self.space = false;
                if name == "th" {
                    self.roles.push(("th".into(), Role::Strong));
                }
            }
            ("th", true) => {
                if let Some(at) = self.roles.iter().rposition(|(n, _)| n == "th") {
                    self.roles.truncate(at);
                }
            }
            ("td", true) => {}
            ("hr", false) => {
                self.newline(false);
                self.roles.push((String::new(), Role::Dim));
                self.push("────────");
                self.roles.pop();
                self.newline(false);
            }
            ("p" | "div" | "table" | "section" | "article" | "figure" | "dl", _) => self.gap(),
            (n, _) if BLOCKS.contains(&n) => self.newline(false),
            _ => {}
        }
    }

    fn end(mut self) -> Vec<Line> {
        self.newline(false);
        while self.lines.last().is_some_and(|l| l.is_empty()) {
            self.lines.pop();
        }
        self.lines
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain(l: &Line) -> String {
        l.iter().map(|r| r.text.as_str()).collect()
    }

    #[test]
    fn headings_lists_tables_links_and_code() {
        let html = r#"<html><head><title>x</title><style>p{}</style></head><body>
            <h1>Launch &amp; return</h1><p>The <b>first</b> stage, <a href="https://example.org/a?b=1&amp;c">see</a>.</p>
            <ul><li>one</li><li>two<ol start=3><li>three</ol></li></ul>
            <table><tr><th>Stage</th><th>Fuel</th></tr><tr><td>1</td><td>LOX</td></tr></table>
            <pre>a  b
  c</pre><script>alert(1)</script><!-- gone --><img src=x alt="A rocket"></body></html>"#;
        let l = lines(html);
        let text: Vec<String> = l.iter().map(plain).collect();
        assert_eq!(text[0], "Launch & return");
        assert_eq!(l[0][0].role, Role::Heading);
        assert_eq!(text[2], "The first stage, see.");
        let link = l[2].iter().find(|r| r.role == Role::Link).unwrap();
        assert_eq!(link.link.as_deref(), Some("https://example.org/a?b=1&c"));
        assert!(l[2].iter().any(|r| r.role == Role::Strong && r.text == "first"));
        assert!(text.contains(&"• one".to_string()) && text.contains(&"• two".to_string()));
        assert!(text.contains(&"  3. three".to_string()), "{text:?}");
        assert!(text.contains(&"Stage │ Fuel".to_string()) && text.contains(&"1 │ LOX".to_string()), "{text:?}");
        assert!(text.contains(&"a  b".to_string()) && text.contains(&"  c".to_string()), "{text:?}");
        assert!(!text.iter().any(|t| t.contains("alert") || t.contains("gone") || t.contains("p{}")));
        assert_eq!(text.last().unwrap(), "[A rocket]");
    }

    /// A head without `</head>` ends at the body, as it may (#1441); one with neither shows its page.
    #[test]
    fn a_head_left_open_ends_at_the_body() {
        let text = |h: &str| lines(h).iter().map(plain).collect::<Vec<_>>();
        assert_eq!(text("<html><head><title>T</title><body><p>Launch</p></body></html>"), ["Launch"]);
        assert_eq!(text("<HEAD><style>p{}</style></head><body><p>Launch</p>"), ["Launch"]);
        assert_eq!(text("<head><meta charset=utf-8><p>Launch</p>"), ["Launch"]);
        assert_eq!(text("<head><title>T</title><p>Launch</p>"), ["Launch"]);
        assert_eq!(text("<svg><p>Launch</p>"), ["Launch"]);
        // Many elements that never end, or end only far away: the page is gone through once for
        // each kind of end, so 8 times the openers cost 8 times the scan (not 64 times).
        for opener in ["<svg>", "<script>", "<head>", "<head><body>"] {
            let page = |n: usize| format!("{}<p>Launch</p></head>", opener.repeat(n));
            let scanned = |n: usize| {
                let mut s = 0;
                lines_counted(&page(n), &mut s);
                s
            };
            let (one, eight) = (scanned(2_000), scanned(16_000));
            assert!(eight <= 9 * one, "{opener}: {one} bytes for n, {eight} for 8n");
        }
    }

    #[test]
    fn broken_pages_end() {
        assert!(lines("<p>open <b>bold <i>and <a href='x").iter().all(|l| !l.is_empty()));
        // An element left out that never ends leaves out its tag, not the rest of the page.
        assert_eq!(lines("<script>never closed").iter().map(plain).collect::<Vec<_>>(), ["never closed"]);
        assert_eq!(entities("&#x263A; &#9731; &bogus; & &lt;"), "☺ ☃ &bogus; & <");
        // A reference before letters of several bytes, and a tag cut off in one.
        assert!(lines("<p>R&amp;日本語のテキスト R&日本語のテキスト</p>")[0].iter().any(|r| r.text.contains("R&日本")));
        assert_eq!(lines("<p>x</p><aé").len(), 1);
        assert_eq!(lines("<p>x</p><a href=\"é").len(), 1);
        // Quotes as deep as a page likes: the bars stop at 16, and the text is counted.
        let deep = format!("{}{}", "<blockquote>".repeat(10_000), "<p>x</p>".repeat(10_000));
        let l = lines(&deep);
        assert!(l.iter().map(|l| l.iter().map(|r| r.text.len()).sum::<usize>()).max().unwrap() < 100);
        // A run costs its bytes and its own size: bold and plain in turn make no more runs than
        // the most allows (#1823). Counted, not timed.
        let runs = MOST_TEXT / std::mem::size_of::<Run>();
        let page = format!("<p>{}</p>", "<b>a</b>a".repeat(runs));
        let made: usize = lines(&page).iter().map(Vec::len).sum();
        assert!(made <= runs + 1, "{made} runs, at most {runs}");
        let many = "<p>x</p>".repeat(MOST_LINES + 10);
        assert!(lines(&many).len() <= MOST_LINES * 2);
    }
}
