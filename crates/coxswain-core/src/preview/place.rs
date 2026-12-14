//! Where a proposed new file goes when file 0 is inside an archive (`docs/plugins/interactive.md`,
//! "Proposed edits"; #1350 with G's #1349). A file on the disk gets its new file beside it. One
//! inside an archive asks the user, as saving a game's line did: beside the archive (the
//! default), in a folder the user names, or into the archive itself next to file 0 when the
//! archive can be written. Never over a file: a taken name gets the next free one.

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
/// error when the archive it came from is gone, as before: nothing is ever saved into the
/// cache beside the copy instead.
pub fn archived(path: &Path) -> Result<Option<Archived>, String> {
    let from = crate::archive::peeked_from(path).or_else(|| (!path.exists()).then(|| path.to_path_buf()));
    let Some(from) = from else { return Ok(None) };
    let (archive, inner) = crate::archive::split(&from).ok_or_else(|| crate::t!("chess.save_archive_gone"))?;
    let writable = !crate::archive::read_only(&archive) && !crate::archive::nested(&archive, &inner, false);
    Ok(Some(Archived { archive, inner, writable }))
}

/// `name` with ` 2`, ` 3` … before its ending for the `n`th try: `games line.pgn`, `games line 2.pgn`.
fn numbered(name: &str, n: u32) -> String {
    if n <= 1 {
        return name.to_string();
    }
    match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() => format!("{stem} {n}.{ext}"),
        _ => format!("{name} {n}"),
    }
}

/// A name a new file may have: one name, no separator, no `..`, nothing to hide; on any system
/// none that Windows reads as a drive (`C:x`), a stream (`a:b`) or a device (`CON`, `nul.txt`).
fn sane(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or("").trim_end().to_ascii_uppercase();
    let device = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$")
        || (stem.len() == 4 && (stem.starts_with("COM") || stem.starts_with("LPT")) && stem.as_bytes()[3].is_ascii_digit() && stem.as_bytes()[3] != b'0');
    !name.is_empty() && name != "." && name != ".." && !name.contains(['/', '\\', ':']) && !name.chars().any(char::is_control) && !device
}

/// Writes `bytes` as a new file named `name` (or the first free `name 2` …) in `dir`, never
/// over a file. Its path.
pub fn write_in(dir: &Path, name: &str, bytes: &[u8]) -> Result<PathBuf, String> {
    if !sane(name) {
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
            if !sane(name) {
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
        assert_eq!(write_in(&d, "games line.pgn", b"b").unwrap(), d.join("games line 2.pgn"));
        assert_eq!(std::fs::read(d.join("games line.pgn")).unwrap(), b"a");
        for bad in ["", "..", "a/b", "a\\b", "a\nb", "C:x.pgn", "a:b", "CON", "nul.txt", "com1.pgn", "Lpt9", "aux .pgn"] {
            assert!(write_in(&d, bad, b"x").is_err(), "{bad:?}");
        }
        assert_eq!(numbered("x", 3), "x 3");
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
        crate::archive::create(&zip, &[games.clone()]).unwrap();
        std::fs::remove_file(&games).unwrap();
        assert!(archived(&d.join("other")).unwrap().is_none(), "a folder on the disk is in no archive");
        let a = archived(&zip.join("games.pgn")).unwrap().unwrap();
        assert_eq!((a.archive.as_path(), a.inner.as_str(), a.writable), (zip.as_path(), "games.pgn", true));
        let beside = write_new(&a, &Place::Beside, "games line.pgn", b"a").unwrap();
        assert_eq!(beside, d.join("games line.pgn").display().to_string());
        let folder = write_new(&a, &Place::Folder(d.join("other")), "games line.pgn", b"b").unwrap();
        assert_eq!(folder, d.join("other/games line.pgn").display().to_string());
        assert!(write_new(&a, &Place::Folder("relative".into()), "x.pgn", b"c").is_err());
        assert_eq!(write_new(&a, &Place::Inside, "games line.pgn", b"1. d4 *\n").unwrap(), "games line.pgn");
        assert_eq!(write_new(&a, &Place::Inside, "games line.pgn", b"1. c4 *\n").unwrap(), "games line 2.pgn");
        assert_eq!(crate::archive::head(&zip.join("games line.pgn"), 100).unwrap().0, b"1. d4 *\n");
        assert_eq!(crate::archive::head(&zip.join("games.pgn"), 100).unwrap().0, b"1. e4 *\n");
        // Names that are fine stay fine.
        for good in ["games line.pgn", "console.pgn", "com.pgn", "COM0.pgn"] {
            assert!(sane(good), "{good}");
        }

        // The archive gone: an error, and nothing in the cache beside the copy, as before.
        let copy = crate::archive::peek(&zip.join("games.pgn")).unwrap();
        std::fs::remove_file(&zip).unwrap();
        assert!(archived(&copy).is_err());
        assert!(write_new(&a, &Place::Beside, "games line.pgn", b"x").is_err());
        assert!(!copy.with_file_name("games line.pgn").exists());
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn an_archive_that_cannot_be_written_takes_nothing_inside() {
        let d = std::env::temp_dir().join(format!("coxswain-place-ro-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let mbox = d.join("Games.mbox");
        std::fs::write(&mbox, "From a@example.com Mon Sep 28 10:00:00 2026\nFrom: a@example.com\nSubject: x\n\nbody\n\n").unwrap();
        let (list, _) = crate::archive::list(&mbox, 10).unwrap();
        let copy = crate::archive::peek(&mbox.join(&list[0].name)).unwrap();
        let a = archived(&copy).unwrap().unwrap();
        assert!(!a.writable);
        assert!(write_new(&a, &Place::Inside, "x line.pgn", b"x").is_err());
        assert!(write_new(&a, &Place::Beside, "x line.pgn", b"x").is_ok());
        std::fs::remove_dir_all(&d).unwrap();
    }
}
