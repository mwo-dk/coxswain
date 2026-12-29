//! Rendered documents on the preview blocks (#1357; `docs/plugins/interactive.md`, rows 5, 6
//! and 8): Markdown, Mermaid, Graphviz, AsciiDoc, HTML pages, Word documents and Jupyter
//! notebooks.
//!
//! - The desktop app draws them as before, in the sealed web view (owner's answer 6): a `web`
//!   block whose entry is the documents' viewer (`docs/index.html#<kind>`, built from
//!   `gui/sealed/docs`), served the file and nothing else. What the viewer cannot do in its
//!   frame comes by message: the page answers the theme, links and the files beside the
//!   document (pictures, style sheets); this session answers AsciiDoc's diagram blocks
//!   ([`Event::Message`]: `{"adoc":true}`, then `{"diagram":n}`, each answered by
//!   [`Next::Reply`]), drawn by their programs as the preview drew them before.
//! - The terminal app gets blocks: the document as lines of styled text (headings, lists,
//!   tables, code, links: `preview::html`), and a *Source* tab with its text (a Word file's
//!   bytes). Mermaid and Graphviz show their source. A query on either marks what matches
//!   ([`Role::Match`]) and `Want::Hits` gives the lines with it.
//!
//! AsciiDoc has **Build PDF** in both apps (`Action::AdocPdf`). An HTML page has **Run this
//! page's scripts** in the desktop app where its sealed window holds (`Action::PageScripts`,
//! [`super::PAGE_SCRIPTS`]): the app opens it, the session only shows the button.
//!
//! A draw.io diagram (a `.drawio`, or one kept in a `.drawio.svg` or `.drawio.png`) is drawn by
//! draw.io's own viewer in the desktop app (a `web` block whose entry is `drawio/`, served
//! nothing: the app sends it the diagram, `export::drawio_xml`); the terminal app shows the
//! diagram's XML.

use std::io::Read as _;
use std::path::Path;

use super::html::{self, Line};
use super::{
    App, Arena, Block, Button, Count, Error, Event, Files, Got, Kind, Next, Offer, PAGE_SCRIPTS, Preview, Role, Source,
    Span, Want,
};
use crate::config::{Action, PreviewConfig};
use crate::t;

/// The kinds this session shows (`viewers::detect_any`).
pub const KINDS: &[&str] = &["markdown", "mermaid", "graphviz", "asciidoc", "html", "docx", "notebook", "drawio"];

/// The most of a text document the desktop app's viewer is served (its text was read so far).
const MOST_TEXT_WEB: u64 = 512 * 1024;
/// The most of a Word file or notebook the viewer reads (as `renderers.js` `bytes` did).
const MOST_WHOLE: u64 = 25 * 1024 * 1024;
/// The most of an HTML page the viewer reads whole: it is parsed three times (`DOMParser`,
/// DOMPurify, `innerHTML`) on a thread WebKitGTK shares with the app. A larger page is shown as
/// its source, as other kinds are past their most (#1823).
const MOST_PAGE: u64 = 4 * 1024 * 1024;
/// The most of a document the terminal app reads.
const MOST_TERMINAL: u64 = 16 * 1024 * 1024;

/// Block ids.
const ROOT: u32 = 1;
const WEB: u32 = 2;
const BUTTONS: u32 = 3;
const RENDERED: u32 = 4;
const SOURCE: u32 = 5;
const TABS: u32 = 6;
const NOTE: u32 = 7;

/// Whether `kind` of the file at `path` opens this session: a file on the disk, here (one inside
/// an archive is previewed from its copy, which is on the disk).
pub fn takes(kind: &str, path: &Path) -> bool {
    KINDS.contains(&kind) && crate::modules::off_for(kind).is_none() && path.is_file() && !crate::cloud::unasked(path)
}

/// The file's start, up to `most` bytes.
fn head(files: &Files, most: u64) -> std::io::Result<Vec<u8>> {
    let mut b = vec![];
    files.open(0)?.take(most).read_to_end(&mut b)?;
    Ok(b)
}

/// The text the terminal app shows a document as.
fn rendered(kind: &str, path: &Path, text: &str) -> Vec<Line> {
    let plain = |s: &str| s.lines().map(|l| vec![html::Run { text: l.to_string(), ..Default::default() }]).collect();
    // A scanner that trips is left out, never the app.
    let safe = |f: &dyn Fn() -> Vec<Line>| std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).unwrap_or_default();
    match kind {
        "markdown" => safe(&|| {
            let mut page = String::new();
            let opts = pulldown_cmark::Options::ENABLE_TABLES | pulldown_cmark::Options::ENABLE_STRIKETHROUGH | pulldown_cmark::Options::ENABLE_TASKLISTS;
            pulldown_cmark::html::push_html(&mut page, pulldown_cmark::Parser::new_ext(text, opts));
            html::lines(&page)
        }),
        "html" => safe(&|| html::lines(text)),
        "asciidoc" => plain(&crate::export::adoc_text(text)),
        "docx" => plain(&crate::extract::word::text(path, MOST_WHOLE).map(|t| crate::extract::tidy(&t)).unwrap_or_default()),
        "notebook" => plain(&crate::extract::notebook::text(path, MOST_TERMINAL).unwrap_or_default()),
        _ => vec![],
    }
}

/// The source the terminal app shows beside the rendered text: its lines, at their starts.
struct Text {
    text: String,
    starts: Vec<usize>,
}

impl Text {
    fn new(text: String) -> Text {
        let starts = std::iter::once(0).chain(text.match_indices('\n').map(|(i, _)| i + 1)).filter(|&i| i < text.len() || i == 0).collect();
        Text { text, starts }
    }
    fn line(&self, i: usize) -> &str {
        let end = self.starts.get(i + 1).copied().unwrap_or(self.text.len());
        self.text[self.starts[i]..end].trim_end_matches(['\n', '\r'])
    }
}

/// Lower case a character at a time, as `matches` takes a line: a final Σ too.
fn lower(s: &str) -> String {
    s.chars().flat_map(char::to_lowercase).collect()
}

/// Where `query` ([`lower`], not empty) is in `line`, case aside, as byte ranges of `line`.
fn matches(line: &str, query: &str) -> Vec<std::ops::Range<usize>> {
    // Each byte of the lower-cased line, and the character of `line` it came from.
    let (mut low, mut from) = (String::with_capacity(line.len()), Vec::with_capacity(line.len()));
    for (i, c) in line.char_indices() {
        low.extend(c.to_lowercase());
        from.resize(low.len(), i..i + c.len_utf8());
    }
    low.match_indices(query).map(|(a, m)| from[a].start..from[a + m.len() - 1].end).collect()
}

/// The spans of a line given as `runs`, what matches `query` marked, across runs too.
fn marked<'a>(runs: &[(&'a str, Role, Option<&'a str>)], query: &str) -> Vec<Span<'a>> {
    let found = if query.is_empty() { vec![] } else { matches(&runs.iter().map(|r| r.0).collect::<String>(), query) };
    let mut out = vec![];
    let mut at = 0;
    for &(text, role, link) in runs {
        let end = at + text.len();
        let mut done = at;
        let mut put = |to: usize, role: Role| {
            if to > done {
                out.push(Span { text: text[done - at..to - at].into(), role, link: link.map(Into::into) });
                done = to;
            }
        };
        for m in found.iter().filter(|m| m.start < end && m.end > at) {
            put(m.start.max(at), role);
            put(m.end.min(end), Role::Match);
        }
        put(end, role);
        at = end;
    }
    out
}

/// What `fetch` got ready: lines of a block, or the lines that match the query.
enum Ready {
    Nothing,
    Lines(u32, std::ops::Range<u64>),
    Hits(Vec<u64>),
}

/// One document open for its preview.
pub struct Document {
    files: Files,
    name: String,
    kind: &'static str,
    terminal: bool,
    /// Desktop: the viewer's entry and how much of the file it is served; none when the file is
    /// too large for it.
    entry: String,
    served: Option<u64>,
    /// Terminal: the document drawn, and its source (none for a Word file: its bytes).
    lines: Vec<Line>,
    source: Option<Text>,
    /// AsciiDoc on the desktop: its diagram blocks, as the viewer asked for them, and the
    /// settings their programs run with.
    diagrams: Vec<crate::export::Block>,
    cfg: Option<PreviewConfig>,
    /// The key of the button's action (Build PDF, Run this page's scripts), when it has one.
    button_key: String,
    got: Ready,
    /// The search, lower case, and the revision of the lines its marks are in.
    query: String,
    revision: u32,
}

impl std::fmt::Debug for Document {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Document").field("name", &self.name).field("kind", &self.kind).finish_non_exhaustive()
    }
}

impl Document {
    fn source_language(&self) -> &'static str {
        match self.kind {
            "markdown" => "markdown",
            "asciidoc" => "asciidoc",
            "html" => "html",
            "notebook" => "json",
            "graphviz" => "dot",
            "drawio" => "xml",
            _ => "",
        }
    }

    /// A message from the documents' viewer: what an AsciiDoc document's diagrams need.
    fn message(&mut self, m: &str) -> Result<Next, Error> {
        let Ok(m) = serde_json::from_str::<serde_json::Value>(m) else { return Ok(Next::Same) };
        if self.kind != "asciidoc" || self.terminal {
            return Ok(Next::Same);
        }
        let reply = if m.get("adoc").is_some() {
            let text = crate::view::decode(&head(&self.files, MOST_TEXT_WEB)?).unwrap_or_default();
            let (source, blocks) = crate::export::with_placeholders(&text);
            let kinds: Vec<_> = blocks.iter().map(|b| serde_json::json!({ "kind": b.kind, "text": b.text })).collect();
            self.diagrams = blocks;
            serde_json::json!({ "source": source, "blocks": kinds })
        } else if let Some(n) = m.get("diagram").and_then(serde_json::Value::as_u64) {
            // Only the document's own diagrams, as it was read: the frame names one by number.
            let Some(b) = self.diagrams.get(n as usize) else { return Ok(Next::Same) };
            let cfg = self.cfg.get_or_insert_with(|| crate::config::Config::load().unwrap_or_default().preview);
            match crate::convert::adoc_diagram(cfg, &b.kind, &b.text) {
                Ok(svg) => serde_json::json!({ "svg": svg }),
                Err(e) => serde_json::json!({ "error": e }),
            }
        } else {
            return Ok(Next::Same);
        };
        Ok(Next::Reply(reply.to_string()))
    }

    /// The app's action a button above the document asks for: Build PDF for AsciiDoc in both
    /// apps; Run this page's scripts for a page the desktop app is served, where it runs them.
    fn button(&self) -> Option<(Action, super::AppAction)> {
        match self.kind {
            "asciidoc" => Some((Action::AdocPdf, super::AppAction::AdocPdf)),
            "html" if !self.terminal && self.served.is_some() && PAGE_SCRIPTS => Some((Action::PageScripts, super::AppAction::PageScripts)),
            _ => None,
        }
    }

    fn buttons<'s>(&'s self, out: &mut Arena<'s>) -> Option<u32> {
        let (action, app) = self.button()?;
        let label = if action == Action::AdocPdf { out.make(format_args!("{}", t!("export.go_adoc"))) } else { out.make(format_args!("{}", action.label())) };
        let start = out.buttons.len() as u32;
        // Its key, when the action has one: shown, and pressed in the preview.
        out.buttons.push(Button { id: app.id_str().into(), label, key: self.button_key.as_str().into(), enabled: true, ..Button::default() });
        Some(out.block(BUTTONS, 0, Block::Buttons { buttons: start..start + 1 }))
    }

    /// `first` above `second`, in a split of `shares`.
    fn split<'s>(out: &mut Arena<'s>, at: usize, first: u32, second: u32) {
        let c = out.children.len() as u32;
        out.children.extend([first, second]);
        let s = out.shares.len() as u32;
        out.shares.extend([5, 95]);
        out.blocks[at].block = Block::Split { across: false, children: c..c + 2, shares: s..s + 2 };
    }

    fn desktop<'s>(&'s self, out: &mut Arena<'s>) {
        let root = self.button().map(|_| out.block(ROOT, 0, Block::Split { across: false, children: 0..0, shares: 0..0 }) as usize);
        let body = match self.served {
            Some(len) => {
                let entry = out.text(self.entry.as_str());
                let at = out.serves.len() as u32;
                // draw.io's viewer is sent its diagram by the app: nothing served.
                if self.kind != "drawio" {
                    out.serves.push((0, 0..len));
                }
                out.block(WEB, 0, Block::Web { entry, serves: at..out.serves.len() as u32 })
            }
            None => {
                let text = out.make(format_args!("{}", t!("render.too_large")));
                out.line([Span { text, role: Role::Dim, link: None }]);
                let l = out.lines.len() as u32;
                out.block(NOTE, 0, Block::Note { lines: l - 1..l })
            }
        };
        if let Some(root) = root
            && let Some(b) = self.buttons(out)
        {
            Self::split(out, root, b, body);
        }
    }

    fn terminal<'s>(&'s self, out: &mut Arena<'s>) {
        // A container comes before its children (the apps draw only later blocks as children).
        let root = out.block(ROOT, 0, Block::Split { across: false, children: 0..0, shares: 0..0 }) as usize;
        let buttons = self.buttons(out);
        // Mermaid, Graphviz and draw.io: their source is what the terminal shows of them.
        let tabs = (!matches!(self.kind, "mermaid" | "graphviz" | "drawio")).then(|| out.block(TABS, 0, Block::Tabs { labels: 0..0, children: 0..0, shown: 0 }) as usize);
        let language = out.text(self.source_language());
        let drawn = tabs.map(|_| {
            let plain = out.text("");
            out.block(RENDERED, self.revision, Block::Text { lines: Count::Exact(self.lines.len() as u64), language: plain, wrap: true, header: None })
        });
        let source = match &self.source {
            Some(s) => out.block(SOURCE, self.revision, Block::Text { lines: Count::Exact(s.starts.len() as u64), language, wrap: false, header: None }),
            None => {
                let size = self.files.size(0).unwrap_or(0);
                out.block(SOURCE, 0, Block::Bytes { file: 0, range: 0..size })
            }
        };
        let body = match (tabs, drawn) {
            (Some(at), Some(drawn)) => {
                let (a, b) = (out.make(format_args!("{}", t!("preview.rendered"))), out.make(format_args!("{}", t!(if self.source.is_some() { "preview.source" } else { "preview.bytes" }))));
                let labels = out.texts([a, b]);
                let c = out.children.len() as u32;
                out.children.extend([drawn, source]);
                out.blocks[at].block = Block::Tabs { labels, children: c..c + 2, shown: 0 };
                at as u32
            }
            _ => source,
        };
        match buttons {
            Some(b) => Self::split(out, root, b, body),
            None => {
                let c = out.children.len() as u32;
                out.children.push(body);
                let s = out.shares.len() as u32;
                out.shares.push(100);
                out.blocks[root].block = Block::Split { across: false, children: c..c + 1, shares: s..s + 1 };
            }
        }
    }
}

impl Preview for Document {
    fn open(files: Files, kind: &str, offer: &Offer, _: Option<&[u8]>) -> Result<(Self, Kind), Error> {
        let Some(Source::Path(path)) = files.source(0) else { return Err(Error::Failed("not on the disk".into())) };
        let kind: &'static str = KINDS.iter().find(|k| **k == kind).ok_or_else(|| Error::Failed("not of this kind".into()))?;
        let terminal = offer.app == App::Terminal;
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let size = files.size(0)?;
        let binary_kind = matches!(kind, "docx");
        // A draw.io diagram: the one in the file, or none (a picture of no diagram: its bytes).
        let diagram = if kind == "drawio" { Some(crate::export::drawio_xml(&path).ok_or_else(|| Error::Failed(t!("preview.drawio_none")))?) } else { None };
        // A `.dot` that is no text is a Word template: the Office preview's (`viewers::detect`).
        // Text in UTF-8, UTF-16 by its mark or Windows-1252, as the viewers read it; a zero byte
        // elsewhere is no text (a `.dot` that is a Word template: the Office preview's).
        if !binary_kind && diagram.is_none() && crate::view::decode(&head(&files, 8192)?).is_none() {
            return Err(Error::Failed("not text".into()));
        }
        // A page too large to draw: its source, highlighted, by the text preview.
        if kind == "html" && !terminal && size > MOST_PAGE {
            return Err(Error::Failed(t!("render.too_large")));
        }
        files.work().made(1);
        let action = match kind {
            "asciidoc" => Some(Action::AdocPdf),
            "html" if !terminal => Some(Action::PageScripts),
            _ => None,
        };
        let button_key = match action {
            Some(a) => {
                let c = crate::config::Config::load().unwrap_or_default();
                let k = if terminal { c.tty_key(a) } else { c.keys.get(&a).and_then(|k| k.first()).map(String::as_str) };
                k.unwrap_or_default().to_string()
            }
            None => String::new(),
        };
        let (mut lines, mut source) = (vec![], None);
        if let Some(xml) = &diagram {
            source = terminal.then(|| Text::new(xml.clone()));
        } else if terminal {
            let text = if binary_kind { String::new() } else { crate::view::decode(&head(&files, MOST_TERMINAL)?).unwrap_or_default() };
            lines = rendered(kind, &path, &text);
            source = (!binary_kind).then(|| Text::new(text));
        }
        let served = match kind {
            "docx" | "notebook" => (size <= MOST_WHOLE).then_some(size),
            // A page is read whole by the viewer: one past its most is the text preview's.
            "html" => Some(size),
            _ => Some(size.min(MOST_TEXT_WEB)),
        };
        let s = Document {
            files,
            name,
            kind,
            terminal,
            entry: if diagram.is_some() { "drawio/index.html".into() } else { format!("docs/index.html#{kind}") },
            // draw.io's viewer is sent the diagram by the app, and served nothing.
            served: if diagram.is_some() { Some(0) } else { served },
            lines,
            source,
            diagrams: vec![],
            cfg: None,
            button_key,
            got: Ready::Nothing,
            query: String::new(),
            revision: 0,
        };
        let gives: &[Kind] = if terminal { &[Kind::Blocks] } else { &[Kind::Web] };
        let k = offer.choose(gives).ok_or_else(|| Error::Failed(super::Label::DesktopOnly.text()))?;
        Ok((s, k))
    }

    fn open_text(_: Files, _: &str) -> Result<Self, Error> {
        // Search keeps its own readers (owner's answer 9).
        Err(Error::Failed("not of this kind".into()))
    }

    fn event(&mut self, event: Event<'_>) -> Result<Next, Error> {
        match event {
            Event::Message(m) | Event::Heard(m) => self.message(m),
            Event::Query(_, q) if self.terminal && lower(q) != self.query => {
                self.query = lower(q);
                self.revision = self.revision.wrapping_add(1);
                Ok(Next::View)
            }
            _ => Ok(Next::Same),
        }
    }

    fn view<'s>(&'s self, out: &mut Arena<'s>) {
        out.head.title = self.name.as_str().into();
        if self.terminal { self.terminal(out) } else { self.desktop(out) }
    }

    fn fetch(&mut self, block: u32, revision: u32, want: Want) -> Result<(), Error> {
        // A Word file's bytes are no lines: their revision stays.
        let lines = block == RENDERED || block == SOURCE && self.source.is_some();
        if revision != if lines { self.revision } else { 0 } {
            return Err(Error::Stale);
        }
        let n = match (block, &self.source) {
            (RENDERED, _) => self.lines.len(),
            (SOURCE, Some(s)) => s.starts.len(),
            _ => return Err(Error::Failed("nothing to fetch".into())),
        } as u64;
        self.got = match want {
            Want::Lines(r) => Ready::Lines(block, r.start.min(n)..r.end.min(n).min(r.start.saturating_add(super::MAX_LINES))),
            Want::Hits(r) => {
                let has = |i: &u64| {
                    let i = *i as usize;
                    match &self.source {
                        Some(s) if block == SOURCE => !matches(s.line(i), &self.query).is_empty(),
                        _ => !matches(&self.lines[i].iter().map(|r| r.text.as_str()).collect::<String>(), &self.query).is_empty(),
                    }
                };
                let most = r.end.saturating_sub(r.start).min(super::MAX_HITS);
                let found = (0..n).filter(|i| !self.query.is_empty() && has(i)).skip(r.start as usize).take(most as usize);
                Ready::Hits(found.collect())
            }
            _ => return Err(Error::Failed("nothing to fetch".into())),
        };
        Ok(())
    }

    fn chunk<'s>(&'s self, out: &mut Arena<'s>) {
        let (block, r) = match &self.got {
            Ready::Nothing => return,
            Ready::Hits(h) => {
                out.got = Got::Hits;
                out.hits.extend(h);
                return;
            }
            Ready::Lines(block, r) => (block, r),
        };
        out.got = Got::Lines;
        for i in r.clone() {
            let i = i as usize;
            match (*block, &self.source) {
                (RENDERED, _) => {
                    let runs: Vec<_> = self.lines[i].iter().map(|r| (r.text.as_str(), r.role, r.link.as_deref())).collect();
                    out.line(marked(&runs, &self.query));
                }
                (SOURCE, Some(s)) => {
                    out.line(marked(&[(s.line(i), Role::default(), None)], &self.query));
                }
                _ => {}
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
    use std::path::PathBuf;
    use std::time::Instant;

    fn folder(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("coxswain-document-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn lines(h: &mut Host<Session>, block: u32, n: u64) -> Vec<Vec<(String, Role, Option<String>)>> {
        h.fetch(block, 0, Want::Lines(0..n), Instant::now(), |a| {
            a.lines.iter().map(|l| a.spans[l.start as usize..l.end as usize].iter().map(|s| (a.str(&s.text).to_string(), s.role, s.link.as_ref().map(|l| a.str(l).to_string()))).collect()).collect()
        })
        .unwrap()
    }

    #[test]
    fn the_desktop_gets_the_sealed_viewer_and_the_terminal_styled_lines() {
        let d = folder("md");
        let md = d.join("launch.md");
        std::fs::write(&md, "# Launch\n\nGo to [the pad](https://example.org).\n\n| a | b |\n|---|---|\n| 1 | 2 |\n").unwrap();
        let mut h = Host::<Session>::open(Files::path(&md), "markdown", Offer::desktop("en-GB", 800, 600), Instant::now()).unwrap();
        assert!(matches!(h.session(), Some(Session::Document(_))));
        assert_eq!(h.view_kind(), Kind::Web);
        let (entry, serves) = h.view(|a| match &a.blocks[0].block {
            Block::Web { entry, serves } => (a.str(&a.texts[*entry as usize]).to_string(), a.serves[serves.start as usize..serves.end as usize].to_vec()),
            b => panic!("{b:?}"),
        }).unwrap();
        assert_eq!(entry, "docs/index.html#markdown");
        assert_eq!(serves, vec![(0, 0..std::fs::metadata(&md).unwrap().len())]);

        let mut h = Host::<Session>::open(Files::path(&md), "markdown", Offer::terminal("en-GB", 80, 24), Instant::now()).unwrap();
        assert_eq!(h.view_kind(), Kind::Blocks);
        let got = lines(&mut h, RENDERED, 50);
        assert_eq!(got[0], vec![("Launch".into(), Role::Heading, None)]);
        let link: String = got.iter().flatten().filter(|(_, r, l)| *r == Role::Link && l.as_deref() == Some("https://example.org")).map(|(t, ..)| t.as_str()).collect();
        assert_eq!(link, "thepad", "{got:?}");
        assert_eq!(lines(&mut h, SOURCE, 1)[0][0].0, "# Launch");
        // Every child comes after its container, as the apps draw them.
        h.view(|a| {
            for (i, b) in a.blocks.iter().enumerate() {
                if let Block::Tabs { children, .. } | Block::Split { children, .. } = &b.block {
                    assert!(a.children[children.start as usize..children.end as usize].iter().all(|&c| c as usize > i), "{:?}", a.blocks);
                }
            }
        });
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn asciidoc_asks_for_its_own_diagrams_only_and_builds_a_pdf() {
        let d = folder("adoc");
        let a = d.join("guide.adoc");
        std::fs::write(&a, "= Guide\n\n[d2]\n----\na -> b\n----\n").unwrap();
        let mut h = Host::<Session>::open(Files::path(&a), "asciidoc", Offer::desktop("en-GB", 800, 600), Instant::now()).unwrap();
        let now = Instant::now();
        let Next::Reply(r) = h.event(Event::Message(r#"{"adoc":true}"#), now).unwrap() else { panic!() };
        let r: serde_json::Value = serde_json::from_str(&r).unwrap();
        assert!(r["source"].as_str().unwrap().contains("cx-diagram"));
        assert_eq!(r["blocks"][0]["kind"], "d2");
        // A diagram the document does not have: nothing runs.
        assert_eq!(h.event(Event::Message(r#"{"diagram":7}"#), now).unwrap(), Next::Same);
        assert_eq!(h.event(Event::Message("not json"), now).unwrap(), Next::Same);
        // Build PDF is the app's to do: its button's id says so.
        let ids: Vec<String> = h.view(|a| a.buttons.iter().map(|b| a.str(&b.id).to_string()).collect()).unwrap();
        assert!(ids.contains(&"app:adoc_pdf".to_string()), "{ids:?}");
        // The terminal app: Build PDF too, above the text.
        let mut t = Host::<Session>::open(Files::path(&a), "asciidoc", Offer::terminal("en-GB", 80, 24), now).unwrap();
        assert!(t.view(|a| a.blocks.iter().any(|b| matches!(b.block, Block::Buttons { .. }))).unwrap());
        assert!(lines(&mut t, RENDERED, 50).iter().flatten().any(|(t, ..)| t.contains("Guide")));
        std::fs::remove_dir_all(d).unwrap();
    }

    /// A page has Run this page's scripts above it in the desktop app where the sealed window
    /// holds, with the action's key; never in the terminal app.
    #[test]
    fn a_page_has_run_its_scripts_in_the_desktop_app_only() {
        let d = folder("page-scripts");
        let p = d.join("report.html");
        std::fs::write(&p, "<p>Report<script>search()</script>").unwrap();
        let buttons = |h: &mut Host<Session>| h.view(|a| a.buttons.iter().map(|b| (a.str(&b.id).to_string(), a.str(&b.key).to_string())).collect::<Vec<_>>()).unwrap();
        let mut h = Host::<Session>::open(Files::path(&p), "html", Offer::desktop("en-GB", 800, 600), Instant::now()).unwrap();
        let have = buttons(&mut h);
        if PAGE_SCRIPTS {
            assert_eq!(have, [("app:page_scripts".to_string(), "Alt+Q".to_string())]);
            assert!(h.view(|a| a.blocks.iter().any(|b| matches!(b.block, Block::Web { .. }))).unwrap(), "the page itself stays");
        } else {
            assert!(have.is_empty(), "{have:?}");
        }
        let mut t = Host::<Session>::open(Files::path(&p), "html", Offer::terminal("en-GB", 80, 24), Instant::now()).unwrap();
        assert!(buttons(&mut t).is_empty());
        std::fs::remove_dir_all(d).unwrap();
    }

    /// A page past what the viewer parses is shown as its source by the text preview in the
    /// desktop app; one within it is the viewer's (#1823).
    #[test]
    fn a_big_page_is_shown_as_its_source() {
        let d = folder("big-page");
        let p = d.join("dump.html");
        let para = "<p>row</p>\n";
        std::fs::write(&p, para.repeat(MOST_PAGE as usize / para.len() + 1)).unwrap();
        let h = Host::<Session>::open(Files::path(&p), "html", Offer::desktop("en-GB", 800, 600), Instant::now()).unwrap();
        assert!(matches!(h.session(), Some(Session::Text(_))));
        std::fs::write(&p, para.repeat(10)).unwrap();
        let h = Host::<Session>::open(Files::path(&p), "html", Offer::desktop("en-GB", 800, 600), Instant::now()).unwrap();
        assert!(matches!(h.session(), Some(Session::Document(_))));
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn a_binary_dot_is_no_graph_and_a_big_word_file_says_so() {
        let d = folder("dot");
        let dot = d.join("letter.dot");
        std::fs::write(&dot, b"\xd0\xcf\x11\xe0\0\0\0\0").unwrap();
        assert!(matches!(Host::<Session>::open(Files::path(&dot), "graphviz", Offer::desktop("en-GB", 800, 600), Instant::now()).unwrap().session(), Some(Session::Text(_))));
        // A Markdown file in UTF-16 (PowerShell's `>`) and one in Windows-1252 are text all the same.
        let md = d.join("liesmich.md");
        std::fs::write(&md, b"\xff\xfe#\0 \0\xfc\0").unwrap();
        let mut h = Host::<Session>::open(Files::path(&md), "markdown", Offer::terminal("en-GB", 80, 24), Instant::now()).unwrap();
        assert_eq!(lines(&mut h, RENDERED, 1)[0][0].0, "\u{fc}");
        std::fs::write(&md, b"Gr\xfc\xdfe").unwrap();
        let mut h = Host::<Session>::open(Files::path(&md), "markdown", Offer::terminal("en-GB", 80, 24), Instant::now()).unwrap();
        assert_eq!(lines(&mut h, RENDERED, 1)[0][0].0, "Gr\u{fc}\u{df}e");
        let docx = d.join("big.docx");
        std::fs::File::create(&docx).unwrap().set_len(MOST_WHOLE + 1).unwrap();
        let mut h = Host::<Session>::open(Files::path(&docx), "docx", Offer::desktop("en-GB", 800, 600), Instant::now()).unwrap();
        assert!(h.view(|a| matches!(a.blocks[0].block, Block::Note { .. })).unwrap());
        std::fs::remove_dir_all(d).unwrap();
    }

    /// A search marks what matches, across runs and case aside, and gives the lines with it.
    #[test]
    fn a_query_marks_what_matches_and_gives_its_lines() {
        let d = folder("md-query");
        let md = d.join("a.md");
        std::fs::write(&md, "one\n\nA **Ze**bra, İzebra\n\nΟΔΟΣ\n").unwrap();
        let mut h = Host::<Session>::open(Files::path(&md), "markdown", Offer::terminal("en-GB", 80, 24), Instant::now()).unwrap();
        assert_eq!(h.event(Event::Query(Some(RENDERED), "ZEBRA"), Instant::now()).unwrap(), Next::View);
        assert_eq!(h.fetch(RENDERED, 1, Want::Hits(0..10), Instant::now(), |a| a.hits.clone()).unwrap(), [2]);
        assert_eq!(h.fetch(SOURCE, 1, Want::Hits(0..10), Instant::now(), |a| a.hits.clone()).unwrap(), [2], "İzebra");
        let got = h.fetch(RENDERED, 1, Want::Lines(2..3), Instant::now(), |a| a.spans.iter().filter(|s| s.role == Role::Match).map(|s| a.str(&s.text).to_string()).collect::<Vec<_>>()).unwrap();
        assert_eq!(got, ["Ze", "bra", "zebra"]);
        h.event(Event::Query(Some(RENDERED), "ΟΔΟΣ"), Instant::now()).unwrap();
        assert_eq!(h.fetch(RENDERED, 2, Want::Hits(0..10), Instant::now(), |a| a.hits.clone()).unwrap(), [4]);
        std::fs::remove_dir_all(d).unwrap();
    }
}
