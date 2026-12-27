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

/// A match file read: the match, its first `MAX_GAMES` games, the bytes read, and whether the
/// file has more games than that (only the first `MAX_GAMES` are listed).
pub struct MatchFile {
    pub matched: Match,
    pub bytes: u64,
    pub capped: bool,
}

/// Reads and plays out the match file at `path`, on the disk or inside an archive, as it
/// streams by (`stream`), keeping its first `MAX_GAMES` games: a match of any length is read
/// until then.
pub fn read(path: &Path) -> io::Result<MatchFile> {
    let (mut games, mut capped) = (vec![], false);
    let (mut matched, bytes) = stream(path, |_, g| {
        if games.len() >= MAX_GAMES {
            capped = true;
            return false;
        }
        games.push(g);
        true
    })?;
    matched.games = games;
    Ok(MatchFile { matched, bytes, capped })
}

/// Reads the match file at `path` as it streams by, on the disk or inside an archive as it is
/// unpacked (bragd-gamefiles' `backgammon::read`): each game is handed to `each` with the
/// match's header, one game in memory at a time, until `each` says to stop. Gives the header and
/// the bytes read. Text that is not UTF-8 is read as Windows-1252, as older programs wrote it.
fn stream(path: &Path, each: impl FnMut(&Match, Game) -> bool) -> io::Result<(Match, u64)> {
    let read = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
    let r = io::BufReader::new(crate::chess::games::reader(path, read.clone(), crate::chess::games::Limits::default().unpacked)?);
    let m = bragd_gamefiles::backgammon::read(r, each)?;
    Ok((m, read.load(std::sync::atomic::Ordering::Relaxed)))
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

/// The search store's text of a match file: a line per game (`line`) of the games the preview
/// lists (the first `MAX_GAMES`), up to `max` bytes; none for a file that is no match (a MATLAB
/// `.mat`, a Go `.sgf`).
pub fn search_text(path: &Path, max: usize) -> Option<String> {
    if !sniff(path) {
        return None;
    }
    let (mut out, mut n) = (String::new(), 0);
    stream(path, |m, g| {
        let l = line(m, &g);
        n += 1;
        if n > MAX_GAMES || out.len() + l.len() + 1 > max {
            return false;
        }
        out.push_str(&l);
        out.push('\n');
        true
    })
    .ok()?;
    (!out.trim().is_empty()).then_some(out)
}

/// The game a Find hit in a match file is about, by its snippet: its index, from 0, among the
/// first `MAX_GAMES` (`chess::games::Hit`).
pub fn game_of_hit(path: &Path, snippet: &str) -> Option<u32> {
    let mut hit = crate::chess::games::Hit::new(snippet)?;
    let mut n = 0;
    stream(path, |m, g| {
        n += 1;
        n <= MAX_GAMES && hit.feed(&line(m, &g))
    })
    .ok()?;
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

    /// A match longer than 16 MB is read to its end, a game at a time: the game after a long one
    /// is listed and found (bragd #775). A file of more than `MAX_GAMES` games lists that many and
    /// says it is cut.
    #[test]
    fn a_long_match_is_read_to_its_end() {
        let d = Dir(std::env::temp_dir().join(format!("coxswain-backgammon-long-{}", std::process::id())));
        std::fs::create_dir_all(&d.0).unwrap();
        let turn = "  1) 31: 8/5 6/5                    42: 8/4 6/4\n";
        let game = |n: usize, a: &str, b: &str, turns: usize| format!(" Game {n}\n {a} : 0                       {b} : 0\n{}      Wins 1 point\n\n", turn.repeat(turns));
        let long = d.0.join("long.mat");
        std::fs::write(&long, format!(" 0 point match\n\n{}{}", game(1, "Anna", "Bram", 400_000), game(2, "Carl", "Dora", 1))).unwrap();
        assert!(std::fs::metadata(&long).unwrap().len() > 16 << 20);
        let r = read(&long).unwrap();
        assert_eq!((r.matched.games.len(), r.capped, r.matched.games[1].players.clone()), (2, false, ["Carl".to_string(), "Dora".to_string()]));
        assert!(search_text(&long, 1 << 20).unwrap().contains("Carl – Dora"));
        let (o, c) = crate::store::MARK;
        assert_eq!(game_of_hit(&long, &format!("{o}Carl{c}")), Some(1));
        let many = d.0.join("many.mat");
        std::fs::write(&many, (1..=MAX_GAMES + 1).map(|n| game(n, "A", "B", 1)).collect::<String>()).unwrap();
        let r = read(&many).unwrap();
        assert_eq!((r.matched.games.len(), r.capped), (MAX_GAMES, true));
        assert_eq!(search_text(&many, 1 << 30).unwrap().lines().count(), MAX_GAMES);
    }

    /// A match whose move line holds a long run of tabs: reading it is linear in the line's
    /// length (8 times the tabs, not 64 times the work). bragd-gamefiles before 0.3.1 read such a
    /// line in quadratic time, hours for a long one (bragd #709).
    #[test]
    fn a_long_tabbed_line_is_read_in_linear_time() {
        let mat = |tabs: usize| {
            format!(" 3 point match\n\n Game 1\n Anna : 0\tBram : 0\n  1) 31: 8/5 6/5{}42: 8/4 6/4\n", "\t".repeat(tabs))
        };
        let (short, long) = (mat(4_000), mat(32_000));
        assert_eq!(parse(&long).games.len(), 1);
        crate::assert_costs_at_most(16, || drop(parse(&short)), || drop(parse(&long)));
    }
}
