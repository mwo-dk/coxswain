//! The full guide, built in, in both apps (F1, F9 → *Full guide*, and *Read more* in F1 →
//! Features): README.md and every page under `docs/`, packed by `build.rs` from the same commit,
//! so the guide shown is the one of this version. Offline: links between its pages stay in the
//! app; a link anywhere else (GitHub, another site) is an address the app opens in the browser
//! only when it is clicked. English only, and labelled so. Pictures are not built in (some 60 MB):
//! each is a link to its file on GitHub.

use std::sync::OnceLock;

use serde::Serialize;

use crate::features::fold;

/// Where a link that leaves the guide goes: the file on GitHub, as it was in this version.
pub const GITHUB: &str = concat!("https://github.com/mwo-dk/coxswain/blob/v", env!("CARGO_PKG_VERSION"), "/");

/// The guide's index, its first page.
pub const INDEX: &str = "docs/README.md";

static PACKED: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/manual.deflate"));

/// Every page: its path from the repository's root (`docs/search/find-file.md`) and its text.
fn pages() -> &'static [(String, String)] {
    static PAGES: OnceLock<Vec<(String, String)>> = OnceLock::new();
    PAGES.get_or_init(|| {
        let raw = miniz_oxide::inflate::decompress_to_vec(PACKED).unwrap_or_default();
        let mut parts = raw.split(|&b| b == 0).map(|p| String::from_utf8_lossy(p).into_owned());
        let mut out = vec![];
        while let (Some(path), Some(text)) = (parts.next(), parts.next()) {
            out.push((path, text));
        }
        out
    })
}

/// The guide is in this build. A crate from crates.io has no `docs/` to build it from: there
/// the apps open the guide on GitHub.
pub fn built() -> bool {
    !pages().is_empty()
}

/// The text of the page `path`.
pub fn text(path: &str) -> Option<&'static str> {
    pages().iter().find(|(p, _)| p == path).map(|(_, t)| t.as_str())
}

/// The page's title: its first `# ` heading, else its file name.
pub fn title(path: &str) -> String {
    text(path)
        .and_then(|t| prose(t).find_map(|(_, l)| l.strip_prefix("# ")).map(|h| plain(h).trim().to_string()))
        .unwrap_or_else(|| path.rsplit('/').next().unwrap_or(path).to_string())
}

/// A page of the guide, as the contents list it.
#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct Page {
    pub path: String,
    pub title: String,
}

/// The pages in reading order: the index, the pages in the order it links them (each area's
/// index before its pages), then any the index does not link, and the README.
pub fn contents() -> &'static [Page] {
    static CONTENTS: OnceLock<Vec<Page>> = OnceLock::new();
    CONTENTS.get_or_init(|| {
        let mut order: Vec<String> = vec![];
        let add = |p: String, order: &mut Vec<String>| {
            if text(&p).is_some() && !order.contains(&p) {
                order.push(p);
            }
        };
        add(INDEX.to_string(), &mut order);
        for href in links(text(INDEX).unwrap_or_default()) {
            if let Some(Link::Page { path, .. }) = follow(INDEX, &href).filter(|l| !matches!(l, Link::Page { path, .. } if path == "README.md")) {
                // An area's index before its first page.
                if let Some((dir, _)) = path.rsplit_once('/') {
                    add(format!("{dir}/README.md"), &mut order);
                }
                add(path, &mut order);
            }
        }
        let mut rest: Vec<String> = pages().iter().map(|(p, _)| p.clone()).filter(|p| p != "README.md").collect();
        rest.sort();
        for p in rest.into_iter().chain(["README.md".to_string()]) {
            add(p, &mut order);
        }
        order.into_iter().map(|path| Page { title: title(&path), path }).collect()
    })
}

/// The page of the feature `id` (F1 → Features → *Read more*).
pub fn feature(id: &str) -> Option<String> {
    let page = format!("docs/{}", crate::features::find(id)?.docs);
    text(&page).map(|_| page)
}

/// The lines of `text` outside fenced code, with their numbers (from 0).
fn prose(text: &str) -> impl Iterator<Item = (usize, &str)> {
    let mut fenced = false;
    text.lines().enumerate().filter(move |(_, l)| {
        let t = l.trim_start();
        if t.starts_with("```") || t.starts_with("~~~") {
            fenced = !fenced;
            return false;
        }
        !fenced
    })
}

/// A heading's text without its links' targets and pictures' addresses: `[a](b)` is `a`.
fn plain(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(i) = rest.find("](") {
        let close = rest[i..].find(')').map(|j| i + j);
        let Some(close) = close else { break };
        let open = rest[..i].rfind('[').unwrap_or(i);
        let bang = open > 0 && rest[..open].ends_with('!');
        out.push_str(&rest[..open - bang as usize]);
        out.push_str(&rest[open + 1..i]);
        rest = &rest[close + 1..];
    }
    out.push_str(rest);
    out
}

/// GitHub's anchor for a heading's text (github-slugger), as `tools/docs-check.py` makes it.
pub fn slug(heading: &str) -> String {
    let t = plain(heading);
    // HTML tags go, but not in code, where `<name>` is text.
    let mut no_tags = String::new();
    for (i, part) in t.split('`').filter(|p| !p.is_empty()).enumerate() {
        let in_code = t.starts_with('`') == (i % 2 == 0);
        if in_code {
            no_tags.push_str(part);
        } else {
            let mut tag = false;
            for c in part.chars() {
                match c {
                    '<' => tag = true,
                    '>' if tag => tag = false,
                    _ if !tag => no_tags.push(c),
                    _ => {}
                }
            }
        }
    }
    no_tags
        .to_lowercase()
        .chars()
        .filter(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | ' '))
        .map(|c| if c == ' ' { '-' } else { c })
        .collect()
}

/// A heading of a page: its line (from 0), level (1 for `#`) and anchor.
#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct Heading {
    pub line: usize,
    pub level: u8,
    pub anchor: String,
}

/// The page's headings in order, each with GitHub's anchor (a repeated one `-1`, `-2` …).
pub fn headings(path: &str) -> Vec<Heading> {
    let mut seen = std::collections::HashMap::<String, usize>::new();
    prose(text(path).unwrap_or_default())
        .filter_map(|(line, l)| {
            let level = l.bytes().take_while(|&b| b == b'#').count();
            let rest = l[level..].strip_prefix(' ')?;
            (1..=6).contains(&level).then_some(())?;
            let s = slug(rest.trim().trim_end_matches('#').trim());
            let n = seen.entry(s.clone()).or_default();
            let anchor = if *n == 0 { s.clone() } else { format!("{s}-{n}") };
            *n += 1;
            Some(Heading { line, level: level as u8, anchor })
        })
        .collect()
}

/// The line `anchor` is on in `path` (a heading's, or an `id="…"` / `<a name="…">`); 0 when it
/// has none.
pub fn line_of(path: &str, anchor: &str) -> usize {
    if anchor.is_empty() {
        return 0;
    }
    if let Some(h) = headings(path).into_iter().find(|h| h.anchor == anchor) {
        return h.line;
    }
    let (a, b) = (format!("id=\"{anchor}\""), format!("name=\"{anchor}\""));
    text(path).unwrap_or_default().lines().position(|l| l.contains(&a) || l.contains(&b)).unwrap_or(0)
}

/// Where a link goes from a page of the guide.
#[derive(Clone, Debug, Serialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Link {
    /// Another page (or this one) at `anchor` ("" for its top).
    Page { path: String, anchor: String },
    /// An address for the browser, opened only on a click.
    Web { url: String },
}

/// Where `href` on the page `from` goes: a page of the guide, or an address for the browser (a
/// file of the repository that is not in the guide, a picture, another site). None for any
/// other kind of link (`mailto:`, `file:`, `javascript:`).
pub fn follow(from: &str, href: &str) -> Option<Link> {
    let href = href.trim();
    if href.starts_with("https://") || href.starts_with("http://") {
        return Some(Link::Web { url: href.to_string() });
    }
    if href.contains(':') && !href.starts_with('#') {
        return None;
    }
    let (target, anchor) = href.split_once('#').unwrap_or((href, ""));
    if target.is_empty() {
        return Some(Link::Page { path: from.to_string(), anchor: anchor.to_string() });
    }
    let mut parts: Vec<&str> = if target.starts_with('/') { vec![] } else { from.split('/').collect() };
    if !target.starts_with('/') {
        parts.pop();
    }
    for p in target.split('/') {
        match p {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            p => parts.push(p),
        }
    }
    let path = parts.join("/");
    let index = format!("{path}/README.md");
    for p in [&path, &index] {
        if text(p).is_some() {
            return Some(Link::Page { path: p.clone(), anchor: anchor.to_string() });
        }
    }
    let at = if anchor.is_empty() { String::new() } else { format!("#{anchor}") };
    Some(Link::Web { url: format!("{GITHUB}{path}{at}") })
}

/// The link targets of a Markdown text, in order: `[text](target)`.
fn links(text: &str) -> Vec<String> {
    let mut out = vec![];
    for (_, l) in prose(text) {
        let mut rest = l;
        while let Some(i) = rest.find("](") {
            let tail = &rest[i + 2..];
            let Some(j) = tail.find(')') else { break };
            out.push(tail[..j].split_whitespace().next().unwrap_or_default().to_string());
            rest = &tail[j..];
        }
    }
    out
}

/// A line of the guide that holds what was searched for.
#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct Hit {
    pub path: String,
    /// The page's title.
    pub title: String,
    /// Its line (from 0), and the anchor of the heading it is under ("" above the first).
    pub line: usize,
    pub anchor: String,
    /// The line itself, without Markdown's marks and cut to a readable length.
    pub text: String,
}

/// At most this many hits: more says only that the words are too common.
pub const MOST_HITS: usize = 200;

/// The lines of the guide that hold every word of `query` (case and accents aside), in reading
/// order.
pub fn search(query: &str) -> Vec<Hit> {
    /// Every line of the guide once: its page, number, text folded, text, and the anchor of
    /// the heading it is under. Made on the first search, so a keystroke only compares.
    struct Line {
        page: usize,
        n: usize,
        folded: String,
        text: &'static str,
        anchor: String,
    }
    static LINES: OnceLock<Vec<Line>> = OnceLock::new();
    let words: Vec<String> = fold(query).split_whitespace().map(String::from).collect();
    if words.is_empty() {
        return vec![];
    }
    let lines = LINES.get_or_init(|| {
        let mut out = vec![];
        for (page, p) in contents().iter().enumerate() {
            let heads = headings(&p.path);
            for (n, text) in self::text(&p.path).unwrap_or_default().lines().enumerate() {
                let anchor = heads.iter().take_while(|h| h.line <= n).last().map(|h| h.anchor.clone()).unwrap_or_default();
                out.push(Line { page, n, folded: fold(text), text, anchor });
            }
        }
        out
    });
    let mut out = vec![];
    for l in lines {
        if !words.iter().all(|w| l.folded.contains(w.as_str())) {
            continue;
        }
        let page = &contents()[l.page];
        out.push(Hit { path: page.path.clone(), title: page.title.clone(), line: l.n, anchor: l.anchor.clone(), text: shown(l.text) });
        if out.len() == MOST_HITS {
            break;
        }
    }
    out
}

/// A line as a hit shows it: links as their text, no emphasis or heading marks, at most 160
/// characters.
fn shown(line: &str) -> String {
    let s = plain(line.trim().trim_start_matches(['#', '>', '-', '*', '|', ' ']));
    let s: String = s.chars().filter(|c| !matches!(c, '*' | '`')).collect();
    let s = s.trim();
    match s.char_indices().nth(160) {
        Some((i, _)) => format!("{}…", &s[..i]),
        None => s.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The build packed this commit's docs: every page under `docs/` and the README, with the
    /// same text; nothing else. So the guide cannot fall out of step with the docs.
    #[test]
    fn the_guide_is_this_commits_docs() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        fn walk(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
            for e in std::fs::read_dir(dir).unwrap() {
                let p = e.unwrap().path();
                if p.is_dir() {
                    walk(&p, out);
                } else if p.extension().is_some_and(|x| x == "md") {
                    out.push(p);
                }
            }
        }
        let mut files = vec![root.join("README.md")];
        walk(&root.join("docs"), &mut files);
        assert_eq!(pages().len(), files.len(), "pages added or removed since the build");
        for f in files {
            let rel = f.strip_prefix(&root).unwrap().to_string_lossy().replace('\\', "/");
            let want = std::fs::read_to_string(&f).unwrap().replace("\r\n", "\n");
            assert_eq!(text(&rel), Some(want.as_str()), "{rel} differs from the guide built in");
        }
        assert_eq!(contents().len(), pages().len());
        assert_eq!(contents()[0].path, INDEX);
    }

    /// Every feature's *Read more* opens its page, and every link between pages of the guide
    /// lands on a page and an anchor that are there.
    #[test]
    fn features_and_links_land() {
        for f in crate::features::FEATURES {
            assert!(feature(f.id).is_some(), "{} has no page in the guide", f.id);
        }
        for p in contents() {
            for href in links(text(&p.path).unwrap()) {
                match follow(&p.path, &href) {
                    Some(Link::Page { path, anchor }) if !anchor.is_empty() => {
                        let anchors: Vec<String> = headings(&path).into_iter().map(|h| h.anchor).collect();
                        let named = text(&path).unwrap().contains(&format!("\"{anchor}\""));
                        assert!(anchors.contains(&anchor) || named, "{}: {href}", p.path);
                    }
                    // A docs page the guide lacks would open GitHub instead of the guide.
                    Some(Link::Web { url }) => assert!(!(url.starts_with(GITHUB) && url[GITHUB.len()..].starts_with("docs/") && url.split('#').next().unwrap().ends_with(".md")), "{}: {href} is not in the guide", p.path),
                    _ => {}
                }
            }
        }
    }

    #[test]
    fn links_are_followed_in_the_guide_or_to_the_browser() {
        let from = "docs/search/find-file.md";
        assert_eq!(follow(from, "ask.md#questions"), Some(Link::Page { path: "docs/search/ask.md".into(), anchor: "questions".into() }));
        assert_eq!(follow(from, "../README.md"), Some(Link::Page { path: INDEX.into(), anchor: "".into() }));
        assert_eq!(follow(from, "../../README.md"), Some(Link::Page { path: "README.md".into(), anchor: "".into() }));
        assert_eq!(follow(from, "#contents"), Some(Link::Page { path: from.into(), anchor: "contents".into() }));
        assert_eq!(follow(from, "../panels/"), Some(Link::Page { path: "docs/panels/README.md".into(), anchor: "".into() }));
        assert_eq!(follow(from, "../screenshots/search-find.png"), Some(Link::Web { url: format!("{GITHUB}docs/screenshots/search-find.png") }));
        assert_eq!(follow(from, "https://example.org/x"), Some(Link::Web { url: "https://example.org/x".into() }));
        assert_eq!(follow(from, "../../../../etc/passwd"), None);
        assert_eq!(follow(from, "javascript:alert(1)"), None);
        assert_eq!(follow(from, "file:///etc/passwd"), None);
    }

    #[test]
    fn anchors_as_github_makes_them() {
        assert_eq!(slug("Questions"), "questions");
        assert_eq!(slug("Why does `Ctrl+F` say <b>no</b>?"), "why-does-ctrlf-say-no");
        assert_eq!(slug("The [screen](x.md) and `<name>`"), "the-screen-and-name");
        assert_eq!(slug("Größe ändern"), "größe-ändern");
    }

    #[test]
    fn search_finds_lines_in_reading_order() {
        let hits = search("FIND");
        assert!(!hits.is_empty());
        assert!(hits.iter().all(|h| fold(&text(&h.path).unwrap().lines().nth(h.line).unwrap()).contains("find")));
        assert!(search("zzqqxx-nothing").is_empty());
        assert!(search("  ").is_empty());
        assert!(search("the").len() <= MOST_HITS);
        let h = search("Find is one field for everything").into_iter().find(|h| h.path == "docs/search/find-file.md").unwrap();
        assert_eq!((h.path.as_str(), h.anchor.as_str()), ("docs/search/find-file.md", "find"));
    }
}
