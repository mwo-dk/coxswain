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

/// Why an SVG picture from a plugin is refused, for now.
pub const SVG_REFUSED: &str = "SVG pictures from plugins are not supported yet; send a PNG";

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
                        p.add(|| {
                            format!(
                                "tree node {i} has depth {}, at most {} there",
                                n.depth,
                                most.min(MAX_TREE_DEPTH)
                            )
                        });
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
            p.add(|| {
                format!(
                    "row {i} has {} cells for {} columns",
                    r.len(),
                    t.columns.len()
                )
            });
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
        p.add(|| format!("a total of {n} rows, fewer than the {} given", t.rows.len()));
    }
}

fn picture(p: &mut Problems, pic: &Picture) {
    if pic.data.len() > MAX_PICTURE {
        p.add(|| format!("the picture is larger than {} MiB", MAX_PICTURE / MIB));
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
        // Drawn only once it can be in a process of its own with limits on memory and time.
        PictureFormat::Svg => p.add(|| SVG_REFUSED.into()),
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
        p.add(|| {
            format!(
                "{} positions for {} moves, not one more",
                g.positions.len(),
                g.moves.len()
            )
        });
    }
    for (i, b) in g.positions.iter().take(MAX_MOVES + 2).enumerate() {
        if p.full() {
            return;
        }
        if !(1..=MAX_BOARD_SIDE).contains(&b.files) || !(1..=MAX_BOARD_SIDE).contains(&b.ranks) {
            p.add(|| {
                format!(
                    "position {i} is {} by {}, each side 1 to {MAX_BOARD_SIDE}",
                    b.files, b.ranks
                )
            });
        }
        if b.squares.len() != b.files as usize * b.ranks as usize {
            p.add(|| {
                format!(
                    "position {i} has {} squares for {} by {}",
                    b.squares.len(),
                    b.files,
                    b.ranks
                )
            });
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

/// What a plugin's text may not carry onto a screen: C0 and C1 controls (but for line breaks
/// and tabs where they are kept), and the direction overrides and isolates that reorder what is
/// around them. Joiners, variation selectors, soft hyphens and the direction marks Persian and
/// Hebrew need stay.
pub fn unsafe_char(c: char) -> bool {
    c.is_control() || matches!(c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
}

/// A plugin's text as it is shown: its line breaks (CRLF made LF) and tabs kept, `unsafe_char`s
/// replaced.
pub fn shown(s: &str) -> String {
    s.replace("\r\n", "\n")
        .chars()
        .map(|c| {
            if c != '\n' && c != '\t' && unsafe_char(c) {
                '\u{FFFD}'
            } else {
                c
            }
        })
        .collect()
}

/// A cell, a label, a field, a title: one line, shown, its line breaks and tabs replaced too.
pub fn line(s: &str) -> String {
    s.chars()
        .map(|c| if unsafe_char(c) { '\u{FFFD}' } else { c })
        .collect()
}

/// The widest a table's column is drawn in plain lines.
const COLUMN: usize = 40;
/// The most `lines` writes: past it, a line saying how much more there is.
pub const MAX_LINES_TEXT: usize = 4 * MIB;
/// The most moves a game's list shows.
pub const MAX_MOVES_SHOWN: usize = 2000;

/// The preview as plain lines, as the terminal app shows it: its title, then its content, at
/// most `MAX_LINES_TEXT` (a mark says what is left out). A picture is named with its alt text
/// (it is drawn in the desktop app); a game shows its fields, its moves, then the board before
/// the first move and after each move, as many as fit.
pub fn lines(p: &Preview) -> String {
    // shortcut: columns counted in characters, so wide letters (CJK) misalign; unicode-width if asked.
    let width = |s: &str| s.chars().count();
    let mut out = format!("{}\n\n", line(&p.title));
    let fit = |s: &str, w: usize| {
        let mut t = String::new();
        for c in s.chars() {
            if width(&t) + 1 > w {
                t.push('…');
                break;
            }
            t.push(c);
        }
        let pad = w.saturating_sub(width(&t));
        t + &" ".repeat(pad)
    };
    let full = |out: &String| out.len() >= MAX_LINES_TEXT;
    let more = |out: &mut String, n: usize| {
        out.push_str(&format!("\n{}\n", crate::t!("plugins.more", "n" => n)))
    };
    match &p.content {
        Content::Text(t) => {
            let t = shown(t);
            let cut = (0..=MAX_LINES_TEXT.min(t.len()))
                .rev()
                .find(|&i| t.is_char_boundary(i))
                .unwrap_or(0);
            out.push_str(&t[..cut]);
            if cut < t.len() {
                more(&mut out, t[cut..].lines().count());
            }
        }
        Content::Table(t) => {
            let cells = |r: &[String]| r.iter().map(|c| line(c)).collect::<Vec<_>>();
            let head = cells(&t.columns);
            let rows: Vec<Vec<String>> = t.rows.iter().map(|r| cells(r)).collect();
            let widths: Vec<usize> = (0..head.len())
                .map(|i| {
                    std::iter::once(&head)
                        .chain(&rows)
                        .map(|r| width(&r[i]))
                        .max()
                        .unwrap_or(0)
                        .min(COLUMN)
                })
                .collect();
            let row = |r: &[String]| {
                r.iter()
                    .zip(&widths)
                    .map(|(c, w)| fit(c, *w))
                    .collect::<Vec<_>>()
                    .join(" │ ")
                    .trim_end()
                    .to_string()
            };
            out.push_str(&row(&head));
            out.push('\n');
            out.push_str(
                &widths
                    .iter()
                    .map(|w| "─".repeat(*w))
                    .collect::<Vec<_>>()
                    .join("─┼─"),
            );
            out.push('\n');
            for (i, r) in rows.iter().enumerate() {
                if full(&out) {
                    more(&mut out, rows.len() - i);
                    break;
                }
                out.push_str(&row(r));
                out.push('\n');
            }
            if let Some(n) = t.total.filter(|n| *n > t.rows.len() as u64) {
                out.push_str(&format!(
                    "\n{}\n",
                    crate::t!("plugins.rows_of", "shown" => t.rows.len(), "total" => n)
                ));
            }
        }
        Content::Tree(nodes) => {
            for (i, n) in nodes.iter().enumerate() {
                if full(&out) {
                    more(&mut out, nodes.len() - i);
                    break;
                }
                let detail = if n.detail.is_empty() {
                    String::new()
                } else {
                    format!("  {}", line(&n.detail))
                };
                out.push_str(&format!(
                    "{}{}{detail}\n",
                    "  ".repeat(n.depth.min(64) as usize),
                    line(&n.label)
                ));
            }
        }
        Content::Picture(pic) => {
            // A PNG: `check` refuses an SVG for now.
            let format = "PNG";
            out.push_str(&format!("{}\n\n{}\n", crate::t!("plugins.picture_tui", "format" => format, "size" => crate::settings::human(pic.data.len() as u64)), line(&pic.alt)));
        }
        Content::Game(g) => {
            for (i, f) in g.fields.iter().enumerate() {
                if full(&out) {
                    more(&mut out, g.fields.len() - i);
                    break;
                }
                out.push_str(&format!("{}: {}\n", line(&f.name), line(&f.value)));
            }
            // Ten moves a line.
            let shown_moves: Vec<String> = g
                .moves
                .iter()
                .take(MAX_MOVES_SHOWN)
                .enumerate()
                .map(|(i, m)| format!("{}. {}", i + 1, line(m)))
                .collect();
            out.push('\n');
            for ten in shown_moves.chunks(10) {
                out.push_str(&ten.join("  "));
                out.push('\n');
            }
            if g.moves.len() > MAX_MOVES_SHOWN {
                more(&mut out, g.moves.len() - MAX_MOVES_SHOWN);
            }
            let pieces: Vec<String> = g.pieces.iter().map(|p| line(p)).collect();
            let w = pieces.iter().map(|p| width(p)).max().unwrap_or(1).max(1);
            for (i, b) in g.positions.iter().enumerate() {
                if full(&out) {
                    more(&mut out, g.positions.len() - i);
                    break;
                }
                let head = match i {
                    0 => crate::t!("plugins.game_start"),
                    i => format!("{i}. {}", line(&g.moves[i - 1])),
                };
                out.push_str(&format!("\n{head}\n"));
                for row in b.squares.chunks(usize::from(b.files.max(1))) {
                    let cells: Vec<String> = row
                        .iter()
                        .map(|&s| {
                            if s == 0 {
                                fit("·", w)
                            } else {
                                fit(&pieces[usize::from(s) - 1], w)
                            }
                        })
                        .collect();
                    out.push_str(cells.join(" ").trim_end());
                    out.push('\n');
                }
            }
        }
    }
    out
}

/// `bytes` in base64, for the desktop app (a picture's `data:` address, a board's squares).
pub fn base64(bytes: &[u8]) -> String {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shown_keeps_what_scripts_need_and_replaces_what_reorders() {
        // Persian with a zero-width non-joiner, Hebrew with a right-to-left mark, an emoji with
        // its variation selector: kept. Controls and overrides: replaced. CRLF: LF.
        let fa = "می\u{200C}خواهم";
        let he = "שלום\u{200F} 12";
        assert_eq!(shown(fa), fa);
        assert_eq!(shown(he), he);
        assert_eq!(shown("\u{2764}\u{FE0F}"), "\u{2764}\u{FE0F}");
        assert_eq!(
            shown("a\r\nb\u{202E}c\u{2066}d\u{1b}e\u{85}f"),
            "a\nb\u{FFFD}c\u{FFFD}d\u{FFFD}e\u{FFFD}f"
        );
        assert_eq!(line("a\nb\tc"), "a\u{FFFD}b\u{FFFD}c");
    }

    #[test]
    fn lines_stay_within_their_bound() {
        let p = |content| Preview {
            title: "t".into(),
            text: String::new(),
            content,
        };
        let board = Board {
            files: 32,
            ranks: 32,
            squares: vec![1; 1024],
        };
        let g = Game {
            fields: vec![],
            pieces: vec!["wK".into()],
            moves: vec!["a1-a2".into(); 10_000],
            positions: vec![board; 10_001],
        };
        let out = lines(&p(Content::Game(g)));
        assert!(out.len() < MAX_LINES_TEXT + 64 * 1024, "{}", out.len());
        assert!(
            out.trim_end()
                .lines()
                .last()
                .is_some_and(|l| l.starts_with('…')),
            "a mark at the end"
        );
        let text = lines(&p(Content::Text("x\n".repeat(4 * MIB))));
        assert!(text.len() < MAX_LINES_TEXT + 1024);
    }

    #[test]
    fn lines_show_each_kind_plainly() {
        let p = |content| Preview {
            title: "T\u{202e}x".into(),
            text: String::new(),
            content,
        };
        assert!(
            lines(&p(Content::Text("a\u{1b}[31m\tb\nc".into())))
                .starts_with("T\u{fffd}x\n\na\u{fffd}[31m\tb\nc")
        );
        let tree = lines(&p(Content::Tree(vec![
            TreeNode {
                depth: 0,
                label: "root".into(),
                detail: String::new(),
            },
            TreeNode {
                depth: 1,
                label: "leaf".into(),
                detail: "1 KiB".into(),
            },
        ])));
        assert!(tree.ends_with("root\n  leaf  1 KiB\n"), "{tree}");
        let g = lines(&p(Content::Game(Game {
            fields: vec![],
            pieces: vec!["K".into(), "q".into()],
            moves: vec!["Ka2".into()],
            positions: vec![
                Board {
                    files: 2,
                    ranks: 2,
                    squares: vec![1, 0, 0, 2],
                },
                Board {
                    files: 2,
                    ranks: 2,
                    squares: vec![0, 0, 1, 2],
                },
            ],
        })));
        assert!(
            g.contains("\n1. Ka2\n")
                && g.contains("K ·\n· q\n")
                && g.contains("1. Ka2\n· ·\nK q\n"),
            "{g}"
        );
    }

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
                data: b"<svg/>".to_vec(),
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
        assert!(
            e[0].starts_with("tree node 0 has depth 4294967295, at most 0"),
            "{e:?}"
        );
        assert!(
            e[1].starts_with("tree node 2 has depth 4294967295, at most 1"),
            "{e:?}"
        );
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
