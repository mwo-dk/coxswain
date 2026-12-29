//! The few EXIF fields Coxswain shows of a photo (JPEG, TIFF and DNG, PNG, WebP, HEIF and AVIF),
//! found by seeking: only headers and the fields asked for are read, wherever in the file they
//! are, never as much as the file says there is. `kamadak-exif`'s own reader keeps the whole
//! EXIF block, however long the file says it is, and every field in it; it says the values here.

use std::io::{BufReader, Cursor, Read, Seek, SeekFrom};

use exif::{Field, In, Rational, Tag, Value};

/// The most bytes of one field's value: a camera's name, a date, three numbers of a position.
const VALUE_MOST: usize = 1024;
/// The most chunks, segments or boxes stepped over to find the EXIF. A PNG of more than that before
/// its EXIF (2 GB of the usual 8 KB chunks) shows none.
const STEPS: usize = 1 << 18;
/// The most bytes of a HEIF file's table of contents.
const META_MOST: u64 = 16 * 1024 * 1024;
/// The most bytes of a HEIF file's EXIF, as `kamadak-exif` has it.
const HEIF_EXIF_MOST: u64 = 131_070;

const TIFF_TAGS: &[Tag] = &[Tag::Make, Tag::Model];
const EXIF_TAGS: &[Tag] = &[Tag::LensModel, Tag::DateTimeOriginal, Tag::ExposureTime, Tag::FNumber, Tag::PhotographicSensitivity, Tag::FocalLength];
const GPS_TAGS: &[Tag] = &[Tag::GPSLatitudeRef, Tag::GPSLatitude, Tag::GPSLongitudeRef, Tag::GPSLongitude];

/// A file read in small pieces here and there: headers close together come out of one read.
struct Photo<R: Read + Seek> {
    r: BufReader<R>,
    at: u64,
}

impl<R: Read + Seek> Photo<R> {
    fn new(r: R) -> Option<Self> {
        let mut r = BufReader::with_capacity(512, r);
        r.rewind().ok()?;
        Some(Photo { r, at: 0 })
    }

    /// `n` bytes from `at`, or none when the file ends before.
    fn bytes(&mut self, at: u64, n: usize) -> Option<Vec<u8>> {
        let mut out = vec![];
        let by = i64::try_from(i128::from(at) - i128::from(self.at)).ok()?;
        let read = self.r.seek_relative(by).and_then(|()| self.r.by_ref().take(n as u64).read_to_end(&mut out));
        if read.is_err() {
            // Where the file stands now is not known.
            self.r.rewind().ok()?;
            self.at = 0;
            return None;
        }
        self.at = at + out.len() as u64;
        (out.len() == n).then_some(out)
    }

    fn len(&mut self) -> Option<u64> {
        self.at = self.r.seek(SeekFrom::End(0)).ok()?;
        Some(self.at)
    }
}

fn be16(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes(b.get(at..at + 2)?.try_into().ok()?))
}

fn be32(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

/// The fields of a photo that are shown.
pub fn fields(r: impl Read + Seek) -> Option<Vec<Field>> {
    let mut r = Photo::new(r)?;
    let head = r.bytes(0, 12)?;
    let start = match &head[..] {
        [b'I', b'I', ..] | [b'M', b'M', ..] => 0,
        [0xff, 0xd8, ..] => jpeg(&mut r)?,
        [0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n', ..] => png(&mut r)?,
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P'] => webp(&mut r)?,
        [_, _, _, _, b'f', b't', b'y', b'p', ..] => return tiff(&mut Photo::new(Cursor::new(heif(&mut r)?))?, 0),
        _ => return None,
    };
    tiff(&mut r, start)
}

/// Where a JPEG's EXIF starts: a segment before the picture.
fn jpeg(r: &mut Photo<impl Read + Seek>) -> Option<u64> {
    let mut at = 2;
    for _ in 0..STEPS {
        let h = r.bytes(at, 4)?;
        match h[1] {
            // Not a marker, where one must be.
            _ if h[0] != 0xff => return None,
            // Filled up before the marker.
            0xff => at += 1,
            // Markers with nothing after them.
            0x00 | 0x01 | 0xd0..=0xd7 => at += 2,
            // The picture, or its end.
            0xd8 | 0xd9 | 0xda => return None,
            0xe1 if r.bytes(at + 4, 6).is_some_and(|id| id == b"Exif\0\0") => return Some(at + 10),
            _ => at += 2 + u64::from(be16(&h, 2)?).max(2),
        }
    }
    None
}

fn png(r: &mut Photo<impl Read + Seek>) -> Option<u64> {
    let mut at = 8;
    for _ in 0..STEPS {
        let h = r.bytes(at, 8)?;
        if &h[4..] == b"eXIf" {
            return Some(at + 8);
        }
        at += 12 + u64::from(be32(&h, 0)?);
    }
    None
}

fn webp(r: &mut Photo<impl Read + Seek>) -> Option<u64> {
    let mut at = 12;
    for _ in 0..STEPS {
        let h = r.bytes(at, 8)?;
        if &h[..4] == b"EXIF" {
            // Some programs write a JPEG's mark before it.
            let marked = r.bytes(at + 8, 6).is_some_and(|id| id == b"Exif\0\0");
            return Some(at + if marked { 14 } else { 8 });
        }
        let n = u64::from(u32::from_le_bytes(h[4..].try_into().ok()?));
        at += 8 + n + n % 2;
    }
    None
}

/// The EXIF of a HEIF or AVIF file, put together from its parts.
fn heif(r: &mut Photo<impl Read + Seek>) -> Option<Vec<u8>> {
    let end = r.len()?;
    let mut at = 0;
    for _ in 0..STEPS {
        let h = r.bytes(at, 8)?;
        let (body, size) = match be32(&h, 0)? {
            0 => (at + 8, end.checked_sub(at)?),
            1 => (at + 16, u64::from_be_bytes(r.bytes(at + 8, 8)?.try_into().ok()?)),
            n => (at + 8, u64::from(n)),
        };
        let next = at.checked_add(size).filter(|n| *n >= body)?;
        if &h[4..] == b"meta" {
            let n = next - body;
            let meta = r.bytes(body, usize::try_from(n).ok().filter(|_| n <= META_MOST)?)?;
            let mut out = vec![];
            for (from, len) in heif_parts(&meta, body)? {
                let len = match len {
                    Some(n) => n,
                    None => end.checked_sub(from)?,
                };
                if len > HEIF_EXIF_MOST - out.len() as u64 || from.checked_add(len).is_none_or(|to| to > end) {
                    return None;
                }
                out.extend(r.bytes(from, len as usize)?);
            }
            // Before the EXIF, how far on it starts.
            let skip = be32(&out, 0)? as usize;
            return Some(out.get(4..)?.get(skip..)?.to_vec());
        }
        at = next;
    }
    None
}

/// The boxes in `b`: each one's kind, where its body starts, and the body.
fn boxes(b: &[u8]) -> impl Iterator<Item = (&[u8], usize, &[u8])> {
    let mut at = 0;
    std::iter::from_fn(move || {
        let (from, size) = match be32(b, at)? as usize {
            0 => (at + 8, b.len() - at),
            1 => (at + 16, usize::try_from(u64::from_be_bytes(b.get(at + 8..at + 16)?.try_into().ok()?)).ok()?),
            n => (at + 8, n),
        };
        let body = b.get(from..at.checked_add(size)?)?;
        let found = (b.get(at + 4..at + 8)?, from, body);
        at += size;
        Some(found)
    })
}

/// Where in the file the parts of a HEIF's EXIF are, and how long (none: to the end of the file),
/// from its `meta` box, whose body starts at `meta_at`.
fn heif_parts(meta: &[u8], meta_at: u64) -> Option<Vec<(u64, Option<u64>)>> {
    let inner = meta.get(4..)?;
    let find = |kind: &[u8]| boxes(inner).find(|b| b.0 == kind);
    let (_, _, items) = find(b"iinf")?;
    // Version 0 has a count of two bytes, the later ones of four.
    let id = boxes(items.get(if *items.first()? == 0 { 6 } else { 8 }..)?).filter(|b| b.0 == b"infe").filter_map(|(_, _, b)| {
        let (id, after) = if *b.first()? >= 3 { (be32(b, 4)?, 8) } else { (u32::from(be16(b, 4)?), 6) };
        (b.get(after + 2..after + 6)? == b"Exif").then_some(id)
    });
    let id = u64::from(id.last()?);

    let (_, _, places) = find(b"iloc")?;
    let version = *places.first()?;
    let sizes = be16(places, 4)?;
    let [offset, length, base, index] = [12, 8, 4, 0].map(|by| usize::from(sizes >> by & 0xf));
    let index = if version == 0 { 0 } else { index };
    if [offset, length, base, index].iter().any(|n| ![0, 4, 8].contains(n)) {
        return None;
    }
    let mut at = 6;
    // The next number of `n` bytes, the first of `times`.
    let mut number = |n: usize, times: usize| {
        #[cfg(test)]
        tests::NUMBERS.set(tests::NUMBERS.get() + 1);
        let v = places.get(at..at + n * times)?;
        at += v.len();
        Some(v.iter().take(n).fold(0u64, |v, b| v << 8 | u64::from(*b)))
    };
    let wide = if version < 2 { 2 } else { 4 };
    for _ in 0..number(wide, 1)? {
        let this = number(wide, 1)?;
        let how = if version == 0 { 0 } else { number(2, 1)? & 0xf };
        let file = number(2, 1)?;
        let from = number(base, 1)?;
        let count = number(2, 1)?;
        if this != id {
            // All in one step: a part whose sizes are all 0 takes no bytes, so a small file
            // could name billions of them.
            number(index + offset + length, count as usize)?;
            continue;
        }
        let mut parts = vec![];
        for _ in 0..count {
            number(index, 1)?;
            parts.push((from.checked_add(number(offset, 1)?)?, number(length, 1)?));
        }
        return match how {
            // In this file: another's is not looked for.
            0 if file == 0 => Some(parts.into_iter().map(|(o, n)| (o, Some(n).filter(|n| *n > 0))).collect()),
            // In the table of contents itself.
            1 => {
                let (_, idat, body) = find(b"idat")?;
                let within = parts.iter().map(|&(o, n)| {
                    let n = if n == 0 { (body.len() as u64).checked_sub(o)? } else { n };
                    o.checked_add(n).filter(|end| *end <= body.len() as u64)?;
                    Some((meta_at + 4 + idat as u64 + o, Some(n)))
                });
                within.collect()
            }
            _ => None,
        };
    }
    None
}

/// The fields in the TIFF that starts at `start`, as every photo's EXIF is one.
fn tiff(r: &mut Photo<impl Read + Seek>, start: u64) -> Option<Vec<Field>> {
    let head = r.bytes(start, 8)?;
    let little = match &head[..4] {
        b"II*\0" => true,
        b"MM\0*" => false,
        _ => return None,
    };
    let mut t = Tiff { r, start, little };
    let first = t.long(&head[4..]);
    let (mut out, exif, gps) = t.table(first, TIFF_TAGS)?;
    for (at, tags) in [(exif, EXIF_TAGS), (gps, GPS_TAGS)] {
        if let Some((fields, ..)) = at.and_then(|at| t.table(at, tags)) {
            out.extend(fields);
        }
    }
    Some(out)
}

struct Tiff<'a, R: Read + Seek> {
    r: &'a mut Photo<R>,
    start: u64,
    little: bool,
}

impl<R: Read + Seek> Tiff<'_, R> {
    fn short(&self, b: &[u8]) -> u16 {
        let b = [b[0], b[1]];
        if self.little { u16::from_le_bytes(b) } else { u16::from_be_bytes(b) }
    }

    fn long(&self, b: &[u8]) -> u32 {
        let b = [b[0], b[1], b[2], b[3]];
        if self.little { u32::from_le_bytes(b) } else { u32::from_be_bytes(b) }
    }

    /// The fields of `tags` in the table at `at`, and where the camera's and the position's
    /// tables are.
    fn table(&mut self, at: u32, tags: &[Tag]) -> Option<(Vec<Field>, Option<u32>, Option<u32>)> {
        let at = self.start + u64::from(at);
        let count = self.r.bytes(at, 2)?;
        let rows = self.r.bytes(at + 2, usize::from(self.short(&count)) * 12)?;
        let (mut out, mut exif, mut gps) = (vec![], None, None);
        // Each field once, readable or not: a table can name one 65535 times.
        let mut left = tags.to_vec();
        for row in rows.chunks_exact(12) {
            let number = self.short(row);
            if number == Tag::ExifIFDPointer.number() {
                exif = self.pointer(row);
            } else if number == Tag::GPSInfoIFDPointer.number() {
                gps = self.pointer(row);
            } else if let Some(i) = left.iter().position(|t| t.number() == number) {
                let tag = left.swap_remove(i);
                out.extend(self.value(tag, row).map(|value| Field { tag, ifd_num: In::PRIMARY, value }));
            }
        }
        Some((out, exif, gps))
    }

    /// Where another table is: one number, in the row itself.
    fn pointer(&self, row: &[u8]) -> Option<u32> {
        match (self.short(&row[2..]), self.long(&row[4..])) {
            (3, 1) => Some(u32::from(self.short(&row[8..]))),
            (4, 1) => Some(self.long(&row[8..])),
            _ => None,
        }
    }

    /// The value of `tag`, when it is of the kind that tag has, and says something: a lens without
    /// electronics has a focal length of 0/0.
    fn value(&mut self, tag: Tag, row: &[u8]) -> Option<Value> {
        let kind = self.short(&row[2..]);
        let unit = match (tag, kind) {
            (Tag::PhotographicSensitivity, 3) => 2,
            (Tag::PhotographicSensitivity, 4) => 4,
            (Tag::ExposureTime | Tag::FNumber | Tag::FocalLength | Tag::GPSLatitude | Tag::GPSLongitude, 5 | 10) => 8,
            (Tag::Make | Tag::Model | Tag::LensModel | Tag::DateTimeOriginal | Tag::GPSLatitudeRef | Tag::GPSLongitudeRef, 2) => 1,
            _ => return None,
        };
        let n = (self.long(&row[4..]) as usize).checked_mul(unit).filter(|n| (1..=VALUE_MOST).contains(n))?;
        let b = if n <= 4 { row[8..8 + n].to_vec() } else { self.r.bytes(self.start + u64::from(self.long(&row[8..])), n)? };
        match kind {
            // What stands after the first NUL is what was there before.
            2 => b.split(|c| *c == 0).next().filter(|s| !s.is_empty()).map(|s| Value::Ascii(vec![s.to_vec()])),
            3 => Some(Value::Short(b.chunks_exact(2).map(|b| self.short(b)).collect())),
            4 => Some(Value::Long(b.chunks_exact(4).map(|b| self.long(b)).collect())),
            _ => {
                let all: Vec<_> = b.chunks_exact(8).map(|b| Rational { num: self.long(b), denom: self.long(&b[4..]) }).collect();
                // Some phones write a position's numbers as signed ones.
                let most = if kind == 10 { i32::MAX as u32 } else { u32::MAX };
                all.iter().all(|r| r.denom != 0 && r.num.max(r.denom) <= most).then_some(Value::Rational(all))
            }
        }
    }
}

/// A field's value to show: text as it is written, its control characters escaped (a terminal
/// would take them as orders), and the others as the library says them.
pub(crate) fn shown(f: &Field) -> String {
    if let (Tag::Make | Tag::Model | Tag::LensModel, Value::Ascii(v)) = (f.tag, &f.value)
        && let Some(Ok(s)) = v.first().map(|s| std::str::from_utf8(s))
    {
        return s.chars().map(|c| if c.is_control() { c.escape_default().to_string() } else { c.to_string() }).collect();
    }
    f.display_value().with_unit(()).to_string().trim_matches('"').to_string()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::cell::Cell;

    thread_local! {
        /// How many numbers of a HEIF's table of places were read on this thread.
        pub(super) static NUMBERS: Cell<usize> = const { Cell::new(0) };
    }

    /// `head`, `gap` zeros, `tail`, as a file; how many bytes of it were read.
    struct Long<'a> {
        head: &'a [u8],
        gap: u64,
        tail: &'a [u8],
        at: u64,
        read: &'a Cell<u64>,
        reads: &'a Cell<u64>,
    }

    impl Read for Long<'_> {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let tail_at = self.head.len() as u64 + self.gap;
            let n = if self.at < self.head.len() as u64 {
                (&self.head[self.at as usize..]).read(buf)?
            } else if self.at < tail_at {
                let n = (buf.len() as u64).min(tail_at - self.at) as usize;
                buf[..n].fill(0);
                n
            } else {
                self.tail.get((self.at - tail_at) as usize..).unwrap_or_default().read(buf)?
            };
            self.at += n as u64;
            self.read.set(self.read.get() + n as u64);
            self.reads.set(self.reads.get() + 1);
            Ok(n)
        }
    }

    impl Seek for Long<'_> {
        fn seek(&mut self, to: SeekFrom) -> std::io::Result<u64> {
            self.at = match to {
                SeekFrom::Start(n) => n,
                SeekFrom::Current(n) => self.at.saturating_add_signed(n),
                SeekFrom::End(n) => (self.head.len() as u64 + self.gap + self.tail.len() as u64).saturating_add_signed(n),
            };
            Ok(self.at)
        }
    }

    /// The fields found, and how many bytes were read for them.
    fn found(head: &[u8], gap: u64, tail: &[u8]) -> (Vec<String>, u64) {
        let (read, reads) = (Cell::new(0), Cell::new(0));
        let f = fields(Long { head, gap, tail, at: 0, read: &read, reads: &reads }).unwrap_or_default();
        // Each read is a call to the system, on the terminal app's own thread.
        assert!(reads.get() < 10_000, "{} reads", reads.get());
        (f.iter().map(|f| format!("{} {:?}", f.tag, f.value)).collect(), read.get())
    }

    /// A photo's EXIF, written by the library, in either byte order.
    pub(crate) fn tiff_of(little: bool) -> Vec<u8> {
        let ratio = |v: &[(u32, u32)]| Value::Rational(v.iter().map(|&(num, denom)| Rational { num, denom }).collect());
        let ascii = |s: &str| Value::Ascii(vec![s.as_bytes().to_vec()]);
        let all: Vec<Field> = [
            (Tag::Make, ascii("Canon")),
            (Tag::Model, ascii("R5")),
            (Tag::Software, ascii("not shown")),
            (Tag::DateTimeOriginal, ascii("2026:12:29 09:00:00")),
            (Tag::ExposureTime, ratio(&[(1, 250)])),
            (Tag::FNumber, ratio(&[(28, 10)])),
            (Tag::PhotographicSensitivity, Value::Short(vec![400])),
            (Tag::FocalLength, ratio(&[(50, 1)])),
            (Tag::GPSLatitudeRef, ascii("N")),
            (Tag::GPSLatitude, ratio(&[(55, 1), (40, 1), (30, 1)])),
            (Tag::GPSLongitudeRef, ascii("W")),
            (Tag::GPSLongitude, ratio(&[(12, 1), (30, 1), (0, 1)])),
        ]
        .into_iter()
        .map(|(tag, value)| Field { tag, ifd_num: In::PRIMARY, value })
        .collect();
        let mut w = exif::experimental::Writer::new();
        all.iter().for_each(|f| w.push_field(f));
        let mut out = Cursor::new(vec![]);
        w.write(&mut out, little).unwrap();
        out.into_inner()
    }

    fn boxed(parts: &[&[u8]]) -> Vec<u8> {
        let body = parts.concat();
        [&(body.len() as u32 + 4).to_be_bytes()[..], &body].concat()
    }

    /// A HEIF file up to its picture; its EXIF is `len` bytes at `at` (`how` 0) or in the table
    /// of contents itself (`how` 1), where `idat` is.
    fn heif_file(how: u8, at: u32, len: u32, idat: &[u8]) -> Vec<u8> {
        let infe = boxed(&[b"infe\x02\0\0\0", b"\0\x01\0\0Exif\0"]);
        let iinf = boxed(&[b"iinf\0\0\0\0\0\x01", &infe]);
        let iloc = boxed(&[b"iloc\x01\0\0\0\x44\0\0\x01\0\x01\0", &[how], b"\0\0\0\x01", &at.to_be_bytes(), &len.to_be_bytes()]);
        [boxed(&[b"ftypmif1\0\0\0\0mif1"]), boxed(&[b"meta\0\0\0\0", &iinf, &iloc, &boxed(&[b"idat", idat])])].concat()
    }

    /// A HEIF file up to its picture, in the later versions of its tables: another item first, the
    /// EXIF in two parts, given with eight bytes each after a base; a box with a long size.
    fn heif_later(base: u64, parts: [(u64, u64); 2]) -> Vec<u8> {
        let infe = |id: u32, kind: &[u8]| boxed(&[b"infe\x03\0\0\0", &id.to_be_bytes(), b"\0\0", kind, b"\0"]);
        let iinf = [b"iinf\x01\0\0\0\0\0\0\x02", &infe(1, b"hvc1")[..], &infe(2, b"Exif")].concat();
        let iinf = [&1u32.to_be_bytes()[..], &iinf[..4], &(iinf.len() as u64 + 12).to_be_bytes(), &iinf[4..]].concat();
        let extents = |v: &[(u64, u64)]| v.iter().flat_map(|(o, n)| [[0; 4].to_vec(), o.to_be_bytes().to_vec(), n.to_be_bytes().to_vec()].concat()).collect::<Vec<_>>();
        let item = |id: u32, base: u64, v: &[(u64, u64)]| [&id.to_be_bytes()[..], b"\0\0\0\0", &base.to_be_bytes(), &(v.len() as u16).to_be_bytes(), &extents(v)].concat();
        let iloc = boxed(&[b"iloc\x02\0\0\0\x88\x84\0\0\0\x02", &item(1, 0, &[(9, 9), (8, 8), (7, 7)]), &item(2, base, &parts)]);
        [boxed(&[b"ftypavif\0\0\0\0mif1"]), boxed(&[b"meta\0\0\0\0", &iinf, &iloc])].concat()
    }

    const PNG: &[u8] = b"\x89PNG\r\n\x1a\n";
    const FAR: u32 = 3 << 30;
    /// More than any file here takes to be read; far less than what it says it holds.
    const LITTLE: u64 = 64 * 1024;

    fn webp_head(chunks: u32) -> Vec<u8> {
        [b"RIFF", &(chunks.wrapping_add(4)).to_le_bytes()[..], b"WEBP"].concat()
    }

    #[test]
    fn photo_exif_is_found_in_every_format_wherever_it_is() {
        for little in [true, false] {
            let t = tiff_of(little);
            let n = t.len() as u32;
            // What the library's own reader finds is what is shown.
            let want: Vec<String> = {
                let ex = exif::Reader::new().read_raw(t.clone()).unwrap();
                [TIFF_TAGS, EXIF_TAGS, GPS_TAGS].concat().iter().filter_map(|tag| ex.get_field(*tag, In::PRIMARY)).map(|f| format!("{} {:?}", f.tag, f.value)).collect()
            };
            assert_eq!(want.len(), 11);
            let check = |kind: &str, head: &[u8], gap: u64, tail: &[u8]| {
                let (mut got, read) = found(head, gap, tail);
                let mut want = want.clone();
                (got.sort(), want.sort());
                assert_eq!(got, want, "{kind}");
                assert!(read < LITTLE, "{kind}: {read} read");
            };
            let jpeg = [b"\xff\xd8\xff\xe0\0\x04ab\xff\xff\xe1", &(n as u16 + 8).to_be_bytes()[..], b"Exif\0\0", &t].concat();
            let png_exif = [&n.to_be_bytes()[..], b"eXIf", &t, b"CRC_"].concat();
            let webp_exif = [b"EXIF", &n.to_le_bytes()[..], &t].concat();
            let item = [&[0, 0, 0, 2, b'x', b'x'], &t[..]].concat();
            let heif_n = heif_file(0, 0, 0, b"").len() as u32;
            check("tiff", &t, 0, &[]);
            check("jpeg", &jpeg, 0, &[]);
            check("png", PNG, 0, &png_exif);
            check("webp", &webp_head(webp_exif.len() as u32), 0, &webp_exif);
            let marked = [b"EXIF", &(n + 6).to_le_bytes()[..], b"Exif\0\0", &t].concat();
            check("webp with a jpeg's mark", &webp_head(marked.len() as u32), 0, &marked);
            check("heif", &heif_file(0, heif_n, item.len() as u32, b""), 0, &item);
            check("heif to the end", &heif_file(0, heif_n, 0, b""), 0, &item);
            check("heif in the table", &heif_file(1, 0, item.len() as u32, &item), 0, &[]);
            let later = heif_later(0, [(0, 0); 2]).len() as u64;
            check("heif in two parts", &heif_later(later, [(0, 9), (9, item.len() as u64 - 9)]), 0, &item);
            // Behind gigabytes of picture.
            let far = u64::from(FAR);
            check("far png", &[PNG, &FAR.to_be_bytes(), b"IDAT"].concat(), far + 4, &png_exif);
            check("far webp", &[&webp_head(FAR + 8 + webp_exif.len() as u32)[..], b"VP8 ", &FAR.to_le_bytes()].concat(), far, &webp_exif);
            check("far heif", &heif_file(0, heif_n + FAR, item.len() as u32, b""), far, &item);
        }
        // A large TIFF with its tables at the end, as scanners write them.
        let tail = b"\x01\0\x0f\x01\x02\0\x02\0\0\0Oy\0\0\0\0\0\0";
        let (got, read) = found(&[b"II*\0", &(FAR + 8).to_le_bytes()[..]].concat(), FAR as u64, tail);
        assert!(got == ["Make Ascii([\"Oy\"])"] && read < LITTLE, "{got:?}, {read} read");
    }

    /// What a file says it holds is not taken into memory: counted by the bytes read.
    #[test]
    fn photo_exif_that_says_it_is_huge_is_not_read_whole() {
        let t = tiff_of(true);
        let after = heif_file(0, 0, 0, b"").len() as u32;
        let mut long_meta = heif_file(0, after, 0, b"");
        long_meta[20..24].copy_from_slice(&FAR.to_be_bytes());
        let row = |tag: u16, kind: u16, n: u32, v: u32| [&tag.to_le_bytes()[..], &kind.to_le_bytes(), &n.to_le_bytes(), &v.to_le_bytes()].concat();
        // A camera's name of gigabytes of zeros, and thousands of tables, each a row further on.
        let name = [&b"II*\0\x08\0\0\0\x01\0"[..], &row(0x10f, 2, FAR, 64)].concat();
        let tables = [&b"II*\0\x08\0\0\0\xff\xff"[..], &(0..65535u32).flat_map(|i| row(0x8769, 4, 1, 10 + i * 12)).collect::<Vec<_>>()].concat();
        for (kind, head, most) in [
            ("jpeg with no marker", b"\xff\xd8".to_vec(), LITTLE),
            ("png", [PNG, &FAR.to_be_bytes(), b"eXIf", &t].concat(), LITTLE),
            ("webp", [&webp_head(FAR)[..], b"EXIF", &FAR.to_le_bytes(), &t].concat(), LITTLE),
            ("heif table", long_meta, LITTLE),
            ("heif part", heif_file(0, after, FAR, b""), LITTLE),
            ("heif part to the end", heif_file(0, after, 0, b""), LITTLE),
            ("heif parts past any number", heif_later(0, [(0, 1), (0, u64::MAX)]), LITTLE),
            ("heif part past any place", heif_later(u64::MAX, [(0, 1), (1, 1)]), LITTLE),
            ("name", name, LITTLE),
            ("tables", tables, 2 * 65536 * 12),
        ] {
            let (got, read) = found(&head, u64::from(FAR), &[]);
            assert!(read < most, "{kind}: {read} read");
            assert_eq!(got.is_empty(), !matches!(kind, "png" | "webp"), "{kind}: {got:?}");
        }
    }

    /// Empty chunks and boxes for ever, and tables that name one far value again and again.
    #[test]
    fn photo_exif_is_looked_for_a_bounded_number_of_steps() {
        let steps = 12 * STEPS as u64 + LITTLE;
        for (kind, head) in [("png", PNG.to_vec()), ("webp", webp_head(FAR))] {
            let (got, read) = found(&head, u64::from(FAR), &[]);
            assert!(got.is_empty() && read < steps, "{kind}: {read} read");
        }
        let empty = [boxed(&[b"ftypmif1\0\0\0\0mif1"]), b"\0\0\0\x08free".repeat(STEPS + 20_000)].concat();
        assert!(found(&empty, 0, &[]).1 < 8 * STEPS as u64 + LITTLE);

        const ROWS: u64 = 65535;
        for (tag, kind, n) in [(0x8769u16, 4u16, 256u32), (0x8825, 4, 256), (0x10f, 2, 1024)] {
            for at in [8u32, u32::MAX] {
                let row = [&tag.to_le_bytes()[..], &kind.to_le_bytes(), &n.to_le_bytes(), &at.to_le_bytes()].concat();
                let table = [&b"II*\0\x08\0\0\0\xff\xff"[..], &row.repeat(ROWS as usize)].concat();
                assert!(found(&table, 0, &[]).1 < 12 * ROWS + LITTLE, "{tag:x}");
            }
        }
        // Of a field named twice, the first.
        let row = |v: &[u8; 4]| [&b"\x0f\x01\x02\0\x03\0\0\0"[..], v].concat();
        let twice = [&b"II*\0\x08\0\0\0\x02\0"[..], &row(b"Aa\0\0"), &row(b"Bb\0\0")].concat();
        assert_eq!(found(&twice, 0, &[]).0, ["Make Ascii([\"Aa\"])"]);
    }

    /// A TIFF of one field of the camera, or of its first table.
    fn one(pointer: bool, tag: Tag, kind: u16, n: u32, value: &[u8]) -> Vec<u8> {
        let row = |tag: u16, kind: u16, n: u32, v: u32| [&b"\x01\0"[..], &tag.to_le_bytes(), &kind.to_le_bytes(), &n.to_le_bytes(), &v.to_le_bytes(), &[0; 4]].concat();
        let place = |at: u32| if value.len() <= 4 { u32::from_le_bytes([value, &[0; 4]].concat()[..4].try_into().unwrap()) } else { at };
        let head = b"II*\0\x08\0\0\0".to_vec();
        if pointer { [head, row(0x8769, 4, 1, 26), row(tag.number(), kind, n, place(44)), value.to_vec()].concat() } else { [head, row(tag.number(), kind, n, place(26)), value.to_vec()].concat() }
    }

    #[test]
    fn photo_exif_that_says_nothing_or_is_of_another_kind_is_left_out() {
        let ratio = |a: u32, b: u32| [a.to_le_bytes(), b.to_le_bytes()].concat();
        let ok = one(true, Tag::FocalLength, 5, 1, &ratio(50, 1));
        assert_eq!(found(&ok, 0, &[]).0, ["FocalLength Rational([Rational(50/1)])"]);
        let signed = one(true, Tag::FocalLength, 10, 1, &ratio(50, 1));
        assert_eq!(found(&signed, 0, &[]).0, ["FocalLength Rational([Rational(50/1)])"]);
        for (what, file) in [
            ("a length below nothing", one(true, Tag::FocalLength, 10, 1, &ratio(u32::MAX, 1))),
            ("a lens without electronics", one(true, Tag::FocalLength, 5, 1, &ratio(0, 0))),
            ("an exposure of 1/0", one(true, Tag::ExposureTime, 5, 1, &ratio(1, 0))),
            ("an exposure in text", one(true, Tag::ExposureTime, 2, 6, b"1/250\0")),
            ("an exposure as a whole number", one(true, Tag::ExposureTime, 3, 1, &[4, 0])),
            ("a camera's name as a number", one(false, Tag::Make, 3, 1, &[4, 0])),
        ] {
            assert!(found(&file, 0, &[]).0.is_empty(), "{what}");
        }
    }

    #[test]
    fn photo_exif_text_is_shown_as_written() {
        for (raw, want) in [(&b"X100\0junk\0"[..], "X100"), ("Voigtl\u{e4}nder\0".as_bytes(), "Voigtl\u{e4}nder"), (b"a\x1b[2Jb\n\0", "a\\u{1b}[2Jb\\n"), (b"old \xe9t\xe9\0", "old \\xe9t\\xe9")] {
            let f = fields(Cursor::new(one(true, Tag::LensModel, 2, raw.len() as u32, raw))).unwrap();
            assert_eq!(shown(&f[0]), want);
        }
    }

    /// Of a HEIF's tables: a box shorter than its own head, a part past the end of `idat` or none
    /// of it, and an item kept in another file.
    #[test]
    fn photo_exif_of_a_heif_is_only_what_is_its_own() {
        let t = tiff_of(true);
        let item = [&[0; 4], &t[..]].concat();
        let n = item.len() as u32;
        let good = heif_file(1, 0, n, &item);
        assert!(!found(&good, 0, &[]).0.is_empty());
        let mut short = good.clone();
        short[20..24].copy_from_slice(&4u32.to_be_bytes());
        // The tail is the EXIF, right after an `idat` that holds none of it.
        for (kind, file) in [("a short box", short), ("past idat", heif_file(1, 1, n, b"x")), ("the end of idat", heif_file(1, 1, 0, b"x"))] {
            assert!(found(&file, 0, &item).0.is_empty(), "{kind}");
        }
        let at = heif_file(0, 0, 0, b"").len() as u32;
        let mut elsewhere = heif_file(0, at, n, b"");
        assert!(!found(&elsewhere, 0, &item).0.is_empty());
        let iloc = elsewhere.windows(4).position(|w| w == b"iloc").unwrap();
        elsewhere[iloc + 17] = 1;
        assert!(found(&elsewhere, 0, &item).0.is_empty(), "in another file");
    }

    /// Items of 65535 parts each, which take no bytes in the table: billions of steps one by one.
    #[test]
    fn photo_exif_parts_of_no_size_are_passed_in_one_step() {
        const ITEMS: usize = 65535;
        let iinf = boxed(&[b"iinf\0\0\0\0\0\x01", &boxed(&[b"infe\x02\0\0\0", b"\0\x01\0\0Exif\0"])]);
        let iloc = boxed(&[b"iloc\0\0\0\0\0\0\xff\xff", &b"\0\x02\0\0\xff\xff".repeat(ITEMS)]);
        let file = [boxed(&[b"ftypmif1\0\0\0\0mif1"]), boxed(&[b"meta\0\0\0\0", &iinf, &iloc])].concat();
        NUMBERS.set(0);
        assert!(fields(Cursor::new(&file)).is_none());
        let steps = NUMBERS.get();
        assert!((ITEMS..=5 * ITEMS + 1).contains(&steps), "{steps} steps");
    }

    #[test]
    fn photo_exif_cut_anywhere_is_no_fault() {
        let t = tiff_of(false);
        let item = [&[0; 4], &t[..]].concat();
        for whole in [t.clone(), [b"\xff\xd8\xff\xe1\x7f\0Exif\0\0", &t[..]].concat(), heif_file(1, 0, 0, &item), heif_later(8, [(1, 9), (2, 9)]), [PNG, b"\0\0\0\x01IDATxCRC_\0\0\x01\0eXIf", &t].concat(), [&webp_head(4096)[..], b"VP8 \x01\0\0\0xxEXIF\0\x01\0\0", &t].concat()] {
            for n in 0..whole.len() {
                let _ = fields(Cursor::new(&whole[..n]));
                let mut bad = whole.clone();
                bad[n] ^= 0xff;
                let _ = fields(Cursor::new(&bad));
            }
        }
    }
}
