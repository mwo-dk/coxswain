//! Go games in SGF (docs/previews/go.md), for both apps: a file's games as a list (players,
//! ranks, komi, handicap, result, date, event), each game on a board stepped through move by
//! move, its variations and comments, captures taken off the board as the rules say. Reading
//! only: nothing is played or scored.
//!
//! The reader is bragd-gamefiles' (`bragd_gamefiles::go`); here the files are opened, inside
//! archives too, and a file's games are found by the search store.

pub use bragd_gamefiles::go::*;

use std::io;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// Whether the file is an SGF file, by its name.
pub fn is_sgf(path: &Path) -> bool {
    path.extension().is_some_and(|e| e.eq_ignore_ascii_case("sgf"))
}

/// Starts listing the games of the SGF file at `path`: a file inside an archive is unpacked
/// into memory whole (`games::whole`), each game read from it at its place.
pub fn open(path: &Path) -> io::Result<Collection> {
    Collection::open(opener(path)?)
}

/// What opens the source of the SGF file at `path`, each time anew.
fn opener(path: &Path) -> io::Result<Arc<Open>> {
    Ok(if crate::chess::games::in_archive(path) {
        let bytes = crate::chess::games::whole(path)?;
        Arc::new(move || Ok(Box::new(io::Cursor::new(bytes.clone())) as Box<dyn bragd_gamefiles::Source>))
    } else {
        let path = path.to_path_buf();
        Arc::new(move || Ok(Box::new(std::fs::File::open(&path)?) as Box<dyn bragd_gamefiles::Source>))
    })
}

/// An SGF file's games, listed, with each game's own bytes to be read for a board
/// (`bragd_boards::Game::open`): the Go preview's.
pub struct File {
    pub games: Collection,
    open: Arc<Open>,
}

impl File {
    pub fn open(path: &Path) -> io::Result<File> {
        let open = opener(path)?;
        Ok(File { games: Collection::open(open.clone())?, open })
    }

    /// Game `i`'s own bytes (from 0), once listed: at most `MAX_GAME` of them, and whether the
    /// game is longer than that.
    pub fn bytes(&self, i: usize) -> io::Result<(Vec<u8>, bool)> {
        use std::io::{Read, Seek, SeekFrom};
        let info = self.games.info(i).ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no such game"))?;
        let r = info.range();
        let mut f = (self.open)()?;
        f.seek(SeekFrom::Start(r.start))?;
        let mut b = vec![];
        f.take((r.end - r.start).min(MAX_GAME)).read_to_end(&mut b)?;
        Ok((b, r.end - r.start > MAX_GAME))
    }
}

/// How far the list of `c` has come, as the apps show it.
pub fn progress(c: &Collection) -> crate::chess::Progress {
    let p = c.progress();
    crate::chess::Progress { games: p.games, done: p.done, read: p.read, size: p.size, capped: p.capped, error: p.error, kept: false }
}

/// Node `at`'s move as shown: "37 ● Q16", "38 ○ pass"; empty for a node without one.
pub fn move_text(g: &Game, at: u32) -> String {
    let n = &g.nodes[at as usize];
    let Some(m) = n.mv else { return String::new() };
    let stone = if m.black { "●" } else { "○" };
    let at = m.at.map_or_else(|| crate::t!("go.pass"), |(x, y)| g.point_name(x, y));
    format!("{} {stone} {at}", n.number)
}

/// The games of the SGF file at `path` as they are listed, each handed to `each` until it
/// says to stop or `stop` is set: false when stopped.
fn listed(path: &Path, stop: &AtomicBool, mut each: impl FnMut(&Info) -> bool) -> io::Result<bool> {
    let c = open(path)?;
    let mut at = 0;
    loop {
        c.wait_up_to(at + 1, std::time::Duration::from_millis(50));
        if stop.load(Ordering::Relaxed) {
            return Ok(false);
        }
        let games = c.games(at, 1024);
        if games.is_empty() {
            let p = c.progress();
            if p.done && c.games(at, 1).is_empty() {
                return p.error.map_or(Ok(true), |e| Err(io::Error::other(e)));
            }
            continue;
        }
        at += games.len();
        if !games.iter().all(&mut each) {
            return Ok(true);
        }
    }
}

/// The search store's text of an SGF file: a line per game (`Info::line`), up to `max` bytes.
pub fn search_text(path: &Path, max: usize) -> Option<String> {
    let mut out = String::new();
    listed(path, &AtomicBool::new(false), |g| {
        let line = g.line();
        if out.len() + line.len() + 1 > max {
            return false;
        }
        out.push_str(&line);
        out.push('\n');
        true
    })
    .ok()?;
    (!out.trim().is_empty()).then_some(out)
}

/// The game a Find hit in an SGF file is about, by its snippet: its index, from 0
/// (`chess::games::Hit`). It reads the whole file: call it on a thread of its own; `stop` ends
/// it early, with nothing found.
pub fn game_of_hit(path: &Path, snippet: &str, stop: &AtomicBool) -> Option<u32> {
    let mut hit = crate::chess::games::Hit::new(snippet)?;
    if !listed(path, stop, |g| hit.feed(&g.line())).ok()? {
        return None;
    }
    hit.found()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The FF[4] example's first game, in part, and a game with handicap stones.
    const TWO: &str = "(;FF[4]GM[1]SZ[19]CA[UTF-8]PB[Honinbo Shusaku]BR[4d]PW[Gennan Inseki]WR[8d]RE[B+2]DT[1846]KM[0]\n;B[qd];W[dc];B[pq]C[A \\] bracket\\\n joined]\n(;W[oc];B[cp])\n(;W[dp]N[Other]))\n(;SZ[9]HA[2]AB[cc][gg]PB[Kim]PW[Lee];W[ee];B[tt])";

    #[test]
    fn files_and_hits() {
        let d = std::env::temp_dir().join(format!("coxswain-go-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let p = d.join("two.sgf");
        std::fs::write(&p, TWO).unwrap();
        let c = open(&p).unwrap();
        c.wait(usize::MAX);
        assert_eq!(c.progress().games, 2);
        assert_eq!(c.game(1).unwrap().info.black, "Kim");
        assert_eq!(c.game(1).unwrap().info.n, 2);
        assert!(c.game(2).is_err());
        let g = c.game(0).unwrap();
        assert_eq!(move_text(&g, 1), "1 ● R16");
        let text = search_text(&p, 1 << 20).unwrap();
        assert_eq!(text.lines().count(), 2);
        let (o, cl) = crate::store::MARK;
        assert_eq!(game_of_hit(&p, &format!("{o}Kim{cl} – Lee"), &AtomicBool::new(false)), Some(1));
        assert_eq!(game_of_hit(&p, &format!("…{o}Gennan{cl} Inseki 8d"), &AtomicBool::new(false)), Some(0));
        assert!(crate::extract::text_of(&p, TWO.len() as u64, 1 << 20).is_some_and(|t| t.contains("Shusaku")));
        std::fs::remove_dir_all(&d).unwrap();
    }
}
