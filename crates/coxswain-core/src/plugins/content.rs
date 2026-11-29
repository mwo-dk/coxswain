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

const KIB: usize = 1024;
const MIB: usize = 1024 * KIB;
pub const MAX_TITLE: usize = 256;
pub const MAX_TEXT: usize = 16 * MIB;
pub const MAX_COLUMNS: usize = 256;
pub const MAX_ROWS: usize = 1000;
pub const MAX_CELL: usize = 64 * KIB;
pub const MAX_TREE_NODES: usize = 100_000;
pub const MAX_TREE_DEPTH: u32 = 256;
pub const MAX_LABEL: usize = 4 * KIB;
pub const MAX_PICTURE: usize = 32 * MIB;
pub const MAX_BOARD_SIDE: u8 = 32;
pub const MAX_PIECE: usize = 16;
pub const MAX_PIECES: usize = 255;
pub const MAX_TABLE: usize = 16 * MIB;
pub const MAX_PICTURE_SIDE: u32 = 16_384;
pub const MAX_PICTURE_PIXELS: u64 = 64_000_000;
/// All a result's strings and bytes together, counted by the engine while it lifts them.
pub const MAX_RESULT: usize = 64 * MIB;
pub const MAX_STRINGS: usize = 1_000_000;
pub const MAX_MOVES: usize = 10_000;
pub const MAX_MOVE: usize = 64;
pub const MAX_FIELDS: usize = 256;
pub const MAX_FIELD_NAME: usize = 256;
pub const MAX_FIELD_VALUE: usize = 64 * KIB;
/// A plugin's error message is cut to this.
pub const MAX_ERROR: usize = KIB;

const PNG: &[u8] = b"\x89PNG\r\n\x1a\n";

fn len(what: &str, s: &str, max: usize) -> Result<(), String> {
    if s.len() > max {
        Err(format!("{what} is longer than {max} bytes"))
    } else {
        Ok(())
    }
}

fn count<T>(what: &str, v: &[T], max: usize) -> Result<(), String> {
    if v.len() > max {
        Err(format!("more than {max} {what}"))
    } else {
        Ok(())
    }
}

impl Preview {
    /// Every limit and shape `wit/plugin.wit` states; the reason when one is broken.
    pub fn check(&self) -> Result<(), String> {
        if self.strings() > MAX_STRINGS {
            return Err(format!("more than {MAX_STRINGS} strings"));
        }
        len("the title", &self.title, MAX_TITLE)?;
        len("the text", &self.text, MAX_TEXT)?;
        match &self.content {
            Content::Text(t) => len("the text content", t, MAX_TEXT),
            Content::Table(t) => {
                count("columns", &t.columns, MAX_COLUMNS)?;
                count("rows", &t.rows, MAX_ROWS)?;
                let mut bytes = 0;
                for c in &t.columns {
                    len("a column name", c, MAX_CELL)?;
                    bytes += c.len();
                }
                for (i, r) in t.rows.iter().enumerate() {
                    if r.len() != t.columns.len() {
                        return Err(format!(
                            "row {i} has {} cells for {} columns",
                            r.len(),
                            t.columns.len()
                        ));
                    }
                    for c in r {
                        len("a cell", c, MAX_CELL)?;
                        bytes += c.len();
                    }
                }
                if bytes > MAX_TABLE {
                    return Err(format!("the table is larger than {} MiB", MAX_TABLE / MIB));
                }
                match t.total {
                    Some(n) if n < t.rows.len() as u64 => Err(format!(
                        "a total of {n} rows, fewer than the {} given",
                        t.rows.len()
                    )),
                    _ => Ok(()),
                }
            }
            Content::Tree(nodes) => {
                count("tree nodes", nodes, MAX_TREE_NODES)?;
                let mut before: Option<u32> = None;
                for (i, n) in nodes.iter().enumerate() {
                    let most = before.map_or(0, |d| d + 1);
                    if n.depth > most || n.depth > MAX_TREE_DEPTH {
                        return Err(format!(
                            "tree node {i} has depth {}, at most {} there",
                            n.depth,
                            most.min(MAX_TREE_DEPTH)
                        ));
                    }
                    len("a tree label", &n.label, MAX_LABEL)?;
                    len("a tree detail", &n.detail, MAX_LABEL)?;
                    before = Some(n.depth);
                }
                Ok(())
            }
            Content::Picture(p) => {
                if p.data.len() > MAX_PICTURE {
                    return Err(format!(
                        "the picture is larger than {} MiB",
                        MAX_PICTURE / MIB
                    ));
                }
                len("the alt text", &p.alt, MAX_LABEL)?;
                match p.format {
                    PictureFormat::Png
                        if p.data.len() < 24
                            || !p.data.starts_with(PNG)
                            || p.data.get(12..16) != Some(b"IHDR") =>
                    {
                        Err("the PNG picture has no PNG signature and header".into())
                    }
                    PictureFormat::Png => {
                        let side =
                            |at: usize| u32::from_be_bytes(p.data[at..at + 4].try_into().unwrap());
                        let (w, h) = (side(16), side(20));
                        if w == 0
                            || h == 0
                            || w > MAX_PICTURE_SIDE
                            || h > MAX_PICTURE_SIDE
                            || u64::from(w) * u64::from(h) > MAX_PICTURE_PIXELS
                        {
                            Err(format!(
                                "the PNG picture is {w} by {h} pixels, at most {MAX_PICTURE_SIDE} a side and 64 megapixels"
                            ))
                        } else {
                            Ok(())
                        }
                    }
                    PictureFormat::Svg if std::str::from_utf8(&p.data).is_err() => {
                        Err("the SVG picture is not UTF-8".into())
                    }
                    _ => Ok(()),
                }
            }
            Content::Game(g) => {
                count("fields", &g.fields, MAX_FIELDS)?;
                count("moves", &g.moves, MAX_MOVES)?;
                count("pieces", &g.pieces, MAX_PIECES)?;
                for p in &g.pieces {
                    if p.is_empty() {
                        return Err("a piece without a name".into());
                    }
                    len("a piece", p, MAX_PIECE)?;
                }
                for f in &g.fields {
                    len("a field name", &f.name, MAX_FIELD_NAME)?;
                    len("a field value", &f.value, MAX_FIELD_VALUE)?;
                }
                for m in &g.moves {
                    len("a move", m, MAX_MOVE)?;
                }
                if g.positions.len() != g.moves.len() + 1 {
                    return Err(format!(
                        "{} positions for {} moves, not one more",
                        g.positions.len(),
                        g.moves.len()
                    ));
                }
                for (i, b) in g.positions.iter().enumerate() {
                    if !(1..=MAX_BOARD_SIDE).contains(&b.files)
                        || !(1..=MAX_BOARD_SIDE).contains(&b.ranks)
                    {
                        return Err(format!(
                            "position {i} is {} by {}, each side 1 to {MAX_BOARD_SIDE}",
                            b.files, b.ranks
                        ));
                    }
                    if b.squares.len() != b.files as usize * b.ranks as usize {
                        return Err(format!(
                            "position {i} has {} squares for {} by {}",
                            b.squares.len(),
                            b.files,
                            b.ranks
                        ));
                    }
                    if let Some(s) = b.squares.iter().find(|&&s| usize::from(s) > g.pieces.len()) {
                        return Err(format!(
                            "position {i} names piece {s} of {}",
                            g.pieces.len()
                        ));
                    }
                }
                Ok(())
            }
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
                .unwrap_or_else(|e| panic!("{e}: {c:?}"));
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
    fn an_error_message_shows_as_one_plain_short_line() {
        let m = plain_error(&format!("bad\nline\u{202E}{}", "é".repeat(MAX_ERROR)));
        assert!(
            m.len() <= MAX_ERROR && m.starts_with("bad\u{FFFD}line\u{FFFD}"),
            "{m:?}"
        );
        assert!(!m.chars().any(|c| c.is_control()));
    }
}
