//! Where a proposed new file goes when file 0 is inside an archive (`docs/plugins/interactive.md`,
//! "Proposed edits"; #1350 with G's #1349). A file on the disk gets its new file beside it. One
//! inside an archive asks the user, as saving a game's line did: beside the archive (the
//! default), in a folder the user names, or into the archive itself next to file 0 when the
//! archive can be written. Never over a file: a taken name gets the next free one, `name (2).ext` as a copy's.

use std::io::Write as _;
use std::path::{Path, PathBuf};

/// Where the user chose to put a new file made from a file inside an archive.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Place {
    /// Beside the archive (the default).
    Beside,
    /// In a folder the user names: an absolute path.
    Folder(PathBuf),
    /// Into the archive, in file 0's folder there.
    Inside,
}

/// The archive file 0 is inside, and whether a new file can go into it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Archived {
    pub archive: PathBuf,
    /// File 0's path inside the archive.
    pub inner: String,
    /// The archive can take a new file ([`Place::Inside`]): not read only, not nested.
    pub writable: bool,
}

/// The archive `path` is inside (a path through it, or a copy `archive::peek` made of a file
/// in it); none for a file on the disk, whose new file goes beside it with no question. An
/// error when the archive it came from is gone, or for a copy in the cache whose archive no
/// list knows (an earlier run's peek), as saving a game's line had it: nothing is ever saved
/// into the cache beside the copy.
pub fn archived(path: &Path) -> Result<Option<Archived>, String> {
    let from = crate::archive::peeked_from(path).or_else(|| (!path.exists()).then(|| path.to_path_buf()));
    let Some(from) = from else {
        // Told by where it sits, not by the list, which an earlier run's copies are in no more.
        if crate::helper::folder().is_some_and(|c| path.starts_with(c)) {
            return Err(crate::t!("chess.save_archive_gone"));
        }
        return Ok(None);
    };
    let (archive, inner) = crate::archive::split(&from).ok_or_else(|| crate::t!("chess.save_archive_gone"))?;
    let writable = !crate::archive::read_only(&archive) && !crate::archive::nested(&archive, &inner, false);
    Ok(Some(Archived { archive, inner, writable }))
}

/// `name` for the `n`th try, as a copy names a file whose name is taken (`fs::free_name`):
/// `games line.pgn`, `games line (2).pgn`, … One rule everywhere, inside an archive too.
fn numbered(name: &str, n: u32) -> String {
    crate::fs::name_candidates(name).nth(n.max(1) as usize - 1).unwrap_or_else(|| name.to_string())
}

/// A name a new file may have: one name, no separator, nothing to hide (no leading dot), and
/// on any system none that Windows reads otherwise: a drive (`C:x`), a stream (`a:b`), a device
/// (`CON`, `nul.txt`, `COM1`, `LPT¹`), or a name it strips (a trailing dot or space), so the file
/// made is the one named. No longer than a name may be, and nothing that hides or turns text. The
/// one rule for what a plugin proposes (`plugins::check`), what is staged (`propose`) and what is
/// written here.
pub(crate) fn plain_new_name(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or("").trim_end().to_uppercase();
    let port = ["COM", "LPT"].iter().find_map(|p| stem.strip_prefix(p)).is_some_and(|n| matches!(n, "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"));
    let device = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$") || port;
    !name.is_empty()
        && name.len() <= 255
        && !name.starts_with('.')
        && !name.ends_with(['.', ' '])
        && !name.contains(['/', '\\', ':'])
        && !name.chars().any(|c| c.is_control() || matches!(c, '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{FEFF}'))
        && !device
}

/// Writes `bytes` as a new file named `name` (or the first free `name 2` …) in `dir`, never
/// over a file. Its path.
pub fn write_in(dir: &Path, name: &str, bytes: &[u8]) -> Result<PathBuf, String> {
    if !plain_new_name(name) {
        return Err(crate::t!("preview.place_bad_name"));
    }
    for n in 1..10_000 {
        let p = dir.join(numbered(name, n));
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&p) {
            Ok(mut f) => {
                if let Err(e) = f.write_all(bytes).and_then(|()| f.sync_all()) {
                    drop(f);
                    let _ = std::fs::remove_file(&p);
                    return Err(e.to_string());
                }
                return Ok(p);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e.to_string()),
        }
    }
    Err(crate::t!("preview.place_no_name"))
}

/// Writes the new file of a session on `file0` (inside an archive, `a`) where the user chose.
/// What it got: a path on the disk, or a name inside the archive.
pub fn write_new(a: &Archived, place: &Place, name: &str, bytes: &[u8]) -> Result<String, String> {
    if !a.archive.is_file() {
        return Err(crate::t!("chess.save_archive_gone"));
    }
    match place {
        Place::Beside => write_in(a.archive.parent().unwrap_or(Path::new(".")), name, bytes).map(|p| p.display().to_string()),
        Place::Folder(dir) => {
            if !dir.is_absolute() || !dir.is_dir() {
                return Err(crate::t!("chess.save_folder_bad"));
            }
            write_in(dir, name, bytes).map(|p| p.display().to_string())
        }
        Place::Inside => {
            // Writability is the archive's now, whatever it was when asked.
            if crate::archive::read_only(&a.archive) || crate::archive::nested(&a.archive, &a.inner, false) {
                let archive = a.archive.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                return Err(crate::t!("chess.save_inside_no", "archive" => archive));
            }
            if !plain_new_name(name) {
                return Err(crate::t!("preview.place_bad_name"));
            }
            // shortcut: archive::add_text takes text; a binary new file goes beside, not inside, until a proposal needs it.
            let text = std::str::from_utf8(bytes).map_err(|_| crate::t!("preview.place_bad_name"))?;
            let folder = a.inner.rsplit_once('/').map_or("", |(f, _)| f);
            crate::archive::add_text(&a.archive, folder, &|n| numbered(name, n), text).map_err(|e| e.to_string())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_files_take_a_free_name_and_never_go_over_one() {
        let d = std::env::temp_dir().join(format!("coxswain-place-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        assert_eq!(write_in(&d, "games line.pgn", b"a").unwrap(), d.join("games line.pgn"));
        assert_eq!(write_in(&d, "games line.pgn", b"b").unwrap(), d.join("games line (2).pgn"));
        assert_eq!(std::fs::read(d.join("games line.pgn")).unwrap(), b"a");
        for bad in ["", "..", "a/b", "a\\b", "a\nb", "C:x.pgn", "a:b", "CON", "nul.txt", "com1.pgn", "Lpt9", "aux .pgn", ".hidden.pgn", "x.pgn.", "x.pgn ", "COM¹.pgn", "lpt³", "COM0.pgn", "lpt0", "a\u{202E}b", "a\u{200B}b"] {
            assert!(write_in(&d, bad, b"x").is_err(), "{bad:?}");
        }
        // Names that are fine stay fine.
        for good in ["games line.pgn", "console.pgn", "com.pgn", "COM10.pgn", "\u{265F}\u{FE0F} line.pgn", "x.y.pgn"] {
            assert!(plain_new_name(good), "{good}");
        }
        assert_eq!(numbered("x", 3), "x (3)");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_file_inside_an_archive_goes_beside_it_into_a_folder_or_inside() {
        let d = std::env::temp_dir().join(format!("coxswain-place-zip-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("other")).unwrap();
        let games = d.join("games.pgn");
        std::fs::write(&games, "1. e4 *\n").unwrap();
        let zip = d.join("games.zip");
        crate::archive::create(&zip, std::slice::from_ref(&games)).unwrap();
        std::fs::remove_file(&games).unwrap();
        assert_eq!(archived(&d.join("other")), Ok(None), "a folder on the disk is in no archive");
        let a = archived(&zip.join("games.pgn")).unwrap().unwrap();
        assert_eq!((a.archive.as_path(), a.inner.as_str(), a.writable), (zip.as_path(), "games.pgn", true));
        let beside = write_new(&a, &Place::Beside, "games line.pgn", b"a").unwrap();
        assert_eq!(beside, d.join("games line.pgn").display().to_string());
        let folder = write_new(&a, &Place::Folder(d.join("other")), "games line.pgn", b"b").unwrap();
        assert_eq!(folder, d.join("other").join("games line.pgn").display().to_string());
        assert!(write_new(&a, &Place::Folder("relative".into()), "x.pgn", b"c").is_err());
        assert_eq!(write_new(&a, &Place::Inside, "games line.pgn", b"1. d4 *\n").unwrap(), "games line.pgn");
        assert_eq!(write_new(&a, &Place::Inside, "games line.pgn", b"1. c4 *\n").unwrap(), "games line (2).pgn");
        assert_eq!(crate::archive::head(&zip.join("games line.pgn"), 100).unwrap().0, b"1. d4 *\n");
        assert_eq!(crate::archive::head(&zip.join("games.pgn"), 100).unwrap().0, b"1. e4 *\n");
        // The archive gone: an error, and nothing in the cache beside the copy.
        let copy = crate::archive::peek(&zip.join("games.pgn")).unwrap();
        assert!(archived(&copy).unwrap().is_some());
        std::fs::remove_file(&zip).unwrap();
        assert!(archived(&copy).is_err());
        assert!(write_new(&a, &Place::Beside, "games line.pgn", b"x").is_err());
        assert!(!copy.with_file_name("games line.pgn").exists());
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// A copy in the cache that no list knows (an earlier run's peek) is never taken for a file
    /// on the disk: nothing is saved beside it into the cache.
    #[test]
    fn a_cache_copy_of_an_earlier_run_is_no_file_on_the_disk() {
        let d = crate::helper::folder().unwrap().join(format!("place-test-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let copy = d.join("games.pgn");
        std::fs::write(&copy, "1. e4 *\n").unwrap();
        assert!(archived(&copy).is_err());
        let plain = std::env::temp_dir().join(format!("coxswain-place-plain-{}.pgn", std::process::id()));
        std::fs::write(&plain, "x").unwrap();
        assert_eq!(archived(&plain), Ok(None));
        std::fs::remove_file(&plain).unwrap();
        std::fs::remove_dir_all(&d).unwrap();
    }
}
