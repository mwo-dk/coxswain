//! The games' grids in the terminal app's own piece art, as the games view drew its boards: a
//! grid whose symbols are of a family with art here (chess, draughts, xiangqi, shogi) gets
//! figurines on a small board, or, with room, pieces drawn from block characters
//! (`crate::pieces`) or the desktop app's pictures (`crate::pictures`), as `[chess] pieces`
//! chooses, on the colours of `[chess] board`. A board of points that is not xiangqi is a Go
//! board, drawn as the Go view drew it. Any other grid (bridge, a plugin's) is the renderer's
//! plain one.

use coxswain_core::config::{Config, Theme};
use coxswain_core::mosaic::{self, Pieces, Set};
use coxswain_core::preview::{GridOn, Marks, Tint};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use unicode_width::UnicodeWidthStr;

use super::{GridView, Pen, mix};
use crate::pieces::{self as art, DOWN, LEFT, RIGHT, UP};
use crate::pictures::{self, Picture, Placed};

/// The last move's squares: their colour halfway to this yellow.
const LAST: (u8, u8, u8) = (0xf6, 0xe0, 0x5a);
/// A selected square's, a hit's and a king in check's.
const SELECTED: (u8, u8, u8) = (0x30, 0xc0, 0xc0);
const HIT: (u8, u8, u8) = (0xff, 0x9f, 0x1c);
/// What the side to move can pick (a piece to move, one in hand to drop): magenta, apart from
/// the tints, the last move and the selection, and from the blue and wood boards' squares.
pub(super) const PICKABLE: (u8, u8, u8) = (0xd0, 0x30, 0xb0);
const ALERT: (u8, u8, u8) = (220, 30, 30);
/// The lines of a board of points (xiangqi) and the red of its Red side and of shogi's marks.
const INK: (u8, u8, u8) = (70, 50, 30);
const RED: Color = Color::Rgb(200, 20, 30);
const SHOGI_RED: Color = Color::Rgb(160, 20, 30);

pub(super) struct Boards {
    /// Squares under figurines: the light ones mixed towards the dark, so a white piece stands
    /// out on them.
    small: [Color; 2],
    /// Squares under drawn pieces and pictures, light then dark.
    squares: [Color; 2],
    pieces: Pieces,
    pictures: Option<pictures::Pieces>,
    /// This frame's pictures, drawn over their squares once every block is drawn.
    placed: Vec<Placed>,
    /// `[chess] pieces = "pictures"` in a terminal that shows none: said with the first board.
    unshown: bool,
    /// A board has been drawn.
    drew: bool,
}

impl Boards {
    /// The brown board with figurines and no pictures: until the app's settings are given.
    pub(super) fn plain() -> Boards {
        Boards::of(["#f0d9b5".into(), "#b58863".into()], Pieces::Figurines, None)
    }

    /// From `[chess] board`, `[chess] pieces`, the theme and what the terminal shows.
    pub(super) fn new(cfg: &Config, theme: &Theme) -> Boards {
        let pictures = pictures::support().map(pictures::Pieces::new);
        let unshown = cfg.chess.pieces == "pictures" && pictures.is_none();
        Boards { unshown, ..Boards::of(coxswain_core::chess::board_colours(theme, &cfg.chess.board), art::pieces(cfg), pictures) }
    }

    pub(super) fn of(colours: [String; 2], pieces: Pieces, pictures: Option<pictures::Pieces>) -> Boards {
        let [light, dark] = colours.map(|c| rgb(&c));
        Boards { small: [three_fifths(light, dark), dark], squares: [light, dark], pieces, pictures, placed: vec![], unshown: false, drew: false }
    }

    /// Draws `g` when it is a board of a family with art here; false for any other grid.
    pub(super) fn draw(&mut self, buf: &mut Buffer, pen: &Pen, g: &GridView<'_>, cursor: (u32, u32), focused: bool, area: Rect) -> bool {
        let family = g.cells.iter().find_map(|(s, _, _)| s.split_once(':').map(|(f, _)| f).filter(|f| *f != "text"));
        let cursor = focused.then_some(cursor);
        match (family, g.w, g.h, g.on) {
            (Some("chess"), ..) => self.squares_board(buf, pen, g, &mosaic::CHESS, true, cursor, area),
            (Some("draughts"), ..) => self.squares_board(buf, pen, g, &mosaic::DRAUGHTS, false, cursor, area),
            (Some("xiangqi"), 9, 10, GridOn::Points) => self.xiangqi(buf, pen, g, cursor, area),
            (Some("shogi"), 9, 9, GridOn::Cells) => self.shogi(buf, pen, g, cursor, area),
            (Some("go") | None, _, _, GridOn::Points) => self.go(buf, pen, g, cursor, area),
            _ => return false,
        }
        self.drew = true;
        true
    }

    /// Once, after the first board is drawn: whether the pictures `[chess] pieces` asks for
    /// cannot be shown here, which the status line then says (as the games view did).
    pub(super) fn pictures_unshown(&mut self) -> bool {
        self.drew && std::mem::take(&mut self.unshown)
    }

    /// After every block of a frame: the pictures over their squares, those within `clip`; a
    /// picture of the frame before that is gone is taken away.
    pub(super) fn finish(&mut self, buf: &mut Buffer, clip: Rect) {
        let placed = std::mem::take(&mut self.placed);
        if let Some(p) = self.pictures.as_mut() {
            p.place(buf, (0, 0), clip, placed);
        }
    }

    /// A board of squares (chess, draughts): as large as fits, a square twice as wide as high;
    /// chess's ranks beside it and files below, draughts' empty dark squares numbered.
    #[allow(clippy::too_many_arguments)]
    fn squares_board(&mut self, buf: &mut Buffer, pen: &Pen, g: &GridView<'_>, set: &Set, chess: bool, cursor: Option<(u32, u32)>, area: Rect) {
        let (w, h) = (g.w as u16, g.h as u16);
        let label_w: u16 = if chess { 2 } else { 0 };
        let below = u16::from(chess) + u16::from(!g.arrows.is_empty());
        let (pieces, cw, ch) = art::layout(self.pieces, set, w, h, area.width.saturating_sub(label_w), area.height.saturating_sub(below));
        let x0 = area.x + label_w.min(area.width);
        for r in 0..h {
            let y = area.y.saturating_add(r.saturating_mul(ch));
            if y.saturating_add(ch) > area.bottom() {
                break;
            }
            if chess && let Some(l) = g.rows.get(r as usize) {
                buf.set_stringn(area.x, y + ch / 2, crate::ui::fit(l, 2), 2, pen.dim);
            }
            for c in 0..w {
                let x = x0.saturating_add(c.saturating_mul(cw));
                if x.saturating_add(cw) > area.right() {
                    break;
                }
                let at = (c as u32, r as u32);
                let (sym, marks, tint) = cell(g, at);
                let dark = (r + c) % 2 == 1;
                let base = if pieces == Pieces::Figurines { self.small[dark as usize] } else { self.squares[dark as usize] };
                let colour = shade(base, g, at, marks, tint, cursor == Some(at), pen);
                let piece = letter(sym, chess);
                let square = Rect::new(x, y, cw, ch);
                if let (Pieces::Pictures, Some(p)) = (pieces, piece) {
                    self.placed.push((square, Picture::of(if chess { pictures::chess(p) } else { pictures::draughts(p) }), colour));
                }
                let figurine = piece.map(|p| art::Piece {
                    name: p,
                    figurine: if chess {
                        figurine(p)
                    } else if p.eq_ignore_ascii_case(&'k') {
                        "♚"
                    } else {
                        "●"
                    },
                    colour: if p.is_ascii_uppercase() { Color::Rgb(255, 255, 255) } else { Color::Rgb(0, 0, 0) },
                });
                let mut rows = art::square(pieces, set, figurine, cw, ch, colour);
                // Anything else on a square (a draughts square's number): at its top left.
                if piece.is_none() && !sym.is_empty() {
                    rows[0] = vec![Span::styled(crate::ui::fit(&super::symbol(sym), cw as usize), Style::default().bg(colour).fg(pen.dim.fg.unwrap_or(Color::Gray)))];
                }
                for (k, spans) in rows.into_iter().enumerate() {
                    buf.set_line(x, y + k as u16, &Line::from(spans), cw);
                }
                if marks.contains(Marks::TARGET) {
                    target(buf, square, sym.is_empty(), Color::Rgb(0x30, 0x30, 0x30));
                }
                if marks.contains(Marks::PICKABLE) {
                    pick_mark(buf, square);
                }
            }
        }
        let mut y = area.y.saturating_add(h.saturating_mul(ch));
        if chess && y < area.bottom() {
            for (c, l) in g.columns.iter().take(w as usize).enumerate() {
                let x = x0.saturating_add((c as u16).saturating_mul(cw));
                if x.saturating_add(cw) > area.right() {
                    break;
                }
                let lw = l.width().min(cw as usize) as u16;
                buf.set_stringn(x + (cw - lw) / 2, y, &*super::printable(l), lw as usize, pen.dim);
            }
            y += 1;
        }
        arrows(buf, pen, g, area, y);
    }

    /// A xiangqi board: 9 files by 10 ranks of lines on the wood, the river between the fifth
    /// and sixth ranks, the palaces' centres marked ╳, the files named above (Black's numbers)
    /// and below (Red's), the pieces as their characters in red and black; with room, light
    /// discs with their character on them, or the desktop app's pictures.
    fn xiangqi(&mut self, buf: &mut Buffer, pen: &Pen, g: &GridView<'_>, cursor: Option<(u32, u32)>, area: Rect) {
        // The session's files run a to i unflipped.
        let flipped = g.columns.first().is_some_and(|c| c != "a");
        let wood = self.small[0];
        let ink = Style::default().bg(wood).fg(Color::Rgb(INK.0, INK.1, INK.2));
        let below = 1 + u16::from(!g.arrows.is_empty());
        let (pieces, cols, rows) = art::points(self.pieces, 9, 10, area.width, area.height.saturating_sub(1 + below));
        let names = |red: bool| -> Vec<String> {
            let n: Vec<String> = if red { ["九", "八", "七", "六", "五", "四", "三", "二", "一"].map(String::from).to_vec() } else { (1..=9).map(|n| n.to_string()).collect() };
            if flipped { n.into_iter().rev().collect() } else { n }
        };
        // Each name in the middle of its point, over its file's line.
        let name_line = |red: bool, y: u16, buf: &mut Buffer| {
            if y >= area.bottom() {
                return;
            }
            let mut s = String::new();
            for name in names(red) {
                let w = (name.width() as u16).min(cols);
                let left = ((cols - w) / 2) as usize;
                s.push_str(&format!("{}{name}{}", " ".repeat(left), " ".repeat((cols - w) as usize - left)));
            }
            buf.set_stringn(area.x, y, s, area.width as usize, pen.dim);
        };
        name_line(flipped, area.y, buf);
        let fits = |x: u16, y: u16, w: u16, h: u16| x.saturating_add(w) <= area.right() && y.saturating_add(h) <= area.bottom();
        let mut y = area.y + 1;
        for row in 0..10u16 {
            let (mut grids, mut picks) = (vec![], vec![]);
            for col in 0..9u16 {
                let at = (col as u32, row as u32);
                let (sym, marks, tint) = cell(g, at);
                let bg = shade(wood, g, at, marks, tint, cursor == Some(at), pen);
                let piece = xiangqi_letter(sym);
                let (x, square) = (area.x.saturating_add(col * cols), Rect::new(area.x.saturating_add(col * cols), y, cols, rows));
                if pieces == Pieces::Figurines {
                    let style = ink.bg(bg);
                    if !fits(x, y, 2, 1) {
                        continue;
                    }
                    match piece {
                        Some(p) => {
                            let fg = if p.is_ascii_uppercase() { RED } else { Color::Rgb(0, 0, 0) };
                            buf.set_stringn(x, y, coxswain_core::xiangqi::glyph(p).to_string(), 2, style.fg(fg).add_modifier(Modifier::BOLD));
                        }
                        None => {
                            let (top, bottom, left, right) = (row == 0, row == 9, col == 0, col == 8);
                            let j = match (top, bottom, left, right) {
                                (true, _, true, _) => "┌",
                                (true, _, _, true) => "┐",
                                (_, true, true, _) => "└",
                                (_, true, _, true) => "┘",
                                (true, ..) => "┬",
                                (_, true, ..) => "┴",
                                (_, _, true, _) => "├",
                                (_, _, _, true) => "┤",
                                // The river: the lines stop at its banks.
                                _ if row == 4 => "┴",
                                _ if row == 5 => "┬",
                                _ if col == 4 && (row == 1 || row == 8) => "╳",
                                _ => "┼",
                            };
                            buf.set_stringn(x, y, format!("{j}{}", if col < 8 { "─" } else { " " }), 2, style);
                        }
                    }
                    if marks.contains(Marks::TARGET) {
                        target(buf, Rect::new(x, y, 1, 1), piece.is_none(), Color::Rgb(INK.0, INK.1, INK.2));
                    }
                    if marks.contains(Marks::PICKABLE) {
                        pick_mark(buf, Rect::new(x, y, 2, 1));
                    }
                    continue;
                }
                let edge = col == 0 || col == 8;
                let mut lines = 0;
                if row > 0 && (row != 5 || edge) {
                    lines |= UP;
                }
                if row < 9 && (row != 4 || edge) {
                    lines |= DOWN;
                }
                if col > 0 {
                    lines |= LEFT;
                }
                if col < 8 {
                    lines |= RIGHT;
                }
                let mid = if col == 4 && (row == 1 || row == 8) { '╳' } else { art::junction(lines) };
                let mut grid = art::point(cols, rows, lines, mid, ink.bg(bg));
                if let Some(p) = piece {
                    let disc = mosaic::Shape::Disc { dark: false }.draw(art::glyphs(pieces), cols as usize, rows as usize);
                    art::put(&mut grid, &disc, bg);
                    let fg = if p.is_ascii_uppercase() { RED } else { Color::Rgb(0, 0, 0) };
                    art::label(&mut grid, coxswain_core::xiangqi::glyph(p), fg, art::light());
                    if pieces == Pieces::Pictures && fits(x, y, cols, rows) {
                        let pic = Picture { lines, ink: INK, ..Picture::of(pictures::xiangqi(p)) };
                        self.placed.push((square, pic, bg));
                    }
                }
                if marks.contains(Marks::PICKABLE) {
                    picks.push(square);
                }
                grids.push((grid, marks.contains(Marks::TARGET).then_some((square, piece.is_none()))));
            }
            if pieces == Pieces::Figurines {
                y += 1;
                // The river after the fifth rank.
                if row == 4 && y < area.bottom() {
                    // As wide as a rank: the last point's cell runs one past its line.
                    buf.set_stringn(area.x, y, "│  楚 河  漢 界 │ ", area.width as usize, ink);
                    y += 1;
                }
                continue;
            }
            let (grids, targets): (Vec<art::Grid>, Vec<_>) = grids.into_iter().unzip();
            for sub in 0..rows {
                if y + sub < area.bottom() {
                    buf.set_line(area.x, y + sub, &Line::from(art::spans(&grids, sub as usize)), area.width);
                }
            }
            for (square, empty) in targets.into_iter().flatten() {
                if fits(square.x, square.y, square.width, square.height) {
                    target(buf, square, empty, Color::Rgb(INK.0, INK.1, INK.2));
                }
            }
            for square in picks {
                if fits(square.x, square.y, square.width, square.height) {
                    pick_mark(buf, square);
                }
            }
            y += rows;
        }
        name_line(!flipped, y, buf);
        arrows(buf, pen, g, area, y + 1);
    }

    /// A Go board, as the Go view drew it: the lines on the wood (the light square of
    /// `[chess] board`), the star points ╋, the columns named above and below and the rows
    /// numbered at both sides; the stones as ● on the small board, the last one ◉, or with room
    /// as discs of block characters or their pictures, the last with a red dot; the moves that
    /// go on from here as their letters in red.
    fn go(&mut self, buf: &mut Buffer, pen: &Pen, g: &GridView<'_>, cursor: Option<(u32, u32)>, area: Rect) {
        let (w, h) = (g.w as u16, g.h as u16);
        if w == 0 || h == 0 {
            return;
        }
        let wood = self.squares[0];
        let line = Style::default().bg(wood).fg(Color::Rgb(INK.0, INK.1, INK.2));
        let (pieces, cols, rows) = art::points(self.pieces, w, h, area.width.saturating_sub(8), area.height.saturating_sub(2));
        let label_w: u16 = 4;
        let fits = |x: u16, y: u16, cw: u16, ch: u16| x.saturating_add(cw) <= area.right() && y.saturating_add(ch) <= area.bottom();
        // The column names, each in the middle of its point.
        let names = {
            let mut s = " ".repeat(label_w as usize);
            for c in 0..w {
                let name = g.columns.get(c as usize).map_or("", String::as_str);
                let nw = (name.width() as u16).min(cols);
                let left = ((cols - nw) / 2) as usize;
                s.push_str(&format!("{}{}{}", " ".repeat(left), crate::ui::fit(name, nw as usize), " ".repeat((cols - nw) as usize - left)));
            }
            s
        };
        buf.set_stringn(area.x, area.y, &names, area.width as usize, pen.dim);
        let mut y = area.y + 1;
        for r in 0..h {
            let row_name = g.rows.get(r as usize).map_or("", String::as_str);
            let mut grids = vec![];
            for c in 0..w {
                let at = (c as u32, r as u32);
                let (sym, marks, tint) = cell(g, at);
                let mut bg = shade(wood, g, at, Marks(marks.0 & !Marks::LAST.0), Tint::None, cursor == Some(at), pen);
                let stone = match sym {
                    "go:b" => Some(true),
                    "go:w" => Some(false),
                    _ => None,
                };
                let letter = sym.strip_prefix("text:").and_then(|t| t.chars().next());
                let star = sym == "go:+";
                let last = marks.contains(Marks::LAST);
                if tint != Tint::None && stone.is_none() && letter.is_none() {
                    bg = toward(bg, tint_rgb(tint));
                }
                let x = area.x + label_w + c * cols;
                if pieces == Pieces::Figurines {
                    if !fits(x, y, 2, 1) {
                        continue;
                    }
                    let (glyph, style) = match (stone, letter) {
                        (Some(black), _) => (
                            if last { "◉" } else { "●" }.to_string(),
                            line.bg(bg).fg(if black { Color::Rgb(0, 0, 0) } else { Color::Rgb(255, 255, 255) }).add_modifier(Modifier::BOLD),
                        ),
                        (_, Some(l)) => (l.to_string(), line.bg(bg).fg(Color::Rgb(180, 0, 0)).add_modifier(Modifier::BOLD)),
                        _ => {
                            let (t, b, l, rr) = (r == 0, r + 1 == h, c == 0, c + 1 == w);
                            let j = match (t, b, l, rr) {
                                (true, _, true, _) => "┌",
                                (true, _, _, true) => "┐",
                                (_, true, true, _) => "└",
                                (_, true, _, true) => "┘",
                                (true, ..) => "┬",
                                (_, true, ..) => "┴",
                                (_, _, true, _) => "├",
                                (_, _, _, true) => "┤",
                                _ if star => "╋",
                                _ => "┼",
                            };
                            (j.to_string(), line.bg(bg))
                        }
                    };
                    buf.set_stringn(x, y, &glyph, 1, style);
                    buf.set_stringn(x + 1, y, if c + 1 < w { "─" } else { " " }, 1, line);
                    continue;
                }
                let mut l = 0;
                if r > 0 {
                    l |= UP;
                }
                if r + 1 < h {
                    l |= DOWN;
                }
                if c > 0 {
                    l |= LEFT;
                }
                if c + 1 < w {
                    l |= RIGHT;
                }
                let mid = if l == 15 && star { '╋' } else { art::junction(l) };
                let mut grid = art::point(cols, rows, l, mid, line.bg(bg));
                match (stone, letter) {
                    (Some(black), _) => {
                        let disc = mosaic::Shape::Disc { dark: black }.draw(art::glyphs(pieces), cols as usize, rows as usize);
                        art::put(&mut grid, &disc, bg);
                        // The last stone played: a red dot in its middle.
                        if last {
                            let under = if black { Color::Rgb(0x16, 0x16, 0x16) } else { art::light() };
                            art::label(&mut grid, '●', Color::Rgb(200, 30, 30), under);
                        }
                        if pieces == Pieces::Pictures && fits(x, y, cols, rows) {
                            let pic = Picture { lines: l, ink: INK, mark: last, ..Picture::of(pictures::go(black)) };
                            self.placed.push((Rect::new(x, y, cols, rows), pic, bg));
                        }
                    }
                    (_, Some(ch)) => art::label(&mut grid, ch, Color::Rgb(180, 0, 0), bg),
                    _ => {}
                }
                grids.push(grid);
            }
            let sub_rows = if pieces == Pieces::Figurines { 1 } else { rows };
            for sub in 0..sub_rows {
                if y + sub >= area.bottom() {
                    break;
                }
                let mid = sub == sub_rows / 2;
                if mid {
                    buf.set_stringn(area.x, y + sub, format!("{row_name:>3} "), label_w as usize, pen.dim);
                }
                if pieces != Pieces::Figurines {
                    buf.set_line(area.x + label_w, y + sub, &Line::from(art::spans(&grids, sub as usize)), area.width.saturating_sub(label_w));
                }
                let right = area.x + label_w + w * cols;
                if mid && right + 1 < area.right() {
                    buf.set_stringn(right + 1, y + sub, row_name, area.right().saturating_sub(right + 1) as usize, pen.dim);
                }
            }
            y += sub_rows;
        }
        if y < area.bottom() {
            buf.set_stringn(area.x, y, &names, area.width as usize, pen.dim);
        }
    }

    /// A shogi board: 9×9 squares on the wood, each piece its kanji, Gote's (the side at the
    /// top) after a `v`, as KIF's diagrams write them, and in red, an empty square `・`; the
    /// files ９ to １ above, the ranks 一 to 九 at the right. With room, each piece a tile
    /// pointing away from its player with its name on it, or its picture, on squares in two
    /// shades of the wood.
    fn shogi(&mut self, buf: &mut Buffer, pen: &Pen, g: &GridView<'_>, cursor: Option<(u32, u32)>, area: Rect) {
        use coxswain_core::shogi;
        // The session's files run 9 to 1 unflipped.
        let flipped = g.columns.first().is_some_and(|c| c == "1");
        let wood = self.small[0];
        let ink = Style::default().bg(wood).fg(Color::Rgb(INK.0, INK.1, INK.2));
        let files: Vec<String> = g.columns.iter().take(9).map(|c| c.chars().map(full_width).collect()).collect();
        let below = u16::from(!g.arrows.is_empty());
        let (pieces, cols, rows) = art::tiles(self.pieces, 9, 9, area.width.saturating_sub(3), area.height.saturating_sub(1 + below));
        let cols = if pieces == Pieces::Figurines { 3 } else { cols };
        let pad = " ".repeat((cols as usize / 2).saturating_sub(1));
        let head: String = files.iter().map(|f| if pieces == Pieces::Figurines { format!(" {f}") } else { format!("{pad}{f}{pad}") }).collect();
        buf.set_stringn(area.x, area.y, head, area.width as usize, pen.dim);
        let fits = |x: u16, y: u16, w: u16, h: u16| x.saturating_add(w) <= area.right() && y.saturating_add(h) <= area.bottom();
        let y0 = area.y + 1;
        for row in 0..9u16 {
            let y = y0.saturating_add(row * rows);
            if !fits(area.x, y, 0, rows) {
                break;
            }
            let (mut grids, mut picks) = (vec![], vec![]);
            for col in 0..9u16 {
                let at = (col as u32, row as u32);
                let (sym, marks, tint) = cell(g, at);
                let x = area.x.saturating_add(col * cols);
                let piece = shogi_piece(sym);
                // Gote's pieces point the other way: from the side at the bottom, the other's.
                let gote = piece.is_some_and(|p| p.sente == flipped);
                if pieces == Pieces::Figurines {
                    let style = ink.bg(shade(wood, g, at, marks, tint, cursor == Some(at), pen));
                    if !fits(x, y, 3, 1) {
                        continue;
                    }
                    match piece {
                        Some(p) => {
                            let fg = if gote { SHOGI_RED } else { Color::Rgb(0, 0, 0) };
                            buf.set_stringn(x, y, if gote { "v" } else { " " }, 1, style.fg(fg));
                            buf.set_stringn(x + 1, y, shogi::glyph(p).to_string(), 2, style.fg(fg).add_modifier(Modifier::BOLD));
                        }
                        None => {
                            buf.set_stringn(x, y, " ・", 3, style);
                        }
                    }
                    if marks.contains(Marks::TARGET) {
                        target(buf, Rect::new(x, y, 3, 1), piece.is_none(), Color::Rgb(INK.0, INK.1, INK.2));
                    }
                    if marks.contains(Marks::PICKABLE) {
                        pick_mark(buf, Rect::new(x, y, 3, 1));
                    }
                    continue;
                }
                let base = if (row + col).is_multiple_of(2) { wood } else { art::darker(wood) };
                let bg = shade(base, g, at, marks, tint, cursor == Some(at), pen);
                let square = Rect::new(x, y, cols, rows);
                let mut grid = art::blank(cols, rows, bg);
                if let Some(p) = piece {
                    let tile = mosaic::Shape::Tile { up: !gote }.draw(art::glyphs(pieces), cols as usize, rows as usize);
                    art::put(&mut grid, &tile, bg);
                    // A promoted piece's name in red, as on the desktop app's tiles.
                    let fg = if p.promoted { SHOGI_RED } else { Color::Rgb(0, 0, 0) };
                    art::label(&mut grid, shogi::glyph(p), fg, art::light());
                    if pieces == Pieces::Pictures && fits(x, y, cols, rows) {
                        let pic = Picture { turn: gote, ..Picture::of(pictures::shogi(p.kind, p.promoted)) };
                        self.placed.push((square, pic, bg));
                    }
                }
                if marks.contains(Marks::PICKABLE) {
                    picks.push(square);
                }
                grids.push((grid, marks.contains(Marks::TARGET).then_some((square, piece.is_none()))));
            }
            let rank = g.rows.get(row as usize).map_or(String::new(), |r| format!(" {}", super::printable(r)));
            if pieces == Pieces::Figurines {
                buf.set_stringn(area.x.saturating_add(27), y, rank, area.right().saturating_sub(area.x + 27) as usize, pen.dim);
                continue;
            }
            let (grids, targets): (Vec<art::Grid>, Vec<_>) = grids.into_iter().unzip();
            for sub in 0..rows {
                let mut spans = art::spans(&grids, sub as usize);
                if sub == rows / 2 {
                    spans.push(Span::styled(rank.clone(), pen.dim));
                }
                buf.set_line(area.x, y + sub, &Line::from(spans), area.width);
            }
            for (square, empty) in targets.into_iter().flatten() {
                if fits(square.x, square.y, square.width, square.height) {
                    target(buf, square, empty, Color::Rgb(INK.0, INK.1, INK.2));
                }
            }
            for square in picks {
                if fits(square.x, square.y, square.width, square.height) {
                    pick_mark(buf, square);
                }
            }
        }
        arrows(buf, pen, g, area, y0.saturating_add(9 * rows));
    }
}

/// A cell of the grid, checked: an empty one past the end.
fn cell<'a>(g: &GridView<'a>, (c, r): (u32, u32)) -> (&'a str, Marks, Tint) {
    g.cells.get((r * g.w + c) as usize).map_or(("", Marks::NONE, Tint::None), |(s, m, t)| (s.as_str(), *m, *t))
}

/// A square's or point's colour under its marks: the last move's halfway to yellow, a
/// comment's colour, an arrow's end in its colour and its start lighter, then what the session
/// marks, the cursor last.
fn shade(c: Color, g: &GridView<'_>, at: (u32, u32), marks: Marks, tint: Tint, cursor: bool, pen: &Pen) -> Color {
    let mut c = c;
    if marks.contains(Marks::LAST) {
        c = toward(c, LAST);
    }
    if tint != Tint::None {
        c = toward(c, tint_rgb(tint));
    } else if let Some(a) = g.arrows.iter().find(|a| a.to == at && a.from != a.to) {
        c = toward(c, tint_rgb(a.tint));
    } else if let Some(a) = g.arrows.iter().find(|a| a.from == at && a.from != a.to) {
        c = toward(toward(c, tint_rgb(a.tint)), (0xff, 0xff, 0xff));
    }
    // Over the tints, so a comment's colour still shows under it.
    if marks.contains(Marks::PICKABLE) {
        c = toward(c, PICKABLE);
    }
    for (m, to) in [(Marks::SELECTED, SELECTED), (Marks::HIT, HIT), (Marks::ALERT, ALERT)] {
        if marks.contains(m) {
            c = toward(c, to);
        }
    }
    if cursor {
        c = toward(c, match pen.cursor.bg {
            Some(Color::Rgb(r, g, b)) => (r, g, b),
            _ => (0x3c, 0x78, 0xdc),
        });
    }
    c
}

/// A comment's colours, as the games view drew them: green, red, yellow, and blue for any other.
fn tint_rgb(t: Tint) -> (u8, u8, u8) {
    match t {
        Tint::Green => (21, 160, 27),
        Tint::Red => (220, 30, 30),
        Tint::Yellow => (240, 180, 0),
        _ => (40, 90, 220),
    }
}

fn toward(c: Color, (r, g, b): (u8, u8, u8)) -> Color {
    mix(Color::Rgb(r, g, b), c)
}

/// A square to move to: a dot in the middle of an empty one, an occupied one underlined.
/// A pickable square's shape cue: ▸ in its top left cell when that cell is blank (a figurine's
/// margin, a tile's or disc's corner), so the mark does not rest on colour alone (#1566).
pub(super) fn pick_mark(buf: &mut Buffer, r: Rect) {
    if let Some(c) = buf.cell_mut((r.x, r.y))
        && c.symbol() == " "
    {
        // Black on a light square, white on a dark one.
        let light = match c.bg {
            Color::Rgb(r, g, b) => 299 * r as u32 + 587 * g as u32 + 114 * b as u32 > 128_000,
            _ => true,
        };
        c.set_symbol("▸").set_fg(if light { Color::Rgb(0, 0, 0) } else { Color::Rgb(255, 255, 255) });
        c.modifier.insert(Modifier::BOLD);
    }
}

fn target(buf: &mut Buffer, r: Rect, empty: bool, fg: Color) {
    if empty {
        if let Some(c) = buf.cell_mut((r.x + (r.width.max(1) - 1) / 2, r.y + r.height / 2)) {
            c.set_symbol("•").set_fg(fg);
        }
        return;
    }
    let y = r.y + r.height.max(1) - 1;
    for x in r.x..r.right() {
        if let Some(c) = buf.cell_mut((x, y)) {
            c.modifier.insert(Modifier::UNDERLINED);
        }
    }
}

/// The arrows, which squares alone cannot show, on line `y`: `→ d2–d4` in their colours, from
/// and to by the grid's labels.
fn arrows(buf: &mut Buffer, pen: &Pen, g: &GridView<'_>, area: Rect, y: u16) {
    if g.arrows.is_empty() || y >= area.bottom() {
        return;
    }
    let name = |(c, r): (u32, u32)| format!("{}{}", g.columns.get(c as usize).map_or(c.to_string(), |s| s.clone()), g.rows.get(r as usize).map_or(r.to_string(), |s| s.clone()));
    let mut x = buf.set_stringn(area.x, y, "→", area.width as usize, pen.dim).0;
    for a in g.arrows.iter().filter(|a| a.from != a.to).take(16) {
        if x >= area.right() {
            break;
        }
        let (r, gr, b) = tint_rgb(a.tint);
        let text = format!(" {}–{}", name(a.from), name(a.to));
        x = buf.set_stringn(x, y, &*super::printable(&text), area.right().saturating_sub(x) as usize, pen.dim.fg(Color::Rgb(r, gr, b)).add_modifier(Modifier::BOLD)).0;
    }
}

/// A chess (`chess:wN`) or draughts (`draughts:bK`) piece's letter as FEN writes it: White's
/// upper case.
fn letter(sym: &str, chess: bool) -> Option<char> {
    let code = sym.strip_prefix(if chess { "chess:" } else { "draughts:" })?;
    let mut cs = code.chars();
    let (side, p) = (cs.next()?, cs.next()?);
    let ok = if chess { "KQRBNP".contains(p) } else { "MK".contains(p) };
    (ok && cs.next().is_none()).then_some(())?;
    match side {
        'w' => Some(p),
        'b' => Some(p.to_ascii_lowercase()),
        _ => None,
    }
}

/// A xiangqi piece (`xiangqi:rC`) as FEN writes it: Red's upper case.
fn xiangqi_letter(sym: &str) -> Option<char> {
    let mut cs = sym.strip_prefix("xiangqi:")?.chars();
    let (side, p) = (cs.next()?, cs.next()?);
    if cs.next().is_some() || !"KABNRCP".contains(p) {
        return None;
    }
    match side {
        'r' => Some(p),
        'b' => Some(p.to_ascii_lowercase()),
        _ => None,
    }
}

/// A shogi piece (`shogi:+R`): Sente's upper case, `+` before a promoted one.
fn shogi_piece(sym: &str) -> Option<coxswain_core::shogi::Piece> {
    let code = sym.strip_prefix("shogi:")?;
    let (promoted, code) = code.strip_prefix('+').map_or((false, code), |c| (true, c));
    let mut cs = code.chars();
    let p = cs.next()?;
    let kind = p.to_ascii_uppercase();
    (cs.next().is_none() && coxswain_core::shogi::KINDS.contains(&kind)).then_some(coxswain_core::shogi::Piece { kind, sente: p.is_ascii_uppercase(), promoted })
}

/// The characters of the families drawn here, for a symbol shown alone (a hand, a question's
/// options): xiangqi's and shogi's.
pub(super) fn kanji(family: &str, code: &str) -> Option<String> {
    match family {
        "xiangqi" => xiangqi_letter(&format!("xiangqi:{code}")).map(|p| coxswain_core::xiangqi::glyph(p).to_string()),
        "shogi" => shogi_piece(&format!("shogi:{code}")).map(|p| coxswain_core::shogi::glyph(p).to_string()),
        _ => None,
    }
}

/// A chess piece's figurine: the filled ones for both sides, told apart by their colour.
fn figurine(p: char) -> &'static str {
    match p.to_ascii_lowercase() {
        'k' => "♚",
        'q' => "♛",
        'r' => "♜",
        'b' => "♝",
        'n' => "♞",
        _ => "♟",
    }
}

/// A digit as wide as a kanji: shogi's files.
fn full_width(c: char) -> char {
    match c {
        '0'..='9' => char::from_u32(c as u32 - '0' as u32 + '０' as u32).unwrap_or(c),
        c => c,
    }
}

fn rgb(hex: &str) -> Color {
    let v = u32::from_str_radix(hex.trim_start_matches('#'), 16).unwrap_or(0x888888);
    Color::Rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

/// A light square two fifths of the way to the dark one.
fn three_fifths(light: Color, dark: Color) -> Color {
    match (light, dark) {
        (Color::Rgb(a, b, c), Color::Rgb(x, y, z)) => {
            let m = |p: u8, q: u8| ((p as u16 * 3 + q as u16 * 2) / 5) as u8;
            Color::Rgb(m(a, x), m(b, y), m(c, z))
        }
        (l, _) => l,
    }
}

#[cfg(test)]
pub(super) fn light_square(b: &Boards) -> Color {
    b.small[0]
}
