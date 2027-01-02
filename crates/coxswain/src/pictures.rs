//! Pictures on the terminal boards: the pieces of chess, draughts, Go, shogi and xiangqi as the
//! desktop app's own drawings (`pieces/`: Uray M. János's chess set, the games' own), where
//! the terminal shows images. The terminal is asked once what it
//! can do: kitty's graphics protocol (kitty, Ghostty), drawn through its Unicode placeholders so
//! a picture is a run of characters in the frame like any other and goes when they are drawn
//! over; or sixel (foot, WezTerm, xterm with sixel, mlterm, tmux built with it), one picture per
//! square written in its top left cell. Inside tmux, kitty's pictures go through only where
//! `allow-passthrough` is on already; it is never turned on. Each picture is drawn with
//! resvg to the square's size in pixels, on the square's own colour, once per piece, colour and
//! size. Windows Terminal draws sixel too, and is asked through the console's input. Elsewhere
//! (no answer, the Linux console, Windows' own console) the board keeps its characters.
//!
//! The games module's: a build without it has no resvg, and no picture is drawn.
#![cfg_attr(not(feature = "games"), allow(dead_code, unused_imports))]

use ratatui::buffer::{Buffer, CellDiffOption};
use ratatui::layout::Rect;
use ratatui::style::Color;
#[cfg(feature = "games")]
use resvg::{tiny_skia, usvg};
use std::collections::HashMap;
use std::io::Write;
use std::num::NonZeroU16;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

/// How the terminal takes pictures.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Kitty,
    Sixel,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Support {
    pub kind: Kind,
    /// A character cell's size in pixels, width and height.
    pub cell: (u16, u16),
    /// Inside tmux: kitty's sequences go wrapped, for the terminal outside.
    tmux: bool,
}

/// Set once the app has the terminal: only then is it asked (never in a test).
static LIVE: AtomicBool = AtomicBool::new(false);
static SUPPORT: OnceLock<Option<Support>> = OnceLock::new();

pub fn live() {
    LIVE.store(true, Ordering::Relaxed);
}

/// What the terminal can show, asked the first time and kept: for the boards' pieces and the
/// pictures of a preview drawn in blocks (`blocks`).
pub fn support() -> Option<Support> {
    if !LIVE.load(Ordering::Relaxed) {
        return None;
    }
    *SUPPORT.get_or_init(ask)
}

fn env(k: &str) -> String {
    std::env::var(k).unwrap_or_default()
}

/// Kitty's answer to a query, sixel in the device attributes (4), the cell size (CSI 16 t),
/// and whether the device attributes, which every terminal sends and sends last, have come.
#[derive(Debug, Default, PartialEq)]
struct Reply {
    kitty: bool,
    sixel: bool,
    cell: Option<(u16, u16)>,
    done: bool,
}

fn parse(r: &[u8]) -> Reply {
    let s = String::from_utf8_lossy(r);
    let mut out = Reply { kitty: s.contains("_Gi=31;OK"), ..Reply::default() };
    // `ESC [ 6 ; height ; width t`
    if let Some(at) = s.find("\x1b[6;") {
        let rest = &s[at + 4..];
        if let Some(end) = rest.find('t') {
            let mut n = rest[..end].split(';').filter_map(|x| x.parse::<u16>().ok());
            if let (Some(h), Some(w)) = (n.next(), n.next())
                && h > 0
                && w > 0
            {
                out.cell = Some((w, h));
            }
        }
    }
    // `ESC [ ? 62 ; 4 ; … c`
    if let Some(at) = s.find("\x1b[?") {
        let rest = &s[at + 3..];
        if let Some(end) = rest.find('c')
            && rest[..end].bytes().all(|b| b.is_ascii_digit() || b == b';')
        {
            out.sixel = rest[..end].split(';').any(|x| x == "4");
            out.done = true;
        }
    }
    out
}

/// Wraps a sequence for tmux to hand to the terminal outside it.
fn wrap(tmux: bool, seq: &str) -> String {
    if tmux { format!("\x1bPtmux;{}\x1b\\", seq.replace('\x1b', "\x1b\x1b")) } else { seq.to_string() }
}

#[cfg(unix)]
fn ask() -> Option<Support> {
    let term = env("TERM");
    if term == "linux" || term == "dumb" || term.is_empty() {
        return None;
    }
    let tmux = !env("TMUX").is_empty();
    let ask_tmux = |args: &[&str]| {
        std::process::Command::new("tmux")
            .args(args)
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .unwrap_or_default()
    };
    // Through tmux, kitty's pictures need passthrough, which is the user's to turn on. Sixel
    // not: tmux keeps a picture only until a cell under it is written, and the cells under
    // one are never written here.
    let pass = tmux && matches!(ask_tmux(&["show", "-Apv", "allow-passthrough"]).as_str(), "on" | "all");
    // WezTerm, Konsole and VS Code's terminal answer kitty's query but draw no placeholders:
    // sixel there.
    let placeholders = !matches!(env("TERM_PROGRAM").as_str(), "WezTerm" | "vscode") && env("WEZTERM_EXECUTABLE").is_empty() && env("KONSOLE_VERSION").is_empty();
    // Inside tmux only kitty's pictures can be had, and the whole query goes to the terminal
    // outside, so that its answers come back in order, the device attributes last.
    if tmux && !(pass && placeholders) {
        return None;
    }
    let kitty = if placeholders { "\x1b_Gi=31,s=1,v=1,a=q,t=d,f=24;AAAA\x1b\\" } else { "" };
    let q = wrap(tmux, &format!("{kitty}\x1b[16t\x1b[c"));
    let reply = parse(&read_reply(&q)?);
    if !reply.done {
        return None;
    }
    let cell = reply.cell.or_else(cell_from_winsize)?;
    let kind = if reply.kitty {
        Kind::Kitty
    } else if reply.sixel && !tmux {
        Kind::Sixel
    } else {
        return None;
    };
    Some(Support { kind, cell, tmux: tmux && kind == Kind::Kitty })
}

/// Windows Terminal (1.22 and later) draws sixel; only it is asked, as the console it runs is
/// the one sure to answer at once. It draws a picture in cells of 10 × 20 of its own pixels,
/// whatever the font, and says so to `CSI 16 t`.
#[cfg(windows)]
fn ask() -> Option<Support> {
    if env("WT_SESSION").is_empty() {
        return None;
    }
    let reply = parse(&read_reply("\x1b[16t\x1b[c")?);
    (reply.done && reply.sixel).then(|| Support { kind: Kind::Sixel, cell: reply.cell.unwrap_or((10, 20)), tmux: false })
}

#[cfg(not(any(unix, windows)))]
fn ask() -> Option<Support> {
    None
}

/// The same on Windows: the answer comes through the console's input as key presses, with its
/// virtual terminal input on for the while; the console's mode is put back after.
#[cfg(windows)]
fn read_reply(q: &str) -> Option<Vec<u8>> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::System::Console::{ENABLE_VIRTUAL_TERMINAL_INPUT, GetConsoleMode, INPUT_RECORD, KEY_EVENT, ReadConsoleInputW, SetConsoleMode};
    use windows_sys::Win32::System::Threading::WaitForSingleObject;
    // Where crossterm reads keys: the console's input, whatever standard input is.
    let conin = std::fs::OpenOptions::new().read(true).write(true).open("CONIN$").ok()?;
    let h = conin.as_raw_handle();
    let mut mode = 0;
    if unsafe { GetConsoleMode(h, &mut mode) } == 0 || unsafe { SetConsoleMode(h, mode | ENABLE_VIRTUAL_TERMINAL_INPUT) } == 0 {
        return None;
    }
    let got = (|| {
        let mut out = std::io::stdout();
        out.write_all(q.as_bytes()).ok()?;
        out.flush().ok()?;
        let until = std::time::Instant::now() + std::time::Duration::from_millis(1000);
        let mut units: Vec<u16> = vec![];
        loop {
            let left = until.saturating_duration_since(std::time::Instant::now()).as_millis() as u32;
            if left == 0 || unsafe { WaitForSingleObject(h, left) } != 0 {
                return None;
            }
            let mut recs = [INPUT_RECORD::default(); 64];
            let mut n = 0u32;
            if unsafe { ReadConsoleInputW(h, recs.as_mut_ptr(), recs.len() as u32, &mut n) } == 0 {
                return None;
            }
            for r in &recs[..n as usize] {
                if r.EventType as u32 == KEY_EVENT {
                    let k = unsafe { r.Event.KeyEvent };
                    let c = unsafe { k.uChar.UnicodeChar };
                    if k.bKeyDown != 0 && c != 0 {
                        units.push(c);
                    }
                }
            }
            let got = String::from_utf16_lossy(&units).into_bytes();
            if parse(&got).done {
                return Some(got);
            }
        }
    })();
    unsafe { SetConsoleMode(h, mode) };
    got
}

/// Writes the query and reads the answer, up to the device attributes or a second at most:
/// a terminal that does not answer is not waited for.
#[cfg(unix)]
fn read_reply(q: &str) -> Option<Vec<u8>> {
    use std::os::fd::AsRawFd;
    // Where crossterm reads keys: standard input when it is the terminal, else /dev/tty.
    let tty = (unsafe { libc::isatty(0) } == 0).then(|| std::fs::File::open("/dev/tty").ok()).flatten();
    let fd = tty.as_ref().map_or(0, |f| f.as_raw_fd());
    let mut out = std::io::stdout();
    out.write_all(q.as_bytes()).ok()?;
    out.flush().ok()?;
    let until = std::time::Instant::now() + std::time::Duration::from_millis(1000);
    let mut got = vec![];
    loop {
        let left = until.saturating_duration_since(std::time::Instant::now()).as_millis() as i32;
        if left <= 0 {
            return None;
        }
        let mut p = libc::pollfd { fd, events: libc::POLLIN, revents: 0 };
        if unsafe { libc::poll(&mut p, 1, left) } <= 0 {
            return None;
        }
        let mut buf = [0u8; 256];
        let n = unsafe { libc::read(fd, buf.as_mut_ptr().cast(), buf.len()) };
        if n <= 0 {
            return None;
        }
        got.extend_from_slice(&buf[..n as usize]);
        if parse(&got).done {
            return Some(got);
        }
    }
}

#[cfg(unix)]
fn cell_from_winsize() -> Option<(u16, u16)> {
    let mut ws: libc::winsize = unsafe { std::mem::zeroed() };
    if unsafe { libc::ioctl(1, libc::TIOCGWINSZ, &mut ws) } != 0 || ws.ws_col == 0 || ws.ws_row == 0 {
        return None;
    }
    let (w, h) = (ws.ws_xpixel / ws.ws_col, ws.ws_ypixel / ws.ws_row);
    (w > 0 && h > 0).then_some((w, h))
}

/// What a picture shows: a piece's drawing, turned round (a Gote shogi piece), on a point of a
/// board of lines (`crate::pieces::UP` …, drawn in `ink` through the middle cell), marked with
/// a red dot (the last Go stone played).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Picture {
    pub svg: &'static [u8],
    pub turn: bool,
    pub lines: u8,
    pub ink: (u8, u8, u8),
    pub mark: bool,
}

impl Picture {
    pub fn of(svg: &'static [u8]) -> Picture {
        Picture { svg, turn: false, lines: 0, ink: (0, 0, 0), mark: false }
    }
}

/// A picture's place on a board: its cells (from the board's top left), what and on what colour.
pub type Placed = (Rect, Picture, Color);

/// The draughts men and kings, as `coxswain_core::draughts::cells` names them.
pub fn draughts(p: char) -> &'static [u8] {
    match p {
        'M' => include_bytes!("../pieces/draughts-wm.svg"),
        'K' => include_bytes!("../pieces/draughts-wk.svg"),
        'k' => include_bytes!("../pieces/draughts-bk.svg"),
        _ => include_bytes!("../pieces/draughts-bm.svg"),
    }
}

/// A Go stone.
pub fn go(black: bool) -> &'static [u8] {
    if black { include_bytes!("../pieces/go-b.svg") } else { include_bytes!("../pieces/go-w.svg") }
}

/// A shogi piece by its kind (`coxswain_core::shogi::Piece`), promoted or not.
pub fn shogi(kind: char, promoted: bool) -> &'static [u8] {
    match (kind, promoted) {
        ('R', false) => include_bytes!("../pieces/shogi-R.svg"),
        ('R', true) => include_bytes!("../pieces/shogi-pR.svg"),
        ('B', false) => include_bytes!("../pieces/shogi-B.svg"),
        ('B', true) => include_bytes!("../pieces/shogi-pB.svg"),
        ('G', _) => include_bytes!("../pieces/shogi-G.svg"),
        ('S', false) => include_bytes!("../pieces/shogi-S.svg"),
        ('S', true) => include_bytes!("../pieces/shogi-pS.svg"),
        ('N', false) => include_bytes!("../pieces/shogi-N.svg"),
        ('N', true) => include_bytes!("../pieces/shogi-pN.svg"),
        ('L', false) => include_bytes!("../pieces/shogi-L.svg"),
        ('L', true) => include_bytes!("../pieces/shogi-pL.svg"),
        ('P', false) => include_bytes!("../pieces/shogi-P.svg"),
        ('P', true) => include_bytes!("../pieces/shogi-pP.svg"),
        _ => include_bytes!("../pieces/shogi-K.svg"),
    }
}

/// A xiangqi piece as `coxswain_core::xiangqi::cells` names it, Red's in capitals: the
/// desktop app's with its character as an outline (`tools/xiangqi-outlines.py`).
pub fn xiangqi(p: char) -> &'static [u8] {
    match p {
        'K' => include_bytes!("../pieces/xiangqi-rk.svg"),
        'A' => include_bytes!("../pieces/xiangqi-ra.svg"),
        'B' => include_bytes!("../pieces/xiangqi-rb.svg"),
        'N' => include_bytes!("../pieces/xiangqi-rn.svg"),
        'R' => include_bytes!("../pieces/xiangqi-rr.svg"),
        'C' => include_bytes!("../pieces/xiangqi-rc.svg"),
        'P' => include_bytes!("../pieces/xiangqi-rp.svg"),
        'k' => include_bytes!("../pieces/xiangqi-bk.svg"),
        'a' => include_bytes!("../pieces/xiangqi-ba.svg"),
        'b' => include_bytes!("../pieces/xiangqi-bb.svg"),
        'n' => include_bytes!("../pieces/xiangqi-bn.svg"),
        'r' => include_bytes!("../pieces/xiangqi-br.svg"),
        'c' => include_bytes!("../pieces/xiangqi-bc.svg"),
        _ => include_bytes!("../pieces/xiangqi-bp.svg"),
    }
}

/// The chess pieces' drawings, the desktop app's (a test keeps them the same).
pub fn chess(piece: char) -> &'static [u8] {
    match piece {
        'K' => include_bytes!("../pieces/wK.svg"),
        'Q' => include_bytes!("../pieces/wQ.svg"),
        'R' => include_bytes!("../pieces/wR.svg"),
        'B' => include_bytes!("../pieces/wB.svg"),
        'N' => include_bytes!("../pieces/wN.svg"),
        'P' => include_bytes!("../pieces/wP.svg"),
        'k' => include_bytes!("../pieces/bK.svg"),
        'q' => include_bytes!("../pieces/bQ.svg"),
        'r' => include_bytes!("../pieces/bR.svg"),
        'b' => include_bytes!("../pieces/bB.svg"),
        'n' => include_bytes!("../pieces/bN.svg"),
        _ => include_bytes!("../pieces/bP.svg"),
    }
}

/// A piece on a square of colour `bg`, `cols` × `rows` cells of `cell` pixels: straight RGBA,
/// opaque. A point's lines run through the middle of its middle cell, as the box characters
/// of the points around it.
#[cfg(feature = "games")]
fn raster(pic: Picture, bg: (u8, u8, u8), cols: u16, rows: u16, cell: (u16, u16)) -> Option<tiny_skia::Pixmap> {
    use crate::pieces::{DOWN, LEFT, RIGHT, UP};
    let (w, h) = (cols as u32 * cell.0 as u32, rows as u32 * cell.1 as u32);
    let tree = usvg::Tree::from_data(pic.svg, &usvg::Options::default(), &usvg::Resolvers::default()).ok()?;
    let mut pm = tiny_skia::Pixmap::new(w, h)?;
    pm.fill(tiny_skia::Color::from_rgba8(bg.0, bg.1, bg.2, 255));
    if pic.lines != 0 {
        let (cx, cy) = (((cols - 1) / 2) as f32 * cell.0 as f32 + cell.0 as f32 / 2.0, (rows / 2) as f32 * cell.1 as f32 + cell.1 as f32 / 2.0);
        // Whole pixels, so that a line is sharp.
        let t = (cell.0 / 8).max(1) as f32;
        let (cx, cy) = ((cx - t / 2.0).round() + t / 2.0, (cy - t / 2.0).round() + t / 2.0);
        let mut paint = tiny_skia::Paint::default();
        paint.set_color_rgba8(pic.ink.0, pic.ink.1, pic.ink.2, 255);
        let (wf, hf) = (w as f32, h as f32);
        for (bit, x, y, rw, rh) in [(UP, cx - t / 2.0, 0.0, t, cy + t / 2.0), (DOWN, cx - t / 2.0, cy - t / 2.0, t, hf - cy + t / 2.0), (LEFT, 0.0, cy - t / 2.0, cx + t / 2.0, t), (RIGHT, cx - t / 2.0, cy - t / 2.0, wf - cx + t / 2.0, t)] {
            if pic.lines & bit != 0
                && let Some(r) = tiny_skia::Rect::from_xywh(x, y, rw, rh)
            {
                pm.fill_rect(r, &paint, tiny_skia::Transform::identity(), None);
            }
        }
    }
    let side = w.min(h) as f32 * 0.95;
    let s = side / tree.size().width().max(tree.size().height());
    let mut t = tiny_skia::Transform::from_row(s, 0.0, 0.0, s, (w as f32 - side) / 2.0, (h as f32 - side) / 2.0);
    if pic.turn {
        t = t.post_concat(tiny_skia::Transform::from_rotate_at(180.0, w as f32 / 2.0, h as f32 / 2.0));
    }
    resvg::render(&tree, t, &mut pm.as_mut());
    if pic.mark
        && let Some(dot) = tiny_skia::PathBuilder::from_circle(w as f32 / 2.0, h as f32 / 2.0, side * 0.14)
    {
        let mut paint = tiny_skia::Paint::default();
        paint.set_color_rgba8(200, 30, 30, 255);
        paint.anti_alias = true;
        pm.fill_path(&dot, &paint, tiny_skia::FillRule::Winding, tiny_skia::Transform::identity(), None);
    }
    Some(pm)
}

/// Kitty's row and column marks for placeholders (the first of its list: a square is at most
/// this many cells across).
const MARKS: [char; 39] = [
    '\u{305}', '\u{30D}', '\u{30E}', '\u{310}', '\u{312}', '\u{33D}', '\u{33E}', '\u{33F}', '\u{346}', '\u{34A}', '\u{34B}', '\u{34C}', '\u{350}', '\u{351}', '\u{352}', '\u{357}', '\u{35B}', '\u{363}', '\u{364}', '\u{365}', '\u{366}', '\u{367}', '\u{368}', '\u{369}', '\u{36A}', '\u{36B}', '\u{36C}', '\u{36D}', '\u{36E}', '\u{36F}', '\u{483}', '\u{484}', '\u{485}', '\u{486}', '\u{487}', '\u{592}', '\u{593}', '\u{594}', '\u{595}'
];

/// Image ids: one run per process, in kitty's 24 bits (the placeholder's colour), clear of
/// the small numbers other programs take.
static NEXT_ID: AtomicU32 = AtomicU32::new(0);

fn next_id() -> u32 {
    let base = 0x40_0000 + (std::process::id() & 0x3fff) * 0x100;
    (base + NEXT_ID.fetch_add(1, Ordering::Relaxed)) & 0xff_ffff
}

/// What a square takes: in kitty, an image id; in sixel, the sequence.
enum Made {
    Kitty(u32),
    Sixel(String),
}

/// A picture: the piece, the square's colour and its size in cells.
type Look = (Picture, (u8, u8, u8), u16, u16);

/// A preview's picture as made: its key and its size in cells.
type ImageLook = (u64, u16, u16);

/// The pictures of one board, made as they are needed and kept until it closes; kitty's are
/// taken out of the terminal then.
pub struct Pieces {
    pub support: Support,
    made: HashMap<Look, Option<Made>>,
    /// A preview's pictures, by its block's id: what each was made from (the picture's key and its
    /// size in cells) and its pieces (kitty's, each at most `MARKS` cells a side) or its sixel.
    images: HashMap<u32, (ImageLook, Option<Vec<(Rect, Made)>>)>,
    /// The preview's pictures drawn in this frame, by block id (`finish` forgets the rest).
    drawn: Vec<u32>,
    /// The squares with a picture in the frame before and in this one (`finish`).
    before: Vec<Rect>,
    now: Vec<Rect>,
}

impl Pieces {
    pub fn new(support: Support) -> Pieces {
        Pieces { support, made: HashMap::new(), images: HashMap::new(), drawn: vec![], before: vec![], now: vec![] }
    }

    /// Draws each picture of a board whose top left cell is `at`, those within `clip`, then
    /// `finish`es the frame.
    pub fn place(&mut self, buf: &mut Buffer, at: (u16, u16), clip: Rect, placed: Vec<Placed>) {
        for (r, pic, bg) in placed {
            let r = Rect { x: r.x + at.0, y: r.y + at.1, ..r };
            if r.right() <= clip.right() && r.bottom() <= clip.bottom() {
                self.draw(buf, r, pic, bg);
            }
        }
        self.finish(buf);
    }

    /// The games module left out of the build: no picture, the characters stay.
    #[cfg(not(feature = "games"))]
    pub fn draw(&mut self, _: &mut Buffer, _: Rect, _: Picture, _: Color) -> bool {
        false
    }

    /// Draws `pic` over the cells of `area`, a square of colour `bg`. False when it could
    /// not be made: the characters stay.
    #[cfg(feature = "games")]
    pub fn draw(&mut self, buf: &mut Buffer, area: Rect, pic: Picture, bg: Color) -> bool {
        let Color::Rgb(r, g, b) = bg else { return false };
        if area.width as usize > MARKS.len() || area.height as usize > MARKS.len() || area.is_empty() {
            return false;
        }
        let s = self.support;
        let key = (pic, (r, g, b), area.width, area.height);
        let made = self.made.entry(key).or_insert_with(|| {
            let (w, h) = (area.width as u32 * s.cell.0 as u32, area.height as u32 * s.cell.1 as u32);
            let pm = raster(pic, (r, g, b), area.width, area.height, s.cell)?;
            Some(match s.kind {
                Kind::Kitty => {
                    let id = next_id();
                    transmit(s.tmux, id, &pm.encode_png().ok()?, area.width, area.height).ok()?;
                    Made::Kitty(id)
                }
                Kind::Sixel => Made::Sixel(sixel(pm.data(), w as usize, h as usize)),
            })
        });
        match made {
            None => false,
            Some(Made::Kitty(id)) => {
                let fg = Color::Rgb((*id >> 16) as u8, (*id >> 8) as u8, *id as u8);
                for dy in 0..area.height {
                    for dx in 0..area.width {
                        if let Some(c) = buf.cell_mut((area.x + dx, area.y + dy)) {
                            let mut sym = String::from('\u{10EEEE}');
                            sym.push(MARKS[dy as usize]);
                            sym.push(MARKS[dx as usize]);
                            c.set_symbol(&sym).set_fg(fg).set_bg(bg);
                        }
                    }
                }
                true
            }
            Some(Made::Sixel(seq)) => {
                self.now.push(area);
                for dy in 0..area.height {
                    for dx in 0..area.width {
                        if let Some(c) = buf.cell_mut((area.x + dx, area.y + dy)) {
                            if dx == 0 && dy == 0 {
                                c.set_symbol(seq).set_diff_option(CellDiffOption::ForcedWidth(NonZeroU16::MIN));
                            } else {
                                c.set_diff_option(CellDiffOption::Skip);
                            }
                        }
                    }
                }
                true
            }
        }
    }
}

impl Pieces {
    /// Draws a preview's picture (block `id`, `key` naming its pixels) over `area`, fitted in
    /// proportion on a background of `bg`. False when it could not be made: the caller draws it
    /// in half blocks. Kept, and sent to the terminal, once for each picture and size.
    pub fn image(&mut self, buf: &mut Buffer, id: u32, key: u64, img: &image::RgbaImage, area: Rect, bg: Color) -> bool {
        if area.is_empty() || img.width() == 0 || img.height() == 0 {
            return false;
        }
        let s = self.support;
        let (cw, ch) = (u32::from(s.cell.0.max(1)), u32::from(s.cell.1.max(1)));
        let (aw, ah) = (u32::from(area.width) * cw, u32::from(area.height) * ch);
        let scale = (aw as f64 / img.width() as f64).min(ah as f64 / img.height() as f64);
        let (pw, ph) = (((img.width() as f64 * scale) as u32).clamp(1, aw), ((img.height() as f64 * scale) as u32).clamp(1, ah));
        let (cols, rows) = (pw.div_ceil(cw).min(u32::from(area.width)) as u16, ph.div_ceil(ch).min(u32::from(area.height)) as u16);
        let look = (key, cols, rows);
        if self.images.get(&id).is_none_or(|(l, _)| *l != look) {
            let made = make_image(s, img, (pw, ph), (cols, rows), bg);
            if let Some((_, Some(old))) = self.images.insert(id, (look, made)) {
                forget(s.tmux, old.iter().map(|m| &m.1));
            }
        }
        self.drawn.push(id);
        let Some((_, Some(pieces))) = self.images.get(&id) else { return false };
        // Centred across the area, at its top.
        let at = (area.x + (area.width - cols) / 2, area.y);
        for (r, m) in pieces {
            let r = Rect { x: at.0 + r.x, y: at.1 + r.y, ..*r };
            match m {
                Made::Kitty(id) => kitty_cells(buf, r, *id, bg),
                Made::Sixel(seq) => {
                    self.now.push(r);
                    sixel_cells(buf, r, seq);
                }
            }
        }
        true
    }

    /// After a frame's pictures: a square whose sixel is gone is written again in full, as
    /// its cells may look the same as before to ratatui while the picture still covers them.
    pub fn finish(&mut self, buf: &mut Buffer) {
        // A preview's picture not drawn this frame (a page turned, a tab left): out of the terminal.
        let drawn = std::mem::take(&mut self.drawn);
        let gone: Vec<u32> = self.images.keys().filter(|id| !drawn.contains(id)).copied().collect();
        for id in gone {
            if let Some((_, Some(made))) = self.images.remove(&id) {
                forget(self.support.tmux, made.iter().map(|m| &m.1));
            }
        }
        for r in std::mem::take(&mut self.before) {
            if self.now.contains(&r) {
                continue;
            }
            for y in r.top()..r.bottom() {
                for x in r.left()..r.right() {
                    if let Some(c) = buf.cell_mut((x, y))
                        && c.diff_option == CellDiffOption::None
                    {
                        c.set_diff_option(CellDiffOption::AlwaysUpdate);
                    }
                }
            }
        }
        self.before = std::mem::take(&mut self.now);
    }
}

impl Drop for Pieces {
    fn drop(&mut self) {
        let images = self.images.values().filter_map(|(_, m)| m.as_ref()).flatten().map(|m| &m.1);
        forget(self.support.tmux, self.made.values().flatten().chain(images));
    }
}

/// Takes kitty's pictures among `made` out of the terminal.
fn forget<'a>(tmux: bool, made: impl Iterator<Item = &'a Made>) {
    let mut out = String::new();
    for m in made {
        if let Made::Kitty(id) = m {
            out.push_str(&wrap(tmux, &format!("\x1b_Ga=d,d=I,i={id},q=2\x1b\\")));
        }
    }
    if !out.is_empty() {
        let mut o = std::io::stdout();
        let _ = o.write_all(out.as_bytes()).and_then(|_| o.flush());
    }
}

/// Kitty's placeholders over `r` for image `id`: each cell names its row and column.
fn kitty_cells(buf: &mut Buffer, r: Rect, id: u32, bg: Color) {
    let fg = Color::Rgb((id >> 16) as u8, (id >> 8) as u8, id as u8);
    for dy in 0..r.height {
        for dx in 0..r.width {
            if let Some(c) = buf.cell_mut((r.x + dx, r.y + dy)) {
                let mut sym = String::from('\u{10EEEE}');
                sym.push(MARKS[dy as usize]);
                sym.push(MARKS[dx as usize]);
                c.set_symbol(&sym).set_fg(fg).set_bg(bg);
            }
        }
    }
}

/// A sixel picture written in `r`'s top left cell; the cells under it left alone.
fn sixel_cells(buf: &mut Buffer, r: Rect, seq: &str) {
    for dy in 0..r.height {
        for dx in 0..r.width {
            if let Some(c) = buf.cell_mut((r.x + dx, r.y + dy)) {
                if dx == 0 && dy == 0 {
                    c.set_symbol(seq).set_diff_option(CellDiffOption::ForcedWidth(NonZeroU16::MIN));
                } else {
                    c.set_diff_option(CellDiffOption::Skip);
                }
            }
        }
    }
}

/// `img` scaled to `px` pixels on `bg`, on a canvas of `cells` (the cells' pixels); for kitty in
/// pieces of at most `MARKS` cells a side, each an image of its own, or one sixel.
fn make_image(s: Support, img: &image::RgbaImage, px: (u32, u32), cells: (u16, u16), bg: Color) -> Option<Vec<(Rect, Made)>> {
    let (cw, ch) = (u32::from(s.cell.0.max(1)), u32::from(s.cell.1.max(1)));
    let (w, h) = (u32::from(cells.0) * cw, u32::from(cells.1) * ch);
    let (r, g, b) = match bg {
        Color::Rgb(r, g, b) => (r, g, b),
        _ => (0, 0, 0),
    };
    let mut canvas = image::RgbaImage::from_pixel(w, h, image::Rgba([r, g, b, 255]));
    let small = image::imageops::thumbnail(img, px.0, px.1);
    image::imageops::overlay(&mut canvas, &small, i64::from((w - px.0.min(w)) / 2), 0);
    match s.kind {
        Kind::Sixel => Some(vec![(Rect::new(0, 0, cells.0, cells.1), Made::Sixel(sixel(canvas.as_raw(), w as usize, h as usize)))]),
        Kind::Kitty => {
            let side = MARKS.len() as u16;
            let mut out = vec![];
            for y in (0..cells.1).step_by(side as usize) {
                for x in (0..cells.0).step_by(side as usize) {
                    let r = Rect::new(x, y, side.min(cells.0 - x), side.min(cells.1 - y));
                    let piece = image::imageops::crop_imm(&canvas, u32::from(r.x) * cw, u32::from(r.y) * ch, u32::from(r.width) * cw, u32::from(r.height) * ch).to_image();
                    let mut png = vec![];
                    image::DynamicImage::ImageRgba8(piece).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).ok()?;
                    let id = next_id();
                    transmit(s.tmux, id, &png, r.width, r.height).ok()?;
                    out.push((r, Made::Kitty(id)));
                }
            }
            Some(out)
        }
    }
}

/// An SVG file's picture, at most `side` pixels a side, for a preview drawn in blocks: no file,
/// picture or font it names is read (text is not drawn). None for what does not parse.
///
/// A user's SVG can ask for minutes of work (a blur over a large region): it is drawn on a thread
/// of its own and given up on after `SVG_TIME`, one at a time (while one is still being drawn, no
/// other is begun), and a file over `SVG_BYTES` is not drawn at all.
#[cfg(feature = "games")]
pub fn svg(bytes: &[u8], side: u32) -> Option<image::RgbaImage> {
    static DRAWING: AtomicBool = AtomicBool::new(false);
    if bytes.len() > SVG_BYTES || DRAWING.swap(true, Ordering::AcqRel) {
        return None;
    }
    let (tx, rx) = std::sync::mpsc::channel();
    let bytes = bytes.to_vec();
    let started = std::thread::Builder::new().name("svg".into()).stack_size(SVG_STACK).spawn(move || {
        let img = std::panic::catch_unwind(|| svg_now(&bytes, side)).ok().flatten();
        DRAWING.store(false, Ordering::Release);
        let _ = tx.send(img);
    });
    if started.is_err() {
        DRAWING.store(false, Ordering::Release);
        return None;
    }
    rx.recv_timeout(SVG_TIME).ok().flatten()
}

/// The largest SVG file drawn in the terminal app, and how long one may take.
#[cfg(feature = "games")]
const SVG_BYTES: usize = 8 * 1024 * 1024;
#[cfg(feature = "games")]
const SVG_TIME: std::time::Duration = std::time::Duration::from_secs(2);
/// The stack of the thread that draws it. Only what is used takes memory.
#[cfg(feature = "games")]
const SVG_STACK: usize = 64 << 20;

#[cfg(feature = "games")]
fn svg_now(bytes: &[u8], side: u32) -> Option<image::RgbaImage> {
    let mut resolvers = usvg::Resolvers::default();
    resolvers.image_href = usvg::ImageHrefResolver { resolve_data: Box::new(|_, _, _, _| None), resolve_string: Box::new(|_, _, _| None) };
    let tree = usvg::Tree::from_data(bytes, &usvg::Options::default(), &resolvers).ok()?;
    let (tw, th) = (tree.size().width(), tree.size().height());
    let s = (side as f32 / tw).min(side as f32 / th);
    if !s.is_finite() || s <= 0.0 {
        return None;
    }
    let (w, h) = (((tw * s) as u32).clamp(1, side), ((th * s) as u32).clamp(1, side));
    let mut pm = tiny_skia::Pixmap::new(w, h)?;
    resvg::render(&tree, tiny_skia::Transform::from_scale(s, s), &mut pm.as_mut());
    // tiny-skia keeps its colours premultiplied.
    let px: Vec<u8> = pm.pixels().iter().flat_map(|p| {
        let c = p.demultiply();
        [c.red(), c.green(), c.blue(), c.alpha()]
    }).collect();
    image::RgbaImage::from_raw(w, h, px)
}

#[cfg(not(feature = "games"))]
pub fn svg(_: &[u8], _: u32) -> Option<image::RgbaImage> {
    None
}

/// Sends a PNG to kitty as image `id`, with a virtual placement `cols` × `rows` cells that the
/// placeholders show; q=2: no answer comes back to be read as keys.
fn transmit(tmux: bool, id: u32, png: &[u8], cols: u16, rows: u16) -> std::io::Result<()> {
    use base64::Engine;
    let data = base64::engine::general_purpose::STANDARD.encode(png);
    let chunks: Vec<&[u8]> = data.as_bytes().chunks(4096).collect();
    let mut out = String::new();
    for (i, c) in chunks.iter().enumerate() {
        let more = (i + 1 < chunks.len()) as u8;
        let head = if i == 0 { format!("a=T,U=1,f=100,i={id},c={cols},r={rows},q=2,m={more}") } else { format!("m={more}") };
        out.push_str(&wrap(tmux, &format!("\x1b_G{head};{}\x1b\\", std::str::from_utf8(c).unwrap_or(""))));
    }
    let mut o = std::io::stdout();
    o.write_all(out.as_bytes())?;
    o.flush()
}

/// An opaque RGBA picture as a sixel sequence: its own colours, the 255 most used of them
/// exactly (the square's, black and white among them) and the rest as the nearest of those.
fn sixel(rgba: &[u8], w: usize, h: usize) -> String {
    use std::fmt::Write as _;
    let px: Vec<(u8, u8, u8)> = rgba.chunks_exact(4).map(|p| (p[0], p[1], p[2])).collect();
    let mut count: HashMap<(u8, u8, u8), usize> = HashMap::new();
    for p in &px {
        *count.entry(*p).or_default() += 1;
    }
    let mut colours: Vec<((u8, u8, u8), usize)> = count.into_iter().collect();
    colours.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    let palette: Vec<(u8, u8, u8)> = colours.iter().take(255).map(|c| c.0).collect();
    let mut index: HashMap<(u8, u8, u8), usize> = palette.iter().enumerate().map(|(i, c)| (*c, i)).collect();
    let near = |c: (u8, u8, u8)| {
        let d = |p: &(u8, u8, u8)| {
            let (a, b, e) = (c.0 as i32 - p.0 as i32, c.1 as i32 - p.1 as i32, c.2 as i32 - p.2 as i32);
            a * a + b * b + e * e
        };
        (0..palette.len()).min_by_key(|&i| d(&palette[i])).unwrap_or(0)
    };
    let idx: Vec<usize> = px
        .iter()
        .map(|c| match index.get(c) {
            Some(i) => *i,
            None => {
                let i = near(*c);
                index.insert(*c, i);
                i
            }
        })
        .collect();
    // P2=1: pixels not set leave what is there; the raster attributes give the exact size.
    let mut s = format!("\x1bP0;1;0q\"1;1;{w};{h}");
    for (i, c) in palette.iter().enumerate() {
        let pc = |v: u8| (v as u32 * 100 + 127) / 255;
        let _ = write!(s, "#{i};2;{};{};{}", pc(c.0), pc(c.1), pc(c.2));
    }
    for band in (0..h).step_by(6) {
        let mut first = true;
        for colour in 0..palette.len() {
            let bits: Vec<u8> = (0..w)
                .map(|x| (0..6).filter(|dy| band + dy < h && idx[(band + dy) * w + x] == colour).fold(0u8, |a, dy| a | (1 << dy)))
                .collect();
            if bits.iter().all(|&b| b == 0) {
                continue;
            }
            if !first {
                s.push('$');
            }
            first = false;
            let _ = write!(s, "#{colour}");
            let mut x = 0;
            while x < w {
                let mut run = 1;
                while x + run < w && bits[x + run] == bits[x] {
                    run += 1;
                }
                let ch = (63 + bits[x]) as char;
                if run > 3 {
                    let _ = write!(s, "!{run}{ch}");
                } else {
                    s.extend(std::iter::repeat_n(ch, run));
                }
                x += run;
            }
        }
        s.push('-');
    }
    s.push_str("\x1b\\");
    s
}

#[cfg(all(test, feature = "games"))]
mod tests {
    use super::*;

    #[cfg(feature = "games")]
    #[test]
    fn an_svg_file_is_drawn_and_names_nothing_it_reads() {
        let file = br##"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="200" height="100"><rect width="200" height="100" fill="#ff0000"/><image href="/etc/passwd" width="10" height="10"/></svg>"##;
        // The drawing itself: `svg` gives up after `SVG_TIME` and while another draws, which a
        // loaded machine or a test beside this one would turn into a failure.
        let img = svg_now(file, 64).unwrap();
        assert_eq!(img.dimensions(), (64, 32));
        assert_eq!(img.get_pixel(30, 16).0, [255, 0, 0, 255]);
        assert!(svg(b"no svg", 64).is_none());
    }

    #[test]
    fn a_picture_is_cut_for_kitty_and_whole_for_sixel() {
        let img = image::RgbaImage::from_pixel(400, 400, image::Rgba([1, 2, 3, 255]));
        let s = Support { kind: Kind::Sixel, cell: (10, 20), tmux: false };
        let made = make_image(s, &img, (400, 400), (40, 20), Color::Rgb(0, 0, 0)).unwrap();
        assert_eq!(made.len(), 1);
        assert_eq!(made[0].0, Rect::new(0, 0, 40, 20));
        let mut p = Pieces::new(s);
        let mut buf = Buffer::empty(Rect::new(0, 0, 80, 30));
        assert!(p.image(&mut buf, 7, 1, &img, Rect::new(0, 0, 80, 30), Color::Rgb(0, 0, 0)));
        assert!(buf.content().iter().any(|c| c.symbol().starts_with("\x1bP")), "one sixel in the top left cell");
    }

    #[test]
    fn answers_read() {
        let kitty = parse(b"\x1b_Gi=31;OK\x1b\\\x1b[6;20;10t\x1b[?62;22c");
        assert_eq!(kitty, Reply { kitty: true, sixel: false, cell: Some((10, 20)), done: true });
        let foot = parse(b"\x1b[6;17;8t\x1b[?62;4;22c");
        assert_eq!(foot, Reply { kitty: false, sixel: true, cell: Some((8, 17)), done: true });
        // Half an answer: wait for the rest.
        assert!(!parse(b"\x1b_Gi=31;OK\x1b\\\x1b[6;20;10t\x1b[?6").done);
        assert_eq!(wrap(true, "\x1b_Ga\x1b\\"), "\x1bPtmux;\x1b\x1b_Ga\x1b\x1b\\\x1b\\");
    }

    #[test]
    fn pieces_are_the_desktop_apps() {
        let gui = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../gui/public/vendor/chess-pieces");
        for n in ["K", "Q", "R", "B", "N", "P"] {
            for (side, p) in [("w", n.chars().next().unwrap()), ("b", n.to_ascii_lowercase().chars().next().unwrap())] {
                assert_eq!(std::fs::read(gui.join(format!("{side}{n}.svg"))).unwrap(), chess(p), "{side}{n}.svg");
            }
        }
    }

    #[test]
    fn game_pieces_are_the_desktop_apps() {
        let gui = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../gui/public/vendor/game-pieces");
        let read = |f: &str| std::fs::read(gui.join(f)).unwrap().into_iter().filter(|&b| b != b'\r').collect::<Vec<u8>>();
        let ours = |b: &[u8]| b.iter().copied().filter(|&b| b != b'\r').collect::<Vec<u8>>();
        for (f, p) in [("draughts-wm", 'M'), ("draughts-wk", 'K'), ("draughts-bm", 'm'), ("draughts-bk", 'k')] {
            assert_eq!(read(&format!("{f}.svg")), ours(draughts(p)), "{f}");
        }
        assert_eq!(read("go-b.svg"), ours(go(true)));
        assert_eq!(read("go-w.svg"), ours(go(false)));
        for k in ['K', 'R', 'B', 'G', 'S', 'N', 'L', 'P'] {
            assert_eq!(read(&format!("shogi-{k}.svg")), ours(shogi(k, false)), "{k}");
            if k != 'G' && k != 'K' {
                assert_eq!(read(&format!("shogi-p{k}.svg")), ours(shogi(k, true)), "+{k}");
            }
        }
        // Xiangqi's: made from the desktop app's as it is now, with no text left in them.
        let fnv = |d: &[u8]| d.iter().fold(0xCBF2_9CE4_8422_2325u64, |h, &b| (h ^ b as u64).wrapping_mul(0x0100_0000_01B3));
        for p in "KABNRCPkabnrcp".chars() {
            let f = format!("xiangqi-{}{}.svg", if p.is_ascii_uppercase() { 'r' } else { 'b' }, p.to_ascii_lowercase());
            let svg = String::from_utf8(xiangqi(p).to_vec()).unwrap();
            assert!(svg.contains(&format!("from {f} ({:016x})", fnv(&read(&f)))) && !svg.contains("<text"), "{f} changed: run uv run tools/xiangqi-outlines.py");
        }
    }

    #[test]
    fn a_stone_on_its_lines() {
        use crate::pieces::{DOWN, LEFT, RIGHT, UP};
        let pic = Picture { lines: UP | DOWN | LEFT | RIGHT, ink: (1, 2, 3), ..Picture::of(go(true)) };
        // A point of 7 × 3 cells of 8 × 16: the lines through the middle cell's middle, (28, 24).
        let pm = raster(pic, (200, 150, 100), 7, 3, (8, 16)).unwrap();
        let at = |x: u32, y: u32| pm.pixel(x, y).map(|p| (p.red(), p.green(), p.blue())).unwrap();
        assert_eq!(at(0, 0), (200, 150, 100));
        assert_eq!(at(0, 24), (1, 2, 3));
        assert_eq!(at(28, 0), (1, 2, 3));
        assert_eq!(at(55, 24), (1, 2, 3));
        // The stone over the middle, dark.
        let (r, g, b) = at(28, 24);
        assert!(r < 90 && g < 90 && b < 90, "{r} {g} {b}");
        // The last stone played: a red dot in its middle.
        let pm = raster(Picture { mark: true, ..pic }, (200, 150, 100), 7, 3, (8, 16)).unwrap();
        assert_eq!(pm.pixel(28, 24).map(|p| (p.red(), p.green(), p.blue())), Some((200, 30, 30)));
        // Turned round: the same picture upside down.
        let up = raster(Picture::of(shogi('L', false)), (200, 150, 100), 6, 3, (8, 16)).unwrap();
        let down = raster(Picture { turn: true, ..Picture::of(shogi('L', false)) }, (200, 150, 100), 6, 3, (8, 16)).unwrap();
        let near = |a: Option<tiny_skia::PremultipliedColorU8>, b: Option<tiny_skia::PremultipliedColorU8>| {
            let (a, b) = (a.unwrap(), b.unwrap());
            [(a.red(), b.red()), (a.green(), b.green()), (a.blue(), b.blue())].iter().all(|(x, y)| x.abs_diff(*y) <= 4)
        };
        assert!(near(up.pixel(24, 5), down.pixel(23, 42)) && !near(up.pixel(24, 5), up.pixel(23, 42)));
    }

    #[test]
    fn a_piece_drawn_as_sixel() {
        let pm = raster(Picture::of(chess('N')), (0x76, 0x96, 0x56), 5, 2, (8, 17)).unwrap();
        // The corner is the square's colour, the middle has the knight's black outline or white.
        assert_eq!(&pm.data()[..4], &[0x76, 0x96, 0x56, 0xff]);
        assert!(pm.data().chunks_exact(4).any(|p| p[..3] == [0, 0, 0]));
        let s = sixel(pm.data(), 40, 34);
        assert!(s.starts_with("\x1bP0;1;0q\"1;1;40;34") && s.ends_with("-\x1b\\"));
        // Six bands of six rows for 34.
        assert_eq!(s.matches('-').count(), 6);
        // In a frame: the sequence in the first cell taking one column, the rest skipped.
        let mut p = Pieces::new(Support { kind: Kind::Sixel, cell: (8, 17), tmux: false });
        let mut buf = Buffer::empty(Rect::new(0, 0, 10, 4));
        assert!(p.draw(&mut buf, Rect::new(2, 1, 5, 2), Picture::of(chess('q')), Color::Rgb(1, 2, 3)));
        assert!(buf[(2, 1)].symbol().starts_with("\x1bP"));
        assert_eq!(buf[(3, 1)].diff_option, CellDiffOption::Skip);
        assert_eq!(buf[(6, 2)].diff_option, CellDiffOption::Skip);
        assert_eq!(buf[(7, 2)].diff_option, CellDiffOption::None);
        p.finish(&mut buf);
        // The next frame without it: its cells are written again.
        let mut buf = Buffer::empty(Rect::new(0, 0, 10, 4));
        p.finish(&mut buf);
        assert_eq!(buf[(3, 1)].diff_option, CellDiffOption::AlwaysUpdate);
        assert_eq!(buf[(7, 2)].diff_option, CellDiffOption::None);
    }
}
