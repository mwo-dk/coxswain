//! A view or a chunk copied out of the arena (#1827), so it outlives the call that wrote it:
//! what the terminal app draws, and as JSON what the desktop app's page gets. Every text is cut,
//! counted against one [`Budget`] and cleaned here, once for both apps.

use std::ops::Range;
use std::sync::Arc;

use serde::{Serialize, Serializer};

use super::{Arena, Arrow, BUDGET, Budget, Count, Got, GridKeys, GridOn, LONGEST, LONGEST_LINK, MAX_HITS, MAX_LINES, MAX_NODES, MAX_ROWS, Marks, Open, PictureSource, Role, Target, Text, Tint};
use crate::config::Key;
use crate::preview_keys::{self, Act};

/// The most blocks of a view.
const MOST_BLOCKS: usize = 100_000;
/// How deep containers may nest.
const DEEPEST: usize = 16;
/// The most bytes of a tile.
const TILE: usize = 32 << 20;
/// The most marks of a chunk.
const MOST_MARKS: usize = 100_000;
/// The most columns and rows of a grid.
const GRID: u32 = 64;

/// A run of text in one role.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Run {
    #[serde(rename = "t")]
    pub text: String,
    #[serde(rename = "r")]
    pub role: Role,
    #[serde(rename = "l", skip_serializing_if = "Option::is_none")]
    pub link: Option<String>,
}

/// A line of runs.
pub type Styled = Vec<Run>;

#[derive(Clone, Debug, Default, Serialize)]
pub struct Button {
    /// The session's own, as it gave it.
    pub id: String,
    pub label: String,
    /// Its key, when it may have it (`preview_keys::usable`).
    #[serde(serialize_with = "written")]
    pub key: Option<Key>,
    pub enabled: bool,
    pub prompt: String,
    /// The line its prompt starts with: the value now.
    pub value: String,
    /// That line is ready-made, not the user's: shown selected, so typing replaces it.
    pub ready: bool,
    /// What it does: a tooltip, the status line, F1's list (#1358).
    pub tip: String,
}

/// A part of a picture to point at or pick.
#[derive(Clone, Debug, Default, Serialize)]
pub struct Region {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
    pub tip: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct Node {
    #[serde(serialize_with = "as_text")]
    pub id: u64,
    pub label: Styled,
    pub cells: Vec<String>,
    pub count: Count,
}

/// Where a picture's pixels come from.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(untagged)]
pub enum Pixels {
    Tiles {
        tiles: Option<u32>,
    },
    File {
        #[serde(skip)]
        file: u32,
        /// Start and end in it.
        #[serde(rename = "file")]
        range: (u64, u64),
        mime: String,
        /// The whole file, on disk, for an app that shows it by its path.
        #[serde(skip_serializing_if = "Option::is_none")]
        path: Option<String>,
        /// A picture a program drew (a diagram, a map), not the user's file.
        made: bool,
    },
}

/// A block with what it holds ([`super::Block`] says what each is).
#[derive(Clone, Debug, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Block {
    Note {
        lines: Vec<Styled>,
    },
    /// Name, value and the value's role.
    Fields {
        pairs: Vec<(String, String, Role)>,
    },
    Text {
        count: Count,
        language: String,
        wrap: bool,
        header: Option<String>,
    },
    Bytes {
        #[serde(skip)]
        file: u32,
        start: u64,
        end: u64,
    },
    Table {
        columns: Vec<String>,
        count: Count,
        sorted: Option<(u32, bool)>,
        query: Option<String>,
    },
    Tree {
        columns: Vec<String>,
        count: Count,
        sorted: Option<(u32, bool)>,
    },
    Picture {
        width: u32,
        height: u32,
        /// None: the app cannot show it, its `alt` is.
        source: Option<Pixels>,
        alt: String,
        regions: Vec<Region>,
    },
    Pager {
        count: Count,
        current: u64,
    },
    Timeline {
        count: Count,
        current: u64,
    },
    Grid {
        points: bool,
        /// The arrows walk the session's line ([`GridKeys::Step`]).
        steps: bool,
        columns: u32,
        rows: u32,
        cells: Vec<(String, Marks, Tint)>,
        /// Empty, or one per column (row).
        column_labels: Vec<String>,
        row_labels: Vec<String>,
        arrows: Vec<Arrow>,
    },
    Buttons {
        buttons: Vec<Button>,
    },
    Choice {
        /// The session's own id.
        choice: String,
        label: String,
        options: Vec<String>,
        chosen: u32,
    },
    Media {
        #[serde(skip)]
        file: u32,
        start: u64,
        end: u64,
        mime: String,
        alt: String,
        /// The whole file, and its poster, on disk, for an app that shows them by their paths.
        #[serde(skip_serializing_if = "Option::is_none")]
        path: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        poster: Option<String>,
        #[serde(skip)]
        poster_file: Option<u32>,
    },
    Tabs {
        labels: Vec<String>,
        /// Indexes of [`View::blocks`], each later than this block's own and named once.
        children: Vec<u32>,
        shown: u32,
    },
    Split {
        across: bool,
        children: Vec<u32>,
        shares: Vec<u8>,
    },
    Web {
        entry: String,
    },
}

/// A block in a view, with the id fetches and events name it by and its revision. As JSON it
/// brings what each key does in it (`keys`) and which of them it leaves to a button (`free`).
#[derive(Clone, Debug)]
pub struct Placed {
    pub id: u32,
    pub revision: u32,
    pub block: Block,
}

impl Serialize for Placed {
    fn serialize<S: Serializer>(&self, to: S) -> Result<S::Ok, S::Error> {
        #[derive(Serialize)]
        struct Page<'a> {
            id: u32,
            revision: u32,
            #[serde(flatten)]
            block: &'a Block,
            #[serde(flatten)]
            keys: Option<Keys>,
        }
        #[derive(Serialize)]
        struct Keys {
            keys: std::collections::BTreeMap<&'static str, Act>,
            free: Vec<&'static str>,
        }
        // Buttons and a choice are the page's own controls, with keys of their own.
        let own = matches!(self.block, Block::Buttons { .. } | Block::Choice { .. });
        let acts = if own { vec![] } else { preview_keys::acts(&self.block) };
        let free = acts.iter().map(|a| a.0).filter(|k| k.parse().is_ok_and(|k| !preview_keys::taken_by(&self.block, &k))).collect();
        let keys = (!acts.is_empty()).then(|| Keys { keys: acts.into_iter().collect(), free });
        Page { id: self.id, revision: self.revision, block: &self.block, keys }.serialize(to)
    }
}

/// The thing focused when the view opens: its block's index in [`View::blocks`].
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct Focus {
    pub block: u32,
    pub target: Target,
}

/// Where a tree's cursor goes: the tree's block id, the node's parent and its index there.
#[derive(Clone, Copy, Debug, Serialize)]
pub struct Cursor {
    pub block: u32,
    #[serde(serialize_with = "maybe_text")]
    pub parent: Option<u64>,
    pub index: u64,
}

/// A question the view asks before anything else.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Ask {
    pub question: String,
    pub options: Vec<String>,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct View {
    pub title: String,
    pub status: String,
    pub busy: bool,
    pub focus: Option<Focus>,
    pub ask: Option<Ask>,
    /// None: a block no other one shows.
    pub blocks: Vec<Option<Placed>>,
    /// Tree nodes to open and a tree's cursor, applied when `reveal` changes (#1358).
    pub reveal: u32,
    pub opens: Vec<Open>,
    pub cursor: Option<Cursor>,
    /// The session wants `Event::Point` when a tree's, table's or text's cursor moves.
    pub follow: bool,
}

/// What a fetch brought: the one of these it asked for, and marks.
#[derive(Clone, Debug, Default, Serialize)]
pub struct Chunk {
    pub lines: Vec<Styled>,
    /// The lines' own numbers (from 1), one per line; empty: numbered by row.
    pub numbers: Vec<u64>,
    pub rows: Vec<Vec<Styled>>,
    pub nodes: Vec<Node>,
    /// Shared: the terminal app keeps a picture's tiles for the draws that ask again.
    #[serde(serialize_with = "base64")]
    pub tile: Arc<[u8]>,
    pub page: Option<View>,
    pub hits: Vec<u64>,
    pub marks: Vec<(Target, Marks)>,
}

impl View {
    /// The view in `a`. `built_in`: Coxswain's own preview; a plugin's buttons get neither Esc
    /// nor the ids that ask the app to act (`AppAction`). `most`: the items of one list the app
    /// takes at once.
    pub fn of(a: &Arena<'_>, built_in: bool, most: usize) -> View {
        Copy::new(a, built_in, most, false).view()
    }

    /// The block at `index`, when it is shown.
    pub fn block(&self, index: usize) -> Option<&Placed> {
        self.blocks.get(index)?.as_ref()
    }

    /// Every block shown.
    pub fn shown(&self) -> impl Iterator<Item = &Placed> + Clone {
        self.blocks.iter().flatten()
    }

    pub fn buttons(&self) -> impl Iterator<Item = &Button> {
        self.shown().flat_map(|p| match &p.block {
            Block::Buttons { buttons } => buttons.as_slice(),
            _ => &[],
        })
    }
}

impl Chunk {
    /// The chunk in `a`, as [`View::of`].
    pub fn of(a: &Arena<'_>, built_in: bool, most: usize) -> Chunk {
        let c = Copy::new(a, built_in, most, true);
        let mut chunk = Chunk { marks: a.marks.iter().take(MOST_MARKS).copied().collect(), ..Chunk::default() };
        match a.got {
            Got::None => {}
            Got::Lines => {
                chunk.lines = a.lines.iter().take(MAX_LINES as usize).map(|l| c.spans(l)).collect();
                if a.numbers.len() == a.lines.len() {
                    chunk.numbers = a.numbers.iter().take(chunk.lines.len()).copied().collect();
                }
            }
            Got::Rows => chunk.rows = a.rows.iter().take(MAX_ROWS as usize).map(|r| c.lines(r)).collect(),
            Got::Nodes => chunk.nodes = a.nodes.iter().take(MAX_NODES as usize).map(|n| Node { id: n.id, label: c.spans(&n.label), cells: c.texts(&n.cells), count: n.children }).collect(),
            Got::Tile(picture) if picture.len() <= TILE => chunk.tile = picture.into(),
            Got::Tile(_) => {}
            Got::Page => chunk.page = Some(c.view()),
            Got::Hits => chunk.hits = a.hits.iter().take(MAX_HITS as usize).copied().collect(),
        }
        chunk
    }
}

/// `v[r]`, or nothing when the range is not in `v`.
fn part<'v, T>(v: &'v [T], r: &Range<u32>) -> &'v [T] {
    v.get(r.start as usize..r.end as usize).unwrap_or(&[])
}

/// A text as both apps show it: control characters (but tab) and direction overrides replaced, so
/// a plugin or a file cannot make one text read as another. The marks Persian and Hebrew need
/// (U+200E, U+200F, U+061C) turn nothing round and stay.
pub fn clean(s: &str) -> String {
    let bad = |c: char| c != '\t' && c.is_control() || matches!(c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}');
    if s.contains(bad) { s.replace(bad, "\u{FFFD}") } else { s.into() }
}

struct Copy<'a, 'b> {
    a: &'a Arena<'b>,
    built_in: bool,
    most: usize,
    /// A pager's page: a pager inside it is dropped, so pages never nest.
    page: bool,
    /// For the texts: one past it still comes, as `…`.
    budget: Budget,
    /// For the lists' items, apart, as a list past it ends with no mark. Every line, span and text
    /// of the arena fits once (a wide table's rows); what it bounds is lists named many times over.
    listed: Budget,
}

impl<'a, 'b> Copy<'a, 'b> {
    fn new(a: &'a Arena<'b>, built_in: bool, most: usize, page: bool) -> Self {
        let once = size_of_val(&a.lines[..]) + size_of_val(&a.spans[..]) + size_of_val(&a.texts[..]);
        Copy { a, built_in, most, page, budget: Budget::new(), listed: Budget::of(BUDGET + once) }
    }
    /// A text as the session wrote it (an id, a line to edit), cut to [`LONGEST`] bytes.
    fn raw(&self, t: &Text<'_>) -> String {
        self.budget.text(self.whole(t), LONGEST)
    }
    fn whole<'t>(&'t self, t: &'t Text<'_>) -> &'t str {
        // A range out of `made` is a wrong view, drawn empty.
        match t {
            Text::Borrowed(s) => s,
            Text::Made(r) => self.a.made.get(r.start as usize..r.end as usize).unwrap_or_default(),
        }
    }
    /// The items of `v` that `r` names, each taken from the lists' budget: many blocks may name the same.
    fn items<'v, T>(&'v self, v: &'v [T], r: &Range<u32>) -> impl Iterator<Item = &'v T> {
        part(v, r).iter().take(self.most).take_while(|_| self.listed.take(size_of::<T>()))
    }
    fn text(&self, t: &Text<'_>) -> String {
        clean(&self.raw(t))
    }
    fn named(&self, i: u32) -> String {
        self.a.texts.get(i as usize).map(|t| self.text(t)).unwrap_or_default()
    }
    fn named_raw(&self, i: u32) -> String {
        self.a.texts.get(i as usize).map(|t| self.raw(t)).unwrap_or_default()
    }
    fn texts(&self, r: &Range<u32>) -> Vec<String> {
        self.items(&self.a.texts, r).map(|t| self.text(t)).collect()
    }
    fn spans(&self, r: &Range<u32>) -> Styled {
        self.items(&self.a.spans, r)
            .map(|s| Run {
                text: self.text(&s.text),
                role: s.role,
                // A link longer than a link may be, or past the budget, is left out: cut, it goes elsewhere.
                link: s.link.as_ref().map(|l| self.whole(l)).filter(|l| !l.is_empty() && l.len() <= LONGEST_LINK && self.budget.take(l.len())).map(str::to_string),
            })
            .collect()
    }
    fn lines(&self, r: &Range<u32>) -> Vec<Styled> {
        self.items(&self.a.lines, r).map(|l| self.spans(l)).collect()
    }

    /// Head and blocks. Only blocks reached from block 0 through children at later indexes are
    /// kept, each once: no cycle can be drawn.
    fn view(&self) -> View {
        let (a, h) = (self.a, &self.a.head);
        // The head first: blocks that spend the budget leave it its texts, a question its options.
        let (title, status) = (self.text(&h.title), self.text(&h.status));
        let ask = h.ask.as_ref().map(|q| Ask { question: self.text(&q.question), options: self.texts(&q.options) });
        let n = a.blocks.len();
        let mut depth: Vec<Option<usize>> = vec![None; n];
        if n > 0 {
            depth[0] = Some(0);
        }
        let mut blocks = Vec::with_capacity(n);
        for (i, p) in a.blocks.iter().take(MOST_BLOCKS).enumerate() {
            let Some(d) = depth[i] else {
                blocks.push(None);
                continue;
            };
            let (mut kids, mut left) = (vec![], vec![]);
            if let super::Block::Tabs { children, .. } | super::Block::Split { children, .. } = &p.block
                && d < DEEPEST
            {
                for (at, &c) in self.items(&a.children, children).enumerate() {
                    if c as usize > i && depth.get(c as usize) == Some(&None) {
                        depth[c as usize] = Some(d + 1);
                        kids.push(c);
                    } else {
                        left.push(at);
                    }
                }
            }
            blocks.push(self.block(&p.block, kids, &left).map(|block| Placed { id: p.id, revision: p.revision, block }));
        }
        View {
            title,
            status,
            busy: h.busy,
            // One not drawn is no focus.
            focus: h.focus.filter(|&(b, _)| blocks.get(b as usize).is_some_and(Option::is_some)).map(|(block, target)| Focus { block, target }),
            ask,
            blocks,
            reveal: h.reveal,
            opens: a.opens.iter().take(self.most).copied().collect(),
            cursor: h.cursor.map(|(block, parent, index)| Cursor { block, parent, index }),
            follow: h.follow,
        }
    }

    /// `left`: the places of the children left out, whose labels and shares go with them.
    fn block(&self, b: &super::Block, children: Vec<u32>, left: &[usize]) -> Option<Block> {
        use super::Block as B;
        let a = self.a;
        let stays = |i: &usize| left.binary_search(i).is_err();
        Some(match b {
            B::Note { lines } => Block::Note { lines: self.lines(lines) },
            B::Fields { pairs, roles } => {
                let roles = part(&a.roles, roles);
                Block::Fields { pairs: self.items(&a.pairs, pairs).enumerate().map(|(i, (k, v))| (self.text(k), self.text(v), roles.get(i).copied().unwrap_or_default())).collect() }
            }
            B::Text { lines, language, wrap, header } => Block::Text { count: *lines, language: self.named(*language), wrap: *wrap, header: header.map(|h| self.named(h)) },
            B::Bytes { file, range } => Block::Bytes { file: *file, start: range.start, end: range.end },
            B::Table { columns, rows, sorted, query } => Block::Table { columns: self.texts(columns), count: *rows, sorted: *sorted, query: query.map(|q| self.named_raw(q)) },
            B::Tree { columns, roots, sorted } => Block::Tree { columns: self.texts(columns), count: *roots, sorted: *sorted },
            B::Picture { width, height, source, alt, regions } => Block::Picture {
                width: *width,
                height: *height,
                source: Some(match source {
                    PictureSource::Tiles(n) => Pixels::Tiles { tiles: *n },
                    PictureSource::File { file, range, mime } => Pixels::File { file: *file, range: (range.start, range.end), mime: self.named(*mime), path: None, made: *file > 0 },
                }),
                alt: self.named(*alt),
                regions: self.items(&a.regions, regions).map(|r| Region { x: r.x, y: r.y, width: r.width, height: r.height, tip: self.text(&r.tip) }).collect(),
            },
            B::Pager { .. } if self.page => return None,
            B::Pager { pages, current } => Block::Pager { count: *pages, current: *current },
            B::Timeline { steps, current } => Block::Timeline { count: *steps, current: *current },
            B::Grid { on, keys, columns, rows, cells, column_labels, row_labels, arrows } => {
                let (columns, rows) = (*columns.min(&GRID), *rows.min(&GRID));
                let labels = |r: &Range<u32>, n: u32| if r.len() == n as usize { self.texts(r) } else { vec![] };
                Block::Grid {
                    points: *on == GridOn::Points,
                    steps: *keys == GridKeys::Step,
                    columns,
                    rows,
                    cells: part(&a.cells, cells).iter().take((columns * rows) as usize).map(|c| (self.text(&c.symbol), c.marks, c.tint)).collect(),
                    column_labels: labels(column_labels, columns),
                    row_labels: labels(row_labels, rows),
                    arrows: self.items(&a.arrows, arrows).filter(|w| w.from.0.max(w.to.0) < columns && w.from.1.max(w.to.1) < rows).copied().collect(),
                }
            }
            B::Buttons { buttons } => Block::Buttons {
                buttons: self
                    .items(&a.buttons, buttons)
                    .map(|b| Button {
                        id: self.raw(&b.id),
                        label: self.text(&b.label),
                        key: self.raw(&b.key).parse().ok().filter(|k| preview_keys::usable(k, self.built_in)),
                        enabled: b.enabled,
                        prompt: self.text(&b.prompt),
                        value: self.raw(&b.value),
                        ready: b.ready,
                        tip: self.text(&b.tip),
                    })
                    // Only Coxswain's own previews ask the app to act (`AppAction`).
                    .filter(|b| self.built_in || !b.id.starts_with("app:"))
                    .collect(),
            },
            B::Choice { id, label, options, chosen } => Block::Choice { choice: self.named_raw(*id), label: self.named(*label), options: self.texts(options), chosen: *chosen },
            B::Media { file, range, mime, alt, poster } => {
                Block::Media { file: *file, start: range.start, end: range.end, mime: self.named(*mime), alt: self.named(*alt), path: None, poster: None, poster_file: *poster }
            }
            B::Tabs { labels, shown, .. } => Block::Tabs {
                labels: self.texts(labels).into_iter().enumerate().filter(|(i, _)| stays(i)).map(|(_, l)| l).collect(),
                children,
                shown: shown - left.iter().filter(|&&i| i < *shown as usize).count() as u32,
            },
            B::Split { across, shares, .. } => Block::Split { across: *across, children, shares: self.items(&a.shares, shares).enumerate().filter(|(i, _)| stays(i)).map(|(_, s)| *s).collect() },
            B::Web { entry, .. } => Block::Web { entry: self.named(*entry) },
        })
    }
}

/// A node's id as text: a page's numbers are floats, which cannot hold every one.
pub(super) fn as_text<S: Serializer>(id: &u64, to: S) -> Result<S::Ok, S::Error> {
    to.collect_str(id)
}

pub(super) fn from_text<'de, D: serde::Deserializer<'de>>(from: D) -> Result<u64, D::Error> {
    <String as serde::Deserialize>::deserialize(from)?.parse().map_err(serde::de::Error::custom)
}

pub(super) fn maybe_text<S: Serializer>(id: &Option<u64>, to: S) -> Result<S::Ok, S::Error> {
    match id {
        Some(id) => to.collect_str(id),
        None => to.serialize_none(),
    }
}

fn base64<S: Serializer>(b: &Arc<[u8]>, to: S) -> Result<S::Ok, S::Error> {
    to.serialize_str(&as_base64(b))
}

/// Bytes as the page takes them.
pub fn as_base64(b: &[u8]) -> String {
    use ::base64::Engine;
    ::base64::engine::general_purpose::STANDARD.encode(b)
}

/// A key as the apps write it.
fn written<S: Serializer>(key: &Option<Key>, to: S) -> Result<S::Ok, S::Error> {
    match key {
        Some(k) => to.collect_str(k),
        None => to.serialize_none(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_turns_a_line_round_is_shown_and_what_hebrew_needs_stays() {
        assert_eq!(clean("a\u{202E}b\u{2066}\u{1b}[31m\tc"), "a\u{FFFD}b\u{FFFD}\u{FFFD}[31m\tc");
        assert_eq!(clean("\u{200F}\u{05D0}\u{200D}\u{061C}"), "\u{200F}\u{05D0}\u{200D}\u{061C}");
    }

    #[test]
    fn a_link_too_long_is_left_out_whatever_its_letters() {
        let links = ["x".repeat(LONGEST_LINK), "x".repeat(LONGEST_LINK - 1) + "\u{1F600}/more"];
        let mut a = Arena::default();
        for link in &links {
            a.line([super::super::Span { text: "to".into(), link: Some(link.as_str().into()), ..Default::default() }]);
        }
        a.got = Got::Lines;
        let lines = Chunk::of(&a, true, 100).lines;
        assert!(lines[0][0].link.is_some() && lines[1][0].link.is_none());
    }

    /// A child left out (it names no later block) takes its tab with it: the others keep theirs.
    #[test]
    fn a_tab_whose_child_is_wrong_goes_and_the_others_keep_theirs() {
        use super::super::Block as B;
        let mut a = Arena::default();
        let labels = a.texts(["A", "B", "C"]);
        a.children.extend([1, 0, 2]);
        a.block(0, 0, B::Tabs { labels, children: 0..3, shown: 2 });
        a.block(1, 0, B::Note { lines: 0..0 });
        a.block(2, 0, B::Note { lines: 0..0 });
        let v = View::of(&a, true, 100);
        let Some(Placed { block: Block::Tabs { labels, children, shown }, .. }) = v.block(0) else { panic!("{v:?}") };
        assert_eq!((labels.as_slice(), children.as_slice(), *shown), (&["A".to_string(), "C".into()][..], &[1, 2][..], 1));
    }

    /// A table as wide as the apps take, 200 rows at once: every cell comes, also with two runs
    /// in each (a hit marked in it).
    #[test]
    fn a_wide_table_keeps_every_row() {
        for runs in [1, 2] {
            let mut a = Arena::default();
            let mut rows = vec![];
            for _ in 0..200 {
                let start = a.lines.len() as u32;
                for _ in 0..2_000 {
                    a.line((0..runs).map(|_| super::super::Span { text: "0123456789".into(), ..Default::default() }));
                }
                rows.push(start..a.lines.len() as u32);
            }
            a.rows = rows;
            a.got = Got::Rows;
            let rows = Chunk::of(&a, false, 2_000).rows;
            assert_eq!(rows.len(), 200);
            assert!(rows.iter().all(|r| r.len() == 2_000 && r.iter().all(|c| c.len() == runs)), "{runs}: {:?}", rows.iter().map(Vec::len).collect::<Vec<_>>());
        }
    }

    /// Blocks that spend the whole budget leave the question its options.
    #[test]
    fn a_question_keeps_its_options_past_the_budget() {
        use super::super::{Ask as Question, Block as B};
        let long = "x".repeat(LONGEST);
        let mut a = Arena::default();
        let options = a.texts(["yes", "no"]);
        a.head.ask = Some(Question { question: "Sure?".into(), options });
        let many = a.texts((0..10_000).map(|_| long.as_str()));
        a.children.extend(1..1_000);
        a.block(0, 0, B::Split { across: false, children: 0..999, shares: 0..0 });
        for i in 1..1_000 {
            a.block(i, 0, B::Tree { columns: many.clone(), roots: super::super::Count::Exact(0), sorted: None });
        }
        let ask = View::of(&a, true, 100_000).ask.unwrap();
        assert_eq!((ask.question.as_str(), ask.options), ("Sure?", vec!["yes".to_string(), "no".into()]));
    }

    #[test]
    fn a_link_past_the_budget_is_left_out() {
        let (long, link) = ("x".repeat(LONGEST), "https://example.org/".to_string() + &"y".repeat(1_000));
        let mut a = Arena::default();
        let to = |text| super::super::Span { text, link: Some(link.as_str().into()), ..Default::default() };
        a.line([to("first".into())]);
        a.line((0..BUDGET / LONGEST).map(|_| super::super::Span { text: long.as_str().into(), ..Default::default() }));
        a.line([to("last".into())]);
        a.got = Got::Lines;
        let lines = Chunk::of(&a, true, 100_000).lines;
        assert_eq!((lines[0][0].link.as_deref(), lines[2].len()), (Some(link.as_str()), 1));
        assert_eq!(lines[2][0].link, None, "never cut");
    }

    /// Many blocks that name the same long list are cut at the budget. Counted, not timed.
    #[test]
    fn lists_named_by_many_blocks_stay_in_the_budget() {
        use super::super::{Block as B, Button as Raw};
        let mut a = Arena::default();
        a.buttons.extend((0..10_000).map(|_| Raw::default()));
        a.children.extend(1..2_000);
        a.block(0, 0, B::Split { across: false, children: 0..1_999, shares: 0..0 });
        for i in 1..2_000 {
            a.block(i, 0, B::Buttons { buttons: 0..10_000 });
        }
        let n = View::of(&a, true, 100_000).buttons().count();
        assert!(n > 10_000 && n * size_of::<Raw>() <= BUDGET, "{n} of 19,990,000");
    }
}
