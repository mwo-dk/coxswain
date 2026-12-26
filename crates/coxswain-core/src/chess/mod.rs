//! Chess games and positions (docs/previews/chess.md), for both apps: PGN files (also
//! `.pgn.gz` and `.pgn.zst`) as a table of games, each game as a board with its moves and
//! variations; EPD and FEN files as their positions. A position can be played on (`play`), in
//! the view only, and an installed engine asked about it. Moves are shown in figurines (♘f3) or in the letters of the app's language; the
//! files keep English SAN.

pub mod cbh;
pub mod cbv;
pub mod games;
pub mod memory;
pub use bragd_gamefiles::chess::openings;
pub mod pgn;
pub mod play;
pub mod review;
pub mod scid;
pub(crate) mod table;
pub mod polyglot;
pub mod positions;

pub use games::{Library, Progress, Query, Row, Sort};
pub use pgn::{Game, Node, Token};
pub use bragd_gamefiles::chess::{Format, MAX_POSITIONS, Position, nag, nags, show_san, squares};

use std::path::Path;

use crate::config::Theme;

/// The files beside `path` under its name (a SCID or ChessBase database's), each opened by its
/// ending: `path` itself for its own ending in any case, else the same case first, else in
/// capitals. Plain files only: a FIFO at a companion's name would never answer (#1817).
pub(crate) fn beside(path: &Path) -> Box<bragd_gamefiles::Files> {
    let p = path.to_path_buf();
    Box::new(move |ext| {
        if p.extension().is_some_and(|e| e.eq_ignore_ascii_case(ext)) {
            return Ok(Box::new(crate::fs::open_regular(&p)?) as Box<dyn bragd_gamefiles::Source>);
        }
        let exact = p.with_extension(ext);
        let file = if exact.exists() { exact } else { p.with_extension(ext.to_ascii_uppercase()) };
        Ok(Box::new(crate::fs::open_regular(&file)?) as Box<dyn bragd_gamefiles::Source>)
    })
}

/// The chess file `path` is, by its name.
pub fn format(path: &Path) -> Option<Format> {
    let n = path.file_name()?.to_string_lossy().to_ascii_lowercase();
    // A SCID database is shown by its index, as a PGN file is (`scid`).
    if [".pgn", ".pgn.gz", ".pgn.zst", ".si4", ".si5", ".cbh", ".cbv"].iter().any(|e| n.ends_with(e)) {
        Some(Format::Pgn)
    } else if n.ends_with(".epd") || n.ends_with(".fen") {
        Some(Format::Epd)
    } else if n.ends_with(".sgf") {
        Some(Format::Sgf)
    } else if n.ends_with(".pdn") {
        Some(Format::Pdn)
    } else if n.ends_with(".pbn") {
        Some(Format::Pbn)
    } else if let Some(f) = crate::shogi::format(&n) {
        Some(f)
    } else {
        None
    }
}

/// The games file `path` is: `format`, for a `.bin` file whether its bytes are a Polyglot
/// book's, and for any other whether they are a DhtmlXQ xiangqi game's (read as PGN). It reads the file, so it is for one file the user is on, not a listing.
pub fn sniff(path: &Path) -> Option<Format> {
    format(path)
        // A `.mat` is a backgammon match only by its text: MATLAB's are binary.
        .or_else(|| path.extension().is_some_and(|e| e.eq_ignore_ascii_case("mat")).then_some(()).filter(|_| crate::backgammon::sniff(path)).map(|_| Format::Backgammon)).or_else(|| polyglot::is_book(path).then_some(Format::Book)).or_else(|| games::is_dhtml(path).then_some(Format::Pgn))
}


/// The positions of the EPD or FEN file at `path`, from its first 16 MB (inside an archive,
/// unpacked into memory, no copy).
pub fn read_positions(path: &Path) -> std::io::Result<Vec<Position>> {
    use std::io::Read;
    let mut bytes = vec![];
    if games::in_archive(path) {
        bytes = crate::archive::head(path, games::MAX_GAME as u64)?.0;
    } else {
        // A plain file only: a FIFO named `x.epd` would never answer (#1817).
        crate::fs::open_regular(path)?.take(games::MAX_GAME as u64).read_to_end(&mut bytes)?;
    }
    Ok(positions(&String::from_utf8_lossy(&bytes)))
}

/// The positions of an EPD or FEN file: each line that is not empty.
pub fn positions(text: &str) -> Vec<Position> {
    bragd_gamefiles::chess::positions(text)
}

/// How moves are written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Notation {
    /// ♔ ♕ ♖ ♗ ♘ (the default).
    Figurines,
    /// The app language's letters (`chess.letters`): K D T L S in German.
    Letters,
}

impl Notation {
    pub fn from_config(s: &str) -> Notation {
        if s == "letters" { Notation::Letters } else { Notation::Figurines }
    }
}

/// The letters of King, Queen, Rook, Bishop and Knight in `notation`.
pub fn pieces(notation: Notation) -> [String; 5] {
    let mut out = ["♔", "♕", "♖", "♗", "♘"].map(String::from);
    if notation == Notation::Letters {
        let letters = crate::t!("chess.letters");
        let mut it = letters.split_whitespace();
        for (o, d) in out.iter_mut().zip(["K", "Q", "R", "B", "N"]) {
            *o = it.next().unwrap_or(d).to_string();
        }
    }
    out
}

/// The board's colours, light square then dark, as `#rrggbb`: the theme's (`board` = `theme`),
/// or a tournament board (`green`, `brown`).
pub fn board_colours(theme: &Theme, board: &str) -> [String; 2] {
    match board {
        "green" => return ["#eeeed2".into(), "#769656".into()],
        "brown" => return ["#f0d9b5".into(), "#b58863".into()],
        _ => {}
    }
    // The theme's own colour: its panel's background when that has a colour (Classic blue),
    // else its cursor's, else its accent.
    let rgb = |c: &str| hex(c);
    let tinted = [rgb(&theme.panel.bg), rgb(&theme.cursor.bg), rgb(&theme.accent.bg), rgb(&theme.accent.fg)]
        .into_iter()
        .flatten()
        .find(|&c| hsl(c).1 > 0.25);
    let (h, s) = tinted.map_or((30.0, 0.3), |c| {
        let (h, s, _) = hsl(c);
        (h, s.min(0.7))
    });
    [css(from_hsl(h, s * 0.6, 0.82)), css(from_hsl(h, s * 0.7, 0.45))]
}

fn hex(s: &str) -> Option<(u8, u8, u8)> {
    let s = s.strip_prefix('#')?;
    if s.len() != 6 {
        return None;
    }
    let v = u32::from_str_radix(s, 16).ok()?;
    Some(((v >> 16) as u8, (v >> 8) as u8, v as u8))
}

fn css((r, g, b): (u8, u8, u8)) -> String {
    format!("#{r:02x}{g:02x}{b:02x}")
}

fn hsl((r, g, b): (u8, u8, u8)) -> (f32, f32, f32) {
    let (r, g, b) = (r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0);
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    let l = (max + min) / 2.0;
    if max == min {
        return (0.0, 0.0, l);
    }
    let d = max - min;
    let s = if l > 0.5 { d / (2.0 - max - min) } else { d / (max + min) };
    let h = if max == r {
        (g - b) / d + if g < b { 6.0 } else { 0.0 }
    } else if max == g {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    (h * 60.0, s, l)
}

fn from_hsl(h: f32, s: f32, l: f32) -> (u8, u8, u8) {
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let x = c * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
    let m = l - c / 2.0;
    let (r, g, b) = match (h / 60.0) as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let to = |v: f32| ((v + m) * 255.0).round().clamp(0.0, 255.0) as u8;
    (to(r), to(g), to(b))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A FIFO at a SCID database's companion's name, or named as an EPD file, is refused, never
    /// waited on (#1817).
    #[cfg(unix)]
    #[test]
    fn a_pipe_beside_a_database_is_refused_not_waited_on() {
        let d = crate::fs::Scratch::named("chess-fifo");
        std::fs::write(d.join("x.si4"), "index").unwrap();
        crate::fs::fifo(&d.join("x.sg4"));
        let si4 = d.join("x.si4");
        let r = crate::fs::returns(move || super::beside(&si4)("sg4").err().map(|e| e.kind()));
        assert_eq!(r, Some(std::io::ErrorKind::InvalidInput));
        let si4 = d.join("x.si4");
        assert!(crate::fs::returns(move || super::beside(&si4)("si4").is_ok()));
        let epd = d.join("x.epd");
        crate::fs::fifo(&epd);
        assert!(crate::fs::returns(move || super::read_positions(&epd).is_err()));
    }

    #[test]
    fn moves_as_shown() {
        let fig = pieces(Notation::Figurines);
        assert_eq!(show_san("Nf3", &fig), "♘f3");
        assert_eq!(show_san("Bxb5+", &fig), "♗xb5+");
        assert_eq!(show_san("e8=Q#", &fig), "e8=♕#");
        assert_eq!(show_san("O-O", &fig), "O-O");
        assert_eq!(show_san("Pe4", &fig), "e4");
        let de = ["K", "D", "T", "L", "S"].map(String::from);
        assert_eq!(show_san("Qxd7+", &de), "Dxd7+");
        assert_eq!(nags(&[1, 14]), ("!".into(), "⩲".into()));
        assert_eq!(nag(200), "$200");
    }

    #[test]
    fn names_and_positions() {
        assert_eq!(format(Path::new("/a/Games.PGN.gz")), Some(Format::Pgn));
        assert_eq!(format(Path::new("/a/Club.si4")), Some(Format::Pgn));
        assert_eq!(format(Path::new("/a/Club.si5")), Some(Format::Pgn));
        assert_eq!(format(Path::new("/a/Mega.CBV")), Some(Format::Pgn));
        assert_eq!(format(Path::new("x.fen")), Some(Format::Epd));
        assert_eq!(format(Path::new("x.gz")), None);
        assert_eq!(format(Path::new("Mega.CBH")), Some(Format::Pgn));
        let p = positions("r1bqkb1r/pppp1ppp/2n2n2/4p2Q/2B1P3/8/PPPP1PPP/RNB1K1NR w KQkq - bm Qxf7#; id \"mate\";\n\nnonsense\n8/8/8/8/8/8/8/K6k b - - 3 60\n");
        assert_eq!(p.len(), 3);
        assert!(p[0].fen.is_some() && p[0].about.starts_with("bm Qxf7#"));
        assert!(p[1].fen.is_none());
        assert_eq!(p[2].fen.as_deref(), Some("8/8/8/8/8/8/8/K6k b - - 3 60"));
        let sq = squares(pgn::START);
        assert_eq!((sq[0], sq[4], sq[60], sq[27]), (Some('R'), Some('K'), Some('k'), None));
    }

    #[test]
    fn boards_follow_the_theme() {
        let nc = board_colours(&Theme::nc(), "theme");
        // Classic blue: a blue board.
        let (h, _, _) = hsl(hex(&nc[1]).unwrap());
        assert!((220.0..=250.0).contains(&h), "{nc:?}");
        let (h, _, _) = hsl(hex(&board_colours(&Theme::cyber(), "theme")[1]).unwrap());
        assert!((100.0..=160.0).contains(&h));
        assert_eq!(board_colours(&Theme::nc(), "brown")[0], "#f0d9b5");
    }
}
