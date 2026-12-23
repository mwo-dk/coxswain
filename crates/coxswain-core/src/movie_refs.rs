//! Files that hand the player another address to play: QuickTime and MP4 movies that name one,
//! and streaming playlists (HLS, DASH, Smooth Streaming). The desktop app serves none of them to
//! its web views, so no player opens an address a file names.

use std::collections::HashMap;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::SystemTime;

/// The boxes looked into on the way to a track's sample descriptions and data references.
const INSIDE: [&[u8; 4]; 6] = [b"moov", b"trak", b"mdia", b"minf", b"stbl", b"dinf"];
/// Boxes that make a file name another movie: a reference movie (`rmra` and what it holds), or a
/// compressed movie header (`cmov`), which may hide one.
const REFUSED: [&[u8; 4]; 4] = [b"rmra", b"rmda", b"rdrf", b"cmov"];
/// Entries of a sample description (`stsd`) or a data reference (`dref`) that make a track's
/// samples, or its data, an address.
const REFUSED_ENTRIES: [&[u8; 4]; 2] = [b"rtsp", b"hndl"];
/// Boxes a QuickTime or MP4 file starts with: one that does, and then holds a box that cannot be
/// read, is refused.
const FIRST: [&[u8; 4]; 13] = [b"ftyp", b"moov", b"mdat", b"free", b"skip", b"wide", b"pnot", b"uuid", b"styp", b"sidx", b"moof", b"junk", b"PICT"];
/// At most this many boxes and entries are read, and this deep: a file past them is refused.
const MOST_BOXES: usize = 100_000;
const MOST_DEPTH: usize = 8;
/// The bytes a playlist is told by.
const PLAYLIST_HEAD: u64 = 4096;

/// Whether a file names another address to play: a movie that does (a reference movie, a
/// compressed movie header, a track whose samples or data are an address), or a streaming
/// playlist. A box cut short at the end of the file (a download not finished) is read as far as
/// it goes; one that cannot be read at all, in a file that starts as a movie, is refused.
pub fn names_another(f: &mut (impl Read + Seek)) -> io::Result<bool> {
    let len = f.seek(SeekFrom::End(0))?;
    names_another_within(f, 0..len)
}

/// [`names_another`] for the part of a file at `range`, served as a file of its own.
pub fn names_another_within(f: &mut (impl Read + Seek), range: std::ops::Range<u64>) -> io::Result<bool> {
    if playlist(f, &range)? {
        return Ok(true);
    }
    let mut walk = Walk { boxes: 0, movie: false };
    walk.boxes(f, range.start, range.end, 0)
}

/// [`names_another_within`] for a file on the disk, its verdict kept while the file keeps its
/// size and time: a player reads one movie by many ranges.
pub fn file_names_another(path: &Path, f: &mut std::fs::File, range: std::ops::Range<u64>) -> io::Result<bool> {
    type Key = (PathBuf, Option<SystemTime>, u64, u64, u64);
    static SEEN: Mutex<Option<HashMap<Key, bool>>> = Mutex::new(None);
    let meta = f.metadata()?;
    let key = (path.to_path_buf(), meta.modified().ok(), meta.len(), range.start, range.end);
    if let Some(v) = SEEN.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|m| m.get(&key)) {
        return Ok(*v);
    }
    let v = names_another_within(f, range)?;
    let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    let seen = seen.get_or_insert_default();
    if seen.len() >= 1024 {
        seen.clear();
    }
    seen.insert(key, v);
    Ok(v)
}

/// Whether the file is an HLS, DASH or Smooth Streaming playlist, by its first bytes.
fn playlist(f: &mut (impl Read + Seek), range: &std::ops::Range<u64>) -> io::Result<bool> {
    f.seek(SeekFrom::Start(range.start))?;
    let mut head = Vec::new();
    (&mut *f).take(PLAYLIST_HEAD.min(range.end.saturating_sub(range.start))).read_to_end(&mut head)?;
    let text = String::from_utf8_lossy(&head);
    let text = text.trim_start_matches(['\u{feff}', ' ', '\t', '\r', '\n']);
    if text.starts_with("#EXTM3U") {
        return Ok(true);
    }
    // XML: its root element, past the declaration, comments and white space.
    Ok(text.starts_with('<') && ["<MPD", "<SmoothStreamingMedia"].iter().any(|root| text.contains(root)))
}

struct Walk {
    boxes: usize,
    /// The file starts as a movie: a box that cannot be read is refused from then on.
    movie: bool,
}

impl Walk {
    fn count(&mut self, depth: usize) -> bool {
        self.boxes += 1;
        self.boxes > MOST_BOXES || depth > MOST_DEPTH
    }

    fn boxes(&mut self, f: &mut (impl Read + Seek), mut at: u64, end: u64, depth: usize) -> io::Result<bool> {
        while at < end {
            if self.count(depth) {
                return Ok(true);
            }
            // Too short for a box header: the end of a file cut short, or a broken box.
            if at.saturating_add(8) > end {
                return Ok(self.movie && depth > 0);
            }
            f.seek(SeekFrom::Start(at))?;
            let mut head = [0u8; 8];
            f.read_exact(&mut head)?;
            let kind: [u8; 4] = head[4..8].try_into().expect("four bytes");
            // The first box tells a movie from any other file.
            if depth == 0 && !self.movie {
                if !FIRST.contains(&&kind) {
                    return Ok(false);
                }
                self.movie = true;
            }
            let (size, body) = match u32::from_be_bytes(head[..4].try_into().expect("four bytes")) {
                0 => (end - at, at + 8),
                1 => {
                    if at.saturating_add(16) > end {
                        return Ok(self.movie);
                    }
                    let mut large = [0u8; 8];
                    f.read_exact(&mut large)?;
                    (u64::from_be_bytes(large), at + 16)
                }
                n => (u64::from(n), at + 8),
            };
            if size < body - at {
                return Ok(self.movie);
            }
            // Past the end: a file cut short, read as far as it goes.
            let next = at.saturating_add(size).min(end);
            if REFUSED.contains(&&kind) {
                return Ok(true);
            }
            if INSIDE.contains(&&kind) && self.boxes(f, body, next, depth + 1)? {
                return Ok(true);
            }
            if (&kind == b"stsd" || &kind == b"dref") && self.entries(f, body, next, depth + 1)? {
                return Ok(true);
            }
            at = next;
        }
        Ok(false)
    }

    /// Whether a sample description or a data reference holds a refused entry, or one that cannot
    /// be read. Its body is a version and flags, a count, then the entries as boxes.
    fn entries(&mut self, f: &mut (impl Read + Seek), body: u64, end: u64, depth: usize) -> io::Result<bool> {
        let mut at = body.saturating_add(8);
        while at.saturating_add(8) <= end {
            if self.count(depth) {
                return Ok(true);
            }
            f.seek(SeekFrom::Start(at))?;
            let mut head = [0u8; 8];
            f.read_exact(&mut head)?;
            if REFUSED_ENTRIES.iter().any(|k| head[4..8] == k[..]) {
                return Ok(true);
            }
            let size = u64::from(u32::from_be_bytes(head[..4].try_into().expect("four bytes")));
            if size < 8 {
                return Ok(true);
            }
            at = at.saturating_add(size);
        }
        Ok(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn atom(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
        [&(body.len() as u32 + 8).to_be_bytes()[..], kind, body].concat()
    }
    /// A table of entries (`stsd`, `dref`): version and flags, a count, the entries.
    fn table(kind: &[u8; 4], entries: &[Vec<u8>]) -> Vec<u8> {
        atom(kind, &[&[0u8; 4][..], &(entries.len() as u32).to_be_bytes(), &entries.concat()].concat())
    }
    fn names(bytes: Vec<u8>) -> bool {
        names_another(&mut Cursor::new(bytes)).expect("read from memory")
    }
    fn ftyp() -> Vec<u8> {
        atom(b"ftyp", b"qt  \0\0\0\0qt  ")
    }
    fn track(stsd: &[Vec<u8>], dref: &[Vec<u8>]) -> Vec<u8> {
        let stbl = atom(b"stbl", &table(b"stsd", stsd));
        let dinf = atom(b"dinf", &table(b"dref", dref));
        atom(b"trak", &atom(b"mdia", &atom(b"minf", &[dinf, stbl].concat())))
    }

    #[test]
    fn a_reference_movie_is_refused() {
        let url = b"rtsp://example.invalid/x\0";
        let rdrf = atom(b"rdrf", &[&[0u8; 4][..], b"url ", &(url.len() as u32).to_be_bytes(), url].concat());
        assert!(names([ftyp(), atom(b"moov", &atom(b"rmra", &atom(b"rmda", &rdrf)))].concat()));
        // Behind a large size, and in a movie whose `mdat` comes first.
        let moov = atom(b"moov", &atom(b"rmra", b""));
        let large = [&1u32.to_be_bytes()[..], b"moov", &(moov.len() as u64 + 8).to_be_bytes(), &moov[8..]].concat();
        assert!(names([ftyp(), atom(b"mdat", &[0; 64]), large].concat()));
        assert!(names([ftyp(), atom(b"moov", &atom(b"cmov", b"zlib"))].concat()));
    }

    #[test]
    fn a_track_of_addresses_is_refused() {
        let entry = |k: &[u8; 4]| atom(k, &[0; 16]);
        assert!(names([ftyp(), atom(b"moov", &track(&[entry(b"rtsp")], &[entry(b"url ")]))].concat()));
        assert!(names([ftyp(), atom(b"moov", &track(&[entry(b"avc1")], &[entry(b"hndl")]))].concat()));
        // A second entry counts too.
        assert!(names([ftyp(), atom(b"moov", &track(&[entry(b"avc1"), entry(b"rtsp")], &[]))].concat()));
    }

    #[test]
    fn a_plain_movie_and_other_files_are_served() {
        let entry = |k: &[u8; 4]| atom(k, &[0; 16]);
        assert!(!names([ftyp(), atom(b"moov", &[atom(b"mvhd", &[0; 100]), track(&[entry(b"avc1")], &[entry(b"url ")]), track(&[entry(b"mp4a")], &[])].concat()), atom(b"mdat", &[0; 1000])].concat()));
        // `rtsp` inside a sample's data, not as an entry, is data.
        assert!(!names([ftyp(), atom(b"mdat", b"....rtsp....rmra")].concat()));
        assert!(!names(b"\xFF\xD8\xFF\xE0 a JPEG and the rest".to_vec()));
        assert!(!names(b"PK\x03\x04 a zip".to_vec()));
        assert!(!names(Vec::new()));
        // A part of a file is read as a file of its own.
        let movie = [ftyp(), atom(b"moov", &atom(b"rmra", b""))].concat();
        let both = [b"\0\0\0\x10junkjunkjunk".to_vec(), movie.clone()].concat();
        assert!(names_another_within(&mut Cursor::new(&both), 16..both.len() as u64).unwrap());
        assert!(!names_another_within(&mut Cursor::new(&both), 0..16).unwrap());
        // A download not finished: its last box goes past the end, and it plays as far as it goes.
        let mut cut = [ftyp(), atom(b"moov", &atom(b"mvhd", &[0; 100])), atom(b"mdat", &[0; 1000])].concat();
        cut.truncate(cut.len() - 900);
        assert!(!names(cut));
        assert!(!names(b"<!doctype html><title>a page</title>".to_vec()));
        assert!(!names(b"just some text\n#EXTM3U later".to_vec()));
    }

    #[test]
    fn a_movie_that_cannot_be_read_is_refused() {
        // A box smaller than its header, at the top and inside the movie.
        let broken = [&3u32.to_be_bytes()[..], b"free"].concat();
        assert!(names([ftyp(), broken.clone()].concat()));
        assert!(names([ftyp(), atom(b"moov", &[atom(b"mvhd", &[0; 8]), broken].concat())].concat()));
        // A movie header cut short, which may have held a reference: read as far as it goes.
        let mut cut = [ftyp(), atom(b"moov", &[atom(b"mvhd", &[0; 8]), atom(b"rmra", &[0; 32])].concat())].concat();
        cut.truncate(cut.len() - 20);
        assert!(names(cut.clone()));
        cut.truncate(cut.len() - 10);
        assert!(names(cut), "cut inside the reference's header");
        // An entry smaller than its header.
        let bad = [&4u32.to_be_bytes()[..], b"avc1"].concat();
        assert!(names([ftyp(), atom(b"moov", &track(&[bad], &[]))].concat()));
    }

    #[test]
    fn streaming_playlists_are_refused() {
        assert!(names(b"#EXTM3U\n#EXTINF:2,\nhttp://example.invalid/a.ts\n".to_vec()));
        assert!(names("\u{feff}\r\n #EXTM3U\n".as_bytes().to_vec()));
        assert!(names(br#"<?xml version="1.0"?><!-- a --><MPD xmlns="urn:mpeg:dash:schema:mpd:2011"/>"#.to_vec()));
        assert!(names(br#"<SmoothStreamingMedia MajorVersion="2"/>"#.to_vec()));
        // Within a part of a file.
        let both = [b"\0\0\0\x10junkjunkjunk".to_vec(), b"#EXTM3U\n".to_vec()].concat();
        assert!(names_another_within(&mut Cursor::new(&both), 16..both.len() as u64).unwrap());
    }

    #[test]
    fn too_many_entries_are_refused() {
        let entry = atom(b"avc1", &[]);
        let many = vec![entry; MOST_BOXES + 1];
        assert!(names([ftyp(), atom(b"moov", &track(&many, &[]))].concat()));
    }

    #[test]
    fn a_file_that_changed_is_read_again() {
        let dir = std::env::temp_dir().join(format!("coxswain-movie-refs-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("a.mov");
        std::fs::write(&path, [ftyp(), atom(b"moov", &atom(b"rmra", b""))].concat()).unwrap();
        let mut f = std::fs::File::open(&path).unwrap();
        let len = f.metadata().unwrap().len();
        assert!(file_names_another(&path, &mut f, 0..len).unwrap());
        assert!(file_names_another(&path, &mut f, 0..len).unwrap());
        // Another file at the same path, of another size: read again.
        std::fs::write(&path, [ftyp(), atom(b"moov", &atom(b"mvhd", &[0; 100]))].concat()).unwrap();
        let mut f = std::fs::File::open(&path).unwrap();
        let len = f.metadata().unwrap().len();
        assert!(!file_names_another(&path, &mut f, 0..len).unwrap());
        drop(f);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn too_many_boxes_are_refused() {
        let many: Vec<u8> = (0..MOST_BOXES + 1).flat_map(|_| atom(b"free", b"")).collect();
        assert!(names(many));
        let deep = (0..MOST_DEPTH + 2).fold(Vec::new(), |inner, _| atom(b"moov", &inner));
        assert!(names(deep));
    }
}
