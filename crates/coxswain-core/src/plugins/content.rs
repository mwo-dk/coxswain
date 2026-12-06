//! What a plugin returns (`wit/plugin.wit`'s types), as Coxswain's own types, whichever engine
//! ran it, and the contract's limits checked on them.

/// A file's preview from a plugin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Preview {
    pub title: String,
    /// For Find and Ask.
    pub text: String,
    pub content: Content,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Content {
    Text(String),
    Table(Table),
    Tree(Vec<TreeNode>),
    Picture(Picture),
    Game(Game),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Table {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<String>>,
    pub total: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TreeNode {
    pub depth: u32,
    pub label: String,
    pub detail: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PictureFormat {
    Png,
    Svg,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Picture {
    pub format: PictureFormat,
    pub data: Vec<u8>,
    pub alt: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Field {
    pub name: String,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Board {
    pub files: u8,
    pub ranks: u8,
    /// 0 empty, n the game's piece n (1-based).
    pub squares: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Game {
    pub fields: Vec<Field>,
    pub pieces: Vec<String>,
    pub moves: Vec<String>,
    pub positions: Vec<Board>,
}

pub use super::limits::*;

const PNG: &[u8] = b"\x89PNG\r\n\x1a\n";

/// At most this many broken rules are named; the rest are counted only by the first being there.
pub const MAX_PROBLEMS: usize = 20;

/// The broken rules found so far, at most `MAX_PROBLEMS`. Once it is full nothing more is
/// formatted, and the loops over a result's rows, cells, nodes, pieces, fields, moves and
/// positions stop: the check runs outside the plugin's fuel and deadline.
#[derive(Default)]
struct Problems(Vec<String>);

#[cfg(test)]
thread_local! {
    /// Messages formatted on this thread, so a test can count the work without a clock.
    static FORMATTED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

impl Problems {
    fn full(&self) -> bool {
        self.0.len() >= MAX_PROBLEMS
    }
    fn add(&mut self, m: impl FnOnce() -> String) {
        if !self.full() {
            #[cfg(test)]
            FORMATTED.with(|f| f.set(f.get() + 1));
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
}

impl Preview {
    /// Every limit and shape `wit/plugin.wit` states; every broken one (at most
    /// `MAX_PROBLEMS`, in the order they are found) when any is.
    pub fn check(&self) -> Result<(), Vec<String>> {
        let mut p = Problems::default();
        if self.strings() > MAX_STRINGS {
            p.add(|| format!("more than {MAX_STRINGS} strings"));
        }
        p.len("the title", &self.title, MAX_TITLE);
        p.len("the text", &self.text, MAX_TEXT);
        match &self.content {
            Content::Text(t) => p.len("the text content", t, MAX_TEXT),
            Content::Table(t) => table(&mut p, t),
            Content::Tree(nodes) => {
                p.count("tree nodes", nodes, MAX_TREE_NODES);
                let mut before: Option<u32> = None;
                for (i, n) in nodes.iter().take(MAX_TREE_NODES + 1).enumerate() {
                    if p.full() {
                        break;
                    }
                    let most = before.map_or(0, |d| d + 1);
                    if n.depth > most || n.depth > MAX_TREE_DEPTH {
                        p.add(|| format!(
                            "tree node {i} has depth {}, at most {} there",
                            n.depth,
                            most.min(MAX_TREE_DEPTH)
                        ));
                    }
                    p.len("a tree label", &n.label, MAX_LABEL);
                    p.len("a tree detail", &n.detail, MAX_LABEL);
                    before = Some(n.depth.min(MAX_TREE_DEPTH));
                }
            }
            Content::Picture(pic) => picture(&mut p, pic),
            Content::Game(g) => game(&mut p, g),
        }
        if p.0.is_empty() { Ok(()) } else { Err(p.0) }
    }
}

fn table(p: &mut Problems, t: &Table) {
    p.count("columns", &t.columns, MAX_COLUMNS);
    p.count("rows", &t.rows, MAX_ROWS);
    let mut bytes = 0;
    for c in t.columns.iter().take(MAX_COLUMNS + 1) {
        if p.full() {
            return;
        }
        p.len("a column name", c, MAX_CELL);
        bytes += c.len();
    }
    for (i, r) in t.rows.iter().take(MAX_ROWS + 1).enumerate() {
        if p.full() {
            return;
        }
        if r.len() != t.columns.len() {
            p.add(|| format!(
                "row {i} has {} cells for {} columns",
                r.len(),
                t.columns.len()
            ));
        }
        for c in r.iter().take(MAX_COLUMNS + 1) {
            if p.full() {
                return;
            }
            p.len("a cell", c, MAX_CELL);
            bytes += c.len();
        }
    }
    if bytes > MAX_TABLE {
        p.add(|| format!("the table is larger than {} MiB", MAX_TABLE / MIB));
    }
    if let Some(n) = t.total.filter(|&n| n < t.rows.len() as u64) {
        p.add(|| format!(
            "a total of {n} rows, fewer than the {} given",
            t.rows.len()
        ));
    }
}

fn picture(p: &mut Problems, pic: &Picture) {
    if pic.data.len() > MAX_PICTURE {
        p.add(|| format!(
            "the picture is larger than {} MiB",
            MAX_PICTURE / MIB
        ));
    }
    p.len("the alt text", &pic.alt, MAX_LABEL);
    let d = &pic.data;
    match pic.format {
        PictureFormat::Png
            if d.len() < 24 || !d.starts_with(PNG) || d.get(12..16) != Some(b"IHDR") =>
        {
            p.add(|| "the PNG picture has no PNG signature and header".into());
        }
        PictureFormat::Png => {
            let side = |at: usize| u32::from_be_bytes(d[at..at + 4].try_into().unwrap());
            let (w, h) = (side(16), side(20));
            if w == 0
                || h == 0
                || w > MAX_PICTURE_SIDE
                || h > MAX_PICTURE_SIDE
                || u64::from(w) * u64::from(h) > MAX_PICTURE_PIXELS
            {
                p.add(|| format!(
                    "the PNG picture is {w} by {h} pixels, at most {MAX_PICTURE_SIDE} a side and 64 megapixels"
                ));
            }
        }
        PictureFormat::Svg if std::str::from_utf8(d).is_err() => {
            p.add(|| "the SVG picture is not UTF-8".into());
        }
        PictureFormat::Svg => {}
    }
}

fn game(p: &mut Problems, g: &Game) {
    p.count("fields", &g.fields, MAX_FIELDS);
    p.count("moves", &g.moves, MAX_MOVES);
    p.count("pieces", &g.pieces, MAX_PIECES);
    for piece in g.pieces.iter().take(MAX_PIECES + 1) {
        if p.full() {
            return;
        }
        if piece.is_empty() {
            p.add(|| "a piece without a name".into());
        }
        p.len("a piece", piece, MAX_PIECE);
    }
    for f in g.fields.iter().take(MAX_FIELDS + 1) {
        if p.full() {
            return;
        }
        p.len("a field name", &f.name, MAX_FIELD_NAME);
        p.len("a field value", &f.value, MAX_FIELD_VALUE);
    }
    for m in g.moves.iter().take(MAX_MOVES + 1) {
        if p.full() {
            return;
        }
        p.len("a move", m, MAX_MOVE);
    }
    if g.positions.len() != g.moves.len() + 1 {
        p.add(|| format!(
            "{} positions for {} moves, not one more",
            g.positions.len(),
            g.moves.len()
        ));
    }
    for (i, b) in g.positions.iter().take(MAX_MOVES + 2).enumerate() {
        if p.full() {
            return;
        }
        if !(1..=MAX_BOARD_SIDE).contains(&b.files) || !(1..=MAX_BOARD_SIDE).contains(&b.ranks) {
            p.add(|| format!(
                "position {i} is {} by {}, each side 1 to {MAX_BOARD_SIDE}",
                b.files, b.ranks
            ));
        }
        if b.squares.len() != b.files as usize * b.ranks as usize {
            p.add(|| format!(
                "position {i} has {} squares for {} by {}",
                b.squares.len(),
                b.files,
                b.ranks
            ));
        }
        if let Some(s) = b.squares.iter().find(|&&s| usize::from(s) > g.pieces.len()) {
            p.add(|| format!("position {i} names piece {s} of {}", g.pieces.len()));
        }
    }
}

impl Preview {
    fn strings(&self) -> usize {
        2 + match &self.content {
            Content::Text(_) => 1,
            Content::Table(t) => t.columns.len() + t.rows.iter().map(Vec::len).sum::<usize>(),
            Content::Tree(n) => 2 * n.len(),
            Content::Picture(_) => 1,
            Content::Game(g) => 2 * g.fields.len() + g.pieces.len() + g.moves.len(),
        }
    }
}

/// A plugin's own error message, cut to `MAX_ERROR` with its control and disguising characters
/// replaced, so it shows as one plain line.
pub fn plain_error(m: &str) -> String {
    let mut out = String::new();
    for c in m.chars() {
        let c = if super::manifest::disguising(c) {
            '\u{FFFD}'
        } else {
            c
        };
        if out.len() + c.len_utf8() > MAX_ERROR {
            break;
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn preview(content: Content) -> Preview {
        Preview {
            title: "t".into(),
            text: String::new(),
            content,
        }
    }

    fn board(files: u8, ranks: u8) -> Board {
        Board {
            files,
            ranks,
            squares: vec![0; files as usize * ranks as usize],
        }
    }

    fn png(w: u32, h: u32) -> Vec<u8> {
        let mut b = PNG.to_vec();
        b.extend_from_slice(&13u32.to_be_bytes());
        b.extend_from_slice(b"IHDR");
        b.extend_from_slice(&w.to_be_bytes());
        b.extend_from_slice(&h.to_be_bytes());
        b
    }

    #[test]
    fn each_limit_and_shape_is_checked() {
        let table = |columns: usize, rows: Vec<Vec<String>>, total| {
            Content::Table(Table {
                columns: vec!["c".into(); columns],
                rows,
                total,
            })
        };
        let game = |moves: usize, positions: Vec<Board>| {
            Content::Game(Game {
                fields: vec![],
                pieces: vec!["wK".into()],
                moves: vec!["e4".into(); moves],
                positions,
            })
        };
        let node = |depth| TreeNode {
            depth,
            label: "n".into(),
            detail: String::new(),
        };
        let good = [
            Content::Text("x".into()),
            table(2, vec![vec!["a".into(), "b".into()]; MAX_ROWS], Some(5000)),
            Content::Tree(vec![node(0), node(1), node(2), node(1), node(0)]),
            Content::Picture(Picture {
                format: PictureFormat::Png,
                data: png(16_384, 3_000),
                alt: String::new(),
            }),
            Content::Picture(Picture {
                format: PictureFormat::Svg,
                data: b"<svg/>".to_vec(),
                alt: String::new(),
            }),
            game(
                1,
                vec![
                    board(8, 8),
                    Board {
                        files: 1,
                        ranks: 1,
                        squares: vec![1],
                    },
                ],
            ),
        ];
        for c in good {
            preview(c.clone())
                .check()
                .unwrap_or_else(|e| panic!("{e:?}: {c:?}"));
        }
        let bad = [
            table(2, vec![vec!["a".into(), "b".into()]; MAX_ROWS + 1], None),
            table(MAX_COLUMNS + 1, vec![], None),
            table(2, vec![vec!["a".into()]], None),
            table(1, vec![vec!["a".into()], vec!["b".into()]], Some(1)),
            table(1, vec![vec!["x".repeat(MAX_CELL + 1)]], None),
            Content::Tree(vec![node(1)]),
            Content::Tree(vec![node(0), node(2)]),
            Content::Tree(vec![node(0); MAX_TREE_NODES + 1]),
            Content::Picture(Picture {
                format: PictureFormat::Png,
                data: b"GIF89a".to_vec(),
                alt: String::new(),
            }),
            Content::Picture(Picture {
                format: PictureFormat::Png,
                data: PNG.to_vec(),
                alt: String::new(),
            }),
            Content::Picture(Picture {
                format: PictureFormat::Png,
                data: png(1, 1)[..16].to_vec(),
                alt: String::new(),
            }),
            Content::Picture(Picture {
                format: PictureFormat::Png,
                data: png(16_385, 1),
                alt: String::new(),
            }),
            Content::Picture(Picture {
                format: PictureFormat::Png,
                data: png(10_000, 10_000),
                alt: String::new(),
            }),
            Content::Picture(Picture {
                format: PictureFormat::Png,
                data: png(0, 1),
                alt: String::new(),
            }),
            table(1, vec![vec!["x".repeat(MAX_CELL)]; 257], None),
            Content::Picture(Picture {
                format: PictureFormat::Svg,
                data: vec![0xff, 0xfe],
                alt: String::new(),
            }),
            game(1, vec![board(8, 8)]),
            game(0, vec![board(0, 8)]),
            game(0, vec![board(33, 8)]),
            game(
                0,
                vec![Board {
                    files: 2,
                    ranks: 2,
                    squares: vec![0; 3],
                }],
            ),
            game(
                0,
                vec![Board {
                    files: 1,
                    ranks: 1,
                    squares: vec![2],
                }],
            ),
            Content::Game(Game {
                fields: vec![],
                pieces: vec![String::new()],
                moves: vec![],
                positions: vec![board(1, 1)],
            }),
            Content::Game(Game {
                fields: vec![],
                pieces: vec!["x".repeat(MAX_PIECE + 1)],
                moves: vec![],
                positions: vec![board(1, 1)],
            }),
            Content::Game(Game {
                fields: vec![],
                pieces: vec!["p".into(); 256],
                moves: vec![],
                positions: vec![board(1, 1)],
            }),
            game(MAX_MOVES + 1, vec![board(1, 1); MAX_MOVES + 2]),
        ];
        for c in bad {
            assert!(preview(c.clone()).check().is_err(), "accepted {c:?}");
        }
        let mut long = preview(Content::Text(String::new()));
        long.title = "x".repeat(MAX_TITLE + 1);
        assert!(long.check().is_err());
    }

    #[test]
    fn every_broken_rule_is_named_up_to_the_cap() {
        let mut p = preview(Content::Table(Table {
            columns: vec!["c".into()],
            rows: vec![vec![], vec!["x".repeat(MAX_CELL + 1)]],
            total: Some(0),
        }));
        p.title = "x".repeat(MAX_TITLE + 1);
        let e = p.check().unwrap_err();
        assert_eq!(e.len(), 4, "{e:?}");
        assert!(e[0].starts_with("the title"), "{e:?}");
        assert!(e[1].starts_with("row 0 has 0 cells"), "{e:?}");
        assert!(e[2].starts_with("a cell"), "{e:?}");
        assert!(e[3].starts_with("a total of 0 rows"), "{e:?}");
        // Many broken rows: the first MAX_PROBLEMS are named, in order.
        let many = preview(Content::Table(Table {
            columns: vec!["c".into()],
            rows: vec![vec![]; 100],
            total: None,
        }));
        let e = many.check().unwrap_err();
        assert_eq!(e.len(), MAX_PROBLEMS);
        assert!(e[19].starts_with("row 19 "), "{e:?}");
        // 100,000 broken rows: no message formatted past the cap.
        let huge = preview(Content::Table(Table {
            columns: vec!["c".into()],
            rows: vec![vec![]; 100_000],
            total: None,
        }));
        FORMATTED.with(|f| f.set(0));
        assert_eq!(huge.check().unwrap_err().len(), MAX_PROBLEMS);
        assert_eq!(FORMATTED.with(|f| f.get()), MAX_PROBLEMS);
        // A node past the deepest, then another: named without an overflow.
        let node = |depth| TreeNode {
            depth,
            label: String::new(),
            detail: String::new(),
        };
        let e = preview(Content::Tree(vec![node(u32::MAX), node(0), node(u32::MAX)]))
            .check()
            .unwrap_err();
        assert_eq!(e.len(), 2, "{e:?}");
        assert!(e[0].starts_with("tree node 0 has depth 4294967295, at most 0"), "{e:?}");
        assert!(e[1].starts_with("tree node 2 has depth 4294967295, at most 1"), "{e:?}");
    }

    #[test]
    fn an_error_message_shows_as_one_plain_short_line() {
        let m = plain_error(&format!("bad\nline\u{202E}{}", "é".repeat(MAX_ERROR)));
        assert!(
            m.len() <= MAX_ERROR && m.starts_with("bad\u{FFFD}line\u{FFFD}"),
            "{m:?}"
        );
        assert!(!m.chars().any(|c| c.is_control()));
    }
}
