//! SCID databases (`.si4` index, `.sg4` games, `.sn4` names; SCID 5's `.si5`, `.sg5`, `.sn5`),
//! read in the chess table like a PGN file (docs/previews/chess.md#scid-databases). The reader
//! is bragd-gamefiles' (`bragd_gamefiles::chess::scid`); here a base is opened by its index's
//! path, its other files beside it.

pub use bragd_gamefiles::chess::scid::*;

use std::io;
use std::path::Path;

/// Whether `path` is a SCID index file by its name.
pub fn is_scid(path: &Path) -> bool {
    path.extension().is_some_and(|e| e.eq_ignore_ascii_case("si4") || e.eq_ignore_ascii_case("si5"))
}

/// The database whose index is at `path` (`x.si4`, beside `x.sg4` and `x.sn4`; or SCID 5's).
pub fn open(path: &Path) -> io::Result<Base> {
    let v5 = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("si5"));
    Base::open(super::beside(path), v5)
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    fn dir() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("src/chess/scid-test")
    }

    /// The table, Find's line per game, a hit's game and Find this position read a base as
    /// they read a PGN file.
    #[test]
    fn the_table_and_find_read_a_base() {
        table_and_find("test.si4");
        table_and_find("test.si5");
    }

    fn table_and_find(name: &str) {
        use super::super::games;
        let p = dir().join(name);
        let lib = super::super::Library::open(&p).unwrap();
        while !lib.progress().done {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!((lib.progress().games, lib.progress().error.clone()), (30, None));
        // SCID 5's index is all entries: read whole, its bar is full.
        if name.ends_with("si5") {
            assert_eq!(lib.progress().read, lib.progress().size);
        }
        let r = lib.row(0).unwrap();
        assert_eq!((r.white.as_str(), r.black.as_str(), r.eco.as_str(), r.date.as_str(), r.result.as_str()), ("Morphy, Paul", "Duke Karl / Count Isouard", "C41", "1858.11.02", "1-0"));
        assert_eq!((r.white_elo, r.moves, r.event.as_str()), (Some(2690), 17, "Paris"));
        assert_eq!(lib.game(0).unwrap().main_line().len(), 33);
        let text = games::search_text(&p, 1 << 20).unwrap();
        assert!(text.starts_with("Morphy, Paul – Duke Karl / Count Isouard · Paris · Paris FRA · 1858.11.02"), "{text}");
        let (o, c) = crate::store::MARK;
        assert_eq!(games::game_of_hit(&p, &format!("{o}Promotions{c}")), Some(1));
        let mut seen = vec![];
        games::positions(&p, &|| false, |n, keys| seen.push((n, keys.len()))).unwrap();
        assert_eq!(seen.len(), 30);
        assert!(seen[0].1 > 30);
    }
}
