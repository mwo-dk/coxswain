//! QuickTime and MP4 files that hand the player another address to play: the desktop app serves
//! none of them to its web views, so no player opens an address a file names.

use std::io::{self, Read, Seek, SeekFrom};

/// The boxes looked into on the way to a track's sample descriptions and data references.
const INSIDE: [&[u8; 4]; 6] = [b"moov", b"trak", b"mdia", b"minf", b"stbl", b"dinf"];
/// Boxes that make a file name another movie: a reference movie (`rmra` and what it holds), or a
/// compressed movie header (`cmov`), which may hide one.
const REFUSED: [&[u8; 4]; 4] = [b"rmra", b"rmda", b"rdrf", b"cmov"];
/// Entries of a sample description (`stsd`) or a data reference (`dref`) that make a track's
/// samples, or its data, an address.
const REFUSED_ENTRIES: [&[u8; 4]; 2] = [b"rtsp", b"hndl"];
/// At most this many boxes are read, and this deep: a file past them is refused.
const MOST_BOXES: usize = 100_000;
const MOST_DEPTH: usize = 8;

/// Whether a QuickTime or MP4 file names another movie to play: a reference movie, a compressed
/// movie header, or a track whose samples or data are an address. A file in no such format is
/// not one; nor is a box cut short, which no player reads either.
pub fn names_another(f: &mut (impl Read + Seek)) -> io::Result<bool> {
    let len = f.seek(SeekFrom::End(0))?;
    names_another_within(f, 0..len)
}

/// [`names_another`] for the part of a file at `range`, served as a file of its own.
pub fn names_another_within(f: &mut (impl Read + Seek), range: std::ops::Range<u64>) -> io::Result<bool> {
    let mut boxes = 0;
    walk(f, range.start, range.end, 0, &mut boxes)
}

fn walk(f: &mut (impl Read + Seek), mut at: u64, end: u64, depth: usize, boxes: &mut usize) -> io::Result<bool> {
    while at.saturating_add(8) <= end {
        *boxes += 1;
        if *boxes > MOST_BOXES || depth > MOST_DEPTH {
            return Ok(true);
        }
        f.seek(SeekFrom::Start(at))?;
        let mut head = [0u8; 8];
        f.read_exact(&mut head)?;
        let kind: [u8; 4] = head[4..8].try_into().expect("four bytes");
        let (size, body) = match u32::from_be_bytes(head[..4].try_into().expect("four bytes")) {
            0 => (end - at, at + 8),
            1 => {
                if at.saturating_add(16) > end {
                    return Ok(false);
                }
                let mut large = [0u8; 8];
                f.read_exact(&mut large)?;
                (u64::from_be_bytes(large), at + 16)
            }
            n => (u64::from(n), at + 8),
        };
        if size < body - at || at.saturating_add(size) > end {
            return Ok(false);
        }
        let next = at + size;
        if REFUSED.contains(&&kind) {
            return Ok(true);
        }
        if INSIDE.contains(&&kind) && walk(f, body, next, depth + 1, boxes)? {
            return Ok(true);
        }
        if (&kind == b"stsd" || &kind == b"dref") && entries(f, body, next)? {
            return Ok(true);
        }
        at = next;
    }
    Ok(false)
}

/// Whether a sample description or a data reference holds a refused entry. Its body is a version
/// and flags, a count, then the entries as boxes.
fn entries(f: &mut (impl Read + Seek), body: u64, end: u64) -> io::Result<bool> {
    let mut at = body + 8;
    while at.saturating_add(8) <= end {
        f.seek(SeekFrom::Start(at))?;
        let mut head = [0u8; 8];
        f.read_exact(&mut head)?;
        if REFUSED_ENTRIES.iter().any(|k| head[4..8] == k[..]) {
            return Ok(true);
        }
        let size = u64::from(u32::from_be_bytes(head[..4].try_into().expect("four bytes")));
        if size < 8 {
            return Ok(false);
        }
        at = at.saturating_add(size);
    }
    Ok(false)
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
        // A box cut short ends the walk.
        let mut cut = [ftyp(), atom(b"moov", &atom(b"rmra", b""))].concat();
        cut.truncate(cut.len() - 4);
        assert!(!names(cut));
    }

    #[test]
    fn too_many_boxes_are_refused() {
        let many: Vec<u8> = (0..MOST_BOXES + 1).flat_map(|_| atom(b"free", b"")).collect();
        assert!(names(many));
        let deep = (0..MOST_DEPTH + 2).fold(Vec::new(), |inner, _| atom(b"moov", &inner));
        assert!(names(deep));
    }
}
