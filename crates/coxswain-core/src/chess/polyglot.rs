//! Polyglot opening books (docs/previews/chess.md#opening-books): the moves a book has for a
//! position, with their weights. The reader is bragd-gamefiles' (`bragd_gamefiles::chess::polyglot`);
//! here a book is opened by its path, inside an archive too, and found for a game file.

pub use bragd_gamefiles::chess::polyglot::*;

use serde::Serialize;
use std::path::{Path, PathBuf};

/// The book at `path`: the file, or inside an archive its bytes in memory (`games::whole`).
pub fn open(path: &Path) -> std::io::Result<Book> {
    if super::games::in_archive(path) {
        return Book::new(std::io::Cursor::new(super::games::whole(path)?));
    }
    Book::new(crate::fs::open_regular(path)?)
}

/// Whether the file is a Polyglot book: a `.bin` file of whole 16-byte entries whose first and
/// last keys are in order and whose moves are moves. Reads a few KB of it.
pub fn is_book(path: &Path) -> bool {
    if !path.extension().is_some_and(|e| e.eq_ignore_ascii_case("bin")) {
        return false;
    }
    // Inside an archive, a `.bin` of another kind is not unpacked whole to tell: its size and its
    // first entries first.
    if super::games::in_archive(path) {
        if !crate::archive::entry_size(path).is_ok_and(|n| n % 16 == 0 && n <= super::games::IN_MEMORY) {
            return false;
        }
        // A locked one or one in a disk image has no head to read: told from the whole (a locked
        // one without its password is refused at once).
        if crate::archive::streamable(path) && !crate::archive::head(path, 64 * 16).is_ok_and(|(first, _)| Book::new(std::io::Cursor::new(first)).is_ok_and(|mut b| b.sane())) {
            return false;
        }
    }
    open(path).is_ok_and(|mut b| b.sane())
}

/// The book for a game file: the file itself when it is a book, else the one Settings names
/// (`[chess] book`) when it is one, else the first `.bin` book in the game file's folder, by
/// name.
pub fn find(game: &Path, configured: &str) -> Option<PathBuf> {
    if is_book(game) {
        return Some(game.to_path_buf());
    }
    let configured = configured.trim();
    if !configured.is_empty() {
        let p = crate::fs::resolve(game.parent().unwrap_or(Path::new("")), configured);
        if is_book(&p) {
            return Some(p);
        }
    }
    let dir = game.parent()?;
    let mut bins: Vec<PathBuf> = std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("bin")))
        // A cloud file not on this machine is not downloaded to find out.
        .filter(|p| !crate::cloud::unasked(p))
        .take(1000)
        .collect();
    bins.sort();
    bins.into_iter().find(|p| is_book(p))
}

/// What a book's preview shows: its entries, and its moves from the start position.
#[derive(Clone, Debug, Serialize)]
pub struct Summary {
    pub entries: u64,
    pub moves: Vec<BookMove>,
}

pub fn summary(path: &Path) -> std::io::Result<Summary> {
    let mut b = open(path)?;
    let start = super::pgn::board(super::pgn::START).expect("the start position");
    Ok(Summary { entries: b.entries(), moves: b.moves(&start) })
}

/// The book's moves for the position `fen`, from the book at `path`.
pub fn moves_at(path: &Path, fen: &str) -> Vec<BookMove> {
    match (open(path), super::pgn::board(fen)) {
        (Ok(mut book), Some(b)) => book.moves(&b),
        _ => vec![],
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// The Polyglot key after `moves` from the start position.
    fn key_after(moves: &[&str]) -> u64 {
        let mut b = super::super::pgn::board(super::super::pgn::START).unwrap();
        for m in moves {
            b = b.make_move(super::super::pgn::san_move(&b, m).unwrap());
        }
        key(&b)
    }

    /// A book made here: three moves from the start, one from after 1.e4, and one that cannot
    /// be played (left out).
    pub(crate) fn book(dir: &Path) -> PathBuf {
        let mv = |from: &str, to: &str| -> u16 {
            let s = |t: &str| {
                let b = t.as_bytes();
                (b[0] - b'a') as u16 | (((b[1] - b'1') as u16) << 3)
            };
            s(to) | (s(from) << 6)
        };
        let start = key_after(&[]);
        let e4 = key_after(&["e4"]);
        let mut entries = vec![
            (start, mv("e2", "e4"), 60u16, 0u32),
            (start, mv("d2", "d4"), 30, 0),
            (start, mv("g1", "f3"), 10, 7),
            (start, mv("e2", "e5"), 5, 0),
            (e4, mv("c7", "c5"), 1, 0),
        ];
        entries.sort_by_key(|e| e.0);
        let mut bytes = vec![];
        for (k, m, w, l) in entries {
            bytes.extend(k.to_be_bytes());
            bytes.extend(m.to_be_bytes());
            bytes.extend(w.to_be_bytes());
            bytes.extend(l.to_be_bytes());
        }
        let p = dir.join("tiny.bin");
        std::fs::write(&p, bytes).unwrap();
        p
    }

    #[test]
    fn a_book_read() {
        let d = std::env::temp_dir().join(format!("coxswain-polyglot-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let p = book(&d);
        assert!(is_book(&p));
        let s = summary(&p).unwrap();
        assert_eq!(s.entries, 5);
        let moves: Vec<(&str, &str, u16, u32)> = s.moves.iter().map(|m| (m.san.as_str(), m.uci.as_str(), m.weight, m.learn)).collect();
        assert_eq!(moves, vec![("e4", "e2e4", 60, 0), ("d4", "d2d4", 30, 0), ("Nf3", "g1f3", 10, 7)]);
        assert!((s.moves[0].share - 60.0).abs() < 0.01);
        assert_eq!(moves_at(&p, &s.moves[0].fen)[0].san, "c5");
        assert!(moves_at(&p, "8/8/8/8/8/8/8/K6k w - - 0 1").is_empty());
        assert_eq!(find(&d.join("games.pgn"), ""), Some(p.clone()));
        assert_eq!(find(&d.join("games.pgn"), &p.to_string_lossy()), Some(p.clone()));
        // Not books: a file of the wrong length, keys out of order, nothing, no .bin.
        let other = d.join("other.bin");
        std::fs::write(&other, [1u8; 17]).unwrap();
        assert!(!is_book(&other));
        let mut bytes = std::fs::read(&p).unwrap();
        bytes.rotate_left(16);
        std::fs::write(&other, &bytes).unwrap();
        assert!(!is_book(&other));
        std::fs::write(&other, [0u8; 32]).unwrap();
        assert!(!is_book(&other));
        assert!(!is_book(&d.join("missing.bin")));
        let renamed = d.join("tiny.dat");
        std::fs::copy(&p, &renamed).unwrap();
        assert!(!is_book(&renamed));
        // Any bytes at all: no panic.
        for n in [16usize, 160, 1600] {
            let junk: Vec<u8> = (0..n).map(|i| (i * 7919 % 251) as u8).collect();
            std::fs::write(&other, &junk).unwrap();
            let _ = is_book(&other);
            let _ = summary(&other);
        }
        std::fs::remove_dir_all(&d).unwrap();
    }
}
