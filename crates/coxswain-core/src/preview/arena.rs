//! Where a view or a chunk is written (`docs/plugins/interactive.md`, "The Rust trait"). Blocks
//! hold index ranges into the arena's vectors, so nothing in it points into itself, and the
//! session lends it its strings. The host keeps one arena for the session and recycles it, so a
//! step allocates nothing once the vectors have grown to the view's size.

use std::fmt::Write as _;
use std::ops::Range;

use super::{Count, Target};

/// A text in a view: borrowed from the session, or made for this view into [`Arena::made`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Text<'s> {
    Borrowed(&'s str),
    /// A byte range of [`Arena::made`].
    Made(Range<u32>),
}

impl Default for Text<'_> {
    fn default() -> Self {
        Text::Borrowed("")
    }
}

impl<'s> From<&'s str> for Text<'s> {
    fn from(s: &'s str) -> Self {
        Text::Borrowed(s)
    }
}

/// A named role a span is drawn in; each app maps it to the user's theme. The names are part of
/// the contract (`preview.wit`, `role`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    #[default]
    Plain,
    Heading,
    Dim,
    Strong,
    Emphasis,
    Code,
    Link,
    Keyword,
    String,
    Number,
    Comment,
    Added,
    Removed,
    Changed,
    Match,
    /// What a search found, apart from [`Role::Match`] (the move shown, a page's own `<mark>`):
    /// the host's alone (`find`), never a plugin's, so `preview.wit` has no name for it.
    Hit,
    Warning,
    Error,
}

/// A run of text in one role; a line is a range of spans.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Span<'s> {
    pub text: Text<'s>,
    pub role: Role,
    /// For [`Role::Link`]: where it goes (at most 2 KiB).
    pub link: Option<Text<'s>>,
}

/// How a thing is marked, as bit flags (`preview.wit`, `marks`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash, serde::Serialize)]
pub struct Marks(pub u8);

impl Marks {
    pub const NONE: Marks = Marks(0);
    pub const SELECTED: Marks = Marks(1);
    pub const TARGET: Marks = Marks(1 << 1);
    pub const LAST: Marks = Marks(1 << 2);
    pub const ALERT: Marks = Marks(1 << 3);
    pub const HIT: Marks = Marks(1 << 4);
    /// A thing a pick goes to. On a grid cell both apps draw it (a ring, a magenta square): the
    /// games set it only on shogi, draughts and xiangqi pieces the side to move can pick, and a
    /// plugin's grid cells never carry it (#1566).
    pub const PICKABLE: Marks = Marks(1 << 5);

    pub fn contains(self, other: Marks) -> bool {
        self.0 & other.0 == other.0
    }
}

impl std::ops::BitOr for Marks {
    type Output = Marks;
    fn bitor(self, o: Marks) -> Marks {
        Marks(self.0 | o.0)
    }
}

impl std::ops::BitOrAssign for Marks {
    fn bitor_assign(&mut self, o: Marks) {
        self.0 |= o.0;
    }
}

/// One cell of a grid: a symbol named `family:code` (empty when the cell is empty), marks, and
/// a colour drawn under it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Cell<'s> {
    pub symbol: Text<'s>,
    pub marks: Marks,
    pub tint: Tint,
}

/// A colour a file's author drew on a thing (a PGN comment's `[%csl Ge4]` squares and `[%cal]`
/// arrows): named, so each app draws it in the user's theme, as it draws roles.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Tint {
    #[default]
    None,
    Green,
    Red,
    Yellow,
    Blue,
}

impl Tint {
    /// A colour by its letter as PGN comments write it (`G`, `R`, `Y`, `B`); none for others.
    pub fn of(letter: char) -> Tint {
        match letter.to_ascii_uppercase() {
            'G' => Tint::Green,
            'R' => Tint::Red,
            'Y' => Tint::Yellow,
            'B' => Tint::Blue,
            _ => Tint::None,
        }
    }
}

/// An arrow on a grid, from a cell or point to another (column, row), in a colour.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize)]
pub struct Arrow {
    pub from: (u32, u32),
    pub to: (u32, u32),
    pub tint: Tint,
}

/// A part of a picture the user can point at or pick: a rectangle in full-size pixels and its tip.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Region<'s> {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
    pub tip: Text<'s>,
}

/// An action the user can take.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Button<'s> {
    /// The session's own id, sent back in [`super::Event::Press`].
    pub id: Text<'s>,
    pub label: Text<'s>,
    /// A suggested key ("n", "ctrl+right"), used only when it is free; may be empty.
    pub key: Text<'s>,
    pub enabled: bool,
    /// Non-empty: the app asks for a line of text first, with this prompt.
    pub prompt: Text<'s>,
    /// The line the prompt starts with (the value now, to change); may be empty.
    pub value: Text<'s>,
    /// `value` is a ready-made line, not one the user wrote: shown selected, so typing replaces it.
    pub ready: bool,
    /// What the button does, in a sentence: the desktop app's tooltip and F1's list (the
    /// terminal app's blocks show the label only); may be empty (#1358).
    pub tip: Text<'s>,
}

/// A node of a tree, fetched by parent and range.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Node {
    /// The session's own id, unique in the tree; children are fetched by it.
    pub id: u64,
    /// The label: a range of [`Arena::spans`].
    pub label: Range<u32>,
    /// One value per column of the tree: a range of [`Arena::texts`].
    pub cells: Range<u32>,
    pub children: Count,
}

/// A tree node the app opens when the view's [`Head::reveal`] changes, with where it sits: its
/// parent (none: a root), its index among the parent's children, and its children's count. The
/// node's id is `node`; `block` is the tree's block id (#1358).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub struct Open {
    pub block: u32,
    #[serde(serialize_with = "super::view::maybe_text")]
    pub parent: Option<u64>,
    pub index: u64,
    #[serde(serialize_with = "super::view::as_text")]
    pub node: u64,
    pub children: u64,
}

/// Whether a grid's things sit in its cells (chess, a calendar) or on its points (Go, xiangqi).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum GridOn {
    #[default]
    Cells,
    Points,
}

/// What a grid's arrow keys do while it has the focus.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum GridKeys {
    /// They move a cell (or point) cursor, and Enter picks it (`Target::Cell`).
    #[default]
    Cursor,
    /// They walk the session's line, as a game's board has them: ← → `Step::By(∓1)`, Home and
    /// End `Step::First` and `Step::Last`, ↑ ↓ `Step::Aside(∓1)` (another variation), Enter
    /// `Pick(grid, Target::Item(0))` (the position shown picked: a game plays the engine line
    /// stepped through). No cursor is drawn; a click still picks a cell. A session with a play or place mode switches the
    /// grid to `Cursor` for it (a button), and back.
    Step,
}

/// Where a picture's pixels come from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PictureSource {
    /// Tiles the session makes, each a picture (PNG, JPEG, GIF or WebP, told by its signature; a plugin's are PNG only):
    /// none, one picture fetched as tile (0, 0, 0); some(n), tiles
    /// of n x n pixels at levels 0 (full size) up, each half the last.
    Tiles(Option<u32>),
    /// A range of a file handed in, which the app decodes; `mime` indexes [`Arena::texts`].
    File {
        file: u32,
        range: Range<u64>,
        mime: u32,
    },
}

/// One block of a view. Every `u32` naming a text indexes [`Arena::texts`]; every range indexes
/// the arena vector its comment names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Block {
    /// Short text, sent whole: a range of [`Arena::lines`].
    Note { lines: Range<u32> },
    /// Name and value pairs: a range of [`Arena::pairs`]; `roles` a range of [`Arena::roles`],
    /// empty when every value is plain, else one role per pair (its value's: an expired
    /// certificate's date in `error`).
    Fields { pairs: Range<u32>, roles: Range<u32> },
    /// Lines fetched by range; `language` (a text, empty for none) asks the app to highlight.
    /// `header` (a text) is a line drawn above the lines that scrolls sideways with them: a log's
    /// column names.
    Text {
        lines: Count,
        language: u32,
        wrap: bool,
        header: Option<u32>,
    },
    /// Bytes of a file handed in, drawn as hex; the app reads them itself.
    Bytes { file: u32, range: Range<u64> },
    /// Columns (texts) now, rows by range; sorted by (column, descending). `query`: the user may
    /// type a query, and this text is the query now (empty for none); none: no query.
    Table {
        columns: Range<u32>,
        rows: Count,
        sorted: Option<(u32, bool)>,
        query: Option<u32>,
    },
    /// Columns after the label (texts), roots by range, children by parent and range.
    Tree {
        columns: Range<u32>,
        roots: Count,
        sorted: Option<(u32, bool)>,
    },
    /// `alt` a text; `regions` a range of [`Arena::regions`]. Drawn in proportion, except that the
    /// terminal app stretches a chart to its area: a bar at least eight times as tall as wide, or
    /// two or more regions that are columns of the whole height (`docs/plugins/contract.md`).
    Picture {
        width: u32,
        height: u32,
        source: PictureSource,
        alt: u32,
        regions: Range<u32>,
    },
    /// Numbered pages, one shown; a page is fetched as a view of its own.
    Pager { pages: Count, current: u64 },
    /// Numbered steps with labels fetched by range, one current.
    Timeline { steps: Count, current: u64 },
    /// `cells` a range of [`Arena::cells`], row by row; the labels ranges of texts, each empty
    /// or `columns` (`rows`) long; `arrows` a range of [`Arena::arrows`]. At most 64 x 64.
    /// `keys`: what its arrow keys do.
    Grid {
        on: GridOn,
        keys: GridKeys,
        columns: u32,
        rows: u32,
        cells: Range<u32>,
        column_labels: Range<u32>,
        row_labels: Range<u32>,
        arrows: Range<u32>,
    },
    /// A range of [`Arena::buttons`].
    Buttons { buttons: Range<u32> },
    /// `id` and `label` texts, `options` a range of texts, `chosen` an index into them.
    Choice {
        id: u32,
        label: u32,
        options: Range<u32>,
        chosen: u32,
    },
    /// A range of a file the app's own viewer or player shows; `mime` and `alt` texts.
    /// `poster`: a picture file handed in (PNG) the player shows before it plays (a video's
    /// frame); an app that cannot play the media shows it in its place.
    Media {
        file: u32,
        range: Range<u64>,
        mime: u32,
        alt: u32,
        poster: Option<u32>,
    },
    /// `labels` a range of texts; `children` a range of [`Arena::children`]; `shown` an index.
    Tabs {
        labels: Range<u32>,
        children: Range<u32>,
        shown: u32,
    },
    /// `children` a range of [`Arena::children`], `shares` of [`Arena::shares`] (adding to 100; a share of 0 is as
    /// much room as the child draws in, a row of buttons).
    Split {
        across: bool,
        children: Range<u32>,
        shares: Range<u32>,
    },
    /// The sealed web view: `entry` a text, `serves` a range of [`Arena::serves`].
    Web { entry: u32, serves: Range<u32> },
}

/// A block in a view, with the id fetches and events name it by and its revision.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Placed {
    pub id: u32,
    pub revision: u32,
    pub block: Block,
}

/// A question the view asks before anything else; `options` a range of texts.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Ask<'s> {
    pub question: Text<'s>,
    pub options: Range<u32>,
}

/// A view's head: what is not a block.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Head<'s> {
    pub title: Text<'s>,
    /// The thing focused when the view opens: its block's index and the thing.
    pub focus: Option<(u32, Target)>,
    /// Work still going on that changes the view by itself; the host sends ticks.
    pub busy: bool,
    pub ask: Option<Ask<'s>>,
    /// A line for the status bar; may be empty.
    pub status: Text<'s>,
    /// When this changes from the last view, the app opens [`Arena::opens`] and puts a tree's
    /// cursor at [`Head::cursor`]: the session reveals a node (#1358). The same number in the next
    /// view leaves what the user opened and closed as it is.
    pub reveal: u32,
    /// A tree's cursor, applied with `reveal`: the tree's block id, the node's parent and index.
    pub cursor: Option<(u32, Option<u64>, u64)>,
    /// The app sends [`super::Event::Point`] when the user moves a tree's, a table's or a text's
    /// cursor (after a short pause): the details follow the cursor (#1358), a log keeps its place
    /// (#1452).
    pub follow: bool,
}

/// What a chunk holds; the content itself is in the arena's vectors.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Got<'s> {
    /// Nothing written (a view, not a chunk).
    #[default]
    None,
    /// [`Arena::lines`]: lines of a text block, or step labels of a timeline.
    Lines,
    /// [`Arena::rows`]: table rows, each a range of lines, one per column.
    Rows,
    /// [`Arena::nodes`].
    Nodes,
    /// One tile: a picture (PNG, JPEG, GIF or WebP).
    Tile(&'s [u8]),
    /// A page, as a view: blocks and head.
    Page,
    /// [`Arena::hits`].
    Hits,
}

/// Where a view or a chunk is written. The host empties it before each `view` or `chunk`
/// ([`Arena::recycle`]); blocks name the vectors' items by index.
#[derive(Debug, Default)]
pub struct Arena<'s> {
    pub blocks: Vec<Placed>,
    /// Labels, column names, options, ids, languages, media types, alt texts.
    pub texts: Vec<Text<'s>>,
    /// Fields: name and value.
    pub pairs: Vec<(Text<'s>, Text<'s>)>,
    /// Fields: the role a value is drawn in.
    pub roles: Vec<Role>,
    /// Styled text; a line is a range of spans.
    pub spans: Vec<Span<'s>>,
    /// Lines, as ranges of `spans`.
    pub lines: Vec<Range<u32>>,
    /// For fetched text lines: each line's own number, from 1 (a file's line under a filter),
    /// one per line in `lines`; empty when the lines are numbered by their rows.
    pub numbers: Vec<u64>,
    /// Grids' cells, row by row.
    pub cells: Vec<Cell<'s>>,
    pub regions: Vec<Region<'s>>,
    pub buttons: Vec<Button<'s>>,
    /// Grid arrows.
    pub arrows: Vec<Arrow>,
    /// Containers' children, by block index (always later than the container's).
    pub children: Vec<u32>,
    /// Split shares in percent.
    pub shares: Vec<u8>,
    /// Web view: files served, (file, range).
    pub serves: Vec<(u32, Range<u64>)>,
    /// Fetched table rows: each a range of `lines`, one per column.
    pub rows: Vec<Range<u32>>,
    pub nodes: Vec<Node>,
    pub hits: Vec<u64>,
    /// Tree nodes to open, with [`Head::reveal`].
    pub opens: Vec<Open>,
    /// Marks on fetched things (search hits, the selected row).
    pub marks: Vec<(Target, Marks)>,
    /// Texts made for this view, by byte range ([`Text::Made`]).
    pub made: String,
    pub head: Head<'s>,
    /// What a chunk holds.
    pub got: Got<'s>,
    /// What the session needs to come back to this view in a new session (at most
    /// [`super::MAX_STATE`] bytes). Written by `view`; the host keeps a copy.
    pub state: Vec<u8>,
}

/// Empties `v` and gives it another element type of the same layout (here: the same type with
/// another lifetime), keeping its buffer. Collecting a `vec::IntoIter` through `map` reuses the
/// allocation in place; that is an optimisation of the standard library, not a promise, so
/// `recycle_keeps_capacity` holds it to it.
fn reuse<T, U>(mut v: Vec<T>) -> Vec<U> {
    v.clear();
    v.into_iter().map(|_| unreachable!()).collect()
}

impl<'s> Arena<'s> {
    /// The arena emptied and lent for another lifetime, every buffer kept.
    pub fn recycle<'t>(self) -> Arena<'t> {
        let Arena {
            mut blocks,
            texts,
            pairs,
            mut roles,
            spans,
            mut lines,
            mut numbers,
            cells,
            regions,
            buttons,
            mut arrows,
            mut children,
            mut shares,
            mut serves,
            mut rows,
            mut nodes,
            mut hits,
            mut marks,
            mut opens,
            mut made,
            head: _,
            got: _,
            mut state,
        } = self;
        blocks.clear();
        roles.clear();
        lines.clear();
        numbers.clear();
        rows.clear();
        arrows.clear();
        children.clear();
        shares.clear();
        serves.clear();
        nodes.clear();
        hits.clear();
        marks.clear();
        opens.clear();
        made.clear();
        state.clear();
        Arena {
            blocks,
            texts: reuse(texts),
            pairs: reuse(pairs),
            roles,
            spans: reuse(spans),
            lines,
            numbers,
            cells: reuse(cells),
            regions: reuse(regions),
            buttons: reuse(buttons),
            arrows,
            children,
            shares,
            serves,
            rows,
            nodes,
            hits,
            marks,
            opens,
            made,
            head: Head::default(),
            got: Got::None,
            state,
        }
    }

    /// The string a text names.
    pub fn str<'a>(&'a self, t: &Text<'a>) -> &'a str {
        match t {
            Text::Borrowed(s) => s,
            Text::Made(r) => &self.made[r.start as usize..r.end as usize],
        }
    }

    /// A text made for this view (a status line with a number), written into [`Arena::made`].
    pub fn make(&mut self, args: std::fmt::Arguments<'_>) -> Text<'s> {
        let start = self.made.len() as u32;
        let _ = self.made.write_fmt(args);
        Text::Made(start..self.made.len() as u32)
    }

    /// Adds a text; its index.
    pub fn text(&mut self, t: impl Into<Text<'s>>) -> u32 {
        self.texts.push(t.into());
        self.texts.len() as u32 - 1
    }

    /// Adds texts; their range.
    pub fn texts<T: Into<Text<'s>>>(&mut self, ts: impl IntoIterator<Item = T>) -> Range<u32> {
        let start = self.texts.len() as u32;
        self.texts.extend(ts.into_iter().map(Into::into));
        start..self.texts.len() as u32
    }

    /// Adds a line of spans; its index in [`Arena::lines`].
    pub fn line(&mut self, spans: impl IntoIterator<Item = Span<'s>>) -> u32 {
        let start = self.spans.len() as u32;
        self.spans.extend(spans);
        self.lines.push(start..self.spans.len() as u32);
        self.lines.len() as u32 - 1
    }

    /// Adds a block; its index in the view (0 is the root).
    pub fn block(&mut self, id: u32, revision: u32, block: Block) -> u32 {
        self.blocks.push(Placed {
            id,
            revision,
            block,
        });
        self.blocks.len() as u32 - 1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recycle_keeps_capacity() {
        let owned = String::from("a session's text");
        let mut a: Arena<'static> = Arena::default();
        let caps = {
            let mut b = a.recycle();
            for _ in 0..100 {
                b.text(owned.as_str());
                b.pairs.push((owned.as_str().into(), Text::default()));
                b.line([Span {
                    text: owned.as_str().into(),
                    ..Span::default()
                }]);
                b.cells.push(Cell::default());
                b.regions.push(Region::default());
                b.buttons.push(Button::default());
                let made = b.make(format_args!("{}", 12345));
                assert_eq!(b.str(&made), "12345");
            }
            b.block(0, 0, Block::Note { lines: 0..1 });
            b.roles.push(Role::Warning);
            let caps = [
                b.texts.capacity(),
                b.pairs.capacity(),
                b.spans.capacity(),
                b.cells.capacity(),
                b.regions.capacity(),
                b.buttons.capacity(),
                b.lines.capacity(),
                b.made.capacity(),
            ];
            a = b.recycle();
            caps
        };
        assert!(a.texts.is_empty() && a.blocks.is_empty() && a.made.is_empty() && a.roles.is_empty());
        assert_eq!(
            caps,
            [
                a.texts.capacity(),
                a.pairs.capacity(),
                a.spans.capacity(),
                a.cells.capacity(),
                a.regions.capacity(),
                a.buttons.capacity(),
                a.lines.capacity(),
                a.made.capacity(),
            ]
        );
    }
}
