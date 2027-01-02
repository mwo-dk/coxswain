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

/// The most bytes of a match file the preview reads: a long match is a few MB, so a file of any
/// real match is read to its end, while a crafted or endless one stops here, its games until
/// then listed and the cut said (`MatchFile::capped`).
pub const MAX_BYTES: u64 = 64 << 20;

/// The most actions the preview keeps of a match, all its games together (about 100 bytes
/// each): an SGF file can set up a new position at every node, so its games reach
/// `MAX_ACTIONS` in few bytes.
const MAX_KEPT_ACTIONS: usize = 1_000_000;

/// The most bytes of a match file read for search (`search_text`, `game_of_hit`), which keep
/// the first few MB of its lines (`extract::MAX_TEXT`).
const SEARCH_BYTES: u64 = 16 << 20;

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
/// file has more games than that or more than `MAX_BYTES` (only the games before are listed).
pub struct MatchFile {
    pub matched: Match,
    pub bytes: u64,
    pub capped: bool,
}

/// Reads and plays out the match file at `path`, on the disk or inside an archive, as it
/// streams by (`stream`), up to its first `MAX_GAMES` games, `MAX_KEPT_ACTIONS` actions or
/// `MAX_BYTES` bytes.
pub fn read(path: &Path) -> io::Result<MatchFile> {
    read_within(path, MAX_BYTES)
}

/// `read`, up to `budget` bytes of the file.
fn read_within(path: &Path, budget: u64) -> io::Result<MatchFile> {
    let (mut games, mut more, mut actions) = (vec![], false, 0);
    let (mut matched, bytes, cut) = stream(path, budget, |_, g| {
        actions += g.actions.len();
        if games.len() >= MAX_GAMES || actions > MAX_KEPT_ACTIONS {
            more = true;
            return false;
        }
        games.push(g);
        true
    })?;
    matched.games = games;
    Ok(MatchFile { matched, bytes, capped: more || cut })
}

/// Reads the match file at `path` as it streams by, on the disk or inside an archive as it is
/// unpacked (bragd-gamefiles' `backgammon::read`, which holds one game and a line of at most
/// `MAX_LINE` bytes at a time): each game is handed to `each` with the match's header, until
/// `each` says to stop or `budget` bytes are read. Gives the header, the bytes read, and whether
/// the file went on past `budget`. A `.mat` line that is not UTF-8 is read as Windows-1252, as
/// older programs wrote it; an SGF file by its `CA` character set.
fn stream(path: &Path, budget: u64, each: impl FnMut(&Match, Game) -> bool) -> io::Result<(Match, u64, bool)> {
    if crate::chess::games::in_archive(path) && !crate::archive::streamable(path) {
        // A locked file, or one in a disk image, is not unpacked as a stream: its first `budget`
        // bytes are (`archive::head`, which says `LOCKED` until the password is given).
        let (b, more) = crate::archive::head(path, budget)?;
        return Ok((bragd_gamefiles::backgammon::read(b.as_slice(), each)?, b.len() as u64, more));
    }
    let read = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
    // One byte past the budget: a file of exactly `budget` bytes is not taken for a cut one.
    let mut r = io::BufReader::new(crate::chess::games::reader(path, read.clone(), budget + 1)?.take(budget + 1));
    let m = bragd_gamefiles::backgammon::read(&mut r, each)?;
    let cut = r.get_ref().limit() == 0;
    Ok((m, read.load(std::sync::atomic::Ordering::Relaxed).min(budget), cut))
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
/// lists (the first `MAX_GAMES`, within the file's first `SEARCH_BYTES`), up to `max` bytes; none for a file that is no match (a MATLAB
/// `.mat`, a Go `.sgf`).
pub fn search_text(path: &Path, max: usize) -> Option<String> {
    if !sniff(path) {
        return None;
    }
    let (mut out, mut n) = (String::new(), 0);
    stream(path, SEARCH_BYTES, |m, g| {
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
/// first `MAX_GAMES` within the file's first `SEARCH_BYTES`, as `search_text` reads them
/// (`chess::games::Hit`).
pub fn game_of_hit(path: &Path, snippet: &str) -> Option<u32> {
    let mut hit = crate::chess::games::Hit::new(snippet)?;
    let mut n = 0;
    stream(path, SEARCH_BYTES, |m, g| {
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
    /// is listed (bragd #775). A file of more than `MAX_GAMES` games lists that many and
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
        // Find reads the first `SEARCH_BYTES` only: the game past them is not in its text.
        let text = search_text(&long, 1 << 20).unwrap();
        assert!(text.contains("Anna – Bram") && !text.contains("Carl"), "{text}");
        let many = d.0.join("many.mat");
        std::fs::write(&many, (1..=MAX_GAMES + 1).map(|n| game(n, "A", "B", 1)).collect::<String>()).unwrap();
        let r = read(&many).unwrap();
        assert_eq!((r.matched.games.len(), r.capped), (MAX_GAMES, true));
        assert_eq!(search_text(&many, 1 << 30).unwrap().lines().count(), MAX_GAMES);
    }

    /// A file longer than the budget is read only that far: the games before the cut are listed,
    /// the cut is said, and no more of the file is read. A file of exactly the budget is whole.
    #[test]
    fn a_match_past_the_budget_is_cut() {
        let d = Dir(std::env::temp_dir().join(format!("coxswain-backgammon-cut-{}", std::process::id())));
        std::fs::create_dir_all(&d.0).unwrap();
        // Fewer games than `MAX_GAMES`, about 1 KB each: only the byte budget can cut it.
        let turns = "  1) 31: 8/5 6/5                    42: 8/4 6/4\n".repeat(20);
        let game = |n: usize| format!(" Game {n}\n A : 0                       B : 0\n{turns}      Wins 1 point\n\n");
        let text: String = (1..=5_000).map(game).collect();
        let p = d.0.join("endless.mat");
        std::fs::write(&p, &text).unwrap();
        let budget = 1 << 20;
        assert!(text.len() as u64 > 3 * budget);
        let r = read_within(&p, budget).unwrap();
        let listed = r.matched.games.len();
        assert!(r.capped && listed > 500 && listed < 2_000, "{} {listed}", r.capped);
        let short: String = (1..=100).map(game).collect();
        std::fs::write(&p, &short).unwrap();
        let whole = read_within(&p, short.len() as u64).unwrap();
        assert_eq!((whole.capped, whole.matched.games.len(), whole.bytes), (false, 100, short.len() as u64));
    }

    /// A match in a locked zip says it is locked until the password is given, then opens and is
    /// found: such a file is read as a copy, not streamed.
    #[test]
    fn a_match_in_a_locked_zip_opens_with_its_password() {
        let d = Dir(std::env::temp_dir().join(format!("coxswain-backgammon-locked-{}", std::process::id())));
        std::fs::create_dir_all(&d.0).unwrap();
        let zp = d.0.join("locked.zip");
        let mut w = zip::ZipWriter::new(std::fs::File::create(&zp).unwrap());
        w.start_file("club.mat", zip::write::SimpleFileOptions::default().with_aes_encryption(zip::AesMode::Aes256, "pw")).unwrap();
        io::Write::write_all(&mut w, MAT.as_bytes()).unwrap();
        w.finish().unwrap();
        let inner = zp.join("club.mat");
        let e = read(&inner).err().expect("locked");
        assert!(e.to_string().contains(crate::archive::LOCKED), "{e}");
        crate::archive::remember(&zp, "pw");
        let r = read(&inner).unwrap();
        assert_eq!((r.matched.games.len(), r.capped), (2, false));
        assert!(search_text(&inner, 1 << 20).unwrap().contains("Anna – Bram"));
    }

    /// A match whose move line holds a long run of tabs: reading it is linear in the line's
    /// length (8 times the tabs, not 64 times the work). bragd-gamefiles before 0.3.1 read such a
    /// line in quadratic time, hours for a long one (bragd #709).
    #[test]
    fn a_long_tabbed_line_is_read_in_linear_time() {
        let mat = |tabs: usize| {
            format!(" 3 point match\n\n Game 1\n Anna : 0\tBram : 0\n  1) 31: 8/5 6/5{}42: 8/4 6/4\n", "\t".repeat(tabs))
        };
        let (short, long) = (mat(12_000), mat(96_000));
        assert_eq!(parse(&long).games.len(), 1);
        crate::assert_costs_at_most(16, || drop(parse(&short)), || drop(parse(&long)));
    }
}
