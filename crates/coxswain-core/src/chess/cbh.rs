//! ChessBase databases (docs/previews/chess.md#chessbase-databases): a `.cbh` file and the files
//! beside it under the same name, `.cbg` (the moves), `.cbp` (players) and `.cbt` (tournaments).
//! Each game is read as the PGN it holds, so the table, the board and the search take it as they
//! take a PGN file's games (`games`). Read only. The reader is bragd-gamefiles'
//! (`bragd_gamefiles::chess::cbh`); here a database is opened by its path, and an archive's
//! databases (`cbv`) are read one after the other.

use std::io;
use std::path::{Path, PathBuf};

use bragd_gamefiles::chess::cbh;

/// Whether `path` is a ChessBase database's header file, or an archive of one (`cbv`), by its
/// name.
pub fn is_cbh(path: &Path) -> bool {
    path.extension().is_some_and(|e| e.eq_ignore_ascii_case("cbh")) || super::cbv::is_cbv(path)
}

/// The `.cbh` files to read for `path`: itself, or an archive's unpacked ones (one a database
/// it holds). A game's record names its database in its high 32 bits (`scan`).
fn headers(path: &Path) -> io::Result<Vec<PathBuf>> {
    if super::cbv::is_cbv(path) { super::cbv::unpacked(path) } else { Ok(vec![path.to_path_buf()]) }
}

/// A game as the `.cbh` file lists it: its record, its tags, and its length in moves.
pub(crate) struct Listed<'a> {
    /// Its database (an archive's place among them, else 0) above, its `.cbh` record below.
    pub record: u64,
    pub tags: &'a [(&'static str, String)],
    pub moves: u32,
}

/// The games of the database at `path` (an archive's databases one after the other), in order,
/// each handed to `each` until it says to stop; `read` is told the bytes of the `.cbh` files
/// read so far.
pub(crate) fn scan(path: &Path, stop: &dyn Fn() -> bool, read: &dyn Fn(u64), mut each: impl FnMut(&Listed<'_>) -> bool) -> io::Result<()> {
    let mut base = 0u64;
    for (db, path) in headers(path)?.iter().enumerate() {
        let mut go_on = true;
        cbh::scan(&*super::beside(path), stop, &|n| read(base + n), |g| {
            go_on = each(&Listed { record: (db as u64) << 32 | g.record as u64, tags: &g.tags, moves: g.moves });
            go_on
        })?;
        if !go_on || stop() {
            return Ok(());
        }
        // The `.cbh` file's whole records, as the reader counts them.
        base += std::fs::metadata(path)?.len() / 46 * 46;
    }
    Ok(())
}

/// Game `record` (as `scan` lists it) of the database at `path` as PGN: its tags, then its
/// moves and variations. The notes the reader adds are in the app's language.
pub fn pgn(path: &Path, record: u64) -> io::Result<String> {
    let path = &headers(path)?.into_iter().nth((record >> 32) as usize).ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no such game"))?;
    let text = cbh::pgn(&*super::beside(path), record as u32)?;
    let note = |english: &str, key: &str| (format!("{{{english}}}"), format!("{{{}}}", crate::t!(key).replace(['{', '}'], "")));
    let (cut, cut_here) = note(cbh::CUT_NOTE, "chess.cbh_cut");
    let (castling, castling_here) = note(cbh::CASTLING_NOTE, "chess.cbh_castling");
    Ok(text.replacen(&castling, &castling_here, 1).replacen(&cut, &cut_here, 1))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The test database (`cbh-test/Games.*`) in the table, in Find's lines and in Find this
    /// position, as a PGN file's games are.
    #[test]
    fn the_library_lists_and_opens_a_database() {
        let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/chess/cbh-test/Games.cbh");
        let lib = crate::chess::Library::open(&p).unwrap();
        while !lib.progress().done {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let row = lib.row(0).unwrap();
        assert_eq!((row.white.as_str(), row.moves, row.eco.as_str()), ("Morphy, Paul", 3, "C44"));
        assert_eq!(lib.game(0).unwrap().main_line().len(), 5);
        let text = crate::chess::games::search_text(&p, 1 << 20).unwrap();
        assert!(text.contains("Morphy, Paul – Duke Karl"), "{text}");
        let mut keys = vec![];
        crate::chess::games::positions(&p, &|| false, |n, k| keys.push((n, k.len()))).unwrap();
        assert_eq!(keys, vec![(0, 5)]);
    }
}
