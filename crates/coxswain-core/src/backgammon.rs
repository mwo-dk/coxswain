//! Backgammon matches (docs/previews/backgammon.md), for both apps: GNU Backgammon's match text
//! (`.mat`, which Jellyfish and other programs write too) and its SGF (`GM[6]`). A file's games
//! as a list, each game on a board stepped through action by action: the dice and the checkers
//! moved, doubles, takes and drops, the cube, the bar and the checkers borne off. Reading only:
//! nothing is played or analysed.
//!
//! The reader is bragd-gamefiles' (`bragd_gamefiles::backgammon`), which plays each game by
//! `rules_backgammon`; here the files are opened (inside archives too), told from MATLAB's
//! `.mat` files and Go's `.sgf` files by their bytes, named in the app's language, and read for
//! search.

pub use bragd_gamefiles::backgammon::*;
pub use rules_backgammon::{Concession, Cube, Destination, Position, Side, WinReason};

use std::io::{self, Read};
use std::path::Path;

/// The most bytes of a match file read: a long match is a few hundred KB.
pub const MAX_BYTES: u64 = 16 << 20;

/// How many bytes `sniff` looks at.
const HEAD: u64 = 8 << 10;

/// The ending of the file's name, in lower case.
fn ending(path: &Path) -> Option<String> {
    path.extension().map(|e| e.to_string_lossy().to_ascii_lowercase())
}

/// Whether the text is a `.mat` match's: no zero byte (a MATLAB `.mat` file is binary), and
/// within its first lines `N point match` or `Game N`, as every match file has.
pub fn is_mat(head: &[u8]) -> bool {
    if head.contains(&0) {
        return false;
    }
    let text = String::from_utf8_lossy(head);
    text.lines().take(200).any(|l| {
        let w: Vec<&str> = l.split_whitespace().collect();
        match w.as_slice() {
            [n, "point" | "Point", "match" | "Match"] => n.parse::<u16>().is_ok(),
            ["Game" | "game", n] => n.parse::<u32>().is_ok(),
            _ => false,
        }
    })
}

/// Whether the file at `path` is a backgammon match: a `.mat` file whose text is one (not a
/// MATLAB or Octave file), or an `.sgf` file of backgammon games (not Go). It reads the first
/// bytes of the file, inside an archive too.
pub fn sniff(path: &Path) -> bool {
    let Some(e) = ending(path) else { return false };
    if e != "mat" && e != "sgf" {
        return false;
    }
    // Only a plain file (or one inside an archive): a pipe named `.sgf` would wait for a writer,
    // and this is asked on the UI thread.
    if !crate::chess::games::in_archive(path) && !std::fs::metadata(path).is_ok_and(|m| m.is_file()) {
        return false;
    }
    let head = match head(path) {
        Ok(h) => h,
        Err(_) => return false,
    };
    if e == "mat" { is_mat(&head) } else { is_sgf(&head) }
}

/// The first `HEAD` bytes of the file at `path`.
fn head(path: &Path) -> io::Result<Vec<u8>> {
    if crate::chess::games::in_archive(path) {
        return Ok(crate::archive::head(path, HEAD)?.0);
    }
    let mut b = vec![];
    std::fs::File::open(path)?.take(HEAD).read_to_end(&mut b)?;
    Ok(b)
}

/// A match file read: the match, the bytes read, and whether the file is longer than
/// `MAX_BYTES` (only the games in its first part are listed).
pub struct MatchFile {
    pub matched: Match,
    pub bytes: u64,
    pub capped: bool,
}

/// Reads and plays out the match file at `path`: from the disk up to `MAX_BYTES`, from inside an
/// archive unpacked into memory (`games::whole`). Text that is not UTF-8 is read as Windows-1252,
/// as older programs wrote it.
pub fn read(path: &Path) -> io::Result<MatchFile> {
    let (bytes, capped) = if crate::chess::games::in_archive(path) {
        let b = crate::chess::games::whole(path)?;
        let capped = b.len() as u64 > MAX_BYTES;
        (b[..b.len().min(MAX_BYTES as usize)].to_vec(), capped)
    } else {
        let mut b = vec![];
        std::fs::File::open(path)?.take(MAX_BYTES + 1).read_to_end(&mut b)?;
        let capped = b.len() as u64 > MAX_BYTES;
        b.truncate(MAX_BYTES as usize);
        (b, capped)
    };
    let text = match std::str::from_utf8(&bytes) {
        Ok(t) => std::borrow::Cow::Borrowed(t),
        // Cut inside a character at `MAX_BYTES`: the whole characters before it.
        Err(e) if capped && e.error_len().is_none() => std::borrow::Cow::Borrowed(std::str::from_utf8(&bytes[..e.valid_up_to()]).unwrap_or_default()),
        Err(_) => encoding_rs::WINDOWS_1252.decode_without_bom_handling(&bytes).0,
    };
    Ok(MatchFile { matched: parse(&text), bytes: bytes.len() as u64, capped })
}

/// A side's name in the app's language: White, Black.
pub fn side_name(s: Side) -> String {
    crate::t!(if s == Side::White { "chess.col_white" } else { "chess.col_black" })
}

/// Game `g`'s player on side `s`, else the side's name.
pub fn player(g: &Game, s: Side) -> String {
    let n = g.players[s.index()].trim();
    if n.is_empty() { side_name(s) } else { n.to_string() }
}

/// A grade of a win or a resignation: single, gammon, backgammon.
fn grade(c: Concession) -> String {
    crate::t!(match c {
        Concession::Single => "backgammon.single",
        Concession::Gammon => "backgammon.gammon",
        Concession::Backgammon => "backgammon.backgammon",
    })
}

/// An action as shown: "Anna 3-1: 8/5 6/5", "Bram doubles to 2", "Anna takes".
pub fn action_text(g: &Game, a: &Action, before: Cube) -> String {
    let who = player(g, a.side);
    match &a.kind {
        Kind::Move { roll, turn } => {
            let played = match turn {
                Some(t) if !t.is_pass() => t.to_string(),
                Some(_) => crate::t!("backgammon.no_move"),
                None => String::new(),
            };
            format!("{who} {roll}: {played}").trim_end().to_string()
        }
        Kind::Double => format!("{who}: {}", crate::t!("backgammon.double", "value" => before.value().saturating_mul(2))),
        Kind::Take => format!("{who}: {}", crate::t!("backgammon.take")),
        Kind::Drop => format!("{who}: {}", crate::t!("backgammon.drop")),
        Kind::Resign(c) => format!("{who}: {}", crate::t!("backgammon.resign", "grade" => grade(*c))),
    }
}

/// How game `g` ended, as shown: "Anna wins · 2 points (gammon)"; empty when it did not.
pub fn outcome_text(g: &Game) -> String {
    let Some(o) = g.outcome else { return String::new() };
    let how = match o.reason {
        WinReason::Single => String::new(),
        WinReason::Gammon => grade(Concession::Gammon),
        WinReason::Backgammon => grade(Concession::Backgammon),
        WinReason::DoubleDeclined => crate::t!("backgammon.declined"),
        WinReason::Resignation(c) => crate::t!("backgammon.resigned", "grade" => grade(c)),
    };
    let won = crate::t!("backgammon.won", "player" => player(g, o.winner), "points" => o.points);
    if how.is_empty() { won } else { format!("{won} ({how})") }
}

/// The match's length as shown: "3-point match", "Money game".
pub fn length_text(m: &Match) -> String {
    if m.length == 0 { crate::t!("backgammon.money") } else { crate::t!("backgammon.match", "n" => m.length) }
}

/// Game `g`'s line in the search store: the players, the event, its number and result.
pub fn line(m: &Match, g: &Game) -> String {
    let mut parts = vec![format!("{} – {}", player(g, Side::White), player(g, Side::Black))];
    for t in ["Event", "Site", "EventDate", "Date", "Round"] {
        if let Some(v) = m.tag(t).map(str::trim).filter(|v| !v.is_empty()) {
            parts.push(v.to_string());
        }
    }
    parts.push(format!("{} {}", crate::t!("backgammon.game"), g.number));
    parts.push(format!("{} {}-{}", g.result(), g.score[0], g.score[1]));
    parts.join(" · ")
}

/// The search store's text of a match file: a line per game (`line`), up to `max` bytes; none
/// for a file that is no match (a MATLAB `.mat`, a Go `.sgf`).
pub fn search_text(path: &Path, max: usize) -> Option<String> {
    if !sniff(path) {
        return None;
    }
    let r = read(path).ok()?;
    let mut out = String::new();
    for g in &r.matched.games {
        let l = line(&r.matched, g);
        if out.len() + l.len() + 1 > max {
            break;
        }
        out.push_str(&l);
        out.push('\n');
    }
    (!out.trim().is_empty()).then_some(out)
}

/// The game a Find hit in a match file is about, by its snippet: its index, from 0
/// (`chess::games::Hit`).
pub fn game_of_hit(path: &Path, snippet: &str) -> Option<u32> {
    let mut hit = crate::chess::games::Hit::new(snippet)?;
    let r = read(path).ok()?;
    for g in &r.matched.games {
        if !hit.feed(&line(&r.matched, g)) {
            break;
        }
    }
    hit.found()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// GNU Backgammon's own example of a match, in part: a double dropped, a pass, a game that
    /// stops mid-way.
    pub(crate) const MAT: &str = "; [Site \"Club night\"]\n; [Event \"Winter cup\"]\n\n 3 point match\n\n Game 1\n Anna : 0                       Bram : 0\n  1) 31: 8/5 6/5                    42: 8/4 6/4\n  2) 64: 24/14                      Doubles => 2\n  3)  Takes                         52: 13/11* 13/8\n  4) 63: 25/22 13/7                 33: 13/7(2)\n  5)  Doubles => 4                  Drops\n      Wins 2 points\n\n Game 2\n Anna : 2                       Bram : 0\n  1)                                21: 13/11 6/5\n  2) 65: 24/13                      43: 24/20 13/10\n";

    struct Dir(std::path::PathBuf);
    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn told_from_matlab_and_go() {
        assert!(is_mat(MAT.as_bytes()));
        assert!(!is_mat(b"MATLAB 5.0 MAT-file, Platform: GLNXA64\0\0\x01"));
        assert!(!is_mat(b"# Created by Octave 9.2.0\n# name: x\n# type: scalar\n3\n"));
        let d = Dir(std::env::temp_dir().join(format!("coxswain-backgammon-{}", std::process::id())));
        std::fs::create_dir_all(&d.0).unwrap();
        let (m, g, s) = (d.0.join("club.mat"), d.0.join("go.sgf"), d.0.join("bg.sgf"));
        std::fs::write(&m, MAT).unwrap();
        std::fs::write(&g, "(;GM[1]SZ[9];B[ee])").unwrap();
        std::fs::write(&s, "(;FF[4]GM[6]PW[Anna]PB[Bram];W[31hefe])").unwrap();
        assert!(sniff(&m) && sniff(&s) && !sniff(&g));
        let r = read(&m).unwrap();
        assert_eq!((r.matched.length, r.matched.games.len(), r.capped), (3, 2, false));
        assert_eq!(r.matched.games[0].result(), "1-0");
        let text = search_text(&m, 1 << 20).unwrap();
        assert_eq!(text.lines().count(), 2);
        assert!(text.contains("Anna – Bram") && text.contains("Winter cup"), "{text}");
        assert!(search_text(&g, 1 << 20).is_none());
        let (o, c) = crate::store::MARK;
        assert_eq!(game_of_hit(&m, &format!("{o}Game{c} 2")), Some(1));
    }

    #[test]
    fn actions_in_words() {
        let m = parse(MAT);
        let g = &m.games[0];
        assert_eq!(action_text(g, &g.actions[0], g.cube), "Anna 3-1: 8/5 6/5");
        assert_eq!(action_text(g, &g.actions[3], g.actions[2].cube), "Bram: Doubles to 2");
        assert_eq!(outcome_text(g), "Winner: Anna · points: 2 (double declined)");
        assert_eq!(length_text(&m), "3-point match");
    }

    /// A match whose move line holds a long run of tabs: reading it is linear in the line's
    /// length (8 times the tabs, not 64 times the work). bragd-gamefiles 0.3.0 reads such a line
    /// in quadratic time, hours for a long one (bragd #709). Ignored until the version that
    /// fixes it is pinned in this crate's Cargo.toml; then the ignore goes.
    #[test]
    #[ignore = "bragd-gamefiles 0.3.0 reads a long tabbed line in quadratic time (bragd #709); un-ignore when the fixed version is pinned"]
    fn a_long_tabbed_line_is_read_in_linear_time() {
        let mat = |tabs: usize| {
            format!(" 3 point match\n\n Game 1\n Anna : 0\tBram : 0\n  1) 31: 8/5 6/5{}42: 8/4 6/4\n", "\t".repeat(tabs))
        };
        let (short, long) = (mat(4_000), mat(32_000));
        assert_eq!(parse(&long).games.len(), 1);
        crate::assert_costs_at_most(16, || drop(parse(&short)), || drop(parse(&long)));
    }
}
