//! Models on the preview blocks (#1359): a neural network model (`neural`) and a local model
//! (`local_models`: GGUF, safetensors, a pickle named and never opened). Both apps get tabs of
//! its facts (`fields`), a `tree` of its layers, and a GGUF's chat template (`text`); the desktop
//! app gets a neural network model's graph instead, drawn by Netron in the sealed web view
//! (`web`, alone at the root), the model served to it by ranges. Read with today's readers and
//! their caps; nothing is run.

use std::ops::Range;
use std::path::{Path, PathBuf};

use super::{
    Arena, Block, Count, Error, Event, Files, Got, Kind, Next, Node, Offer, Preview, Source, Span,
    Want,
};
use crate::t;

/// The ids of the blocks; every block keeps revision 0, as a model does not change.
const TABS: u32 = 1;
const FIELDS: u32 = 2;
const TREE: u32 = 3;
const TEMPLATE: u32 = 4;
const BYTES: u32 = 5;
/// The most characters of a chat template shown, as the terminal app's F3 had it.
const MAX_TEMPLATE: usize = 200_000;

/// One row of the tree: its label, its columns' values, its children (indexes of `Models::items`).
#[derive(Debug, Default)]
struct Item {
    label: String,
    params: Option<u64>,
    kind: String,
    bytes: Option<u64>,
    kids: Range<u32>,
}

/// A model open in the preview.
#[derive(Debug)]
pub struct Models {
    /// The model's folder: Netron may be served the files in it (`beside`).
    folder: PathBuf,
    /// The file Netron reads, when the view is the web view: 1 for a Core ML package (its
    /// `Manifest.json`), else 0.
    web: Option<u32>,
    facts: Vec<(String, String)>,
    /// The tree, roots first; a node's id is its index plus one.
    items: Vec<Item>,
    roots: Range<u32>,
    /// A local model's columns are parameters, type and size; a neural network's tree has none:
    /// a port's shape is in its label, whole (a column is cut to its width).
    local: bool,
    template: Lines,
    /// The terminal app's facts, as lines it scrolls and wraps (a `fields` block draws only
    /// the rows that fit).
    facts_text: Option<Lines>,
    /// The file's size: its bytes are a tab of their own (none for a folder).
    size: Option<u64>,
    status: String,
    /// What the last fetch got ready.
    ready: Ready,
}

#[derive(Debug, Default)]
enum Ready {
    #[default]
    None,
    Nodes(Range<u32>),
    /// A text block's lines: the block and the range.
    Lines(u32, Range<usize>),
    /// A text block's hits: the block and the range of them.
    Hits(u32, Range<usize>),
}

/// A text, and its lines as byte ranges of it.
#[derive(Debug, Default)]
struct Lines {
    text: String,
    at: Vec<Range<usize>>,
    /// The search typed into the block (lower case), its revision, and the lines it finds.
    query: String,
    revision: u32,
    hits: Vec<u64>,
}

impl Lines {
    fn new(text: String) -> Lines {
        let mut at = vec![];
        let mut i = 0;
        for l in text.split_inclusive('\n') {
            at.push(i..i + l.trim_end_matches(['\n', '\r']).len());
            i += l.len();
        }
        Lines { text, at, ..Lines::default() }
    }

    /// A new search: its hits, and a new revision, so the app drops lines fetched without marks.
    fn search(&mut self, query: &str) {
        self.query = query.to_lowercase();
        self.revision = self.revision.wrapping_add(1);
        self.hits = (0..self.at.len() as u64).filter(|&i| self.hit(i as usize)).collect();
    }

    fn hit(&self, i: usize) -> bool {
        !self.query.is_empty() && self.text[self.at[i].clone()].to_lowercase().contains(&self.query)
    }

    /// `r` within the lines, at most `MAX_LINES` of them.
    fn range(&self, r: Range<u64>) -> Range<usize> {
        let n = self.at.len();
        let a = usize::try_from(r.start).unwrap_or(usize::MAX).min(n);
        a..usize::try_from(r.end).unwrap_or(usize::MAX).min(n).min(a + super::MAX_LINES as usize).max(a)
    }
}

impl Models {
    /// Whether this arm shows `path` read as `kind`: Netron's models, local models by name, and
    /// files without an ending or a sharded index that may be one by their bytes (a store's blob).
    pub fn takes(path: &Path, kind: &str) -> bool {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        crate::modules::on("neural_networks")
            && (matches!(kind, "netron" | "model")
                || name.ends_with(".safetensors.index.json")
                || (path.extension().is_none() && path.is_file()))
    }

    /// The folder Netron may be served more files from: the package itself, or the model's own.
    pub fn folder(&self) -> &Path {
        &self.folder
    }

    /// A local model's tree: numbered layers ("blk.0") under their name ("blk"), each layer's
    /// tensors under it; the other tensors under their name without its last part. The largest
    /// first, as the facts list them.
    fn local_tree(tensors: &[crate::local_models::Tensor]) -> (Vec<Item>, Range<u32>) {
        use std::collections::BTreeMap;
        // (prefix, layer number) → tensors; a prefix without layers keys layer `None`.
        let mut groups: BTreeMap<&str, BTreeMap<Option<u64>, Vec<usize>>> = BTreeMap::new();
        for (i, (name, ..)) in tensors.iter().enumerate() {
            let seg: Vec<&str> = name.split('.').collect();
            let at = seg.iter().position(|s| !s.is_empty() && s.len() <= 6 && s.bytes().all(|b| b.is_ascii_digit()));
            let (prefix, layer) = match at {
                Some(a) if a > 0 => (&name[..seg[..a].iter().map(|s| s.len() + 1).sum::<usize>() - 1], seg[a].parse().ok()),
                _ => (name.rsplit_once('.').map_or(name.as_str(), |(p, _)| p), None),
            };
            groups.entry(prefix).or_default().entry(layer).or_default().push(i);
        }
        let sum = |ix: &[usize]| ix.iter().fold((0u64, Some(0u64)), |(p, b), &i| (p.saturating_add(tensors[i].1), b.zip(tensors[i].3).map(|(b, t)| b.saturating_add(t))));
        // Each level's items are laid out together, so a node's children are one range.
        // A kid is a layer with its tensors, or (none) tensors straight under the root's name.
        type Kids = Vec<(Option<Item>, Vec<usize>)>;
        let mut roots: Vec<(&str, Item, Kids)> = vec![];
        for (prefix, layers) in &groups {
            let all: Vec<usize> = layers.values().flatten().copied().collect();
            let (params, bytes) = sum(&all);
            let numbered = layers.keys().any(Option::is_some);
            let label = if numbered { format!("{} × {prefix}", layers.keys().flatten().count()) } else { prefix.to_string() };
            let kids: Kids = layers
                .iter()
                .map(|(n, ix)| match n {
                    Some(n) => {
                        let (params, bytes) = sum(ix);
                        (Some(Item { label: format!("{prefix}.{n}"), params: Some(params), bytes, ..Item::default() }), ix.clone())
                    }
                    None => (None, ix.clone()),
                })
                .collect();
            roots.push((prefix, Item { label, params: Some(params), bytes, ..Item::default() }, kids));
        }
        roots.sort_by_key(|(_, r, _)| std::cmp::Reverse(r.params));
        let tensor = |i: usize, prefix: &str| {
            let (name, params, kind, bytes) = &tensors[i];
            let label = name.strip_prefix(prefix).and_then(|n| n.strip_prefix('.')).filter(|n| !n.is_empty()).unwrap_or(name).to_string();
            Item { label, params: Some(*params), kind: kind.clone(), bytes: *bytes, kids: 0..0 }
        };
        let mut items: Vec<Item> = Vec::with_capacity(tensors.len() + roots.len() * 2);
        let n_roots = roots.len() as u32;
        items.extend(roots.iter().map(|_| Item::default()));
        for (r, (prefix, root, kids)) in roots.into_iter().enumerate() {
            let start = items.len() as u32;
            let mut later = vec![];
            for (kid, ix) in kids {
                match kid {
                    Some(kid) => {
                        items.push(kid);
                        later.push((items.len() - 1, ix));
                    }
                    None => items.extend(ix.into_iter().map(|i| tensor(i, prefix))),
                }
            }
            items[r] = Item { kids: start..items.len() as u32, ..root };
            for (at, ix) in later {
                let start = items.len() as u32;
                let prefix = items[at].label.clone();
                items.extend(ix.into_iter().map(|i| tensor(i, &prefix)));
                items[at].kids = start..items.len() as u32;
            }
        }
        (items, 0..n_roots)
    }

    /// A neural network's tree: its inputs, its outputs and its operators, each under a root.
    #[cfg(feature = "neural_networks")]
    fn neural_tree(m: &crate::neural::Model) -> (Vec<Item>, Range<u32>) {
        let more = |n: usize| Item { label: t!("neural.more", "n" => n), ..Item::default() };
        let mut lists: Vec<(String, Vec<Item>)> = vec![];
        for (label, ports, total) in [(t!("neural.inputs"), &m.inputs, m.input_count), (t!("neural.outputs"), &m.outputs, m.output_count)] {
            let mut kids: Vec<Item> = ports.iter().map(|p| Item { label: p.to_string(), ..Item::default() }).collect();
            if total > ports.len() {
                kids.push(more(total - ports.len()));
            }
            lists.push((format!("{label} ({total})"), kids));
        }
        lists.push((t!("neural.operators"), m.ops.iter().map(|(o, n)| Item { label: format!("{o} × {n}"), ..Item::default() }).collect()));
        lists.retain(|(_, kids)| !kids.is_empty());
        let n = lists.len() as u32;
        let mut items: Vec<Item> = Vec::with_capacity(n as usize + lists.iter().map(|l| l.1.len()).sum::<usize>());
        items.extend(lists.iter().map(|(label, _)| Item { label: label.clone(), ..Item::default() }));
        for (r, (_, kids)) in lists.into_iter().enumerate() {
            let start = items.len() as u32;
            items.extend(kids);
            items[r].kids = start..items.len() as u32;
        }
        (items, 0..n)
    }

    fn path(files: &Files) -> Result<PathBuf, Error> {
        match files.source(0) {
            Some(Source::Path(p)) => Ok(p),
            _ => Err(Error::Failed("no file on disk".into())),
        }
    }

    /// The file is no model after all: the door falls back to today's preview.
    /// The text block `block` is, when it is one.
    fn lines(&self, block: u32) -> Option<&Lines> {
        match block {
            TEMPLATE => Some(&self.template).filter(|t| !t.at.is_empty()),
            FIELDS => self.facts_text.as_ref(),
            _ => None,
        }
    }

    fn lines_mut(&mut self, block: u32) -> Option<&mut Lines> {
        match block {
            TEMPLATE => Some(&mut self.template).filter(|t| !t.at.is_empty()),
            FIELDS => self.facts_text.as_mut(),
            _ => None,
        }
    }

    /// The facts as aligned lines, as the terminal app's facts cards have them.
    fn facts_lines(&self) -> Lines {
        let w = self.facts.iter().map(|(k, _)| k.chars().count()).max().unwrap_or(0);
        Lines::new(self.facts.iter().map(|(k, v)| format!("{k}{}  {v}", " ".repeat(w - k.chars().count()))).collect::<Vec<_>>().join("\n"))
    }

    fn not_a_model() -> Error {
        Error::Failed("not a model".into())
    }
}

impl Preview for Models {
    fn open(files: Files, kind: &str, offer: &Offer, _: Option<&[u8]>) -> Result<(Self, Kind), Error> {
        let path = Self::path(&files)?;
        let dir = path.is_dir();
        let folder = if dir { path.clone() } else { path.parent().map(Path::to_path_buf).unwrap_or_default() };
        let mut s = Models {
            folder,
            web: None,
            facts: vec![],
            items: vec![],
            roots: 0..0,
            local: false,
            template: Lines::default(),
            facts_text: None,
            size: files.size(0).ok().filter(|_| !dir),
            status: String::new(),
            ready: Ready::None,
        };
        if kind == "netron" {
            // The desktop app: Netron draws it, from the file itself; its facts are the host's.
            if offer.choose(&[Kind::Web, Kind::Blocks]) == Some(Kind::Web) {
                // A Core ML package is a folder: Netron opens its Manifest.json, file 1.
                s.web = Some(if dir {
                    if files.len() < 2 {
                        files.add(Source::Path(path.join("Manifest.json")));
                    }
                    1
                } else {
                    0
                });
                return Ok((s, Kind::Web));
            }
            #[cfg(feature = "neural_networks")]
            {
                let m = crate::neural::read(&path).ok_or_else(Self::not_a_model)?;
                s.facts = crate::neural::facts(&m);
                (s.items, s.roots) = Self::neural_tree(&m);
                s.status = t!("neural.tui");
                s.facts_text = (offer.app == super::App::Terminal).then(|| s.facts_lines());
                return Ok((s, Kind::Blocks));
            }
            #[cfg(not(feature = "neural_networks"))]
            return Err(Self::not_a_model());
        }
        let r = crate::local_models::read(&path).ok_or_else(Self::not_a_model)?;
        files.work().made(r.tensors.len() as u64);
        s.facts = r.facts;
        s.local = true;
        (s.items, s.roots) = Self::local_tree(&r.tensors);
        if let Some(t) = r.template {
            s.template = Lines::new(match t.char_indices().nth(MAX_TEMPLATE) {
                Some((at, _)) => t[..at].to_string(),
                None => t,
            });
        }
        s.facts_text = (offer.app == super::App::Terminal).then(|| s.facts_lines());
        Ok((s, Kind::Blocks))
    }

    fn open_text(_: Files, _: &str) -> Result<Self, Error> {
        // Find and Ask keep today's readers (#1325, the owner's answer 9).
        Err(Error::Failed("no text".into()))
    }

    fn event(&mut self, event: Event<'_>) -> Result<Next, Error> {
        // A search in the facts or the chat template, as the text viewer had (/, then n).
        if let Event::Query(Some(block), q) = event
            && let Some(l) = self.lines_mut(block)
        {
            l.search(q);
            return Ok(Next::View);
        }
        Ok(Next::Same)
    }

    fn view<'s>(&'s self, out: &mut Arena<'s>) {
        // The app titles the preview with the file's name; the view adds the format, as the old card.
        out.head.title = self.facts.first().map_or("", |(_, v)| v.as_str()).into();
        if let Some(file) = self.web {
            let entry = out.text("index.html");
            out.serves.push((file, 0..u64::MAX));
            out.block(0, 0, Block::Web { entry, serves: 0..1 });
            return;
        }
        out.head.status = self.status.as_str().into();
        let start = out.pairs.len() as u32;
        out.pairs.extend(self.facts.iter().map(|(k, v)| (k.as_str().into(), v.as_str().into())));
        let pairs = start..out.pairs.len() as u32;
        let mut tabs = vec![t!("local_models.model")];
        let mut kids = vec![1];
        if !self.roots.is_empty() {
            tabs.push(t!("local_models.layers"));
            kids.push(2);
        }
        if !self.template.at.is_empty() {
            tabs.push(t!("local_models.chat_template"));
            kids.push(kids.len() as u32 + 1);
        }
        if self.size.is_some() {
            tabs.push(t!("preview.file_itself"));
            kids.push(kids.len() as u32 + 1);
        }
        let labels = made(out, &tabs);
        let cstart = out.children.len() as u32;
        out.children.extend(kids);
        out.block(TABS, 0, Block::Tabs { labels, children: cstart..out.children.len() as u32, shown: 0 });
        match &self.facts_text {
            Some(f) => {
                let language = out.text("");
                out.block(FIELDS, f.revision, Block::Text { lines: Count::Exact(f.at.len() as u64), language, wrap: true, header: None })
            }
            None => out.block(FIELDS, 0, Block::Fields { pairs, roles: 0..0 }),
        };
        if !self.roots.is_empty() {
            let columns = if self.local {
                made(out, &[t!("local_models.parameters"), t!("app.col.type"), t!("app.col.size")])
            } else {
                made(out, &[])
            };
            out.block(TREE, 0, Block::Tree { columns, roots: Count::Exact(self.roots.len() as u64), sorted: None });
        }
        if !self.template.at.is_empty() {
            let language = out.text("");
            out.block(TEMPLATE, self.template.revision, Block::Text { lines: Count::Exact(self.template.at.len() as u64), language, wrap: true, header: None });
        }
        if let Some(size) = self.size {
            out.block(BYTES, 0, Block::Bytes { file: 0, range: 0..size });
        }
    }

    fn fetch(&mut self, block: u32, revision: u32, want: Want) -> Result<(), Error> {
        if revision != self.lines(block).map_or(0, |l| l.revision) {
            return Err(Error::Stale);
        }
        let clamp = |r: Range<u64>, within: Range<u32>| {
            let n = within.len() as u64;
            let (a, b) = (r.start.min(n), r.end.min(n).min(r.start.saturating_add(super::MAX_NODES)));
            within.start + a as u32..within.start + b.max(a) as u32
        };
        self.ready = match (block, want) {
            (TREE, Want::Children(None, r)) => Ready::Nodes(clamp(r, self.roots.clone())),
            (TREE, Want::Children(Some(id), r)) => {
                let kids = id.checked_sub(1).and_then(|i| self.items.get(usize::try_from(i).ok()?)).map(|i| i.kids.clone()).ok_or_else(|| Error::Failed("no such node".into()))?;
                Ready::Nodes(clamp(r, kids))
            }
            (b, Want::Lines(r)) if self.lines(b).is_some() => Ready::Lines(b, self.lines(b).map_or(0..0, |l| l.range(r))),
            (b, Want::Hits(r)) if self.lines(b).is_some() => {
                let n = self.lines(b).map_or(0, |l| l.hits.len());
                let a = usize::try_from(r.start).unwrap_or(usize::MAX).min(n);
                Ready::Hits(b, a..usize::try_from(r.end).unwrap_or(usize::MAX).min(n).min(a + super::MAX_HITS as usize).max(a))
            }
            _ => return Err(Error::Failed("nothing to fetch".into())),
        };
        Ok(())
    }

    fn chunk<'s>(&'s self, out: &mut Arena<'s>) {
        match &self.ready {
            Ready::None => {}
            Ready::Nodes(r) => {
                for i in r.clone() {
                    let it = &self.items[i as usize];
                    let s = out.spans.len() as u32;
                    out.spans.push(Span { text: it.label.as_str().into(), ..Span::default() });
                    let label = s..out.spans.len() as u32;
                    let c = out.texts.len() as u32;
                    if self.local {
                        let params = it.params.map(|p| out.make(format_args!("{}", crate::local_models::count(p)))).unwrap_or_default();
                        let bytes = it.bytes.filter(|_| it.params.is_some()).map(|b| out.make(format_args!("{}", crate::settings::human(b)))).unwrap_or_default();
                        out.texts.extend([params, it.kind.as_str().into(), bytes]);
                    }
                    let cells = c..out.texts.len() as u32;
                    out.nodes.push(Node { id: i as u64 + 1, label, cells, children: Count::Exact(it.kids.len() as u64) });
                }
                out.got = Got::Nodes;
            }
            Ready::Lines(block, r) => {
                let Some(t) = self.lines(*block) else { return };
                for i in r.clone() {
                    out.line([Span { text: t.text[t.at[i].clone()].into(), ..Span::default() }]);
                    if t.hit(i) {
                        out.marks.push((super::Target::Row(i as u64), super::Marks::HIT));
                    }
                }
                out.got = Got::Lines;
            }
            Ready::Hits(block, r) => {
                if let Some(t) = self.lines(*block) {
                    out.hits.extend_from_slice(&t.hits[r.clone()]);
                }
                out.got = Got::Hits;
            }
        }
    }

    fn text(&mut self, _: u64, _: &mut String) -> Result<Option<u64>, Error> {
        Ok(None)
    }
}

/// Texts made for this view (`t!` gives owned strings), kept in the arena; their range.
fn made(out: &mut Arena<'_>, texts: &[String]) -> Range<u32> {
    let start = out.texts.len() as u32;
    for s in texts {
        let t = out.make(format_args!("{s}"));
        out.texts.push(t);
    }
    start..out.texts.len() as u32
}

#[cfg(test)]
mod tests {
    use super::super::{Host, Session};
    use super::*;
    use std::time::Instant;

    /// The labels and first cells of a tree node's children (none: the roots).
    fn kids(h: &mut Host<Session>, parent: Option<u64>) -> Vec<(u64, String, String, u64)> {
        h.fetch(TREE, 0, Want::Children(parent, 0..1000), Instant::now(), |a| {
            a.nodes.iter().map(|n| (n.id, a.str(&a.spans[n.label.start as usize].text).to_string(), a.texts.get(n.cells.start as usize).map(|t| a.str(t).to_string()).unwrap_or_default(), n.children.get())).collect()
        })
        .unwrap()
    }

    #[test]
    fn a_gguf_shows_facts_layers_and_its_template_in_both_apps() {
        let d = crate::local_models::tests::folder("preview");
        let p = d.join("demo.gguf");
        std::fs::write(&p, crate::local_models::tests::gguf_bytes(3)).unwrap();
        for offer in [Offer::terminal("en-GB", 80, 24), Offer::desktop("en-GB", 800, 600)] {
            let mut h = Host::<Session>::open(Files::path(&p), "model", offer, Instant::now()).unwrap();
            assert!(matches!(h.session(), Some(Session::Models(_))));
            assert_eq!(h.view_kind(), Kind::Blocks, "no web view for a GGUF");
            let (tabs, fields) = h.view(|a| (matches!(a.blocks[0].block, Block::Tabs { .. }), a.pairs.iter().any(|(_, v)| a.str(v).contains("llama")))).unwrap();
            assert!(tabs && fields);
            assert!(h.view(|a| matches!(a.blocks.last().unwrap().block, Block::Bytes { file: 0, .. })).unwrap(), "the file itself, as hex");
            // The roots: the numbered blocks first (the most parameters), then the rest.
            let roots = kids(&mut h, None);
            assert_eq!(roots[0].1, "3 × blk", "{roots:?}");
            assert_eq!(roots.len(), 3);
            let layers = kids(&mut h, Some(roots[0].0));
            assert_eq!(layers.iter().map(|l| l.1.as_str()).collect::<Vec<_>>(), ["blk.0", "blk.1", "blk.2"]);
            let tensors = kids(&mut h, Some(layers[1].0));
            assert_eq!(tensors.iter().map(|l| (l.1.as_str(), l.3)).collect::<Vec<_>>(), [("attn_q.weight", 0), ("ffn_up.weight", 0)]);
            // Ids are unique across the tree.
            let mut ids: Vec<u64> = roots.iter().chain(&layers).chain(&tensors).map(|n| n.0).collect();
            ids.sort();
            ids.dedup();
            assert_eq!(ids.len(), roots.len() + layers.len() + tensors.len());
            // The chat template, in lines.
            let lines = h.fetch(TEMPLATE, 0, Want::Lines(0..100), Instant::now(), |a| a.lines.len()).unwrap();
            assert_eq!(lines, 3);
            // A search: a new revision, its hits, the hit lines marked.
            assert_eq!(h.event(Event::Query(Some(TEMPLATE), "CONTENT"), Instant::now()).unwrap(), Next::View);
            assert!(matches!(h.fetch(TEMPLATE, 0, Want::Lines(0..3), Instant::now(), |_| ()), Err(Error::Stale)));
            assert_eq!(h.fetch(TEMPLATE, 1, Want::Hits(0..10), Instant::now(), |a| a.hits.clone()).unwrap(), [1]);
            assert_eq!(h.fetch(TEMPLATE, 1, Want::Lines(0..3), Instant::now(), |a| a.marks.len()).unwrap(), 1);
            assert!(matches!(h.fetch(TREE, 1, Want::Children(None, 0..1), Instant::now(), |_| ()), Err(Error::Stale)));
            assert!(h.fetch(TREE, 0, Want::Children(Some(999_999), 0..1), Instant::now(), |_| ()).is_err());
        }
        // Not a model after all: the arm that shows it (text, here).
        let q = d.join("noise");
        std::fs::write(&q, b"plain text, no ending").unwrap();
        let h = Host::<Session>::open(Files::path(&q), "text", Offer::terminal("en-GB", 80, 24), Instant::now()).unwrap();
        assert!(!matches!(h.session(), Some(Session::Models(_))));
        std::fs::remove_dir_all(d).unwrap();
    }

    #[cfg(feature = "neural_networks")]
    #[test]
    fn an_onnx_model_is_netron_in_the_desktop_app_and_a_tree_in_the_terminal_app() {
        let d = crate::neural::tests::folder("preview");
        let p = d.join("net.onnx");
        std::fs::write(&p, crate::neural::tests::onnx_bytes()).unwrap();
        let mut h = Host::<Session>::open(Files::path(&p), "netron", Offer::desktop("en-GB", 800, 600), Instant::now()).unwrap();
        assert_eq!(h.view_kind(), Kind::Web);
        let web = h.view(|a| matches!(a.blocks[0].block, Block::Web { .. }) && a.serves == [(0, 0..u64::MAX)]).unwrap();
        assert!(web, "the model itself, served whole by ranges");
        let mut h = Host::<Session>::open(Files::path(&p), "netron", Offer::terminal("en-GB", 80, 24), Instant::now()).unwrap();
        assert_eq!(h.view_kind(), Kind::Blocks);
        let roots = kids(&mut h, None);
        assert!(roots[0].1.starts_with(&t!("neural.inputs")), "{roots:?}");
        let inputs = kids(&mut h, Some(roots[0].0));
        assert_eq!(inputs[0].1, "image float32[batch,3,32,32]");
        // A Core ML package: Netron reads its Manifest.json, added once as file 1.
        let pkg = d.join("m.mlpackage");
        std::fs::create_dir_all(&pkg).unwrap();
        let files = Files::path(&pkg);
        let mut h = Host::<Session>::open(files.clone(), "netron", Offer::desktop("en-GB", 800, 600), Instant::now()).unwrap();
        assert_eq!(h.view(|a| a.serves.clone()).unwrap(), [(1, 0..u64::MAX)]);
        assert_eq!(files.source(1), Some(Source::Path(pkg.join("Manifest.json"))));
        std::fs::remove_dir_all(d).unwrap();
    }
}
