//! Archives: zip (and the formats that are zips: jar, apk, whl, nupkg, vsix), tar, tar
//! compressed with gzip, bzip2, xz or zstd, and 7z. List, extract, and inside them read and
//! write as in a folder. All in pure Rust. Entries that would land outside the destination
//! (`..`, absolute paths) are refused. Disk images open here too, read-only, when that option
//! is on: `disk_image` lists them and copies out of them with an installed 7-Zip. So do a
//! comic (`.cbz`, a zip of pictures) and a mailbox (`.mbox`, read-only: one `.eml` a message),
//! which search does not look into as archives. A cpio, a Debian or RPM package and a cabinet
//! are read, never written (`archive_ro`).

use serde::Serialize;
use std::fs::File;
use std::io::{self, BufReader, Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::work::Work;

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct ArchiveEntry {
    /// Path inside the archive, `/`-separated.
    pub name: String,
    pub size: u64,
    pub is_dir: bool,
    /// Seconds since the Unix epoch; 0 when the archive does not say.
    pub modified: u64,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum Kind {
    Zip,
    Tar(Pack),
    SevenZ,
    /// A disk image, read with 7-Zip (`disk_image`): never written.
    Disk,
    /// A mailbox, its messages as files (`extract::mail::mailbox`): never written.
    Mbox,
    /// A container image, its layers merged (`container_image`): never written.
    Image,
    /// A cpio, a Debian or RPM package, a cabinet (`archive_ro`): never written.
    Ro(crate::archive_ro::Format),
}

/// How a tar is compressed.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum Pack {
    None,
    Gz,
    Bz2,
    Xz,
    Zst,
}

impl Pack {
    /// How a stream is packed, told by its first bytes (six tell them all); `None` for none of
    /// these.
    pub(crate) fn sniff(head: &[u8]) -> Option<Pack> {
        match head {
            [0x1f, 0x8b, ..] => Some(Pack::Gz),
            [b'B', b'Z', b'h', ..] => Some(Pack::Bz2),
            [0xfd, b'7', b'z', b'X', b'Z', 0, ..] => Some(Pack::Xz),
            [0x28, 0xb5, 0x2f, 0xfd, ..] => Some(Pack::Zst),
            _ => None,
        }
    }

    /// `r` unpacked as it is read, the places a gzip, bzip2 or zstd can later be unpacked from
    /// noted in `note`: the one pick of a decoder for a tar, an image's layer and an RPM's payload.
    pub(crate) fn unpack<'a, R: io::BufRead + 'a>(self, r: R, note: Option<crate::tar_index::Points>) -> Box<dyn Read + 'a> {
        match self {
            Pack::None => Box::new(r),
            Pack::Gz => Box::new(crate::tar_index::Gz::new(r, note)),
            Pack::Bz2 if note.is_some() => Box::new(crate::tar_index::Bz::new(r, note)),
            Pack::Bz2 => Box::new(bzip2::read::MultiBzDecoder::new(r)),
            Pack::Xz => xz(r, true),
            Pack::Zst => Box::new(crate::tar_index::Zst::new(r, note)),
        }
    }
}

/// The endings each kind is known by, longest first where one ends another.
const ENDINGS: &[(&str, Kind)] = &[
    (".tar.gz", Kind::Tar(Pack::Gz)),
    (".tgz", Kind::Tar(Pack::Gz)),
    (".tar.bz2", Kind::Tar(Pack::Bz2)),
    (".tbz2", Kind::Tar(Pack::Bz2)),
    (".tbz", Kind::Tar(Pack::Bz2)),
    (".tar.xz", Kind::Tar(Pack::Xz)),
    (".txz", Kind::Tar(Pack::Xz)),
    (".tar.zst", Kind::Tar(Pack::Zst)),
    (".tzst", Kind::Tar(Pack::Zst)),
    (".tar", Kind::Tar(Pack::None)),
    (".7z", Kind::SevenZ),
    // The first part of a 7z split into parts: the parts are read joined, never written.
    (".7z.001", Kind::SevenZ),
    (".zip", Kind::Zip),
    // A zip split into parts (7-Zip's -v, or `split`): read joined, never written.
    (".zip.001", Kind::Zip),
    (".jar", Kind::Zip),
    (".apk", Kind::Zip),
    (".nupkg", Kind::Zip),
    (".whl", Kind::Zip),
    (".vsix", Kind::Zip),
    // Read, never written (`archive_ro`).
    (".cpio", Kind::Ro(crate::archive_ro::Format::Cpio)),
    // A cpio packed in gzip (`.cpgz` as macOS names it), bzip2, xz, zstd or lzma.
    (".cpio.gz", Kind::Ro(crate::archive_ro::Format::CpioPacked)),
    (".cpgz", Kind::Ro(crate::archive_ro::Format::CpioPacked)),
    (".cpio.bz2", Kind::Ro(crate::archive_ro::Format::CpioPacked)),
    (".cpio.xz", Kind::Ro(crate::archive_ro::Format::CpioPacked)),
    (".cpio.zst", Kind::Ro(crate::archive_ro::Format::CpioPacked)),
    (".cpio.lzma", Kind::Ro(crate::archive_ro::Format::CpioPacked)),
    (".deb", Kind::Ro(crate::archive_ro::Format::Deb)),
    (".udeb", Kind::Ro(crate::archive_ro::Format::Deb)),
    (".rpm", Kind::Ro(crate::archive_ro::Format::Rpm)),
    (".cab", Kind::Ro(crate::archive_ro::Format::Cab)),
];

/// What opens like a folder but is no archive search looks into: a comic, a mailbox (read with
/// the documents module's mail reader: not in a build without it).
#[cfg(feature = "documents")]
const OPEN_ONLY: &[(&str, Kind)] = &[(".cbz", Kind::Zip), (".mbox", Kind::Mbox)];
#[cfg(not(feature = "documents"))]
const OPEN_ONLY: &[(&str, Kind)] = &[(".cbz", Kind::Zip)];

/// What `path` opens as: an archive by its ending, a comic or a mailbox, else a disk image
/// when those open, or an OCI layout's `index.json`. A plain tar that is a container image
/// (read once per change) opens as that image.
fn kind(path: &Path) -> Option<Kind> {
    match named_kind(path)? {
        Kind::Tar(Pack::None) if crate::container_image::is_image(path) => Some(Kind::Image),
        k => Some(k),
    }
}

/// `kind`, from the name alone: a container image's tar is still a tar.
fn named_kind(path: &Path) -> Option<Kind> {
    ending_kind(path)
        .or_else(|| ends_in(path, OPEN_ONLY))
        .or_else(|| crate::disk_image::opens(path).then_some(Kind::Disk))
        .or_else(|| crate::container_image::layout_index(path).then_some(Kind::Image))
}

/// The archive `path` is by its ending (never a disk image).
fn ending_kind(path: &Path) -> Option<Kind> {
    ends_in(path, ENDINGS)
}

fn ends_in(path: &Path, list: &[(&str, Kind)]) -> Option<Kind> {
    // Asked of every file the name index walks: no allocation.
    let n = path.file_name()?.as_encoded_bytes();
    list.iter()
        .find(|(e, _)| {
            n.len() >= e.len() && n[n.len() - e.len()..].eq_ignore_ascii_case(e.as_bytes())
        })
        .map(|(_, k)| *k)
}

/// An archive by its ending, or an OCI layout's `index.json`: one search looks into. Never a
/// disk image (`opens`).
pub fn is_archive(path: &Path) -> bool {
    search_kind(path).is_some()
}

/// `is_archive` of the file `name` in `dir`, the folder looked at only for an `index.json`.
pub(crate) fn is_archive_in(dir: &Path, name: &str) -> bool {
    is_archive(Path::new(name)) || name == "index.json" && is_archive(&dir.join(name))
}

/// What search looks into `path` as: its ending's kind, or an image for an OCI layout.
fn search_kind(path: &Path) -> Option<Kind> {
    ending_kind(path).or_else(|| crate::container_image::layout_index(path).then_some(Kind::Image))
}

/// `opens` as far as the name alone tells, no disk asked: not `.vhd`, `.img` or `index.json`.
pub(crate) fn opens_by_name(path: &Path) -> bool {
    ending_kind(path).or_else(|| ends_in(path, OPEN_ONLY)).is_some() || crate::disk_image::open_on() && crate::disk_image::sure(path)
}

/// `path` opens like a folder: an archive, or a disk image when those open.
pub fn opens(path: &Path) -> bool {
    named_kind(path).is_some()
}

/// What Enter does on `path` on the disk when it opens like a folder (`enter`).
pub(crate) fn opens_as(path: &Path) -> Option<crate::enter::Enter> {
    kind(path).map(enter_of)
}

/// `opens_as` by the name alone, nothing read: a container image's tar is an archive here.
pub(crate) fn named_opens_as(path: &Path) -> Option<crate::enter::Enter> {
    named_kind(path).map(enter_of)
}

/// What Enter does on the file `path` inside an archive when it opens like a folder there.
pub(crate) fn opens_inside_as(path: &Path) -> Option<crate::enter::Enter> {
    opens_inside(path).then(|| ending_kind(path).or_else(|| ends_in(path, OPEN_ONLY)).map_or(crate::enter::Enter::DiskImage, enter_of))
}

/// `path` is a plain tar by its name: inside an archive it may be a container image's.
pub(crate) fn plain_tar(path: &Path) -> bool {
    ending_kind(path) == Some(Kind::Tar(Pack::None))
}

fn enter_of(k: Kind) -> crate::enter::Enter {
    use crate::enter::Enter;
    match k {
        Kind::Zip | Kind::Tar(_) | Kind::SevenZ | Kind::Ro(_) => Enter::Archive,
        Kind::Disk => Enter::DiskImage,
        Kind::Mbox => Enter::Mailbox,
        Kind::Image => Enter::Image,
    }
}

/// `archive` is opened like a folder read-only: a disk image, a mailbox, a container image, or
/// an archive split into parts.
pub fn read_only(archive: &Path) -> bool {
    matches!(kind(archive), Some(Kind::Disk | Kind::Mbox | Kind::Image | Kind::Ro(_))) || in_parts(archive) || split_zip(archive)
}

/// `name` is the first part of a 7z or zip split into parts by 7-Zip or `split` (`x.7z.001`,
/// `x.zip.001`; `.002` … next to it).
fn in_parts(name: &Path) -> bool {
    let n = name.to_string_lossy().to_ascii_lowercase();
    n.ends_with(".7z.001") || n.ends_with(".zip.001")
}

/// The number of a later part of a 7z split into parts (`x.7z.002`: 2), and the name of its
/// first part (`x.7z.001`); `None` for any other name, the first part's too.
pub fn part_of(name: &str) -> Option<(u32, String)> {
    let (first, n) = name.rsplit_once('.')?;
    if n.len() < 3 || !n.bytes().all(|b| b.is_ascii_digit()) || !first.to_ascii_lowercase().ends_with(".7z") {
        return None;
    }
    let n: u32 = n.parse().ok()?;
    (n > 1).then(|| (n, format!("{first}.{:0w$}", 1, w = 3)))
}

/// The parts before `name`, the last part of a zip split into parts (`x.zip`, with `x.z01`,
/// `x.z02` … beside it, as Info-ZIP and WinZip split one): their names in order, as long as
/// `exists` says each is there. Empty for any other name.
fn zip_parts(name: &str, exists: impl Fn(&str) -> bool) -> Vec<String> {
    let Some(stem) = name.len().checked_sub(4).filter(|&i| name.is_char_boundary(i) && name[i..].eq_ignore_ascii_case(".zip")).map(|i| &name[..i]) else {
        return vec![];
    };
    let z = if name.ends_with(".ZIP") { 'Z' } else { 'z' };
    (1..=99).map(|n| format!("{stem}.{z}{n:02}")).take_while(|p| exists(p)).collect()
}

/// `path` is a zip split into parts on disk: `x.z01` is beside it.
fn split_zip(path: &Path) -> bool {
    !zip_parts(&path.to_string_lossy(), |p| Path::new(p).is_file()).is_empty()
}

/// The number of an earlier part of a zip split into parts (`x.z02`: 2), and the name of the
/// part it opens from (`x.zip`); `None` for any other name.
pub fn zip_part_of(name: &str) -> Option<(u32, String)> {
    let (stem, e) = name.rsplit_once('.')?;
    let n = e.strip_prefix(['z', 'Z']).filter(|d| d.len() == 2 && d.bytes().all(|b| b.is_ascii_digit()))?;
    let n: u32 = n.parse().ok().filter(|&n| n > 0)?;
    Some((n, format!("{stem}.{}", if e.starts_with('Z') { "ZIP" } else { "zip" })))
}

/// The name of part `n` of the 7z split into parts whose first part is `first` (`x.7z.001`).
fn part_name(first: &str, n: u32) -> String {
    format!("{}{n:03}", &first[..first.len() - 3])
}

/// An archive inside another that is stored there as it is (a zip's entry not packed, a
/// plain tar's file): read in place, as a range of the outer file, never copied. Its name in
/// the cache (`marker`) is an empty file, so a path through it is a path as any other.
/// The window is tied to the outer file as it was when its range was found (`which`): another
/// archive renamed over that path since has other bytes there, so the window is then dropped.
struct Window {
    marker: PathBuf,
    file: PathBuf,
    start: u64,
    len: u64,
    which: Which,
}

static WINDOWS: std::sync::Mutex<Vec<Window>> = std::sync::Mutex::new(Vec::new());

/// The markers of windows dropped because their outer file changed, the newest last: a path
/// through one still says so, not only to the first to find it.
static DROPPED: std::sync::Mutex<Vec<PathBuf>> = std::sync::Mutex::new(Vec::new());
const DROPPED_KEPT: usize = 64;

/// `e`, met at `path`; said as the outer archive changed when `path` is a dropped window's marker.
fn dropped_or(path: &Path, e: io::Error) -> io::Error {
    if e.kind() == io::ErrorKind::NotFound && DROPPED.lock().unwrap_or_else(|e| e.into_inner()).iter().any(|m| m == path) {
        return outer_changed();
    }
    e
}

/// Which file an open file is, as it is now: device, inode (on Windows volume and file ID),
/// size and modified time.
type Which = (u64, u128, u64, (i64, u32));

fn which(f: &File) -> io::Result<Which> {
    let s = crate::pinned::stat_of(f)?;
    Ok((s.id.dev, s.id.ino, s.size, s.modified))
}

/// A range of a file on the disk that an archive is read in place from, and which file that
/// was when the range was found.
type Place = (PathBuf, u64, u64, Which);

/// The file and the range of it that `path` is, when it is an archive read in place.
fn window_of(path: &Path) -> Option<Place> {
    WINDOWS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .find(|w| w.marker == path)
        .map(|w| (w.file.clone(), w.start, w.len, w.which))
}

/// The outer file of a window is no longer the one its range was found in: every window into
/// that one goes, with its marker (so a path through it is not there, rather than an empty
/// file) and the list kept of it.
fn drop_windows(file: &Path, was: Which) {
    let mut gone = vec![];
    WINDOWS.lock().unwrap_or_else(|e| e.into_inner()).retain(|w| {
        let stale = w.file == file && w.which == was;
        if stale {
            gone.push(w.marker.clone());
        }
        !stale
    });
    for m in &gone {
        let _ = std::fs::remove_file(m);
        uncache(m);
    }
    let mut dropped = DROPPED.lock().unwrap_or_else(|e| e.into_inner());
    dropped.extend(gone);
    let over = dropped.len().saturating_sub(DROPPED_KEPT);
    dropped.drain(..over);
}

fn outer_changed() -> io::Error {
    io::Error::new(io::ErrorKind::NotFound, crate::t!("archive.outer_changed"))
}

/// An archive's bytes: its file, or the range of another it is read in place from.
enum Raw {
    File(File),
    Part { f: File, file: PathBuf, start: u64, len: u64, at: u64 },
}

impl Read for Raw {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            Raw::File(f) => f.read(buf),
            Raw::Part { f, start, len, at, .. } => {
                let want = buf.len().min(usize::try_from(len.saturating_sub(*at)).unwrap_or(usize::MAX));
                if want == 0 {
                    return Ok(0);
                }
                f.seek(io::SeekFrom::Start(*start + *at))?;
                let n = f.read(&mut buf[..want])?;
                *at += n as u64;
                Ok(n)
            }
        }
    }
}

impl Seek for Raw {
    fn seek(&mut self, to: io::SeekFrom) -> io::Result<u64> {
        match self {
            Raw::File(f) => f.seek(to),
            Raw::Part { len, at, .. } => {
                let next = match to {
                    io::SeekFrom::Start(n) => Some(n),
                    io::SeekFrom::End(d) => len.checked_add_signed(d),
                    io::SeekFrom::Current(d) => at.checked_add_signed(d),
                };
                *at = next.ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "a seek before the start"))?;
                Ok(*at)
            }
        }
    }
}

/// The bytes of the archive at `path`: its file, or the range it is read in place from.
/// A window whose outer file is no longer the one it was found in is dropped, and refused.
fn open_raw(path: &Path) -> io::Result<Raw> {
    Ok(match window_of(path) {
        Some((file, start, len, was)) => {
            let f = File::open(&file)?;
            if which(&f)? != was {
                drop_windows(&file, was);
                return Err(outer_changed());
            }
            Raw::Part { f, file, start, len, at: 0 }
        }
        None => Raw::File(File::open(path).map_err(|e| dropped_or(path, e))?),
    })
}

impl Raw {
    /// How long it is: of the file opened, never of the path, which another program may have
    /// put a new archive at since (a rename in place); that one's ending was then looked for
    /// where the old one's was, and the archive read as "not a zip".
    fn len(&self) -> io::Result<u64> {
        match self {
            Raw::File(f) => Ok(f.metadata()?.len()),
            Raw::Part { len, .. } => Ok(*len),
        }
    }

    /// Where its bytes lie on the disk: `path`'s file (this one opened) or the outer file its
    /// window is in; where they start there; and which file that is now.
    fn whence(&self, path: &Path) -> io::Result<(PathBuf, u64, Which)> {
        Ok(match self {
            Raw::File(f) => (path.to_path_buf(), 0, which(f)?),
            Raw::Part { f, file, start, .. } => (file.clone(), *start, which(f)?),
        })
    }
}

/// The files of a 7z or zip read as one: `x.7z` alone, every part of one split into parts, from
/// its first, `x.7z.001` (or `x.zip.001`), to the last of `.002` … that is there, or a zip split
/// into parts (`spanned`).
struct Joined {
    /// Each part, and where in the whole it starts.
    parts: Vec<(Raw, u64)>,
    /// What stands in for the parts from `tail_at` on: a split zip's list of contents, rewritten.
    tail: Vec<u8>,
    tail_at: u64,
    len: u64,
    at: u64,
}

/// The most a split zip's list of contents may be: it is held in memory, rewritten.
const ZIP_PARTS_LIST_MAX: u64 = 64 << 20;

impl Joined {
    fn open(path: &Path) -> io::Result<Joined> {
        let zipped = zip_parts(&path.to_string_lossy(), |p| Path::new(p).is_file());
        if !zipped.is_empty() {
            let mut all: Vec<PathBuf> = zipped.into_iter().map(PathBuf::from).collect();
            all.push(path.to_path_buf());
            return Joined::spanned(&all);
        }
        let mut paths = vec![path.to_path_buf()];
        if in_parts(path) {
            let first = path.to_string_lossy().into_owned();
            for n in 2..=999 {
                let p = PathBuf::from(part_name(&first, n));
                if !p.is_file() {
                    break;
                }
                paths.push(p);
            }
        }
        let (mut parts, mut len) = (vec![], 0);
        for p in paths {
            let part = open_raw(&p)?;
            let size = part.len()?;
            parts.push((part, len));
            len += size;
        }
        Ok(Joined { parts, tail: vec![], tail_at: len, len, at: 0 })
    }

    /// A zip split into parts (`x.z01` … then `x.zip`, the last), as the one zip the zip
    /// reader takes: the parts joined, and the list of contents (from the last part) rewritten
    /// so that each entry's place counts from the start of the first part and every part
    /// number is 0. A part missing is named; a zip64 one is refused.
    fn spanned(paths: &[PathBuf]) -> io::Result<Joined> {
        let mut j = Joined { parts: vec![], tail: vec![], tail_at: 0, len: 0, at: 0 };
        for p in paths {
            let part = open_raw(p)?;
            let size = part.len()?;
            j.parts.push((part, j.len));
            j.len += size;
        }
        j.tail_at = j.len;
        let bad = |what: &str| io::Error::new(io::ErrorKind::InvalidData, format!("not a zip split into parts: {what}"));
        let last_start = j.parts.last().map_or(0, |p| p.1);
        let back = (j.len - last_start).min(22 + 65_535);
        let mut end = vec![0u8; back as usize];
        j.seek(io::SeekFrom::Start(j.len - back))?;
        j.read_exact(&mut end)?;
        let e = end.windows(4).rposition(|w| w == b"PK\x05\x06").filter(|&e| end.len() - e >= 22).ok_or_else(|| bad("no end record"))?;
        let u16_at = |b: &[u8], i: usize| u16::from_le_bytes([b[i], b[i + 1]]);
        let u32_at = |b: &[u8], i: usize| u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]);
        let record = end[e..].to_vec();
        let (disk, cd_disk, entries, cd_size, cd_off) = (u16_at(&record, 4), u16_at(&record, 6), u16_at(&record, 10), u32_at(&record, 12), u32_at(&record, 16));
        if disk as usize + 1 > paths.len() {
            let name = paths[0].file_name().unwrap_or_default().to_string_lossy().into_owned();
            let missing = format!("{}{:02}", &name[..name.len() - 2], paths.len());
            return Err(io::Error::new(io::ErrorKind::NotFound, crate::t!("archive.zip_part_missing", "name" => missing)));
        }
        if disk as usize + 1 != paths.len() || cd_disk > disk {
            return Err(bad("its parts do not match"));
        }
        if entries == u16::MAX || cd_off == u32::MAX || cd_size == u32::MAX {
            return Err(io::Error::other(crate::t!("archive.zip_parts_zip64")));
        }
        if cd_size as u64 > ZIP_PARTS_LIST_MAX {
            return Err(io::Error::other(crate::t!("archive.header_too_big", "mb" => cd_size >> 20, "max" => ZIP_PARTS_LIST_MAX >> 20)));
        }
        let starts: Vec<u64> = j.parts.iter().map(|p| p.1).collect();
        let start = |d: u16| starts.get(d as usize).copied().ok_or_else(|| bad("a part number past the parts"));
        let cd_at = start(cd_disk)? + cd_off as u64;
        if cd_at + cd_size as u64 > j.len {
            return Err(bad("its list of contents is past the end"));
        }
        let mut cd = vec![0u8; cd_size as usize];
        j.seek(io::SeekFrom::Start(cd_at))?;
        j.read_exact(&mut cd)?;
        let mut i = 0usize;
        for _ in 0..entries {
            if i + 46 > cd.len() || cd[i..i + 4] != *b"PK\x01\x02" {
                return Err(bad("an entry of its list of contents"));
            }
            let (d, off) = (u16_at(&cd, i + 34), u32_at(&cd, i + 42));
            if d == u16::MAX || off == u32::MAX {
                return Err(io::Error::other(crate::t!("archive.zip_parts_zip64")));
            }
            let at = u32::try_from(start(d)? + off as u64).map_err(|_| io::Error::other(crate::t!("archive.zip_parts_zip64")))?;
            cd[i + 34..i + 36].copy_from_slice(&0u16.to_le_bytes());
            cd[i + 42..i + 46].copy_from_slice(&at.to_le_bytes());
            i += 46 + u16_at(&cd, i + 28) as usize + u16_at(&cd, i + 30) as usize + u16_at(&cd, i + 32) as usize;
        }
        let cd_at32 = u32::try_from(cd_at).map_err(|_| io::Error::other(crate::t!("archive.zip_parts_zip64")))?;
        let mut tail = cd;
        let mut rec = record;
        rec[4..8].copy_from_slice(&[0, 0, 0, 0]);
        rec[8..10].copy_from_slice(&entries.to_le_bytes());
        rec[16..20].copy_from_slice(&cd_at32.to_le_bytes());
        tail.extend(rec);
        j.len = cd_at + tail.len() as u64;
        j.tail_at = cd_at;
        j.tail = tail;
        j.at = 0;
        Ok(j)
    }
}

impl Read for Joined {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.at >= self.tail_at {
            let from = usize::try_from(self.at - self.tail_at).unwrap_or(usize::MAX).min(self.tail.len());
            let n = buf.len().min(self.tail.len() - from);
            buf[..n].copy_from_slice(&self.tail[from..from + n]);
            self.at += n as u64;
            return Ok(n);
        }
        let i = self.parts.partition_point(|(_, start)| *start <= self.at).saturating_sub(1);
        let end = self.parts.get(i + 1).map_or(self.tail_at, |(_, s)| *s).min(self.tail_at);
        if self.at >= end || buf.is_empty() {
            return Ok(0);
        }
        let (f, start) = &mut self.parts[i];
        f.seek(io::SeekFrom::Start(self.at - *start))?;
        let want = buf.len().min(usize::try_from(end - self.at).unwrap_or(usize::MAX));
        let n = f.read(&mut buf[..want])?;
        self.at += n as u64;
        Ok(n)
    }
}

impl Seek for Joined {
    fn seek(&mut self, to: io::SeekFrom) -> io::Result<u64> {
        let at = match to {
            io::SeekFrom::Start(n) => Some(n),
            io::SeekFrom::End(d) => self.len.checked_add_signed(d),
            io::SeekFrom::Current(d) => self.at.checked_add_signed(d),
        };
        self.at = at.ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "a seek before the start"))?;
        Ok(self.at)
    }
}

/// `archive` is a container image (`container_image`).
pub fn is_image(archive: &Path) -> bool {
    kind(archive) == Some(Kind::Image)
}

/// `archive` is a comic: a zip of pictures, its pages shown one by one in the desktop app.
pub fn is_comic(path: &Path) -> bool {
    ends_in(path, &OPEN_ONLY[..1]).is_some()
}

/// The pages of a comic: its pictures, in the order of their names (`collate`: 2 before 10).
pub fn pages(comic: &Path) -> io::Result<Vec<String>> {
    Ok(listed(comic, &Work::default())?.pages())
}

/// The messages of a mailbox, from the last look when it has not changed since.
fn messages(mbox: &Path) -> io::Result<Arc<[crate::extract::mail::Listed]>> {
    type Kept = Option<(PathBuf, Stamp, Arc<[crate::extract::mail::Listed]>)>;
    static KEPT: std::sync::Mutex<Kept> = std::sync::Mutex::new(None);
    let st = stamp(mbox)?;
    if let Some((p, s, m)) = KEPT.lock().unwrap().as_ref()
        && p == mbox
        && *s == st
    {
        return Ok(m.clone());
    }
    let m: Arc<[_]> = crate::extract::mail::mailbox(mbox)?.into();
    *KEPT.lock().unwrap() = Some((mbox.to_path_buf(), st, m.clone()));
    Ok(m)
}

/// The file name a message of a mailbox has inside it: its number, date, sender and subject.
fn message_name(i: usize, digits: usize, m: &crate::extract::mail::Listed) -> String {
    let date = Some(m.secs).filter(|s| *s > 0).and_then(|s| crate::clock::utc(s, "%Y-%m-%d"));
    let words: Vec<&str> = [date.as_deref().unwrap_or(""), &m.from, &m.subject]
        .into_iter()
        .filter(|w| !w.trim().is_empty())
        .collect();
    // Controls, the characters no file system takes, and those that turn text around or hide
    // (U+200B–U+200F, U+202A–U+202E, U+2066–U+2069) become `_`; at most 100 bytes, a whole
    // character at the end, so the name stays far below the 255 bytes a file name may have.
    let hidden = |c: char| matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}');
    let mut name = String::new();
    for c in words.join(" - ").chars() {
        let c = if c.is_control() || hidden(c) || "/\\:*?\"<>|".contains(c) { '_' } else { c };
        if name.len() + c.len_utf8() > 100 {
            break;
        }
        name.push(c);
    }
    name = name.trim().trim_end_matches('.').to_string();
    format!("{:0digits$} {name}.eml", i + 1)
}

fn not_archive(path: &Path) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        format!("{} is not an archive Coxswain reads", path.display()),
    )
}

/// A tar, its compression undone as it is read.
pub(crate) fn tar_reader(path: &Path, k: Kind) -> io::Result<tar::Archive<Box<dyn ReadSeek>>> {
    tar_reader_noting(path, k, None, &Work::default()).map(|(t, _)| t)
}

/// A tar, its compression undone as it is read, the places a gzip or zstd can later be
/// unpacked from noted in `note`, and where its entries are in the tar as stored.
fn tar_reader_noting(
    path: &Path,
    k: Kind,
    note: Option<crate::tar_index::Points>,
    work: &Work,
) -> io::Result<(tar::Archive<Box<dyn ReadSeek>>, Spot)> {
    let Kind::Tar(pack) = k else {
        return Err(not_archive(path));
    };
    let r = PaxSized::new(Fwd(unpacked(path, pack, note, work)?));
    let spot = r.spot();
    Ok((tar::Archive::new(Box::new(r)), spot))
}

/// The tar `path` as stored, its compression undone as it is read; the bytes read of it
/// counted in `work`.
pub(crate) fn unpacked(path: &Path, pack: Pack, note: Option<crate::tar_index::Points>, work: &Work) -> io::Result<Box<dyn Read>> {
    // Stop is looked at on every read, so unpacking a large file stops inside it.
    let f = BufReader::new(crate::stop::Reader(work.counted(File::open(path)?)));
    Ok(pack.unpack(f, note))
}

/// The most memory (KiB) an xz or plain lzma stream may ask for to be unpacked: `xz -9` needs
/// 64 MiB, while a crafted header may ask for 4 GiB, grown into as the output comes.
pub(crate) const UNPACK_MEMORY_KB: u32 = 256 << 10;

/// The xz stream `r` (with `multiple`, the streams that follow it too), unpacked as it is
/// read; a block asking for more memory than `UNPACK_MEMORY_KB` is an error that says so.
pub(crate) fn xz<'a, R: Read + 'a>(r: R, multiple: bool) -> Box<dyn Read + 'a> {
    Box::new(MemoryCapped(lzma_rust2::XzReader::new_mem_limit(r, multiple, UNPACK_MEMORY_KB)))
}

/// A reader whose "out of memory" (a stream asking past `UNPACK_MEMORY_KB`) is told in words.
struct MemoryCapped<R>(R);

impl<R: Read> Read for MemoryCapped<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.0.read(buf).map_err(too_much_memory)
    }
}

/// `e`, said in words when it is a stream asking for more memory than it is given.
pub(crate) fn too_much_memory(e: io::Error) -> io::Error {
    if e.kind() != io::ErrorKind::OutOfMemory {
        return e;
    }
    io::Error::new(
        io::ErrorKind::OutOfMemory,
        crate::t!("archive.too_much_memory", "max" => UNPACK_MEMORY_KB >> 10),
    )
}

/// What is unpacked at most after a tar's end, to reach the end of its bzip2 stream.
const TAR_TRAIL: u64 = 16 << 20;

/// The most bytes of a tar's long name or PAX record: the tar crate reads those whole into
/// memory, however large a crafted header says they are.
pub(crate) const TAR_META: u64 = 64 * 1024;

/// A tar as it is read, with the `size` of a PAX record written into the header of the entry
/// it is for (past 8 GiB in base-256, as GNU tar writes it), so the crate's raw reading steps
/// over the data its own reading and other tars do: the listing, previews, F5, the kept index
/// and `rewrite` all see an entry's real size (#982). A GNU sparse file (old GNU type `S`, and
/// the PAX formats 0.0, 0.1 and 1.0) is given as the plain file `tar -x` writes out: its holes
/// as zeros, its real size in the header, the `GNU.sparse` keys gone from its PAX record (its
/// real name its `path`), so every reading, Extract and `rewrite` too, sees that file (#1078).
/// Nothing else is changed. A header it cannot follow (a bad checksum, a sparse map that is
/// not sound, a record past `TAR_META`) ends the changing, and `tar_named_at` refuses what then
/// disagrees. Past a sparse file the places in this stream are not those in the tar as stored:
/// `Spot` gives those.
pub(crate) struct PaxSized<R> {
    inner: R,
    /// Read ahead and given out first: a header, and a PAX record's data after it.
    ahead: Vec<u8>,
    used: usize,
    /// Where this stream is, and where its next header starts, from where it began.
    pos: u64,
    next: u64,
    /// The bytes taken from `inner`.
    taken: u64,
    /// The size a PAX record gives the next entry.
    size: Option<u64>,
    lost: bool,
    /// The last header was a record (a long name, a PAX record) of the entry still to come.
    record: bool,
    /// The sparse file whose data is being given out.
    body: Option<Body>,
    spot: Spot,
}

/// The most pieces of one sparse file's map, kept in memory while it is read (16 bytes each).
const SPARSE_MAX: usize = 1 << 18;

/// A sparse file as it is given out: its pieces of data (where in the file, how long, in the
/// order they are stored), zeros between them.
struct Body {
    map: Vec<(u64, u64)>,
    /// The piece read now, and where in the file this stream is.
    i: usize,
    at: u64,
    real: u64,
    /// What is stored after the last piece, to its 512 bytes.
    pad: u64,
}

/// Where the entry a `PaxSized` gives now is in the tar as stored, and its map when it is a
/// sparse file.
#[derive(Clone, Default)]
pub(crate) struct Spot(std::sync::Arc<std::sync::Mutex<(i128, Option<std::sync::Arc<Sparse>>)>>);

/// A sparse file as stored: its pieces (where in the file, how long), its real size, and where
/// its pieces' data starts in the tar as stored (from where the stream began), one after
/// another.
pub(crate) struct Sparse {
    pub(crate) map: Vec<(u64, u64)>,
    pub(crate) real: u64,
    pub(crate) data: u64,
}

impl Sparse {
    /// The bytes of its pieces, all stored.
    pub(crate) fn stored(&self) -> u64 {
        self.map.iter().map(|p| p.1).sum()
    }
}

impl Spot {
    fn get(&self) -> (i128, bool) {
        let g = self.0.lock().unwrap_or_else(|e| e.into_inner());
        (g.0, g.1.is_some())
    }
    fn set(&self, shift: i128, sparse: Option<Sparse>) {
        *self.0.lock().unwrap_or_else(|e| e.into_inner()) = (shift, sparse.map(std::sync::Arc::new));
    }
    /// The sparse file given now, if it is one.
    pub(crate) fn sparse(&self) -> Option<std::sync::Arc<Sparse>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).1.clone()
    }
    /// The place in the stored tar of `at`, a place of the entry's first header (its long name
    /// or PAX record) in the stream.
    pub(crate) fn at(&self, at: u64) -> u64 {
        (i128::from(at) + self.get().0) as u64
    }
    /// The place in the stored tar of `at`, a place of the entry's data in the stream: `None`
    /// for a sparse file, whose data is not stored as it is read.
    pub(crate) fn data(&self, at: u64) -> Option<u64> {
        let (shift, sparse) = self.get();
        (!sparse).then(|| (i128::from(at) + shift) as u64)
    }
}

/// Whether the pieces of a sparse file's map are as GNU tar writes them and as it and the crate
/// read them alike: in order, apart, inside `real`, each but the last a whole number of blocks
/// (each piece is stored from a block of its own), the last ending at `real` (a hole at the end
/// is a piece of none), and `stored` bytes of data in all.
fn sound_map(map: &[(u64, u64)], real: u64, stored: u64) -> bool {
    let (mut end, mut data) = (0u64, 0u64);
    for &(at, len) in map {
        if at < end || len > 0 && data % 512 != 0 {
            return false;
        }
        let (Some(e), Some(d)) = (at.checked_add(len), data.checked_add(len)) else { return false };
        (end, data) = (e, d);
        if end > real {
            return false;
        }
    }
    end == real && data == stored && real <= i64::MAX as u64
}

/// A line of a PAX record: its key, its value and the whole line.
type PaxLine<'a> = (&'a [u8], &'a [u8], &'a [u8]);

/// A PAX record's lines, read by their lengths (a value may hold a line break). `None` when one
/// is not sound.
fn pax_lines(mut data: &[u8]) -> Option<Vec<PaxLine<'_>>> {
    let mut all = vec![];
    while !data.is_empty() {
        let sp = data.iter().take(21).position(|b| *b == b' ')?;
        let len: usize = std::str::from_utf8(&data[..sp]).ok()?.parse().ok()?;
        let line = data.get(..len).filter(|l| len > sp + 1 && l.ends_with(b"\n"))?;
        let kv = &line[sp + 1..len - 1];
        let eq = kv.iter().position(|b| *b == b'=')?;
        all.push((&kv[..eq], &kv[eq + 1..], line));
        data = &data[len..];
    }
    Some(all)
}

/// A PAX line for `key` and `value`, its length in front.
fn pax_line(key: &[u8], value: &[u8]) -> Vec<u8> {
    let rest = key.len() + value.len() + 3;
    let mut n = rest + 1;
    while n.to_string().len() + rest != n {
        n += 1;
    }
    let mut v = n.to_string().into_bytes();
    v.push(b' ');
    v.extend_from_slice(key);
    v.push(b'=');
    v.extend_from_slice(value);
    v.push(b'\n');
    v
}

/// A number of a sparse map: digits only, as GNU tar reads them.
fn sparse_number(v: &[u8]) -> Option<u64> {
    (!v.is_empty() && v.len() <= 20 && v.iter().all(u8::is_ascii_digit)).then(|| std::str::from_utf8(v).ok()?.parse().ok()).flatten()
}

impl<R: Read> PaxSized<R> {
    pub(crate) fn new(inner: R) -> Self {
        Self {
            inner,
            ahead: vec![],
            used: 0,
            pos: 0,
            next: 0,
            taken: 0,
            size: None,
            lost: false,
            record: false,
            body: None,
            spot: Spot::default(),
        }
    }

    /// Where the entry given now is in the tar as stored.
    pub(crate) fn spot(&self) -> Spot {
        self.spot.clone()
    }

    /// Reads as much of `to` as there is.
    fn fill(&mut self, to: &mut [u8]) -> io::Result<usize> {
        let mut n = 0;
        while n < to.len() {
            match self.inner.read(&mut to[n..]) {
                Ok(0) => break,
                Ok(k) => n += k,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                // What was read is not given back: nothing after it is followed.
                Err(e) => {
                    self.lost = true;
                    return Err(e);
                }
            }
        }
        self.taken += n as u64;
        Ok(n)
    }

    /// The header at `next` read ahead (with a PAX record's data), its size set as the crate
    /// reads it unraw: the first `size` of the PAX record before it, unless that record fails
    /// to parse before it (`tar::Archive::entries`). A sparse file's is changed to the plain
    /// file's.
    fn header(&mut self) -> io::Result<()> {
        let mut h = [0u8; 512];
        let n = self.fill(&mut h)?;
        (self.ahead, self.used) = (h[..n].to_vec(), 0);
        if n < h.len() {
            self.lost = true;
            return Ok(());
        }
        if h.iter().all(|b| *b == 0) {
            self.next += 512;
            return Ok(());
        }
        if !self.record {
            self.spot.set(i128::from(self.taken - 512) - i128::from(self.pos), None);
        }
        self.record = false;
        let Some(mut head) = Self::checked(&h) else {
            self.lost = true;
            return Ok(());
        };
        let (t, known) = (head.entry_type(), head.as_gnu().is_some() || head.as_ustar().is_some());
        let Ok(mut size) = head.entry_size() else {
            self.lost = true;
            return Ok(());
        };
        if t.is_gnu_sparse() {
            // Old GNU: its map in the header, and in blocks after it while it says so. GNU tar
            // ends it at the first empty slot, the crate passes over one: a slot after one, or a
            // block after one, is refused, so both read the same.
            let slots = |all: &[tar::GnuSparseHeader], more: bool, map: &mut Vec<(u64, u64)>| {
                let mut ended = false;
                for s in all {
                    match (s.is_empty(), ended) {
                        (true, _) => ended = true,
                        (false, true) => return false,
                        (false, false) => match s.offset().and_then(|o| Ok((o, s.length()?))) {
                            Ok(p) => map.push(p),
                            Err(_) => return false,
                        },
                    }
                }
                !(ended && more)
            };
            let mut map = vec![];
            let gnu = head
                .as_gnu()
                .filter(|_| self.size.is_none())
                .map(|g| (slots(&g.sparse, g.is_extended(), &mut map), g.is_extended(), g.real_size()));
            let Some((true, mut more, Ok(real))) = gnu else {
                self.lost = true;
                return Ok(());
            };
            let mut map = Some(map);
            let mut blocks = 0;
            while more && let Some(m) = &mut map {
                blocks += 1;
                let mut ext = tar::GnuExtSparseHeader::new();
                let got = self.fill(ext.as_mut_bytes())?;
                self.ahead.extend_from_slice(&ext.as_bytes()[..got]);
                if got < 512 || blocks > SPARSE_MAX / 21 + 1 || !slots(&ext.sparse, ext.is_extended(), m) {
                    map = None;
                    break;
                }
                more = ext.is_extended();
            }
            match map.filter(|m| sound_map(m, real, size)) {
                Some(map) => {
                    let b = head.as_mut_bytes();
                    b[386..495].fill(0);
                    head.set_entry_type(tar::EntryType::Regular);
                    self.sparse(vec![], head, map, real, size);
                }
                None => self.lost = true,
            }
            return Ok(());
        }
        if known && t.is_pax_local_extensions() {
            if size > TAR_META {
                self.lost = true;
                return Ok(());
            }
            let mut data = vec![0; size.next_multiple_of(512) as usize];
            let got = self.fill(&mut data)?;
            self.ahead.extend_from_slice(&data[..got]);
            if got < data.len() {
                self.lost = true;
                return Ok(());
            }
            let data = &data[..size as usize];
            let sparse = match pax_lines(data) {
                Some(lines) => lines.iter().any(|(k, _, _)| k.starts_with(b"GNU.sparse.")),
                None => data.windows(11).any(|w| w == b"GNU.sparse."),
            };
            if sparse {
                let ok = self.pax_sparse(head, data)?;
                self.lost |= !ok;
                return Ok(());
            }
            self.size = None;
            self.record = true;
            for x in tar::PaxExtensions::new(data) {
                let Ok(x) = x else { break };
                if x.key_bytes() == b"size" {
                    self.size = x.value().ok().and_then(|v| v.parse().ok());
                    break;
                }
            }
        } else if t.is_gnu_longname() || t.is_gnu_longlink() || t.is_pax_local_extensions() || t.is_pax_global_extensions() {
            // A record without a tar's magic, and a global one, the crate takes for an entry:
            // the size goes to it, unused.
            if !known || t.is_pax_global_extensions() {
                self.size = None;
            } else {
                self.record = true;
            }
        } else if let Some(s) = self.size.take() {
            if s != size {
                head.set_size(s);
                head.set_cksum();
                self.ahead.copy_from_slice(head.as_bytes());
            }
            size = s;
        }
        match size.checked_next_multiple_of(512).and_then(|s| self.next.checked_add(512 + s)) {
            Some(next) => self.next = next,
            None => self.lost = true,
        }
        Ok(())
    }

    /// The header `h` if its checksum is right.
    fn checked(h: &[u8; 512]) -> Option<tar::Header> {
        let sum = h[..148].iter().chain(&h[156..]).map(|b| u32::from(*b)).sum::<u32>() + 8 * 32;
        let mut head = tar::Header::new_old();
        head.as_mut_bytes().copy_from_slice(h);
        head.cksum().ok().filter(|c| *c == sum).map(|_| head)
    }

    /// A PAX record `data` with `GNU.sparse` keys (its header `rec` and data read ahead), and
    /// the file it is for: read ahead too and given as the plain file. False when they are not
    /// a sparse file as GNU tar writes one: all read so far is given as it is.
    fn pax_sparse(&mut self, mut rec: tar::Header, data: &[u8]) -> io::Result<bool> {
        let Some(lines) = pax_lines(data) else { return Ok(false) };
        let (mut one, mut offsets, mut sizes) = (std::collections::HashMap::new(), vec![], vec![]);
        let mut kept = vec![];
        for (k, v, line) in &lines {
            match *k {
                b"GNU.sparse.offset" if offsets.len() == sizes.len() => offsets.push(sparse_number(v)),
                b"GNU.sparse.numbytes" if offsets.len() == sizes.len() + 1 => sizes.push(sparse_number(v)),
                b"GNU.sparse.offset" | b"GNU.sparse.numbytes" => return Ok(false),
                b"GNU.sparse.size" | b"GNU.sparse.numblocks" | b"GNU.sparse.map" | b"GNU.sparse.name" | b"GNU.sparse.realsize"
                | b"GNU.sparse.major" | b"GNU.sparse.minor" | b"size" | b"path" => {
                    if one.insert(*k, *v).is_some() {
                        return Ok(false);
                    }
                }
                k if k.starts_with(b"GNU.sparse.") => return Ok(false),
                _ => kept.push(*line),
            }
        }
        if offsets.len() != sizes.len() || offsets.len() > SPARSE_MAX {
            return Ok(false);
        }
        let number = |k: &[u8]| one.get(k).map(|v| sparse_number(v));
        // 1.0: its map at the head of its data; 0.1 in one key; 0.0 in pairs of keys.
        let v1 = one.contains_key(&b"GNU.sparse.major"[..]);
        let (real, mut map) = if v1 {
            if one.get(&b"GNU.sparse.major"[..]) != Some(&&b"1"[..])
                || one.get(&b"GNU.sparse.minor"[..]) != Some(&&b"0"[..])
                || ["size", "numblocks", "map"].iter().any(|k| one.contains_key(format!("GNU.sparse.{k}").as_bytes()))
                || !offsets.is_empty()
            {
                return Ok(false);
            }
            let Some(Some(real)) = number(b"GNU.sparse.realsize") else { return Ok(false) };
            (real, None)
        } else {
            let (Some(Some(real)), Some(Some(count))) = (number(b"GNU.sparse.size"), number(b"GNU.sparse.numblocks")) else {
                return Ok(false);
            };
            if one.contains_key(&b"GNU.sparse.realsize"[..]) || one.contains_key(&b"GNU.sparse.minor"[..]) {
                return Ok(false);
            }
            let pairs: Option<Vec<u64>> = match one.get(&b"GNU.sparse.map"[..]) {
                Some(_) if !offsets.is_empty() => return Ok(false),
                Some(&&[]) => Some(vec![]),
                Some(m) => m.split(|b| *b == b',').map(sparse_number).collect(),
                None => offsets.iter().zip(&sizes).flat_map(|(o, s)| [*o, *s]).collect(),
            };
            let Some(pairs) = pairs.filter(|p| p.len() % 2 == 0 && p.len() / 2 == count as usize && count as usize <= SPARSE_MAX) else {
                return Ok(false);
            };
            (real, Some(pairs.chunks(2).map(|p| (p[0], p[1])).collect::<Vec<_>>()))
        };
        // The file's header, a plain file's.
        let mut h = [0u8; 512];
        let got = self.fill(&mut h)?;
        self.ahead.extend_from_slice(&h[..got]);
        let Some(head) = (got == 512).then(|| Self::checked(&h)).flatten() else { return Ok(false) };
        if head.entry_type() != tar::EntryType::Regular || head.as_gnu().is_none() && head.as_ustar().is_none() {
            return Ok(false);
        }
        let stored = match one.get(&b"size"[..]) {
            Some(v) => sparse_number(v),
            None => head.entry_size().ok(),
        };
        let Some(mut stored) = stored else { return Ok(false) };
        if map.is_none() {
            // Lines of digits: how many pieces, then each one's place and length; its blocks
            // count in the stored size.
            let (mut numbers, mut line, mut blocks) = (vec![], vec![], 0u64);
            let mut want = 1usize;
            while numbers.len() < want {
                if (blocks + 1) * 512 > stored {
                    return Ok(false);
                }
                let mut b = [0u8; 512];
                let got = self.fill(&mut b)?;
                self.ahead.extend_from_slice(&b[..got]);
                if got < 512 {
                    return Ok(false);
                }
                blocks += 1;
                for c in b {
                    if numbers.len() == want {
                        break;
                    }
                    if c != b'\n' {
                        line.push(c);
                        if line.len() > 20 {
                            return Ok(false);
                        }
                        continue;
                    }
                    let Some(n) = sparse_number(&line) else { return Ok(false) };
                    line.clear();
                    numbers.push(n);
                    if numbers.len() == 1 {
                        if n > SPARSE_MAX as u64 {
                            return Ok(false);
                        }
                        want = 1 + 2 * n as usize;
                    }
                }
            }
            stored -= blocks * 512;
            map = Some(numbers[1..].chunks(2).map(|p| (p[0], p[1])).collect());
        }
        let Some(map) = map.filter(|m| sound_map(m, real, stored)) else { return Ok(false) };
        // The record without its sparse keys and size, its real name its path, first: read
        // before anything in it the crate cannot read.
        let mut new = match one.get(&b"GNU.sparse.name"[..]).or(one.get(&b"path"[..])) {
            Some(name) => pax_line(b"path", name),
            None => vec![],
        };
        for line in kept {
            new.extend_from_slice(line);
        }
        let len = new.len() as u64;
        new.resize(new.len().next_multiple_of(512), 0);
        rec.set_size(len);
        rec.set_cksum();
        let mut out = rec.as_bytes().to_vec();
        out.extend_from_slice(&new);
        self.sparse(out, head, map, real, stored);
        Ok(true)
    }

    /// The sparse file of `head` given as the plain file: `before` (its record anew), its
    /// header with the real size, and its data from the pieces of `map`.
    fn sparse(&mut self, before: Vec<u8>, mut head: tar::Header, map: Vec<(u64, u64)>, real: u64, stored: u64) {
        let end = (before.len() as u64 + 512).checked_add(real.next_multiple_of(512)).and_then(|n| self.pos.checked_add(n));
        if end.is_none() {
            self.lost = true;
            return;
        }
        head.set_size(real);
        head.set_cksum();
        let shift = self.spot.get().0;
        self.spot.set(shift, Some(Sparse { map: map.clone(), real, data: self.taken }));
        self.ahead = before;
        self.ahead.extend_from_slice(head.as_bytes());
        self.used = 0;
        self.body = Some(Body { map, i: 0, at: 0, real, pad: stored.next_multiple_of(512) - stored });
    }

    /// Up to `most` bytes of the sparse file given now, from where it is: zeros of a hole
    /// (`None`), or so many of a piece's data, read next from `inner`.
    fn piece(&mut self, most: u64) -> io::Result<(u64, bool)> {
        let Some(b) = &mut self.body else { return Ok((0, false)) };
        while b.i < b.map.len() && b.map[b.i].0 + b.map[b.i].1 <= b.at && b.map[b.i].0 <= b.at {
            b.i += 1;
        }
        if b.at >= b.real {
            // The data's padding first, then the plain file's.
            if b.pad > 0 {
                let mut pad = [0u8; 512];
                let want = b.pad as usize;
                b.pad = 0;
                if self.fill(&mut pad[..want])? < want {
                    self.lost = true;
                    return Err(io::ErrorKind::UnexpectedEof.into());
                }
            }
            let Some(b) = &mut self.body else { return Ok((0, false)) };
            return Ok(((b.real.next_multiple_of(512) - b.at).min(most), false));
        }
        Ok(match b.map.get(b.i) {
            Some(&(at, _)) if b.at < at => ((at - b.at).min(most), false),
            Some(&(at, len)) => ((at + len - b.at).min(most), true),
            None => ((b.real - b.at).min(most), false),
        })
    }

    /// `n` bytes of the sparse file given: past its end, the next header is read.
    fn went(&mut self, n: u64) {
        self.pos += n;
        if let Some(b) = &mut self.body {
            b.at += n;
            if b.at == b.real.next_multiple_of(512) && b.pad == 0 {
                self.body = None;
                self.next = self.pos;
            }
        }
    }

    fn body_read(&mut self, to: &mut [u8]) -> io::Result<usize> {
        let (n, data) = self.piece(to.len() as u64)?;
        let n = n as usize;
        if data {
            let got = self.inner.read(&mut to[..n])?;
            if got == 0 {
                self.lost = true;
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            self.taken += got as u64;
            self.went(got as u64);
            return Ok(got);
        }
        // Zeros: nothing read, so Stop is looked at here.
        crate::stop::check()?;
        to[..n].fill(0);
        #[cfg(test)]
        ZEROS.with(|z| z.set(z.get() + n as u64));
        self.went(n as u64);
        Ok(n)
    }
}

impl<R: Read> Read for PaxSized<R> {
    fn read(&mut self, to: &mut [u8]) -> io::Result<usize> {
        if to.is_empty() {
            return Ok(0);
        }
        if self.used == self.ahead.len() {
            if self.body.is_some() {
                let n = self.body_read(to)?;
                // Its end: the next header.
                if n > 0 || self.body.is_some() {
                    return Ok(n);
                }
            }
            if !self.lost && self.pos == self.next {
                self.header()?;
            }
        }
        let n = if self.used < self.ahead.len() {
            let n = to.len().min(self.ahead.len() - self.used);
            to[..n].copy_from_slice(&self.ahead[self.used..self.used + n]);
            self.used += n;
            n
        } else {
            // Never past the next header, which is read ahead first.
            let most = if self.lost { to.len() } else { (self.next - self.pos).min(to.len() as u64) as usize };
            let n = self.inner.read(&mut to[..most])?;
            self.taken += n as u64;
            n
        };
        self.pos += n as u64;
        Ok(n)
    }
}

/// Forward only, as the crate skips an entry's data: what is read ahead first, a sparse file's
/// holes by counting. Gives the place in this stream, which the crate takes for its own.
impl<R: Read + Seek> Seek for PaxSized<R> {
    fn seek(&mut self, to: io::SeekFrom) -> io::Result<u64> {
        let io::SeekFrom::Current(n) = to else {
            return Err(io::ErrorKind::Unsupported.into());
        };
        let mut n = u64::try_from(n).map_err(|_| io::Error::from(io::ErrorKind::Unsupported))?;
        let taken = n.min((self.ahead.len() - self.used) as u64);
        self.used += taken as usize;
        self.pos += taken;
        n -= taken;
        while n > 0 && self.body.is_some() {
            let (k, data) = self.piece(n)?;
            if data {
                self.inner.seek(io::SeekFrom::Current(k as i64))?;
                self.taken += k;
            }
            self.went(k);
            n -= k;
        }
        if n > 0 {
            self.inner.seek(io::SeekFrom::Current(i64::try_from(n).map_err(|_| io::Error::from(io::ErrorKind::Unsupported))?))?;
            self.taken += n;
            self.pos += n;
            // Past a header unread: nothing after it is followed.
            if self.pos > self.next {
                self.lost = true;
            }
        }
        Ok(self.pos)
    }
}

/// A tar stream read through and seekable both, as `tar_reader` gives one.
pub(crate) trait ReadSeek: Read + Seek {}
impl<T: Read + Seek> ReadSeek for T {}

/// A stream that seeks forward by reading, so the crate skips through a `PaxSized` over it
/// (and a sparse file's holes by counting).
pub(crate) struct Fwd<R>(pub(crate) R);

impl<R: Read> Read for Fwd<R> {
    fn read(&mut self, to: &mut [u8]) -> io::Result<usize> {
        self.0.read(to)
    }
}

impl<R: Read> Seek for Fwd<R> {
    fn seek(&mut self, to: io::SeekFrom) -> io::Result<u64> {
        let io::SeekFrom::Current(n) = to else {
            return Err(io::ErrorKind::Unsupported.into());
        };
        let n = u64::try_from(n).map_err(|_| io::Error::from(io::ErrorKind::Unsupported))?;
        if io::copy(&mut (&mut self.0).take(n), &mut io::sink())? < n {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        // Its place is not known; `PaxSized` keeps its own.
        Ok(0)
    }
}

/// The tar `archive` as stored (plain, or packed as `pack`), read from place to place forward:
/// a sparse file's data where it is stored, while a pass over its entries gives them out. A
/// packed one is unpacked once for the pass, not once for each file.
struct Stored<'a> {
    archive: &'a Path,
    pack: Pack,
    /// What is open, and where it is.
    cur: Option<(Box<dyn Read>, u64)>,
}

impl<'a> Stored<'a> {
    fn new(archive: &'a Path, pack: Pack) -> Self {
        Self { archive, pack, cur: None }
    }

    /// The `len` bytes from `at` on, read by `f`, all of them: a short tar is an error, never a
    /// shorter file.
    fn read<T>(&mut self, at: u64, len: u64, f: impl FnOnce(&mut dyn Read) -> io::Result<T>) -> io::Result<T> {
        let (mut r, pos) = match self.cur.take() {
            Some((r, pos)) if pos <= at && self.pack != Pack::None => (r, pos),
            _ => self.open(at)?,
        };
        let skip = at - pos;
        if io::copy(&mut (&mut r).take(skip), &mut io::sink())? != skip {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        let mut w = Whole(r, len);
        let out = f(&mut w)?;
        if w.1 > 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        self.cur = Some((w.0, at + len));
        Ok(out)
    }

    /// The sparse file `s` written into `f` (new, empty, named `name` in `dir`), its holes kept
    /// as holes if the disk has room for it (`sparse_room`), its data read from `at` in the
    /// tar as stored: Extract and a copy out write one the same way.
    fn sparse_into(&mut self, f: &mut File, dir: &Path, name: &str, s: &Sparse, at: u64) -> io::Result<()> {
        let holes = sparse_room(f, dir, name, s)?;
        self.read(at, s.stored(), |r| write_sparse(f, r, s, holes))
    }

    /// The tar from `at` or a place before it: a plain one sought, a packed one unpacked from a
    /// kept place before it, or from its start. Stop is looked at on every read.
    fn open(&self, at: u64) -> io::Result<(Box<dyn Read>, u64)> {
        if self.pack == Pack::None {
            let mut f = File::open(self.archive)?;
            f.seek(io::SeekFrom::Start(at))?;
            return Ok((Box::new(BufReader::new(crate::stop::Reader(f))), at));
        }
        Ok(match crate::tar_index::from(self.archive, self.pack, at)? {
            // An xz's blocks are read without Stop; a gzip's, bzip2's or zstd's with it.
            Some((r, skip)) if self.pack == Pack::Xz => (Box::new(crate::stop::Reader(r)), at - skip),
            Some((r, skip)) => (r, at - skip),
            None => (unpacked(self.archive, self.pack, None, &Work::default())?, 0),
        })
    }
}

/// A reader of `.1` bytes at most that fails when its stream ends before them, so nothing
/// written from it is ever shorter than asked.
struct Whole<R>(R, u64);

impl<R: Read> Read for Whole<R> {
    fn read(&mut self, to: &mut [u8]) -> io::Result<usize> {
        let most = (self.1.min(to.len() as u64)) as usize;
        if most == 0 {
            return Ok(0);
        }
        let n = self.0.read(&mut to[..most])?;
        if n == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        self.1 -= n as u64;
        Ok(n)
    }
}

#[cfg(test)]
thread_local! {
    /// The free space and whether holes are kept, as the disk would say, for a test.
    static ROOM: std::cell::Cell<Option<(u64, bool)>> = const { std::cell::Cell::new(None) };
}

/// Whether the disk keeps holes in `f` (new and empty). On Windows it is marked sparse, which
/// NTFS and ReFS keep; elsewhere it is lengthened by a MiB and must hold none of it. Not asked for
/// a file of a MiB or less, which is counted and written whole. Anything that fails: no holes.
fn holes_kept(f: &File, real: u64) -> bool {
    const PROBE: u64 = 1 << 20;
    if real <= PROBE {
        return false;
    }
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::System::IO::DeviceIoControl;
        const FSCTL_SET_SPARSE: u32 = 0x0009_00C4;
        let mut n = 0u32;
        // SAFETY: an open handle; no buffers (a null input marks the file sparse).
        let ok = unsafe { DeviceIoControl(f.as_raw_handle(), FSCTL_SET_SPARSE, std::ptr::null(), 0, std::ptr::null_mut(), 0, &mut n, std::ptr::null_mut()) };
        ok != 0
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let kept = f.set_len(PROBE).is_ok() && f.metadata().is_ok_and(|m| m.blocks() * 512 < PROBE / 2);
        f.set_len(0).is_ok() && kept
    }
    #[cfg(not(any(unix, windows)))]
    false
}

/// Room on the disk for the sparse file `s`, to be written into `f` (new, empty) in `dir`: its
/// pieces where the disk keeps holes, its whole size where it does not (FAT, exFAT). Refused when
/// it would not fit, or room is not known and its holes would be written, so a small tar that
/// says its file is huge never fills a disk. Whether the holes are kept.
fn sparse_room(f: &File, dir: &Path, name: &str, s: &Sparse) -> io::Result<bool> {
    let (free, holes) = (crate::fs::free_space(dir), holes_kept(f, s.real));
    #[cfg(test)]
    let (free, holes) = ROOM.with(|r| r.get()).map_or((free, holes), |(f, h)| (Some(f), h));
    let need = if holes { s.stored() } else { s.real };
    let short = |free: String| {
        Err(io::Error::new(
            io::ErrorKind::StorageFull,
            crate::t!("archive.sparse_room", "name" => name, "need" => crate::settings::human(need), "free" => free),
        ))
    };
    match free {
        Some(free) if need > free => short(crate::settings::human(free)),
        None if need > s.stored().max(1 << 20) => short("?".into()),
        _ => Ok(holes),
    }
}

/// The sparse file `s` written into `f`: each piece read from `data` (its pieces' data, as
/// stored) and written where it goes. Its holes are sought past where the disk keeps them, so
/// they stay holes; elsewhere they are written as zeros, a MiB at a time, so Stop ends it.
fn write_sparse(f: &mut File, data: &mut dyn Read, s: &Sparse, holes: bool) -> io::Result<()> {
    let zeros = |f: &mut File, mut n: u64| -> io::Result<()> {
        let block = vec![0u8; 1 << 20];
        while n > 0 {
            crate::stop::check()?;
            let k = n.min(block.len() as u64);
            f.write_all(&block[..k as usize])?;
            n -= k;
        }
        Ok(())
    };
    let mut end = 0;
    for &(at, len) in &s.map {
        if holes {
            f.seek(io::SeekFrom::Start(at))?;
        } else {
            zeros(f, at - end)?;
        }
        io::copy(&mut Whole(&mut *data, len), f)?;
        end = at + len;
    }
    if !holes {
        zeros(f, s.real - end)?;
    }
    f.set_len(s.real)
}

/// The header and extended blocks of `s` as GNU tar's own sparse file, for a tar written anew:
/// its owner, mode and time from `h`, its data the pieces' bytes only.
fn gnu_sparse(h: &tar::Header, s: &Sparse) -> io::Result<(tar::Header, Vec<u8>)> {
    let mut g = tar::Header::new_gnu();
    g.set_mode(h.mode()?);
    g.set_uid(h.uid()?);
    g.set_gid(h.gid()?);
    g.set_mtime(h.mtime()?);
    if let Ok(Some(u)) = h.username() {
        g.set_username(u)?;
    }
    if let Ok(Some(u)) = h.groupname() {
        g.set_groupname(u)?;
    }
    g.set_entry_type(tar::EntryType::GNUSparse);
    g.set_size(s.stored());
    // Octal, or past 8 GiB base-256, as GNU tar writes a number.
    let number = |d: &mut [u8], v: u64| {
        if v < 1 << 33 {
            d.copy_from_slice(format!("{v:011o}\0").as_bytes());
        } else {
            d.fill(0);
            d[4..].copy_from_slice(&v.to_be_bytes());
            d[0] = 0x80;
        }
    };
    let b = g.as_mut_bytes();
    for (i, &(at, len)) in s.map.iter().take(4).enumerate() {
        number(&mut b[386 + 24 * i..398 + 24 * i], at);
        number(&mut b[398 + 24 * i..410 + 24 * i], len);
    }
    b[482] = u8::from(s.map.len() > 4);
    number(&mut b[483..495], s.real);
    let rest: Vec<_> = s.map.iter().skip(4).collect();
    let blocks: Vec<_> = rest.chunks(21).collect();
    let mut ext = Vec::with_capacity(blocks.len() * 512);
    for (k, block) in blocks.iter().enumerate() {
        let mut e = [0u8; 512];
        for (i, &&(at, len)) in block.iter().enumerate() {
            number(&mut e[24 * i..24 * i + 12], at);
            number(&mut e[24 * i + 12..24 * i + 24], len);
        }
        e[504] = u8::from(k + 1 < blocks.len());
        ext.extend_from_slice(&e);
    }
    Ok((g, ext))
}

/// Each entry of `entries` with its whole name and link target (GNU long names and PAX paths,
/// read here with `TAR_META` at most), until `f` says enough. Those records are not entries.
/// Each header read is an item made in `work`.
pub(crate) fn tar_named<'a, R: Read>(
    entries: tar::Entries<'a, R>,
    work: &Work,
    mut f: impl FnMut(String, Option<String>, &mut tar::Entry<'a, R>) -> io::Result<bool>,
) -> io::Result<()> {
    tar_named_at(entries, work, |name, link, e, _| f(name, link, e))
}

/// `tar_named`, with where each entry starts in the unpacked tar: its first header, the long
/// name or PAX record before it if it has one (where reading it again can start).
fn tar_named_at<'a, R: Read>(
    entries: tar::Entries<'a, R>,
    work: &Work,
    mut f: impl FnMut(String, Option<String>, &mut tar::Entry<'a, R>, u64) -> io::Result<bool>,
) -> io::Result<()> {
    tar_raw_named_at(entries, work, |n, e, at| f(n.name, n.link, e, at))
}

/// An entry's name and link target as `tar_named` gives them, and the bytes they are written
/// with in the tar, as they are (not `./` trimmed, nor made UTF-8).
struct Named {
    name: String,
    link: Option<String>,
    raw_name: Vec<u8>,
    raw_link: Option<Vec<u8>>,
    /// The name and link target are those of the entry's own header, no record's.
    in_header: bool,
}

/// `tar_named_at`, with the bytes of each name and link target too.
fn tar_raw_named_at<'a, R: Read>(
    entries: tar::Entries<'a, R>,
    work: &Work,
    mut f: impl FnMut(Named, &mut tar::Entry<'a, R>, u64) -> io::Result<bool>,
) -> io::Result<()> {
    let mut start = None;
    let bytes = |b: &[u8]| b.strip_suffix(&[0]).unwrap_or(b).to_vec();
    let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
    // Read as the crate's own reading (`unpack_tar`, Extract) reads them: a GNU long name or
    // link before a PAX one, the first PAX `path` of a record, each taken by the next entry.
    let (mut long, mut link, mut pax_path, mut pax_link) = (None, None, None, None);
    // A PAX `size` is in the header by now (`PaxSized`); one that is not (two sizes, one
    // unreadable), or a sparse file: raw entries apply neither, so this list would not be what
    // Extract and other tars read (#960). Refused, never read past.
    let (mut sizes, mut pax) = (Vec::<Option<u64>>::new(), false);
    let unsafe_tar = || io::Error::new(io::ErrorKind::InvalidData, crate::t!("err.tar_unsafe"));
    for e in entries.raw(true) {
        let mut e = e?;
        work.made(1);
        let at = *start.get_or_insert(e.raw_header_position());
        let t = e.header().entry_type();
        // A record without a tar's magic is an entry to the crate, not a record.
        let known = e.header().as_gnu().is_some() || e.header().as_ustar().is_some();
        let global = t.is_pax_global_extensions();
        if global || known && (t.is_gnu_longname() || t.is_gnu_longlink() || t.is_pax_local_extensions()) {
            // What is pending goes to a global record, which the crate takes for an entry.
            if global && sizes.iter().any(|s| *s != Some(e.size())) {
                return Err(unsafe_tar());
            }
            if e.size() > TAR_META {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "a name in this tar is too long",
                ));
            }
            let mut buf = vec![];
            e.read_to_end(&mut buf)?;
            // Given twice for one entry: the crate fails, so is refused here too.
            let once = |had: bool| if had { Err(unsafe_tar()) } else { Ok(()) };
            if t.is_gnu_longname() {
                once(long.is_some())?;
                long = Some(bytes(&buf));
            } else if t.is_gnu_longlink() {
                once(link.is_some())?;
                link = Some(bytes(&buf));
            } else {
                // Records the crate cannot read (a value with a line break, as an ACL) are
                // passed over by it too; every `size` is looked at, as it takes the first.
                for x in tar::PaxExtensions::new(&buf).filter_map(Result::ok) {
                    match x.key_bytes() {
                        b"size" if global => return Err(unsafe_tar()),
                        b"size" => sizes.push(x.value().ok().and_then(|v| v.parse().ok())),
                        k if k.starts_with(b"GNU.sparse.") => return Err(unsafe_tar()),
                        _ if global => {}
                        b"path" => drop(pax_path.get_or_insert_with(|| bytes(x.value_bytes()))),
                        b"linkpath" => drop(pax_link.get_or_insert_with(|| bytes(x.value_bytes()))),
                        _ => {}
                    }
                }
                if global {
                    (long, link, pax_path, pax_link, pax) = (None, None, None, None, false);
                    sizes.clear();
                    start = None;
                } else {
                    once(pax)?;
                    pax = true;
                }
            }
            continue;
        }
        if t.is_gnu_sparse() || sizes.iter().any(|s| *s != Some(e.size())) {
            return Err(unsafe_tar());
        }
        let mut in_header = true;
        let (name, raw_name) = match long.take().or(pax_path.take()) {
            Some(n) => {
                in_header = false;
                (text(&n), n)
            }
            None => (e.path()?.to_string_lossy().into_owned(), e.path_bytes().into_owned()),
        };
        let (link, raw_link) = match link.take().or(pax_link.take()) {
            Some(l) => {
                in_header = false;
                (Some(text(&l)), Some(l))
            }
            None => (e.link_name()?.map(|l| l.to_string_lossy().into_owned()), e.link_name_bytes().map(|l| l.into_owned())),
        };
        (pax_path, pax_link, pax) = (None, None, false);
        sizes.clear();
        start = None;
        let name = name.trim_start_matches("./").trim_end_matches('/').to_string();
        if !f(Named { name, link, raw_name, raw_link, in_header }, &mut e, at)? {
            break;
        }
    }
    Ok(())
}

/// A new file at `path` for an archive being written, never one that is there: a link put
/// in its place (by someone else, in a shared folder) is removed, not written through.
/// `old`, the archive that is there and that it replaces: for this user alone while it is written
/// (it gets the old one's owner, group and permissions when it is whole, `fs::over_as_it_was`).
fn create_fresh(path: &Path, old: Option<&PathBuf>) -> io::Result<File> {
    let _ = std::fs::remove_file(path);
    let mut new = std::fs::OpenOptions::new();
    new.write(true).create_new(true);
    #[cfg(unix)]
    if old.is_some() {
        std::os::unix::fs::OpenOptionsExt::mode(&mut new, 0o600);
    }
    let f = new.open(path)?;
    if let Some(old) = old {
        #[cfg(unix)]
        let _ = (old, crate::fs::without_inherited(&f));
        #[cfg(windows)]
        crate::pinned::close_for(old, path);
    }
    Ok(f)
}

/// Where a tar written anew goes: compressed as `pack` says on its way into the file, never
/// written plain on the disk first (a 1 GB `.tar.zst` that unpacks to 20 GB took a 20 GB
/// passing file beside it, #1821). zstd has no compressor that is written to: it reads the tar
/// through a pipe, on a thread of its own, joined before the file is used or removed.
enum Packer {
    Plain(io::BufWriter<File>),
    Gz(flate2::write::GzEncoder<io::BufWriter<File>>),
    Bz2(bzip2::write::BzEncoder<io::BufWriter<File>>),
    Xz(lzma_rust2::XzWriter<io::BufWriter<File>>),
    Zst(ZstPipe),
}

/// The tar's way into the zstd compressor, and the thread that compresses it into the file.
struct ZstPipe {
    w: Option<io::BufWriter<io::PipeWriter>>,
    job: Option<std::thread::JoinHandle<io::Result<()>>>,
}

impl ZstPipe {
    /// The end of the tar: the compressor reads to it and stops; its error, if any, before
    /// one of the pipe's.
    fn end(&mut self) -> io::Result<()> {
        let flushed = self.w.take().map_or(Ok(()), |mut w| w.flush());
        let done = self.job.take().map_or(Ok(()), |j| j.join().unwrap_or_else(|_| Err(io::Error::other("zstd compression failed"))));
        done.and(flushed)
    }

    /// `buf` into the pipe. A compressor that ended (failed) closes it: its own error is said,
    /// not the broken pipe.
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let w = self.w.as_mut().ok_or_else(|| io::Error::from(io::ErrorKind::BrokenPipe))?;
        w.write(buf).map_err(|e| self.end().err().unwrap_or(e))
    }
}

impl Drop for ZstPipe {
    /// Failed half way: the compressor is let finish before its file is removed (Windows
    /// removes no file that is open).
    fn drop(&mut self) {
        let _ = self.end();
    }
}

impl Packer {
    fn new(to: File, pack: Pack) -> io::Result<Packer> {
        let out = io::BufWriter::new(to);
        Ok(match pack {
            Pack::None => Packer::Plain(out),
            Pack::Gz => Packer::Gz(flate2::write::GzEncoder::new(out, flate2::Compression::default())),
            Pack::Bz2 => Packer::Bz2(bzip2::write::BzEncoder::new(out, bzip2::Compression::default())),
            Pack::Xz => Packer::Xz(lzma_rust2::XzWriter::new(out, lzma_rust2::XzOptions::with_preset(6)).map_err(io::Error::other)?),
            Pack::Zst => {
                let (r, w) = io::pipe()?;
                let job = std::thread::Builder::new().name("tar-zstd".into()).spawn(move || {
                    let (mut r, mut w) = (Keep::new(BufReader::new(r)), Keep::new(out));
                    zstd_into(&mut r, &mut w)?;
                    w.inner.flush()
                })?;
                Packer::Zst(ZstPipe { w: Some(io::BufWriter::with_capacity(256 << 10, w)), job: Some(job) })
            }
        })
    }

    /// The rest written and the file flushed; the first error of all, the compressor's too.
    fn finish(self) -> io::Result<()> {
        match self {
            Packer::Plain(mut w) => w.flush(),
            Packer::Gz(w) => w.finish()?.flush(),
            Packer::Bz2(w) => w.finish()?.flush(),
            Packer::Xz(w) => w.finish().map_err(io::Error::other)?.flush(),
            Packer::Zst(mut p) => p.end(),
        }
    }
}

impl Write for Packer {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        // Stop is looked at as the tar is written, as it was when the plain one was compressed.
        crate::stop::check()?;
        match self {
            Packer::Plain(w) => w.write(buf),
            Packer::Gz(w) => w.write(buf),
            Packer::Bz2(w) => w.write(buf),
            Packer::Xz(w) => w.write(buf),
            Packer::Zst(p) => p.write(buf),
        }
    }
    fn flush(&mut self) -> io::Result<()> {
        match self {
            Packer::Plain(w) => w.flush(),
            Packer::Gz(w) => w.flush(),
            Packer::Bz2(w) => w.flush(),
            Packer::Xz(w) => w.flush(),
            Packer::Zst(p) => p.w.as_mut().map_or(Ok(()), |w| w.flush()),
        }
    }
}

/// zstd-compress `r` into `w`. ruzstd unwraps its reads and writes, so both go through
/// `Keep`, which stores the first error and lets the compressor run out; that error, or a
/// panic of the compressor's own, comes back here as an `Err`.
fn zstd_into<R: Read, W: Write>(r: &mut Keep<R>, w: &mut Keep<W>) -> io::Result<()> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        ruzstd::encoding::compress(
            &mut *r,
            &mut *w,
            ruzstd::encoding::CompressionLevel::Fastest,
        )
    }))
    .map_err(|_| io::Error::other("zstd compression failed"))?;
    match r.err.take().or(w.err.take()) {
        Some(e) => Err(e),
        None => Ok(()),
    }
}

/// A reader or writer that never fails: the first error is kept in `err`, and from then on
/// reads give the end and writes take everything.
struct Keep<T> {
    inner: T,
    err: Option<io::Error>,
}

impl<T> Keep<T> {
    fn new(inner: T) -> Self {
        Keep { inner, err: None }
    }
}

impl<T: Read> Read for Keep<T> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        while self.err.is_none() {
            match self.inner.read(buf) {
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => self.err = Some(e),
                r => return r,
            }
        }
        Ok(0)
    }
}

impl<T: Write> Write for Keep<T> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        while self.err.is_none() {
            match self.inner.write(buf) {
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => self.err = Some(e),
                r => return r,
            }
        }
        Ok(buf.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        if self.err.is_none()
            && let Err(e) = self.inner.flush()
        {
            self.err = Some(e);
        }
        Ok(())
    }
}

/// Passwords given for locked archives while the app runs: in memory only, never written, and
/// gone when the app ends. A 7z whose names are locked needs one even to be looked into.
static PASSWORDS: std::sync::Mutex<Vec<(PathBuf, String)>> = std::sync::Mutex::new(Vec::new());

/// Remember `password` for `archive` until the app ends (or `forget`).
pub fn remember(archive: &Path, password: &str) {
    let mut all = PASSWORDS.lock().unwrap();
    all.retain(|(a, _)| a != archive);
    all.push((archive.to_path_buf(), password.to_string()));
    drop(all);
    uncache(archive);
}

/// Whether a password was given for `archive` in this run: one that still fails was wrong.
pub fn has_password(archive: &Path) -> bool {
    password_for(archive, None).is_some()
}

/// Forget the password given for `archive`.
pub fn forget(archive: &Path) {
    let mut all = PASSWORDS.lock().unwrap();
    all.retain(|(a, _)| a != archive);
    // Its 7z keys go too, unless another archive was opened with the same password.
    SEVEN_KEYS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .retain(|(t, _)| all.iter().any(|(_, p)| p == t));
    drop(all);
    uncache(archive);
}

/// The 7z passwords last used, each as one `sevenz_rust2::Password`, newest last. One keeps the
/// keys made from it (2^19 rounds of SHA-256, 10 to 60 ms, more on a slow machine) for all its
/// clones; a new one makes them again, so each file read out of a locked 7z would. In memory
/// only, like `PASSWORDS`, and dropped with it (`forget`).
static SEVEN_KEYS: std::sync::Mutex<Vec<(String, sevenz_rust2::Password)>> =
    std::sync::Mutex::new(Vec::new());
const SEVEN_KEYS_KEPT: usize = 16;
/// Each password text a `sevenz_rust2::Password` was made for, so a test counts them.
#[cfg(test)]
static SEVEN_KEYS_MADE: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

/// The `sevenz_rust2::Password` for `password` (none: an empty one), made once while it is kept.
fn seven_password(password: Option<&str>) -> sevenz_rust2::Password {
    let Some(text) = password else {
        return sevenz_rust2::Password::empty();
    };
    let mut kept = SEVEN_KEYS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(i) = kept.iter().position(|(t, _)| t == text) {
        let one = kept.remove(i);
        let pw = one.1.clone();
        kept.push(one);
        return pw;
    }
    #[cfg(test)]
    SEVEN_KEYS_MADE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).push(text.to_string());
    let pw = sevenz_rust2::Password::from(text);
    if kept.len() >= SEVEN_KEYS_KEPT {
        kept.remove(0);
    }
    kept.push((text.to_string(), pw.clone()));
    pw
}

/// The password to use: the one that opened `archive` before (kept only once it did), else
/// the one given, which may be another archive's when a copy goes from one into another.
fn password_for(archive: &Path, given: Option<&str>) -> Option<String> {
    PASSWORDS
        .lock()
        .unwrap()
        .iter()
        .find(|(a, _)| a == archive)
        .map(|(_, p)| p.clone())
        .or_else(|| given.map(String::from))
}

/// The entries of the archives last looked into, newest last, with their size and modified
/// time: browsing an archive lists it once per folder, and a compressed tar is read in full
/// each time. A few, so the preview of another archive does not push out the one browsed.
static LAST: std::sync::Mutex<Vec<Looked>> = std::sync::Mutex::new(Vec::new());
/// The archive, how it was, its entries, and the token its panels' holds share (`hold`).
type Looked = (PathBuf, Stamp, Arc<Items>, Arc<()>);
const LAST_KEPT: usize = 4;
/// The most the lists kept take together (`Items::bytes`), the newest always kept.
const LAST_BYTES: usize = if cfg!(test) { 4 << 20 } else { 128 << 20 };

/// A file's size, its modified time, and a hash of which file it is (device and inode; on
/// Windows volume and file ID).
type Stamp = (u64, Option<std::time::SystemTime>, u64);

/// A file's `Stamp`; for an archive split into parts, of all its parts together, so a part
/// changed, added or taken away is noticed. Another file put in its place with the same size and
/// modified time (a copy that keeps the time) is another inode or file ID where the file system
/// tells files apart: not taken for it. shortcut: one written over in place with its old size and
/// time is still taken for itself (the change time would tell, but moves by itself on UFS and with
/// a tag or a chmod, listing again for nothing); add it if such copies matter.
fn stamp(path: &Path) -> io::Result<Stamp> {
    use std::hash::{Hash, Hasher};
    let m = std::fs::metadata(path).map_err(|e| dropped_or(path, e))?;
    let (mut len, mut time) = (m.len(), m.modified().ok());
    let mut ids = std::hash::DefaultHasher::new();
    id_of(path, &m).hash(&mut ids);
    let name = path.to_string_lossy();
    let mut others = zip_parts(&name, |p| Path::new(p).is_file());
    if in_parts(path) {
        others.extend((2..=999).map(|n| part_name(&name, n)).take_while(|p| Path::new(p).is_file()));
    }
    if matches!(ending_kind(path), Some(Kind::Ro(crate::archive_ro::Format::Cab))) {
        others.extend(crate::archive_cab::other_parts(path).into_iter().map(|p| p.to_string_lossy().into_owned()));
    }
    for p in others {
        let m = std::fs::metadata(&p)?;
        len = len.wrapping_add(m.len()).wrapping_add(1);
        time = time.max(m.modified().ok());
        id_of(Path::new(&p), &m).hash(&mut ids);
    }
    Ok((len, time, ids.finish()))
}

/// Which file `path` is, `m` its metadata: device and inode; on Windows volume and file ID, from
/// a handle opened to read attributes only (which another program's sharing does not refuse); a
/// pipe named `x.zip` is never opened. (0, 0) when not known.
fn id_of(path: &Path, m: &std::fs::Metadata) -> (u64, u128) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let _ = path;
        (m.dev(), u128::from(m.ino()))
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        if !m.is_file() {
            return (0, 0);
        }
        // FILE_READ_ATTRIBUTES.
        std::fs::OpenOptions::new().access_mode(0x80).open(path).and_then(|f| crate::pinned::stat_of(&f)).map(|s| (s.id.dev, s.id.ino)).unwrap_or_default()
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (path, m);
        (0, 0)
    }
}

fn uncache(archive: &Path) {
    LAST.lock().unwrap().retain(|(p, ..)| p != archive);
    TWICE.lock().unwrap_or_else(|e| e.into_inner()).retain(|(p, ..)| p != archive);
}

/// The names given twice (a file, a link or a device; not a folder) by the archives last
/// listed whole, as `listed_twice` asks of them: kept far longer than their lists (`LAST_KEPT`),
/// being small, so a one-file read of an archive listed in this run does not list it again.
/// Known by its `Stamp`, as `LAST` is.
static TWICE: std::sync::Mutex<Vec<Twice>> = std::sync::Mutex::new(Vec::new());
/// The archive, how it was, its names given twice, and the bytes they take (`twice_bytes`).
type Twice = (PathBuf, Stamp, Arc<[String]>, usize);
const TWICE_KEPT: usize = 1024;
/// The most bytes kept for one archive: past it, nothing (it is listed again when asked), so
/// an archive of millions of short names given twice does not fill memory.
const TWICE_BYTES: usize = 1 << 20;
/// The most bytes kept for all archives together; the oldest go first.
const TWICE_ALL: usize = 8 << 20;

/// About the bytes `names` of `archive` take kept: each name's own, its `String`, and what the
/// allocator adds to it (its header, a 32-byte least).
fn twice_bytes(archive: &Path, names: &[&str]) -> usize {
    archive.as_os_str().len() + names.iter().map(|n| n.len().max(24) + 8 + std::mem::size_of::<String>()).sum::<usize>()
}

/// The names given twice of `archive` into `kept`, unless they take more than `TWICE_BYTES`; the
/// oldest go past `TWICE_KEPT` archives or `TWICE_ALL` bytes. What was kept of `archive` goes.
fn twice_into(kept: &mut Vec<Twice>, archive: &Path, stamp: Stamp, names: &[&str]) {
    kept.retain(|(p, ..)| p != archive);
    let bytes = twice_bytes(archive, names);
    if bytes > TWICE_BYTES {
        return;
    }
    let mut all = kept.iter().map(|t| t.3).sum::<usize>() + bytes;
    while !kept.is_empty() && (kept.len() >= TWICE_KEPT || all > TWICE_ALL) {
        all -= kept.remove(0).3;
    }
    kept.push((archive.to_path_buf(), stamp, names.iter().map(|n| n.to_string()).collect(), bytes));
}

/// Whether a 7z's contents are locked: any of its blocks is AES-encrypted.
fn seven_locked(a: &sevenz_rust2::Archive) -> bool {
    a.blocks.iter().any(|b| {
        b.coders
            .iter()
            .any(|c| c.encoder_method_id() == sevenz_rust2::EncoderMethod::ID_AES256_SHA256)
    })
}

/// A 7z entry being read out, noting whether the reading failed: with no password, or a wrong
/// one, that is how a locked entry fails, as an error in what it reads rather than a word.
/// An entry that ends before its `left` bytes failed too: sevenz checks the checksum only at
/// the end, and a wrong key can make the stream end at once (LZMA2's end byte, about 1 in 256).
struct Noting<'a> {
    from: &'a mut dyn Read,
    left: u64,
    failed: bool,
}

impl Read for Noting<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let r = match self.from.read(buf) {
            Ok(0) if !buf.is_empty() && self.left > 0 => Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "the entry ends early",
            )),
            r => r,
        };
        match &r {
            Ok(n) => self.left = self.left.saturating_sub(*n as u64),
            Err(_) => self.failed = true,
        }
        r
    }
}

/// The error of copying an entry: `LOCKED` when a locked entry could not be read.
fn copy_error(err: io::Error, noting: &Noting, locked: bool) -> io::Error {
    if locked && noting.failed {
        self::locked()
    } else {
        err
    }
}

/// Why the 7z split into parts whose first part is `path` does not open: a part is missing
/// (`archive.part_missing`, naming it). `None` for any other file, and one with all its parts.
pub fn missing_part(path: &Path) -> Option<String> {
    if !in_parts(path) {
        return None;
    }
    part_missing(&mut Joined::open(path).ok()?, path).ok().flatten()
}

/// `missing_part` on the parts opened: read from their start, left there.
fn part_missing(file: &mut Joined, path: &Path) -> io::Result<Option<String>> {
    if !in_parts(path) {
        return Ok(None);
    }
    // Parts that stop short of its list of contents: one is missing.
    let mut start = [0u8; 32];
    let mut why = None;
    if file.read(&mut start)? == 32 && start[..6] == *b"7z\xBC\xAF\x27\x1C" {
        let at = u64::from_le_bytes(start[12..20].try_into().unwrap());
        let len = u64::from_le_bytes(start[20..28].try_into().unwrap());
        if 32u64.saturating_add(at).saturating_add(len) > file.len {
            let first = path.file_name().unwrap_or_default().to_string_lossy();
            let missing = part_name(&first, file.parts.len() as u32 + 1);
            why = Some(crate::t!("archive.part_missing", "name" => missing));
        }
    }
    file.seek(io::SeekFrom::Start(0))?;
    Ok(why)
}

/// A 7z, opened with `password` (none: an empty one).
fn seven(path: &Path, password: Option<&str>) -> io::Result<sevenz_rust2::ArchiveReader<Joined>> {
    let pw = seven_password(password);
    let mut file = Joined::open(path)?;
    if let Some(why) = part_missing(&mut file, path)? {
        return Err(io::Error::new(io::ErrorKind::NotFound, why));
    }
    let size = seven_header_size(&mut file)?;
    if size > SEVEN_HEADER_MAX {
        return Err(io::Error::other(
            crate::t!("archive.header_too_big", "mb" => size >> 20, "max" => SEVEN_HEADER_MAX >> 20),
        ));
    }
    file.seek(io::SeekFrom::Start(0))?;
    let mut r = sevenz_rust2::ArchiveReader::new(file, pw).map_err(seven_error)?;
    // One thread: with more, the crate unpacks each LZMA2 run between two resets whole into
    // memory, and a few hundred kilobytes of one can unpack to gigabytes.
    r.set_thread_count(1);
    Ok(r)
}

/// The most a 7z's packed list of contents may unpack to: it is unpacked whole, into memory,
/// before anything is read, so a few bytes that unpack to gigabytes would take as much.
/// The crate also makes room for every file the list names before reading them, over a
/// hundred bytes each, however few bytes the list gives each. 64 MB lets a real one name about
/// 900,000 files (a collection of Go games in one 7z names 891,188 in 61 MB, and takes about
/// 600 MB of memory to list).
const SEVEN_HEADER_MAX: u64 = 64 << 20;

/// What a 7z's packed list of contents (its encoded header) says it unpacks to, the largest of
/// its streams; 0 when it is not packed. Read from the archive's own bytes, before opening it.
fn seven_header_size(file: &mut (impl Read + Seek)) -> io::Result<u64> {
    let bad = || io::Error::new(io::ErrorKind::InvalidData, "a broken 7z header");
    let mut start = [0u8; 32];
    if file.read(&mut start)? < 32 || start[..6] != *b"7z\xBC\xAF\x27\x1C" {
        return Ok(0);
    }
    let at = u64::from_le_bytes(start[12..20].try_into().unwrap());
    let len = u64::from_le_bytes(start[20..28].try_into().unwrap());
    // No list of contents: an empty 7z only as 7-Zip writes one (when its last entry is
    // deleted): at offset 0, with no checksum of its own, the start header's checksum that of
    // those 20 zero bytes. Any other is refused. An all-zero start header (checksum 0 too) above
    // all: the crate would then look for a list of contents near the file's end, unpacked
    // whatever its size, which this check never sees.
    if len == 0 {
        let crc = u32::from_le_bytes(start[8..12].try_into().unwrap());
        return if start[12..32] == [0; 20] && crc == 0x0FD5_9B8D { Ok(0) } else { Err(bad()) };
    }
    file.seek(io::SeekFrom::Start(32u64.saturating_add(at)))?;
    // The streams of a packed header take a few dozen bytes.
    let mut head = vec![];
    file.take(len.min(1 << 16)).read_to_end(&mut head)?;
    let r = &mut head.as_slice();
    fn byte(r: &mut &[u8]) -> io::Result<u8> {
        let (&b, rest) = r.split_first().ok_or(io::ErrorKind::UnexpectedEof)?;
        *r = rest;
        Ok(b)
    }
    fn skip(r: &mut &[u8], n: u64) -> io::Result<()> {
        *r = r
            .get(usize::try_from(n).map_err(|_| io::ErrorKind::UnexpectedEof)?..)
            .ok_or(io::ErrorKind::UnexpectedEof)?;
        Ok(())
    }
    // 7-Zip's numbers: the first byte's leading ones say how many bytes follow.
    fn number(r: &mut &[u8]) -> io::Result<u64> {
        let first = byte(r)? as u64;
        let mut value = 0;
        for i in 0..8 {
            let mask = 0x80 >> i;
            if first & mask == 0 {
                return Ok(value | (first & (mask - 1)) << (8 * i));
            }
            value |= (byte(r)? as u64) << (8 * i);
        }
        Ok(value)
    }
    // Every count below is of things that take a byte or more, so a false one ends at the
    // header's end.
    if byte(r)? != 0x17 {
        return Ok(0);
    }
    let mut id = byte(r)?;
    if id == 0x06 {
        // Where the packed streams are, their sizes and checksums.
        number(r)?;
        let n = number(r)?;
        loop {
            match byte(r)? {
                0x00 => break,
                0x09 => (0..n).try_for_each(|_| number(r).map(drop))?,
                0x0A => {
                    let defined = if byte(r)? != 0 {
                        n
                    } else {
                        let bits = &r[..r.len().min(n.div_ceil(8) as usize)];
                        skip(r, n.div_ceil(8))?;
                        bits.iter().map(|b| b.count_ones() as u64).sum()
                    };
                    skip(r, defined.saturating_mul(4))?;
                }
                _ => return Err(bad()),
            }
        }
        id = byte(r)?;
    }
    // The blocks, the coders of each and how they are chained, then the size of each stream.
    if id != 0x07 || byte(r)? != 0x0B {
        return Err(bad());
    }
    let blocks = number(r)?;
    if byte(r)? != 0 {
        return Err(bad());
    }
    let mut outs = 0u64;
    for _ in 0..blocks {
        let (mut ins, mut out) = (0u64, 0u64);
        for _ in 0..number(r)? {
            let bits = byte(r)?;
            skip(r, (bits & 0xF) as u64)?;
            let (i, o) = if bits & 0x10 != 0 {
                (number(r)?, number(r)?)
            } else {
                (1, 1)
            };
            (ins, out) = (ins.saturating_add(i), out.saturating_add(o));
            if bits & 0x20 != 0 {
                let props = number(r)?;
                skip(r, props)?;
            }
        }
        let binds = out.saturating_sub(1);
        (0..binds.saturating_mul(2)).try_for_each(|_| number(r).map(drop))?;
        let packed = ins.saturating_sub(binds);
        if packed > 1 {
            (0..packed).try_for_each(|_| number(r).map(drop))?;
        }
        outs = outs.saturating_add(out);
    }
    if byte(r)? != 0x0C {
        return Err(bad());
    }
    (0..outs).try_fold(0, |most, _| Ok(number(r)?.max(most)))
}

/// A 7z's error, a missing or wrong password said as `LOCKED`.
fn seven_error(e: sevenz_rust2::Error) -> io::Error {
    match e {
        sevenz_rust2::Error::PasswordRequired | sevenz_rust2::Error::MaybeBadPassword(_) => {
            locked()
        }
        e => io::Error::other(e),
    }
}

/// The first `max` entries, and whether there were more.
pub fn list(path: &Path, max: usize) -> io::Result<(Vec<ArchiveEntry>, bool)> {
    // Not looked into yet: only as far as is shown (a big compressed tar is not unpacked to
    // its end for a preview's first rows).
    // Read to its end within that, it is kept as `items` keeps it.
    let st = stamp(path)?;
    // A disk image is listed once, whole, by 7-Zip, and kept: the preview, Enter and F5 use it.
    // So is a container image, its layers merged.
    let disk = matches!(kind(path), Some(Kind::Disk | Kind::Image));
    let (all, more) = match cached(path, st) {
        _ if disk => {
            let all = items(path)?;
            let more = all.len() > max || crate::disk_image::was_cut(path);
            (all, more)
        }
        Some(all) => {
            let more = all.len() > max;
            (all, more)
        }
        None => {
            let raw = read_raw_items(
                path,
                password_for(path, None).as_deref(),
                max.saturating_add(1),
                &Work::default(),
            )?;
            let more = raw.seen > max;
            let all = Arc::new(raw.done());
            if !more {
                keep_items(path, st, all.clone());
            }
            (all, more)
        }
    };
    Ok((
        all.iter()
            .take(max)
            .map(|it| ArchiveEntry {
                name: it.name.to_string(),
                size: it.size,
                is_dir: it.dir,
                modified: it.modified,
            })
            .collect(),
        more,
    ))
}

/// Extract into a new folder named after the archive inside `dest_dir`. Returns that folder.
pub fn extract(path: &Path, dest_dir: &Path) -> io::Result<PathBuf> {
    extract_locked(path, dest_dir, None)
}

/// The folder `extract` makes for `path` in `dest_dir`: the archive's name without its ending, or
/// the first free `name (2)` when that is taken.
fn extract_target(path: &Path, dest_dir: &Path) -> PathBuf {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let lower = name.to_lowercase();
    let stem_len = ENDINGS
        .iter()
        .map(|(e, _)| *e)
        .find(|e| lower.ends_with(e))
        .map_or_else(
            || name.rfind('.').unwrap_or(name.len()),
            |e| name.len() - e.len(),
        );
    // An OCI layout's `index.json` comes out under its folder's name.
    let base = match path.parent().and_then(Path::file_name) {
        Some(d) if crate::container_image::layout_index(path) => d.to_string_lossy().into_owned(),
        _ => name[..stem_len].to_string(),
    };
    // A name taken (`twice` beside `twice.zip`, from `twice.tar` extracted before): the first
    // free one, `twice (2)`, as a copy beside its source is named (#1269).
    // An archive named only by its ending (`.zip`) keeps its plain place, refused when taken.
    if base.is_empty() {
        return dest_dir.join(base);
    }
    (1..)
        .map(|n| dest_dir.join(if n == 1 { base.clone() } else { format!("{base} ({n})") }))
        .find(|p| std::fs::symlink_metadata(p).is_err())
        .expect("a free name")
}

#[cfg(test)]
thread_local! {
    /// A test's other program, called once as an extract starts, with the first name free then.
    pub(crate) static STARTS: std::cell::Cell<Option<fn(&Path)>> = const { std::cell::Cell::new(None) };
    /// A test's crash: the next extract panics once everything is out, before it has its name.
    static ENDS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// `extract`, with the password of a locked archive. Stopped half way, the folder keeps what
/// came out so far; the file it was on is removed.
pub fn extract_locked(path: &Path, dest_dir: &Path, password: Option<&str>) -> io::Result<PathBuf> {
    extract_locked_noting(path, dest_dir, password, &mut None)
}

/// `extract_locked`; `made`: the folder it made and left, stopped half way too, for undo.
pub(crate) fn extract_locked_noting(path: &Path, dest_dir: &Path, password: Option<&str>, made: &mut Option<PathBuf>) -> io::Result<PathBuf> {
    #[cfg(test)]
    if let Some(makes) = STARTS.take() {
        makes(&extract_target(path, dest_dir));
    }
    let k = kind(path).ok_or_else(|| not_archive(path))?;
    // Not known until this archive's total is: never the one before's.
    crate::stop::expect(0);
    let mut to = extract_target(path, dest_dir);
    std::fs::create_dir_all(dest_dir)?;
    if std::fs::symlink_metadata(&to).is_ok() {
        return Err(crate::fs::exists(&to));
    }
    // Filled under a passing name, as a copy out is, and named at the end.
    let dir = crate::fs::passing_dir(&to, true)?;
    let tmp = dir.path.join(to.file_name().unwrap_or_default());
    if let Err(e) = std::fs::create_dir(&tmp) {
        return dir.end(Err(e)).map(|()| to);
    }
    // A 7z or a zip is read once (a locked one with the password): no links made, nothing
    // sized by what the archive claims. A tar's files and folders as the crate unpacks them,
    // which keeps them inside; its names are read first (from the last look, when it was
    // browsed), since the crate would read a crafted long-name record whole, however large:
    // `TAR_META` at most.
    let r = if matches!(k, Kind::SevenZ | Kind::Zip | Kind::Disk | Kind::Mbox | Kind::Image | Kind::Ro(_)) {
        // How far, by the bytes its files come out to (a solid 7z's one large file too). A disk
        // image comes out through 7-Zip, uncounted.
        if k != Kind::Disk
            && let Ok(all) = items(path)
        {
            crate::stop::expect(all.iter().filter(|it| !it.dir).map(|it| it.size).sum());
        }
        copy_out_with(
            path,
            "",
            &tmp,
            password_for(path, password).as_deref(),
            Copy::default(),
        )
        .map(drop)
    } else {
        // How far, by the packed bytes read of it: its names were read first.
        items(path).and_then(|_| {
            crate::stop::expect(std::fs::metadata(path)?.len());
            let Kind::Tar(pack) = k else { return Err(not_archive(path)) };
            let (tar, spot) = tar_reader_noting(path, k, None, &Work::default())?;
            unpack_tar(tar, &spot, path, pack, &tmp)
        })
    };
    #[cfg(test)]
    assert!(!ENDS.take(), "a test's crash");
    // A mailbox some messages of which could not come out keeps the others; what came out
    // before a Stop stays. A disk image comes out whole or not at all.
    let some = || std::fs::read_dir(&tmp).is_ok_and(|mut d| d.next().is_some());
    let named = if r.is_ok() || (k != Kind::Disk && crate::stop::asked()) || (k == Kind::Mbox && some()) {
        loop {
            // Longer than a copy on Windows, where a scanner reads what was just unpacked.
            match dir.name(2 * crate::fs::LONG, &tmp, &to) {
                // Another program took the name meanwhile: the next free one.
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => to = extract_target(path, dest_dir),
                named => break named,
            }
        }
        .inspect(|()| *made = Some(to.clone()))
    } else {
        Ok(())
    };
    if let Err(e) = named {
        return Err(dir.keep(e));
    }
    dir.end(r).map(|()| to)
}

/// The permission bits an archive cannot give what comes out of it: write for the group and
/// for everyone else (a script anyone may change, a folder anyone may put files in), as tar
/// does for a user who is not root.
const NOT_SHARED: u32 = 0o022;

/// The files one pass writes out of an archive, by the path asked for and the one taken, and
/// for a copy out those paths folded as a file system that ignores case (and Unicode form) sees
/// them. Extract (`unpack_tar`, into a folder made empty) and a copy out (`copy_entries`, beside
/// what is there, which it never takes the name of) both keep the later of two names the disk
/// takes for one as `name (2).ext`.
#[derive(Default)]
struct Written {
    taken: std::collections::HashMap<PathBuf, PathBuf>,
    /// Filled by `note` only: Extract does not look here.
    folded: std::collections::HashSet<String>,
    /// The next `name (n)` to try, by the name folded (`free_name_from`).
    next: std::collections::HashMap<String, usize>,
}

impl Written {
    /// Where the file asked for at `asked` was written this pass.
    fn took(&self, asked: &Path) -> Option<&PathBuf> {
        self.taken.get(asked)
    }

    /// Whether `p` is one a file system that ignores case takes for a file written this pass.
    fn like_one_written(&self, p: &Path) -> bool {
        self.folded.contains(&fold(p))
    }

    /// A free name beside `asked`, which the disk already has: `name (2).ext`, then `(3)` …
    fn free(&mut self, asked: &Path) -> PathBuf {
        // By the name the disk has for it (macOS and Windows give their own spelling), so names
        // it takes for one that `fold` does not are counted together.
        let at = self.next.entry(fold(&std::fs::canonicalize(asked).unwrap_or_else(|_| asked.to_path_buf()))).or_insert(2);
        crate::fs::free_name_from(asked.parent().unwrap_or(Path::new("")), &asked.file_name().unwrap_or_default().to_string_lossy(), at)
    }

    /// The file asked for at `asked` is written whole, at `took`.
    fn note(&mut self, asked: &Path, took: &Path) {
        self.folded.insert(fold(asked));
        self.folded.insert(fold(took));
        self.taken.insert(asked.to_path_buf(), took.to_path_buf());
    }
}

/// A program out of an archive stays one: of its permission bits, all but `NOT_SHARED`.
#[cfg(unix)]
fn keep_mode(path: &Path, mode: u32) -> io::Result<()> {
    crate::fs::set_mode_at(path, std::os::unix::fs::PermissionsExt::from_mode(mode & 0o777 & !NOT_SHARED))
}

/// Whether a folder may hand down ACL entries that a change of mode drops (ZFS, `fs::set_mode`).
const HANDS_DOWN: bool = cfg!(any(target_os = "freebsd", target_os = "netbsd", target_os = "illumos", target_os = "solaris"));

/// Where a tar's `p` goes below `to`: its plain parts, joined one at a time (a `\\?\` path takes no
/// `/`); `None` with a `..` in it, or no plain part.
fn below(to: &Path, p: &Path) -> Option<PathBuf> {
    use std::path::Component::{Normal, ParentDir};
    let plain = !p.components().any(|c| c == ParentDir) && p.components().any(|c| matches!(c, Normal(_)));
    plain.then(|| p.components().filter(|c| matches!(c, Normal(_))).fold(to.to_path_buf(), |at, c| at.join(c)))
}

/// The folder `dir` in `to` (or `to` itself) and those on the way to it, each made or a folder that
/// is there: never through a link, which another user may have put in a folder they may write to.
// shortcut: each is looked at and then used by name, as the tar crate does it, so a link put there
// in that instant is followed; folders held open (`pinned::Dir`) would end that.
fn folders_in(to: &Path, dir: &Path) -> io::Result<()> {
    let mut at = to.to_path_buf();
    for part in dir.strip_prefix(to).map_err(io::Error::other)?.components() {
        at.push(part);
        match std::fs::create_dir(&at) {
            Err(e) => match std::fs::symlink_metadata(&at) {
                Ok(m) if m.is_dir() => {}
                Ok(m) if m.is_symlink() => return Err(io::Error::other(format!("{}: {}", at.display(), crate::t!("pinned.link")))),
                Ok(_) => return Err(crate::fs::exists(&at)),
                Err(_) => return Err(e),
            },
            r => r?,
        }
    }
    Ok(())
}

/// A tar's files, hard links and folders into `to`, as `tar::Archive::unpack` does, its
/// folders last so a read-only one does not keep out what is in it. Symbolic links (which may
/// point anywhere, and need a right of their own on Windows) and devices are left out. A name
/// given twice keeps the later file; names that differ only in case (or Unicode form) on a file
/// system that ignores those are both kept, the later as `name (2).ext`, as `copy_entries` does.
fn unpack_tar(mut tar: tar::Archive<Box<dyn ReadSeek>>, spot: &Spot, archive: &Path, pack: Pack, to: &Path) -> io::Result<()> {
    tar.set_mask(NOT_SHARED);
    // Long paths on Windows: `\\?\` in front, as the crate does.
    let to = &to.canonicalize().unwrap_or_else(|_| to.to_path_buf());
    let mut dirs = vec![];
    let mut written = Written::default();
    let mut stored = Stored::new(archive, pack);
    for e in tar.entries_with_seek()? {
        let mut e = e?;
        let t = e.header().entry_type();
        if cfg!(windows) && e.path().is_ok_and(|p| p.iter().any(|c| device(&c.to_string_lossy()))) {
            continue;
        }
        // An old tar's folder is a file whose name ends in `/`, as the crate takes it too.
        let old_dir = || HANDS_DOWN && t.is_file() && e.header().as_ustar().is_none() && e.path_bytes().ends_with(b"/");
        if t.is_dir() || old_dir() {
            dirs.push(e);
        } else if t.is_file() || t.is_gnu_sparse() || t.is_hard_link() {
            // Where the crate puts it below `to` (which was made empty for this): its plain parts,
            // a `/` or a drive in front and `./` dropped, as the crate drops them; none for `..`,
            // which the crate refuses, or a name of no plain part (`.`), which it leaves out.
            let asked = e.path().ok().and_then(|p| below(to, &p));
            let took = asked.as_ref().map(|asked| match written.took(asked) {
                Some(took) => took.clone(),
                // `to` was made empty, so what is there and not written here under this name is
                // one the disk takes for it, by its own rule of case and Unicode form (NTFS's is
                // not `fold`), or a folder made for a file inside it.
                None if !t.is_hard_link() && std::fs::symlink_metadata(asked).is_ok() => written.free(asked),
                None => asked.clone(),
            });
            // A sparse file: written here, its holes kept as holes, if the disk has room for it; on
            // ZFS every file, as the crate's change of mode drops the ACL entries it has from its
            // folder. One of no plain name the crate leaves out, so it is left out here too.
            if !t.is_hard_link() && (HANDS_DOWN || t.is_file() && spot.sparse().is_some()) {
                let Some(took) = &took else { continue };
                let name = took.file_name().unwrap_or_default().to_string_lossy().into_owned();
                let (mode, secs) = (e.header().mode().unwrap_or(0o644), e.header().mtime().unwrap_or(0));
                let size = e.size();
                let r = (|| {
                    let dir = took.parent().unwrap_or(to);
                    folders_in(to, dir)?;
                    // Never written through a link made by an entry before it.
                    crate::fs::remove_passing(took);
                    let mut f = File::create_new(took)?;
                    match spot.sparse() {
                        Some(s) => stored.sparse_into(&mut f, dir, &name, &s, s.data)?,
                        None if crate::fs::copy_with_holes(&mut e, &mut f)? != size => return Err(io::ErrorKind::UnexpectedEof.into()),
                        None => {}
                    }
                    #[cfg(unix)]
                    keep_mode(took, mode)?;
                    #[cfg(not(unix))]
                    let _ = mode;
                    f.set_modified(crate::fs::epoch(secs))
                })();
                if let Err(err) = r {
                    crate::fs::remove_passing(took);
                    return Err(err);
                }
                if let Some(asked) = asked {
                    written.taken.insert(asked, took.clone());
                }
                continue;
            }
            let r = match (&asked, &took) {
                // Never a hard link: `unpack` would take its target unchecked.
                (Some(asked), Some(took)) if took != asked && !t.is_hard_link() => e.unpack(took).map(drop),
                _ => e.unpack_in(to).map(drop),
            };
            if let Err(err) = r {
                // Stopped inside it: the file half written goes.
                if crate::stop::asked()
                    && let Some(took) = &took
                    && std::fs::symlink_metadata(took).is_ok_and(|m| m.is_file())
                {
                    crate::fs::remove_passing(took);
                }
                return Err(err);
            }
            if let (Some(asked), Some(took)) = (asked, took) {
                written.taken.insert(asked, took);
            }
        }
    }
    dirs.sort_by(|a, b| b.path_bytes().cmp(&a.path_bytes()));
    for mut d in dirs {
        // As its files above.
        #[cfg(unix)]
        if HANDS_DOWN {
            let Some(at) = d.path().ok().and_then(|p| below(to, &p)) else { continue };
            folders_in(to, &at)?;
            // Not where it was given before, as one that cannot be read.
            if let Ok(f) = File::open(&at) {
                f.set_modified(crate::fs::epoch(d.header().mtime().unwrap_or(0)))?;
            }
            keep_mode(&at, d.header().mode().unwrap_or(0o755))?;
            continue;
        }
        d.unpack_in(to)?;
    }
    Ok(())
}

// ---------------------------------------------------------------- inside an archive

/// What an error says when a file inside an archive is locked and no password, or a wrong one,
/// was given: the apps ask for one then.
pub const LOCKED: &str = "locked: a password is needed";

fn locked() -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, LOCKED)
}

/// Where a path goes through an archive: the archive file, and the path inside it
/// (`/`-separated, "" for its top). `None` for a path that is not inside one.
pub fn split(path: &Path) -> Option<(PathBuf, String)> {
    let mut inner: Vec<String> = vec![];
    for a in path.ancestors() {
        if a.is_file() {
            return opens(a).then(|| {
                inner.reverse();
                (a.to_path_buf(), inner.join("/"))
            });
        }
        if a.is_dir() {
            return None;
        }
        inner.push(a.file_name()?.to_string_lossy().into_owned());
    }
    None
}

// ---------------------------------------------------------------- archives inside archives

/// The most archives inside each other that are opened, the outer one not counted.
const NESTED_DEPTH: usize = 8;
/// The most bytes one archive inside another is unpacked to without being copied out by hand:
/// what it claims first, then counted as it comes out (a claim may be a lie). Larger ones say
/// to copy them out with F5, a choice the user makes knowing the size.
const NESTED_MAX: u64 = if cfg!(test) { 1 << 20 } else { 512 << 20 };
/// The most bytes all the copies kept take together; the oldest go first to make room.
const NESTED_ALL: u64 = if cfg!(test) { 3 << 20 } else { 2 << 30 };
/// Archives inside archives kept unpacked in the cache this run; the oldest goes past this.
const NESTED_KEPT: usize = 8;

/// A copy of an archive inside another: the archive it is in, as it was then, its name in
/// it, the copy, and its size.
struct Spilled {
    outer: PathBuf,
    id: Stamp,
    name: String,
    copy: PathBuf,
    size: u64,
}

/// The copies made this run, oldest first.
static NESTED: std::sync::Mutex<Vec<Spilled>> = std::sync::Mutex::new(Vec::new());
/// The copies being made now, by archive and name: a second look waits for the first.
static MAKING: std::sync::Mutex<Vec<(PathBuf, String, Arc<std::sync::Mutex<()>>)>> =
    std::sync::Mutex::new(Vec::new());
/// The copy the last preview of an archive inside an archive returned (`peek`), held until
/// the next: the preview opens it after `peek` returns, and copies made meanwhile must not
/// take it away.
static PEEKED: std::sync::Mutex<Option<Held>> = std::sync::Mutex::new(None);
/// The copies an operation goes through now (`Held`): never evicted while it runs.
static HELD: std::sync::Mutex<Vec<PathBuf>> = std::sync::Mutex::new(Vec::new());

/// Copies of archives inside archives held for as long as this lives: those `resolve` went
/// through, so a copy is never taken away while it is read, however many come meanwhile.
#[derive(Default)]
pub(crate) struct Held(Vec<PathBuf>);

impl Drop for Held {
    fn drop(&mut self) {
        let mut held = HELD.lock().unwrap_or_else(|e| e.into_inner());
        for p in &self.0 {
            if let Some(i) = held.iter().position(|h| h == p) {
                held.swap_remove(i);
            }
        }
    }
}

/// A preview's hold on the file it shows, for the preview's lifetime: a copy of an archive
/// inside an archive (`peek`) is never evicted while one is held, whatever other previews peek
/// meanwhile (`PEEKED` keeps only the last). A file that is no such copy is held for nothing.
pub struct CopyHold(#[allow(dead_code)] Held);

impl std::fmt::Debug for CopyHold {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("CopyHold")
    }
}

/// Holds `path` (`CopyHold`) until the hold is dropped.
pub fn hold_copy(path: &Path) -> CopyHold {
    HELD.lock().unwrap_or_else(|e| e.into_inner()).push(path.to_path_buf());
    CopyHold(Held(vec![path.to_path_buf()]))
}

/// Whether `path` is held now (by an operation or a preview).
#[cfg(test)]
pub(crate) fn is_held(path: &Path) -> bool {
    HELD.lock().unwrap_or_else(|e| e.into_inner()).iter().any(|h| h == path)
}

/// The number of the next copy's folder: never one used before in this run.
static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Where the first archive inside `archive` on the way to `inner` ends in `inner`: the length
/// of its name. `into`: `inner` is looked into, so an archive at its very end counts too;
/// otherwise `inner` is a file to act on, and an archive at its end is only that file.
fn nested_cut(archive: &Path, inner: &str, into: bool) -> io::Result<Option<usize>> {
    let ends: Vec<usize> = inner
        .match_indices('/')
        .map(|(i, _)| i)
        .chain(into.then_some(inner.len()))
        .filter(|&i| i > 0 && (opens_inside(Path::new(&inner[..i])) || layout_folder(&inner[..i]).is_some()))
        .collect();
    if ends.is_empty() {
        return Ok(None);
    }
    // Only now the listing: a path through no archive by name costs nothing.
    let all = items(archive)?;
    Ok(ends.into_iter().find(|&i| {
        let name = &inner[..i];
        all.iter().any(|it| !it.dir && it.name == name) && (opens_inside(Path::new(name)) || layout_in(&all, name))
    }))
}

/// The folder (`/`-separated, "" for the top) whose `index.json` `name` is, when it is one.
fn layout_folder(name: &str) -> Option<&str> {
    let dir = name.strip_suffix("index.json")?;
    match dir.strip_suffix('/') {
        Some(d) => Some(d),
        None => dir.is_empty().then_some(""),
    }
}

/// `name` in the archive listed as `all` is an OCI layout's `index.json`: an `oci-layout`
/// file lies beside it. It opens as the image, from a copy of its folder.
fn layout_in(all: &Items, name: &str) -> bool {
    let Some(dir) = layout_folder(name) else { return false };
    let marker = if dir.is_empty() { "oci-layout".to_string() } else { format!("{dir}/oci-layout") };
    all.iter().any(|it| !it.dir && it.name == marker)
}

/// The file at `path` (a path through an archive) is an OCI layout's `index.json`: what Enter
/// opens as the image there, as on the disk. Read from the listing, nothing unpacked.
pub(crate) fn layout_inside(path: &Path) -> bool {
    if path.file_name().is_none_or(|n| n != "index.json") {
        return false;
    }
    let Some((archive, inner)) = split(path) else { return false };
    let Ok((at, rest, _held)) = resolve(&archive, &inner, false) else { return false };
    items(&at).is_ok_and(|all| layout_in(&all, &rest))
}

/// The archive file `inner` of `archive` is in, and its path inside that one: `archive` itself,
/// or the copy in the cache of the archive inside it that `inner` goes through (`nested_cut`),
/// as deep as they go. Each such archive is unpacked to the cache once, never into memory. The
/// copies gone through are held until the `Held` is dropped.
fn resolve(archive: &Path, inner: &str, into: bool) -> io::Result<(PathBuf, String, Held)> {
    let (mut at, mut rest, mut held) = (archive.to_path_buf(), inner.to_string(), Held::default());
    for depth in 0.. {
        let Some(cut) = nested_cut(&at, &rest, into)? else {
            break;
        };
        if depth == NESTED_DEPTH {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                crate::t!("archive.nested_too_deep", "depth" => NESTED_DEPTH),
            ));
        }
        let mut copy = spilled(&at, &rest[..cut])?;
        at = copy.0[0].clone();
        held.0.append(&mut copy.0);
        rest = rest[cut..].trim_start_matches('/').to_string();
    }
    Ok((at, rest, held))
}

/// Whether the file `path` inside an archive opens like a folder too: by its name alone, an
/// archive, a comic or a mailbox, and a disk image by its sure name while those open (looked
/// into from a copy, as an archive inside one is).
pub fn opens_inside(path: &Path) -> bool {
    ending_kind(path).or_else(|| ends_in(path, OPEN_ONLY)).is_some()
        || (crate::disk_image::open_on() && crate::disk_image::sure(path))
}

/// Whether `inner` of `archive` lies inside an archive inside it, where nothing is changed.
/// `into` as for `nested_cut`.
pub fn nested(archive: &Path, inner: &str, into: bool) -> bool {
    nested_cut(archive, inner, into).is_ok_and(|c| c.is_some())
}

/// Whether the folder `dir` (a path through an archive) is inside an archive inside another.
pub fn nested_dir(dir: &Path) -> bool {
    split(dir).is_some_and(|(a, inner)| nested(&a, &inner, true))
}

fn nested_read_only() -> io::Error {
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        crate::t!("archive.nested_read_only"),
    )
}

/// The copy in the cache of `name`, an archive inside `archive`: made when there is none of
/// it as `archive` is now. In this run's own folder, readable by this user alone, in a fresh
/// folder of its own (never a number used before in this run) under the name it has in the
/// archive (`sound` names only: no `..`, no separators). At most `NESTED_MAX` bytes a copy and
/// `NESTED_ALL` for all, `NESTED_KEPT` copies; the oldest not held go first, and all when the
/// app ends. The copy is held (`Held`, taken while the list is locked) until that is dropped.
fn spilled(archive: &Path, name: &str) -> io::Result<Held> {
    let id = stamp(archive)?;
    let find = |kept: &mut Vec<Spilled>| -> Option<Held> {
        let i = kept.iter().position(|k| {
            k.outer == archive && k.id == id && k.name == name && k.copy.is_file()
        })?;
        let it = kept.remove(i);
        let copy = it.copy.clone();
        kept.push(it);
        HELD.lock().unwrap_or_else(|e| e.into_inner()).push(copy.clone());
        Some(Held(vec![copy]))
    };
    if let Some(copy) = find(&mut NESTED.lock().unwrap_or_else(|e| e.into_inner())) {
        return Ok(copy);
    }
    // One copy of the same archive at a time; others are made meanwhile.
    let key = {
        let mut making = MAKING.lock().unwrap_or_else(|e| e.into_inner());
        match making.iter().find(|(a, n, _)| a == archive && n == name) {
            Some((.., k)) => k.clone(),
            None => {
                let k = Arc::new(std::sync::Mutex::new(()));
                making.push((archive.to_path_buf(), name.to_string(), k.clone()));
                k
            }
        }
    };
    let made = {
        let _one = key.lock().unwrap_or_else(|e| e.into_inner());
        // The guard goes before `spill`, which takes the lock again.
        let found = find(&mut NESTED.lock().unwrap_or_else(|e| e.into_inner()));
        match found {
            Some(copy) => Ok(copy),
            None => spill(archive, name, id),
        }
    };
    MAKING
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .retain(|(a, n, _)| !(a == archive && n == name));
    made
}

/// `name`, and the other parts of the archive split into parts it opens from, as long as
/// `exists` says each is there: a 7z's or zip's later ones (`x.7z.002` …), a zip's earlier
/// ones (`x.z01` …). Just `name` for an archive in one piece.
fn parts_of(name: &str, exists: impl Fn(&str) -> bool) -> Vec<String> {
    let mut names = vec![name.to_string()];
    if in_parts(Path::new(name)) {
        names.extend((2..=999).map(|n| part_name(name, n)).take_while(|n| exists(n)));
    }
    names.extend(zip_parts(name, exists));
    names
}

/// `spilled`'s copy, made: what the archive claims is looked at first.
fn spill(archive: &Path, name: &str, id: Stamp) -> io::Result<Held> {
    // A copy made outside `nested_alone` lands in `NESTED` beside a locked test's, which asserts
    // what it holds (#1764).
    #[cfg(test)]
    assert!(tests::alone(), "a copy of an archive inside an archive in a test that does not hold nested_alone");
    let all = items(archive)?;
    let size_of = |n: &str| all.iter().find(|it| it.name == n && !it.dir).map(|it| it.size);
    // An archive split into parts is copied with all its parts there, next to each other.
    let names = parts_of(name, |n| size_of(n).is_some());
    // A zip or 7z (all its parts) stored as it is in a zip or a plain tar: read in place,
    // however large, never copied.
    let places = if matches!(ending_kind(Path::new(name)), Some(Kind::Zip | Kind::SevenZ)) {
        let mut all = vec![];
        for n in &names {
            all.push(in_place(archive, n)?);
        }
        all.into_iter().collect::<Option<Vec<_>>>()
    } else {
        None
    };
    if let Some(places) = places {
        let base = run_folder("nested", false)?;
        let dir = base.join(NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed).to_string());
        let _ = std::fs::remove_dir_all(&dir);
        crate::fs::private_dir(&dir)?;
        let marker_of = |n: &str| dir.join(n.rsplit('/').next().unwrap_or("archive"));
        let marker = marker_of(name);
        for (n, (file, start, len, which)) in names.iter().zip(places) {
            let m = marker_of(n);
            File::create_new(&m)?;
            WINDOWS.lock().unwrap_or_else(|e| e.into_inner()).push(Window { marker: m, file, start, len, which });
        }
        // No bytes on the disk: read where they are.
        return Ok(keep_spilled(archive, id, name, marker, 0));
    }
    // An OCI layout's `index.json`: its whole folder is copied, and the copy's `index.json`
    // opens as the image.
    if let Some(folder) = layout_folder(name).filter(|_| layout_in(&all, name)) {
        let prefix = if folder.is_empty() { String::new() } else { format!("{folder}/") };
        let claimed: u64 = all.iter().filter(|it| !it.dir && it.name.starts_with(&prefix)).map(|it| it.size).sum();
        // Too large: the folder is what to copy out, not its index.json.
        let shown = if folder.is_empty() { name } else { folder };
        if claimed > NESTED_MAX {
            return Err(too_large(shown));
        }
        let dir = run_folder("nested", false)?.join(NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed).to_string());
        let _ = std::fs::remove_dir_all(&dir);
        crate::fs::private_dir(&dir)?;
        let base = dir.join(folder.rsplit('/').next().filter(|n| !n.is_empty()).unwrap_or("layout"));
        // The whole archive (a layout at its top): into a folder made here, as a disk image's
        // top expects one.
        if folder.is_empty() {
            crate::fs::private_dir(&base)?;
        }
        let how = Copy { limit: NESTED_MAX, ..Copy::default() };
        if let Err(e) = copy_out_with(archive, folder, &base, password_for(archive, None).as_deref(), how) {
            let _ = std::fs::remove_dir_all(&dir);
            return Err(e);
        }
        let size = crate::fs::dir_size(&base).0;
        return Ok(keep_spilled(archive, id, name, base.join("index.json"), size));
    }
    let claimed: u64 = names.iter().map(|n| size_of(n).unwrap_or(0)).sum();
    if claimed > NESTED_MAX {
        return Err(too_large(name));
    }
    let base = run_folder("nested", false)?;
    let dir = base.join(
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            .to_string(),
    );
    let _ = std::fs::remove_dir_all(&dir);
    crate::fs::private_dir(&dir)?;
    let base_name = |n: &str| dir.join(n.rsplit('/').next().unwrap_or("archive"));
    let copy = base_name(name);
    let mut left = NESTED_MAX;
    let made = names.iter().try_fold(0, |size, n| {
        copy_out_with(
            archive,
            n,
            &base_name(n),
            password_for(archive, None).as_deref(),
            Copy {
                limit: left,
                ..Copy::default()
            },
        )?;
        let m = std::fs::metadata(base_name(n))?.len();
        left = left.saturating_sub(m);
        Ok::<_, io::Error>(size + m)
    });
    let size = match made {
        Ok(m) => m,
        Err(e) => {
            let _ = std::fs::remove_dir_all(&dir);
            return Err(e);
        }
    };
    Ok(keep_spilled(archive, id, name, copy, size))
}

/// The copy `copy` (of `size` bytes) of `name` inside `archive`, kept in `NESTED` and held.
fn keep_spilled(archive: &Path, id: Stamp, name: &str, copy: PathBuf, size: u64) -> Held {
    let mut kept = NESTED.lock().unwrap_or_else(|e| e.into_inner());
    let mut held = HELD.lock().unwrap_or_else(|e| e.into_inner());
    // The oldest not in use go; while all are, there are more for a while.
    while kept.len() >= NESTED_KEPT || kept.iter().map(|k| k.size).sum::<u64>() + size > NESTED_ALL {
        let Some(i) = kept.iter().position(|k| !held.contains(&k.copy)) else { break };
        evict(&mut kept, i);
    }
    kept.push(Spilled {
        outer: archive.to_path_buf(),
        id,
        name: name.to_string(),
        copy: copy.clone(),
        size,
    });
    held.push(copy.clone());
    Held(vec![copy])
}

/// Where the file `name` inside `archive` is stored as it is: the file its bytes are in, and
/// their start and length there (through `archive`'s own range when it is read in place too).
/// `None` when it is packed or locked, or `archive` is no zip or plain tar.
fn in_place(archive: &Path, name: &str) -> io::Result<Option<Place>> {
    Ok(match kind(archive) {
        Some(Kind::Zip) => {
            let raw = open_raw(archive)?;
            // Which file it is, before it is read: a change meanwhile drops the window.
            let (file, outer, was) = raw.whence(archive)?;
            let mut f = BufReader::new(raw);
            match crate::zip_dir::find(&mut f, name, listed_twice(archive, &|n| n == name)?) {
                Ok(Some(c)) => c.stored(&mut f)?.map(|(start, len)| (file, outer + start, len, was)),
                _ => None,
            }
        }
        Some(Kind::Tar(Pack::None)) if window_of(archive).is_none() => {
            let mut found = None;
            // A name given twice: its later file, so all headers are read then.
            let twice = listed_twice(archive, &|n| n == name)?;
            let f = File::open(archive)?;
            let was = which(&f)?;
            let r = PaxSized::new(BufReader::new(f));
            let spot = r.spot();
            tar_named(
                tar::Archive::new(r).entries_with_seek()?,
                &Work::default(),
                |n, _, e| {
                    // A sparse file's data is not stored as it is read.
                    if n == name && e.header().entry_type().is_file() {
                        found = spot.data(e.raw_file_position()).map(|at| (at, e.size()));
                        return Ok(twice);
                    }
                    Ok(true)
                },
            )?;
            found.map(|(start, len)| (archive.to_path_buf(), start, len, was))
        }
        _ => None,
    })
}

/// Takes the copy `kept[i]` away, and every copy made out of it, as deep as they go.
fn evict(kept: &mut Vec<Spilled>, i: usize) {
    let gone = kept.remove(i);
    WINDOWS.lock().unwrap_or_else(|e| e.into_inner()).retain(|w| w.marker.parent() != gone.copy.parent());
    uncache(&gone.copy);
    forget(&gone.copy);
    if let Some(d) = gone.copy.parent() {
        let _ = std::fs::remove_dir_all(d);
        // A layout's copy is a folder in the copy's own numbered folder: that goes too.
        if layout_folder(&gone.name).is_some() && !opens_inside(Path::new(&gone.name)) {
            let _ = d.parent().map(std::fs::remove_dir);
        }
    }
    while let Some(j) = kept.iter().position(|k| k.outer == gone.copy) {
        evict(kept, j);
    }
}

/// Removes this run's copies of archives inside archives: the apps call it as they end.
/// Copies a run left behind (it crashed) go after a day.
pub fn clean_up() {
    #[cfg(test)]
    assert!(tests::alone(), "clean_up in a test that does not hold nested_alone: it empties the others' copies");
    PEEKED.lock().unwrap_or_else(|e| e.into_inner()).take();
    let mut kept = NESTED.lock().unwrap_or_else(|e| e.into_inner());
    kept.clear();
    WINDOWS.lock().unwrap_or_else(|e| e.into_inner()).clear();
    DROPPED.lock().unwrap_or_else(|e| e.into_inner()).clear();
    if let Some(d) = crate::helper::folder() {
        let me = crate::spill::run();
        let _ = std::fs::remove_dir_all(d.join("nested").join(me));
        // ChessBase archives this run unpacked (up to 16 GB each): no other run reads them.
        let _ = std::fs::remove_dir_all(d.join("cbv").join(me));
    }
}

/// Seconds since the Unix epoch of a 7z entry's modified time (0: none). Counted here: a time
/// past what the system's clock holds must not panic.
fn seven_secs(e: &sevenz_rust2::ArchiveEntry) -> u64 {
    (u64::from(e.last_modified_date) / 10_000_000).saturating_sub(11_644_473_600)
}

/// Seconds since the Unix epoch of a zip's date and time, which is local time without a zone
/// (as zip tools write it); a time that does not exist (a clock change) takes the one after.
fn unix(t: zip::DateTime) -> u64 {
    jiff::civil::DateTime::new(t.year() as i16, t.month() as i8, t.day() as i8, t.hour() as i8, t.minute() as i8, t.second() as i8, 0)
        .ok()
        .and_then(crate::clock::from_local)
        .map_or(0, |d| d.max(0) as u64)
}

/// An entry of an archive: its path inside, size, whether a folder, modified (seconds), locked.
#[derive(Clone)]
struct Item {
    name: String,
    size: u64,
    dir: bool,
    modified: u64,
    locked: bool,
    /// A link, shown as what it leads to: not counted again in its folder's size.
    link: bool,
    /// Reached only by unpacking another file first: further into a solid 7z's block.
    further: bool,
}

/// An archive's entries as they are kept: their names one after another in one string, the
/// rest in rows of 32 bytes, so a list of millions takes about the bytes of its names and 32
/// a file, not an allocation of its own for every name. Names that could not be a path
/// through the archive (`sound`) are left out as they come; `seen` counts them too.
#[derive(Default)]
struct Items {
    names: String,
    rows: Vec<Row>,
    seen: usize,
}

/// An entry of `Items`: where its name ends in `names`, and the rest of an `Item`.
struct Row {
    end: usize,
    size: u64,
    modified: u64,
    dir: bool,
    locked: bool,
    link: bool,
    further: bool,
}

/// An entry of `Items` as it is read: its name borrowed from them.
#[derive(Clone, Copy)]
struct ItemRef<'a> {
    name: &'a str,
    size: u64,
    dir: bool,
    modified: u64,
    locked: bool,
    link: bool,
    further: bool,
}

impl ItemRef<'_> {
    fn owned(self) -> Item {
        Item {
            name: self.name.to_string(),
            size: self.size,
            dir: self.dir,
            modified: self.modified,
            locked: self.locked,
            link: self.link,
            further: self.further,
        }
    }
}

impl Items {
    fn push(&mut self, it: Item) {
        self.seen += 1;
        if !sound(&it.name) {
            return;
        }
        self.names.push_str(&it.name);
        self.rows.push(Row {
            end: self.names.len(),
            size: it.size,
            modified: it.modified,
            dir: it.dir,
            locked: it.locked,
            link: it.link,
            further: it.further,
        });
    }

    fn len(&self) -> usize {
        self.rows.len()
    }

    /// The entry at `i` (below `len`).
    fn get(&self, i: usize) -> ItemRef<'_> {
        let start = if i == 0 { 0 } else { self.rows[i - 1].end };
        let r = &self.rows[i];
        ItemRef { name: &self.names[start..r.end], size: r.size, dir: r.dir, modified: r.modified, locked: r.locked, link: r.link, further: r.further }
    }

    fn iter(&self) -> impl Iterator<Item = ItemRef<'_>> + '_ {
        let mut start = 0;
        self.rows.iter().map(move |r| {
            let name = &self.names[start..r.end];
            start = r.end;
            ItemRef {
                name,
                size: r.size,
                dir: r.dir,
                modified: r.modified,
                locked: r.locked,
                link: r.link,
                further: r.further,
            }
        })
    }

    /// The memory they take.
    fn bytes(&self) -> usize {
        self.names.capacity() + self.rows.capacity() * std::mem::size_of::<Row>()
    }

    /// Done growing: the room kept for more is handed back.
    fn done(mut self) -> Self {
        self.names.shrink_to_fit();
        self.rows.shrink_to_fit();
        self
    }
}

impl FromIterator<Item> for Items {
    fn from_iter<I: IntoIterator<Item = Item>>(iter: I) -> Self {
        let iter = iter.into_iter();
        let mut out = Items::default();
        out.rows.reserve(iter.size_hint().0);
        iter.for_each(|it| out.push(it));
        out
    }
}

/// The archive's entries, from the last look at it when it has not changed since.
fn items(archive: &Path) -> io::Result<Arc<Items>> {
    items_in(archive, &Work::default())
}

/// `items`, what is read to list them counted in `work`: nothing when the list is kept.
fn items_in(archive: &Path, work: &Work) -> io::Result<Arc<Items>> {
    let stamp = stamp(archive)?;
    if let Some(items) = cached(archive, stamp) {
        return Ok(items);
    }
    let out = Arc::new(read_items(archive, work)?.done());
    keep_items(archive, stamp, out.clone());
    Ok(out)
}

/// Every entry of the archive `path` (a file on the disk), as browsing reads and keeps them: a
/// preview's tree is made from it (`preview::archive`). What is read to list them, the first
/// time, is counted in `work`.
pub fn listed(path: &Path, work: &Work) -> io::Result<Listing> {
    let items = items_in(path, work)?;
    let st = stamp(path)?;
    let known = TWICE.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|(p, s, ..)| p == path && *s == st).map(|t| t.2.clone());
    let twice = known.unwrap_or_else(|| twice_of(&items).into_iter().map(str::to_string).collect());
    Ok(Listing(items, twice))
}

/// The entries of one archive, in its order; shared with browsing's kept list.
pub struct Listing(Arc<Items>, Arc<[String]>);

/// One entry of a [`Listing`]: its whole name inside the archive (`/` between folders).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Listed<'a> {
    pub name: &'a str,
    pub size: u64,
    pub dir: bool,
    /// Seconds since 1970; 0 when the archive gives none.
    pub modified: u64,
    pub locked: bool,
    /// A link: its size is counted where its target is.
    pub link: bool,
}

impl Listing {
    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.len() == 0
    }

    /// The names of files the archive gives more than once, sorted (most give none).
    pub fn twice(&self) -> &[String] {
        &self.1
    }

    pub fn iter(&self) -> impl Iterator<Item = Listed<'_>> + '_ {
        self.0.iter().map(Listed::of)
    }

    /// A comic's pages: its pictures, in the order of their names (`collate`: 2 before 10).
    pub fn pages(&self) -> Vec<String> {
        let mut v: Vec<String> = self.iter().filter(|e| !e.dir && crate::pictures::is_page(Path::new(e.name))).map(|e| e.name.to_string()).collect();
        v.sort_by_cached_key(|n| crate::collate::key(n));
        v
    }

    /// The entry at `i`, below [`Listing::len`].
    pub fn get(&self, i: usize) -> Listed<'_> {
        Listed::of(self.0.get(i))
    }
}

impl<'a> Listed<'a> {
    fn of(it: ItemRef<'a>) -> Self {
        Listed { name: it.name, size: it.size, dir: it.dir, modified: it.modified, locked: it.locked, link: it.link }
    }
}

/// The entries of `archive` from the last look, if it has not changed since.
fn cached(archive: &Path, stamp: Stamp) -> Option<Arc<Items>> {
    LAST.lock()
        .unwrap()
        .iter()
        .find(|(p, s, ..)| p == archive && *s == stamp)
        .map(|(_, _, items, _)| items.clone())
}

/// Keep all the entries of `archive`, read when it was as `stamp` says, for the next look.
/// The oldest go first past `LAST_KEPT` lists, or past `LAST_BYTES` with the new one: a list
/// of millions is kept alone.
fn keep_items(archive: &Path, stamp: Stamp, items: Arc<Items>) {
    let twice = twice_of(&items);
    twice_into(&mut TWICE.lock().unwrap_or_else(|e| e.into_inner()), archive, stamp, &twice);
    drop(twice);
    kept_with(&mut LAST.lock().unwrap(), archive, stamp, items);
}

/// The names `items` gives twice (not folders), sorted, however many the entries: a list of
/// millions, which `LAST` keeps only while a panel holds it, keeps its "none twice" in `TWICE`.
/// Found by the names' hashes, sorted (8 bytes an entry): only names whose hash comes twice
/// are looked at by name.
fn twice_of(items: &Items) -> Vec<&str> {
    use std::hash::BuildHasher;
    let h = std::hash::RandomState::new();
    let mut hashes: Vec<u64> = items.iter().filter(|it| !it.dir).map(|it| h.hash_one(it.name)).collect();
    hashes.sort_unstable();
    let doubled: std::collections::HashSet<u64> = hashes.windows(2).filter(|w| w[0] == w[1]).map(|w| w[0]).collect();
    drop(hashes);
    if doubled.is_empty() {
        return vec![];
    }
    let mut seen = std::collections::HashSet::new();
    // Borrowed: copied only when within `TWICE_BYTES`.
    let mut twice: Vec<&str> = items.iter().filter(|it| !it.dir && doubled.contains(&h.hash_one(it.name)) && !seen.insert(it.name)).map(|it| it.name).collect();
    twice.sort_unstable();
    twice.dedup();
    twice
}

/// `keep_items` into `last`. A list a panel holds (`hold`) goes past `LAST_BYTES` only, never
/// past `LAST_KEPT`, which counts the others: previews of other archives do not push it out,
/// so the panel's next one-file read does not list its archive again.
fn kept_with(last: &mut Vec<Looked>, archive: &Path, stamp: Stamp, items: Arc<Items>) {
    // A list read anew keeps the token of the one it replaces: the panels' holds go on holding it.
    let token = last.iter().find(|(p, ..)| p == archive).map_or_else(|| Arc::new(()), |l| l.3.clone());
    last.retain(|(p, ..)| p != archive);
    // Held: a token beside `last`'s own (every hold is made under `last`'s lock); the new list
    // is held when the one it replaces was, and then is not counted against `LAST_KEPT`.
    let held = |l: &Looked| Arc::strong_count(&l.3) > 1;
    let room = LAST_KEPT + usize::from(Arc::strong_count(&token) > 1);
    let mut bytes: usize = last.iter().map(|(_, _, i, _)| i.bytes()).sum::<usize>() + items.bytes();
    loop {
        let full = bytes > LAST_BYTES;
        if !full && last.iter().filter(|l| !held(l)).count() < room {
            break;
        }
        // The oldest not held; past the bytes, a held one too when no other is left.
        let free = |l: &Looked| !pinned(&l.0);
        let Some(oldest) = last.iter().position(|l| free(l) && !held(l)).or_else(|| last.iter().position(|l| full && free(l))) else { break };
        bytes -= last.remove(oldest).2.bytes();
    }
    last.push((archive.to_path_buf(), stamp, items, token));
}

#[cfg(test)]
/// Archives whose lists other tests' lists never push out (`kept_with`), so a test of what a
/// read costs with the list in memory does not depend on what runs beside it.
static PINNED: std::sync::Mutex<Vec<PathBuf>> = std::sync::Mutex::new(Vec::new());

fn pinned(_archive: &Path) -> bool {
    #[cfg(test)]
    return PINNED.lock().unwrap_or_else(|e| e.into_inner()).iter().any(|p| p == _archive);
    #[cfg(not(test))]
    false
}

/// A list kept past this many bytes is kept only while a panel shows a folder of its archive
/// (`hold`): a list of millions is not kept beside the panel's own once the panel has left.
const HELD_ONLY: usize = LAST_BYTES / LAST_KEPT;

/// A panel's hold on the list kept of the archive it shows a folder of (`hold`). When the last
/// hold on a list larger than `HELD_ONLY` goes, the list goes too, whoever still reads it
/// meanwhile (a preview, a search: they keep their own `Arc<Items>` until done).
pub struct Hold(Option<Arc<()>>);

/// The hold on the kept list of the archive `dir` is inside of, when one is kept. Looks at no
/// disk: `dir` is matched against the archives kept. shortcut: an archive inside an archive is
/// kept by its copy's path and so not held (kept as before, by `kept_with`'s limits alone);
/// hold it through `NESTED` if lists of millions inside archives inside archives matter.
pub fn hold(dir: &Path) -> Option<Hold> {
    let last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    last.iter().rev().find(|(p, ..)| dir.starts_with(p)).map(|(.., token)| Hold(Some(token.clone())))
}

impl Drop for Hold {
    fn drop(&mut self) {
        if let Some(mine) = self.0.take() {
            let_go(&mut LAST.lock().unwrap_or_else(|e| e.into_inner()), mine);
        }
    }
}

/// `mine`, a hold's token, let go of: its list out of `last` too when it is large and no other
/// hold has its token (only `last` and `mine` do: every hold is made under `last`'s lock).
fn let_go(last: &mut Vec<Looked>, mine: Arc<()>) {
    last.retain(|(_, _, i, t)| !(Arc::ptr_eq(t, &mine) && Arc::strong_count(t) == 2 && i.bytes() > HELD_ONLY));
}

fn read_items(archive: &Path, work: &Work) -> io::Result<Items> {
    read_raw_items(archive, password_for(archive, None).as_deref(), usize::MAX, work)
}

/// The first `max` entries, a locked 7z's names read with `password`; those whose names
/// could not be a path through it (`..`, an empty part, on Windows a drive or `\\`) left out
/// (`Items::push`), so nothing that acts on an entry is led outside the archive.
/// The first `max` entries, as `Items` keeps them: `seen` counts those left out too. The bytes
/// read and the entries decoded (a tar's headers) are counted in `work`.
fn read_raw_items(archive: &Path, password: Option<&str>, max: usize, work: &Work) -> io::Result<Items> {
    let k = kind(archive).ok_or_else(|| not_archive(archive))?;
    let mut out = Items::default();
    if k == Kind::Disk {
        // An entry without a time (a partition) has the image's.
        let own = modified(archive);
        // All of it, whatever `max`: it is kept (`list`), and Enter and F5 need it all.
        let _ = max;
        return Ok(crate::disk_image::list(archive)?
            .into_iter()
            .filter(|e| !e.link)
            .map(|e| Item {
                name: e.name,
                size: e.size,
                dir: e.dir,
                modified: if e.modified == 0 { own } else { e.modified },
                locked: false,
                link: false,
                further: false,
            })
            .collect());
    }
    if k == Kind::Image {
        let _ = max;
        return Ok(crate::container_image::tree(archive)?
            .files
            .iter()
            .map(|(name, n)| Item {
                name: name.clone(),
                size: n.size,
                dir: n.dir,
                modified: n.modified,
                locked: false,
                link: n.linked,
                further: false,
            })
            .collect());
    }
    if k == Kind::Mbox {
        let all = messages(archive)?;
        let digits = all.len().to_string().len().max(3);
        return Ok(all
            .iter()
            .take(max)
            .enumerate()
            .map(|(i, m)| Item {
                name: message_name(i, digits, m),
                size: m.len,
                dir: false,
                modified: m.secs.max(0) as u64,
                locked: false,
                link: false,
                further: false,
            })
            .collect());
    }
    if let Kind::Ro(format) = k {
        crate::archive_ro::each(work.counted(open_raw(archive)?), archive, format, &|_| false, &mut |e, _| {
            work.made(1);
            out.push(Item {
                name: e.name.clone(),
                size: e.size,
                dir: e.dir,
                modified: e.modified,
                locked: false,
                link: false,
                further: false,
            });
            Ok(out.seen < max)
        })?;
        return Ok(out);
    }
    if k == Kind::Zip {
        // Its directory gone through an entry at a time, never built whole (`zip_dir`).
        let mut walked = Items::default();
        match crate::zip_dir::entries(&mut BufReader::new(work.counted(Joined::open(archive)?)), &mut |c| {
            work.made(1);
            walked.push(Item {
                name: c.name.trim_end_matches('/').to_string(),
                size: c.size,
                dir: c.dir(),
                modified: c.modified().map_or(0, unix),
                locked: c.encrypted(),
                link: false,
                further: false,
            });
            walked.seen < max
        }) {
            Ok(()) => return Ok(walked),
            Err(e) if !crate::zip_dir::is_unsure(&e) => return Err(e),
            Err(_) => {}
        }
        let mut z =
            zip::ZipArchive::new(BufReader::new(work.counted(Joined::open(archive)?))).map_err(io::Error::other)?;
        for i in 0..z.len().min(max) {
            let e = z.by_index_raw(i).map_err(io::Error::other)?;
            work.made(1);
            out.push(Item {
                name: e
                    .name()
                    .map_err(io::Error::other)?
                    .trim_end_matches('/')
                    .to_string(),
                size: e.size(),
                dir: e.is_dir(),
                modified: e.last_modified().map_or(0, unix),
                locked: e.encrypted(),
                link: false,
                further: false,
            });
        }
        return Ok(out);
    }
    if k == Kind::SevenZ {
        // Its list read as it is unpacked (`seven_list`), so a list too large to unpack whole
        // is listed too; one with its names locked, or one it does not read, by the crate.
        // After a Stop the crate is not tried: it would unpack the whole list again.
        let listed = match crate::seven_list::read(&mut BufReader::new(work.counted(Joined::open(archive)?)), max) {
            Err(e) if crate::stop::is(&e) => return Err(e),
            l => l,
        };
        if let Ok(l) = listed {
            let locked = l.locked();
            work.made(l.entries.len() as u64);
            return Ok(l
                .entries
                .into_iter()
                .map(|e| Item {
                    name: e.name.replace('\\', "/").trim_end_matches('/').to_string(),
                    size: e.size,
                    dir: e.dir,
                    modified: e.modified,
                    locked: locked && e.has_stream(),
                    link: false,
                    further: !e.first_in_block(),
                })
                .collect());
        }
        // Not read there (or found broken there): the crate's say.
        let r = seven(archive, password)?;
        let locked = seven_locked(r.archive());
        let a = r.archive();
        for (i, f) in a.files.iter().take(max).enumerate() {
            let modified = seven_secs(f);
            out.push(Item {
                name: f.name.replace('\\', "/").trim_end_matches('/').to_string(),
                size: f.size,
                dir: f.is_directory,
                modified,
                locked: locked && f.has_stream,
                link: false,
                further: a.stream_map.file_block_index[i].is_some_and(|b| a.stream_map.block_first_file_index.get(b) != Some(&i)),
            });
        }
        return Ok(out);
    }
    let mut item = |name: String, h: &tar::Header, size: u64| {
        out.push(Item {
            name,
            size,
            dir: h.entry_type().is_dir(),
            modified: h.mtime().unwrap_or(0),
            locked: false,
            link: false,
            further: false,
        });
        Ok(out.seen < max)
    };
    if k == Kind::Tar(Pack::None) {
        // A plain tar's headers are read by seeking past what lies between them.
        tar_named(
            tar::Archive::new(PaxSized::new(BufReader::new(work.counted(File::open(archive)?)))).entries_with_seek()?,
            work,
            |n, _, e| item(n, e.header(), e.size()),
        )?;
    } else if let Some(kept) = crate::tar_index::load(archive, work) {
        // Unpacked once before, in this run or an earlier one: its list is kept.
        for l in kept.iter().take(max) {
            out.push(Item {
                name: l.name.clone(),
                size: l.size,
                dir: l.dir,
                modified: l.modified,
                locked: false,
                link: false,
                further: false,
            });
        }
    } else {
        let (mut all, mut whole) = (vec![], true);
        let points = crate::tar_index::Points::default();
        let (mut tar, spot) = tar_reader_noting(archive, k, Some(points.clone()), work)?;
        tar_named_at(tar.entries_with_seek()?, work, |name, _, e, at| {
            let h = e.header();
            all.push(crate::tar_index::Listed {
                name: name.clone(),
                size: e.size(),
                dir: h.entry_type().is_dir(),
                file: h.entry_type().is_file(),
                modified: h.mtime().unwrap_or(0),
                // Where it is in the tar as stored, which is unpacked again from there.
                at: spot.at(at),
            });
            let go = item(name, e.header(), e.size())?;
            whole &= go;
            Ok(go)
        })?;
        if whole {
            // What follows the tar's end (zeros filling its last record, as a rule) is
            // unpacked too: a bzip2's points are kept only once its stream's end checks them.
            if k == Kind::Tar(Pack::Bz2) {
                let _ = io::copy(&mut tar.into_inner().take(TAR_TRAIL), &mut io::sink());
            }
            // A Stop in the trail leaves the points unchecked: nothing kept.
            if !crate::stop::asked() {
                crate::tar_index::save(archive, &all);
                crate::tar_index::save_points(archive, &points.borrow());
            }
        }
    }
    Ok(out)
}

// ---------------------------------------------------------------- for search

/// The most entries of one archive that search knows.
pub(crate) const SEARCH_ENTRIES: usize = 50_000;
/// A compressed tar or a 7z is unpacked from its start to be read, a compressed tar even to be
/// listed, a container image's layers all to know its files: larger ones are found by their
/// own name only, until they were opened once.
pub(crate) const SEARCH_UNPACK: u64 = 256 << 20;
/// The most a 7z's list of contents unpacks to for search to look into it: what it reads stays
/// small in memory. A 7z split into parts on the disk is found by its own name only; one inside
/// an archive (`depth` over 0) is looked into with all its parts (`copied_for_search`).
const SEARCH_SEVEN_HEADER: u64 = 16 << 20;

fn search_skips_seven(archive: &Path, depth: usize) -> bool {
    (in_parts(archive) && depth == 0)
        || Joined::open(archive)
            .and_then(|mut f| seven_header_size(&mut f))
            .map_or(true, |h| h > SEARCH_SEVEN_HEADER)
}
/// The most bytes read out of one archive for its files' text.
pub(crate) const SEARCH_READ: u64 = 128 << 20;

/// Whether getting at `archive`'s entries means unpacking all before them.
fn streamed(archive: &Path) -> bool {
    matches!(kind(archive), Some(Kind::Tar(p)) if p != Pack::None)
        || matches!(kind(archive), Some(Kind::SevenZ | Kind::Ro(crate::archive_ro::Format::CpioPacked | crate::archive_ro::Format::Rpm | crate::archive_ro::Format::Cab)))
}

/// A name inside an archive that can be a path through it: no `..`, nothing empty, and no
/// deeper than 64 folders (search builds its tree of them by recursion).
pub(crate) fn sound(name: &str) -> bool {
    name.split('/').count() <= 64
        && name.split('/').all(|p| {
            !p.is_empty() && p != "." && p != ".." && !(cfg!(windows) && (p.contains([':', '\\']) || device(p)))
        })
}

/// Whether `part` is one of Windows' device names (`NUL`, `CON`, `CONIN$`, `COM0` to `COM9`,
/// `COM¹` …, with any ending): a file of that name there is the device, not a file.
pub(crate) fn device(part: &str) -> bool {
    let stem = part.split('.').next().unwrap_or_default().trim_end().to_ascii_uppercase();
    matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$")
        || ["COM", "LPT"].iter().any(|p| {
            stem.strip_prefix(p)
                .is_some_and(|n| matches!(n, "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"))
        })
}

/// What search may know of `archive` (`size` bytes) by name: its first `SEARCH_ENTRIES`
/// entries, as far as they are seen without a password, those whose names could not be a path
/// through it left out. `None` for one it does not look into: not an archive, too large to be
/// unpacked for a listing, unreadable, or only in the cloud (reading it would download it).
pub(crate) fn search_entries(archive: &Path, size: u64) -> Option<Vec<ArchiveEntry>> {
    entries_at(archive, size, 0)
}

/// How deep search looks into archives inside archives, the outer one not counted.
const SEARCH_DEPTH: usize = 3;

/// Whether an entry named `name` is an archive search looks into when it is inside another: the
/// first part of one split into parts too, with its other parts (`parts_of`).
fn nests(name: &str) -> bool {
    ending_kind(Path::new(name)).is_some()
}

/// `search_entries` of an archive `depth` archives deep. The archives inside it, up to
/// `SEARCH_UNPACK` each, are each copied into this run's own folder, listed there as one on disk
/// is, and the copy goes; their entries follow under their names, `SEARCH_ENTRIES` in all.
fn entries_at(archive: &Path, size: u64, depth: usize) -> Option<Vec<ArchiveEntry>> {
    // Never a disk image: they can be huge, and need 7-Zip.
    let k = search_kind(archive)?;
    if crate::cloud::keep_out(archive) || waits_to_be_opened(archive, size) {
        return None;
    }
    if k == Kind::SevenZ && search_skips_seven(archive, depth) {
        return None;
    }
    // An RPM is unpacked whole to be listed: a large one is found by its own name.
    if matches!(k, Kind::Ro(_)) && streamed(archive) && size > SEARCH_UNPACK {
        return None;
    }
    // Never a password given in this run: what search knows is what anyone sees.
    let items = read_raw_items(archive, None, SEARCH_ENTRIES, &Work::default()).ok()?;
    let mut out: Vec<ArchiveEntry> = items
        .iter()
        .take(SEARCH_ENTRIES)
        .map(|it| ArchiveEntry {
            name: it.name.to_string(),
            size: it.size,
            is_dir: it.dir,
            modified: it.modified,
        })
        .collect();
    let inner: std::collections::HashSet<String> = out
        .iter()
        .filter(|e| depth < SEARCH_DEPTH && !e.is_dir && nests(&e.name))
        .map(|e| e.name.clone())
        .collect();
    if !inner.is_empty() {
        let mut more = vec![];
        let room = SEARCH_ENTRIES - out.len().min(SEARCH_ENTRIES);
        let sizes: std::collections::HashMap<String, u64> = out.iter().filter(|e| inner.contains(&e.name)).map(|e| (e.name.clone(), e.size)).collect();
        let all: std::collections::HashSet<&str> = out.iter().filter(|e| !e.is_dir).map(|e| e.name.as_str()).collect();
        let _ = search_read_at(archive, size, depth, &|n, _| inner.contains(n), &|_| false, &mut |names, from| {
            let name = names[0];
            let parts = parts_of(name, |n| all.contains(n));
            let _ = copied_for_search(archive, &parts, sizes.get(name).copied().unwrap_or(u64::MAX), from, &mut |copy, len| {
                for e in entries_at(copy, len, depth + 1).unwrap_or_default() {
                    more.push(ArchiveEntry { name: format!("{name}/{}", e.name), ..e });
                }
            });
            more.len() < room
        });
        more.truncate(room);
        out.extend(more);
    }
    Some(out)
}

/// `parts[0]` (`size` bytes), an archive inside `archive`, for `f` to look into with its size:
/// read in place when it is stored there as it is (`in_place`), whatever its size; else `from`
/// is copied into a folder of its own in this run's own folder of the cache, no more than
/// `SEARCH_UNPACK` bytes, and the copy goes after. An archive split into parts (`parts_of`) is
/// read with all its parts beside it, each in place or copied out (no more than `SEARCH_UNPACK`
/// bytes for all), `from` not read. `false` when it could not be looked into.
// ponytail: a packed archive inside one is copied to be looked into, even a tar that could be
// read as it streams by; read tars in place if the copies show.
fn copied_for_search(archive: &Path, parts: &[String], size: u64, from: &mut dyn Read, f: &mut dyn FnMut(&Path, u64)) -> bool {
    static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let name = parts[0].as_str();
    // A first part without the others here (a set split across archives) cannot be read.
    if in_parts(Path::new(name)) && parts.len() == 1 {
        return false;
    }
    let zipped = matches!(ending_kind(Path::new(name)), Some(Kind::Zip | Kind::SevenZ));
    let places: Option<Vec<_>> = if zipped {
        parts.iter().map(|n| in_place(archive, n).ok().flatten()).collect()
    } else {
        None
    };
    if places.is_none() && parts.len() == 1 && size > SEARCH_UNPACK {
        return false;
    }
    let Ok(base) = run_folder("search-nested", false) else { return false };
    let dir = base.join(N.fetch_add(1, std::sync::atomic::Ordering::Relaxed).to_string());
    let _ = std::fs::remove_dir_all(&dir);
    if crate::fs::private_dir(&dir).is_err() {
        return false;
    }
    let copy_of = |n: &str| dir.join(n.rsplit('/').next().unwrap_or("archive"));
    let copy = copy_of(name);
    let ok = match places {
        // Their names only, empty: their bytes are read where they are.
        Some(places) => {
            let markers: Vec<PathBuf> = parts.iter().map(|n| copy_of(n)).collect();
            let made = markers.iter().all(|m| File::create_new(m).is_ok());
            if made {
                let len = places.iter().map(|p| p.2).sum();
                WINDOWS.lock().unwrap_or_else(|e| e.into_inner()).extend(
                    markers.iter().zip(places).map(|(m, (file, start, len, which))| Window { marker: m.clone(), file, start, len, which }),
                );
                f(&copy, len);
                WINDOWS.lock().unwrap_or_else(|e| e.into_inner()).retain(|w| !markers.contains(&w.marker));
            }
            made
        }
        // Each part copied out of the archive, all of them within the limit; never out of a
        // compressed tar or a 7z, which would be unpacked from its start again for each part.
        None if parts.len() > 1 && streamed(archive) => false,
        None if parts.len() > 1 => {
            let mut left = SEARCH_UNPACK;
            let made = parts.iter().try_for_each(|n| {
                let to = copy_of(n);
                copy_out_with(archive, n, &to, None, Copy { limit: left, ..Copy::default() })?;
                left = left.saturating_sub(std::fs::metadata(&to)?.len());
                Ok::<_, io::Error>(())
            });
            if made.is_ok() {
                f(&copy, SEARCH_UNPACK - left);
            }
            made.is_ok()
        }
        None => {
            let made = File::create_new(&copy).and_then(|mut to| io::copy(&mut from.take(SEARCH_UNPACK + 1), &mut to));
            let ok = matches!(made, Ok(n) if n <= SEARCH_UNPACK);
            if let (true, Ok(n)) = (ok, made) {
                f(&copy, n);
            }
            ok
        }
    };
    let _ = std::fs::remove_dir_all(&dir);
    ok
}

/// `archive` (`size` bytes) is one search lists only once it was opened, its list or tree then
/// kept: a compressed tar or a container image too large to unpack for a listing, whose list
/// or tree is not kept yet. Opening it later is no change of the file: the store asks again.
pub(crate) fn waits_to_be_opened(archive: &Path, size: u64) -> bool {
    match search_kind(archive) {
        Some(Kind::Tar(p)) if p != Pack::None => {
            size > SEARCH_UNPACK && crate::tar_index::load(archive, &Work::default()).is_none()
        }
        // A container image: the files of its merged layers, never its blobs. An OCI layout's
        // size is that of its layers, not of its `index.json`.
        Some(Kind::Tar(Pack::None) | Kind::Image) if crate::container_image::is_image(archive) => {
            let size = match crate::container_image::layout_index(archive) {
                true => crate::container_image::image(archive)
                    .map_or(0, |i| i.layers.iter().map(|l| l.1).sum()),
                false => size,
            };
            size > SEARCH_UNPACK && !crate::container_image::tree_known(archive)
        }
        _ => false,
    }
}

/// Whether listing `archive` (`size` bytes) now means unpacking more than `most` bytes of it: a
/// compressed tar whose list is neither in memory nor kept on the disk.
pub(crate) fn unpacks_to_list(archive: &Path, size: u64, most: u64) -> bool {
    matches!(kind(archive), Some(Kind::Tar(p)) if p != Pack::None)
        && size > most
        && !stamp(archive).is_ok_and(|st| cached(archive, st).is_some())
        && !crate::tar_index::is_kept(archive)
}

/// Read the files of `archive` (`size` bytes) that `wanted` picks by name and size, in the
/// order they are in it: `read` gets each with its names (more than one when the same bytes
/// are there under several: links in a container image), and says whether to go on. Locked
/// files are never read, and no password is ever used. Archives that would be unpacked past
/// `SEARCH_UNPACK` are not read, nor archives only in the cloud. An archive inside it that
/// `inside` picks by name (up to `SEARCH_DEPTH` deep, `SEARCH_UNPACK` each) is copied out and
/// read so too, its files named through it (`inner.zip/notes.txt`).
pub(crate) fn search_read(
    archive: &Path,
    size: u64,
    wanted: &dyn Fn(&str, u64) -> bool,
    inside: &dyn Fn(&str) -> bool,
    read: &mut dyn FnMut(&[&str], &mut dyn Read) -> bool,
) -> io::Result<()> {
    search_read_at(archive, size, 0, wanted, inside, read)
}

/// `search_read` of an archive `depth` archives deep.
fn search_read_at(
    archive: &Path,
    size: u64,
    depth: usize,
    wanted: &dyn Fn(&str, u64) -> bool,
    inside: &dyn Fn(&str) -> bool,
    read: &mut dyn FnMut(&[&str], &mut dyn Read) -> bool,
) -> io::Result<()> {
    // An archive inside picked: read in place or through a copy, its files named through it.
    let looked = |name: &str, _: u64| depth < SEARCH_DEPTH && nests(name) && inside(name);
    // The archive's names, once, for the parts of an archive split into parts inside it.
    let listed: std::cell::OnceCell<std::collections::HashSet<String>> = std::cell::OnceCell::new();
    let mut read = |names: &[&str], from: &mut dyn Read| -> bool {
        let name = names[0];
        if !(depth < SEARCH_DEPTH && nests(name) && inside(name)) {
            return read(names, from);
        }
        let mut go = true;
        // Its other parts, when it is split into parts: by the archive's list, read only then.
        let parts = if in_parts(Path::new(name)) || name.to_ascii_lowercase().ends_with(".zip") {
            let all = listed.get_or_init(|| items(archive).map(|all| all.iter().filter(|it| !it.dir).map(|it| it.name.to_string()).collect()).unwrap_or_default());
            parts_of(name, |n| all.contains(n))
        } else {
            vec![name.to_string()]
        };
        copied_for_search(archive, &parts, 0, from, &mut |copy, len| {
            let _ = search_read_at(
                copy,
                len,
                depth + 1,
                &|n, s| wanted(&format!("{name}/{n}"), s),
                &|n| inside(&format!("{name}/{n}")),
                &mut |n, r| {
                    let full: Vec<String> = n.iter().map(|n| format!("{name}/{n}")).collect();
                    go = read(&full.iter().map(String::as_str).collect::<Vec<_>>(), r);
                    go
                },
            );
        });
        go
    };
    let read = &mut read;
    let wanted = &|name: &str, size: u64| wanted(name, size) || looked(name, size);
    let k = search_kind(archive).ok_or_else(|| not_archive(archive))?;
    if crate::cloud::keep_out(archive) {
        return Err(crate::cloud::not_here(archive));
    }
    if streamed(archive) && size > SEARCH_UNPACK {
        return Ok(());
    }
    if matches!(k, Kind::Tar(Pack::None) | Kind::Image) && crate::container_image::is_image(archive) {
        if waits_to_be_opened(archive, size) {
            return Ok(());
        }
        return crate::container_image::search_read(archive, &|name, n| sound(name) && wanted(name, n), read);
    }
    match k {
        Kind::Zip => {
            // Its directory gone through an entry at a time (`zip_dir`), each wanted file
            // unpacked from its place; the directory names where they are first, so they are
            // read from it in that order.
            let mut file = BufReader::new(Joined::open(archive)?);
            let mut picked = vec![];
            let mut seen = 0;
            let walked = crate::zip_dir::entries(&mut file, &mut |c| {
                seen += 1;
                if !c.dir() && !c.link() && !c.encrypted() && sound(&c.name) && wanted(&c.name, c.size) {
                    picked.push(c);
                }
                seen < SEARCH_ENTRIES
            });
            match walked {
                Ok(()) => {
                    for c in picked {
                        // An entry that cannot be opened is passed over, not the rest.
                        let Ok(mut f) = c.open(&mut file) else { continue };
                        if !read(&[&c.name], &mut f) {
                            break;
                        }
                    }
                    return Ok(());
                }
                Err(e) if !crate::zip_dir::is_unsure(&e) => return Err(e),
                Err(_) => {}
            }
            let mut z = zip::ZipArchive::new(file).map_err(io::Error::other)?;
            for i in 0..z.len().min(SEARCH_ENTRIES) {
                // An entry that cannot be opened is passed over, not the rest of the archive.
                let (name, ok) = {
                    let Ok(e) = z.by_index_raw(i) else { continue };
                    let Ok(name) = e.name().map(|n| n.trim_end_matches('/').to_string()) else {
                        continue;
                    };
                    let ok =
                        e.is_file() && !e.encrypted() && sound(&name) && wanted(&name, e.size());
                    (name, ok)
                };
                if ok
                    && let Ok(mut f) = z.by_index(i)
                    && crate::zip_dir::readable(&f).is_ok()
                    && !read(&[&name], &mut f)
                {
                    break;
                }
            }
        }
        Kind::SevenZ => {
            if search_skips_seven(archive, depth) {
                return Ok(());
            }
            let mut r = seven(archive, None)?;
            if seven_locked(r.archive()) {
                return Ok(());
            }
            // An entry not read to its end must still be read past: in a solid 7z the next one
            // comes from the same stream.
            r.for_each_entries(|e, from| {
                let name = e.name.replace('\\', "/").trim_end_matches('/').to_string();
                let go = e.is_directory
                    || !e.has_stream
                    || !sound(&name)
                    || !wanted(&name, e.size)
                    || read(&[&name], from);
                if go {
                    io::copy(from, &mut io::sink())?;
                }
                Ok(go)
            })
            .map_err(seven_error)?;
        }
        Kind::Disk | Kind::Mbox | Kind::Image => {}
        Kind::Ro(format) => {
            let mut seen = 0;
            let pick = |e: &crate::archive_ro::Entry| e.file && sound(&e.name) && wanted(&e.name, e.size);
            crate::archive_ro::each(open_raw(archive)?, archive, format, &pick, &mut |e, from| {
                seen += 1;
                Ok(seen <= SEARCH_ENTRIES && !(pick(e) && !read(&[&e.name], from)))
            })?;
        }
        Kind::Tar(_) => {
            let mut seen = 0;
            tar_named(tar_reader(archive, k)?.entries_with_seek()?, &Work::default(), |name, _, e| {
                seen += 1;
                Ok(seen <= SEARCH_ENTRIES
                    && !(e.header().entry_type().is_file()
                        && sound(&name)
                        && wanted(&name, e.size())
                        && !read(&[&name], e)))
            })?;
        }
    }
    Ok(())
}

/// Each line of the whole text of `path`, a file inside an archive (not inside one in it), as
/// `extract::whole_lines` or `extract::plain::each_line` gives a file's on disk: text, code,
/// CSV and logs as they are unpacked; a document (`extract::whole_document`) from a copy of
/// it, no larger than `SEARCH_UNPACK`, in this run's own folder, gone once read. `None` when
/// it cannot be read now, as `search_read` would not read it.
pub(crate) fn whole_lines_inside(path: &Path, f: &mut dyn FnMut(&str)) -> Option<bool> {
    let (archive, inner) = split(path).filter(|(_, i)| !i.is_empty())?;
    let size = std::fs::metadata(&archive).ok()?.len();
    let name = Path::new(&inner);
    let document = crate::extract::whole_document(name);
    let mut out = None;
    let wanted = |n: &str, size: u64| n == inner && (!document || size <= SEARCH_UNPACK);
    let inside = |n: &str| inner.strip_prefix(n).is_some_and(|rest| rest.starts_with('/'));
    search_read(&archive, size, &wanted, &inside, &mut |_, from| {
        out = if document {
            run_folder("whole", true).ok().and_then(|dir| {
                let copy = dir.join(inner.rsplit('/').next().unwrap_or("file"));
                let made = File::create(&copy)
                    .and_then(|mut to| io::copy(&mut from.take(SEARCH_UNPACK + 1), &mut to));
                let lines = made
                    .ok()
                    .filter(|&n| n <= SEARCH_UNPACK)
                    .and_then(|_| crate::extract::whole_lines(&copy, f));
                let _ = std::fs::remove_file(&copy);
                lines
            })
        } else {
            crate::extract::plain::each_line_from(from, crate::code::is_code(&inner), f).map(|()| true)
        };
        false
    })
    .ok()?;
    out
}

/// What is inside `archive` at `inner`, as a folder listing: its files, and the folders in it,
/// also those the archive only names in the paths of its files. `..` leads back out.
pub fn list_in(archive: &Path, inner: &str) -> io::Result<Vec<crate::fs::Entry>> {
    listing(archive, inner).map(|(entries, _)| entries)
}

/// `list_in`, and whether anything in that folder or below it is locked. A folder's size is
/// that of the files in it.
pub fn listing(archive: &Path, inner: &str) -> io::Result<(Vec<crate::fs::Entry>, bool)> {
    listing_at(archive, inner, None)
}

/// `listing`; with `lean`, the folder as the panel names it, each entry's path is left out
/// (`fs::list_lean`) where it is that folder joined with the name.
pub(crate) fn listing_at(archive: &Path, inner: &str, lean: Option<&Path>) -> io::Result<(Vec<crate::fs::Entry>, bool)> {
    let (real, inside, _held) = resolve(archive, inner, true)?;
    // Part by part, so the paths have the system's separator throughout, as the search's do.
    let at = inner
        .split('/')
        .filter(|p| !p.is_empty())
        .fold(archive.to_path_buf(), |p, part| p.join(part));
    let lean = lean == Some(at.as_path());
    let prefix = if inside.is_empty() {
        String::new()
    } else {
        format!("{inside}/")
    };
    // Each name once, borrowed from the kept list: its place in `out`.
    let mut seen: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
    let up = at.parent().unwrap_or(archive).to_path_buf();
    let mut out = vec![crate::fs::Entry {
        name: "..".into(),
        path: up,
        is_dir: true,
        is_symlink: false,
        is_exec: false,
        hidden: false,
        size: 0,
        modified: 0,
        created: 0,
        online: false,
        referenced: 0,
        origin: PathBuf::new(),
    }];
    let mut locked = false;
    let all = items(&real)?;
    for it in all.iter() {
        let Some(rest) = it.name.strip_prefix(&prefix).filter(|r| !r.is_empty()) else {
            continue;
        };
        locked |= it.locked;
        let (first, deeper) = match rest.split_once('/') {
            Some((first, _)) => (first, true),
            None => (rest, it.dir),
        };
        let i = *seen.entry(first).or_insert_with(|| {
            out.push(crate::fs::Entry {
                path: if lean { PathBuf::new() } else { at.join(first) },
                hidden: first.starts_with('.'),
                name: first.to_string(),
                is_dir: deeper,
                is_symlink: false,
                is_exec: false,
                size: 0,
                modified: it.modified,
                created: 0,
                online: false,
                referenced: 0,
                origin: PathBuf::new(),
            });
            out.len() - 1
        });
        let e = &mut out[i];
        if deeper {
            e.is_dir = true;
            // A link shows as its target, which is counted where it is.
            if !it.link {
                e.size += it.size;
            }
        } else if it.dir {
            e.modified = it.modified;
        } else {
            (e.size, e.modified) = (it.size, it.modified);
        }
    }
    drop(seen);
    out[1..].sort_unstable_by(|a, b| a.name.cmp(&b.name));
    Ok((out, locked))
}

/// Whether `inner` is a folder in the archive (its top, a folder entry, or a folder only named
/// in the paths of its files).
pub fn is_folder(archive: &Path, inner: &str) -> io::Result<bool> {
    let (archive, inner, _held) = resolve(archive, inner, true)?;
    let prefix = format!("{inner}/");
    Ok(inner.is_empty()
        || items(&archive)?
            .iter()
            .any(|it| (it.dir && it.name == inner) || it.name.starts_with(&prefix)))
}

/// Whether anything at or below `inner` is locked with a password ("" for the whole archive).
pub fn locked_at(archive: &Path, inner: &str) -> io::Result<bool> {
    let (archive, inner, _held) = resolve(archive, inner, true)?;
    let inner = inner.as_str();
    let prefix = format!("{inner}/");
    Ok(items(&archive)?.iter().any(|it| {
        it.locked && (inner.is_empty() || it.name == inner || it.name.starts_with(&prefix))
    }))
}

/// `locked_at`, or a locked file on the way to `inner`: a picture in a zip inside a locked 7z.
pub fn locked_on_the_way(archive: &Path, inner: &str) -> io::Result<bool> {
    for (end, _) in inner.match_indices('/') {
        let (at, cut, _held) = resolve(archive, &inner[..end], false)?;
        if items(&at)?.iter().any(|it| it.locked && it.name == cut) {
            return Ok(true);
        }
    }
    locked_at(archive, inner)
}

/// What copying `inner` ("" for everything) out of `archive` takes: its bytes and files, and
/// whether a file of it is locked with no password known this run.
pub fn measure(archive: &Path, inner: &str) -> io::Result<(u64, usize, bool)> {
    let prefix = format!("{inner}/");
    let known = password_for(archive, None).is_some();
    let mut out = (0, 0, false);
    for it in items(archive)?
        .iter()
        .filter(|it| inner.is_empty() || it.name == inner || it.name.starts_with(&prefix))
    {
        if !it.dir {
            out.0 += it.size;
            out.1 += 1;
        }
        out.2 |= it.locked && !known;
    }
    Ok(out)
}

/// Copy `inner` (a file, or a folder and everything in it) out of `archive` into `dest`, as
/// `fs::copy` would: into it when it is a folder. Returns where it landed. A locked file needs
/// `password`; without it, or with a wrong one, the error is `LOCKED`. `whole`: every entry
/// below `inner` comes out, or none does (a move takes them out of the archive after).
pub fn copy_out(
    archive: &Path,
    inner: &str,
    dest: &Path,
    password: Option<&str>,
    whole: bool,
) -> io::Result<PathBuf> {
    copy_out_noting(archive, inner, dest, password, whole, &mut None)
}

/// `copy_out`; `made`: what it made and left, stopped half way too, for undo. In a folder of its
/// own under a passing name until it ends, so what another program makes at its place meanwhile is neither written
/// into nor removed (#1331).
pub(crate) fn copy_out_noting(
    archive: &Path,
    inner: &str,
    dest: &Path,
    password: Option<&str>,
    whole: bool,
    made: &mut Option<PathBuf>,
) -> io::Result<PathBuf> {
    let name = inner
        .rsplit('/')
        .next()
        .filter(|n| !n.is_empty())
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "nothing to copy"))?;
    let to = if dest.is_dir() {
        dest.join(name)
    } else {
        dest.to_path_buf()
    };
    if std::fs::symlink_metadata(&to).is_ok() {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            format!("{} exists", to.display()),
        ));
    }
    let (archive, inner, _held) = resolve(archive, inner, false)?;
    // A tar's list in memory, as `copy_out_files` has it: a name given twice is then known, and
    // the later file comes out, however the list was kept before.
    if matches!(kind(&archive), Some(Kind::Tar(_))) {
        items(&archive)?;
    }
    if let Some(parent) = to.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)?;
    }
    let dir = crate::fs::passing_dir(&to, true)?;
    let tmp = dir.path.join(to.file_name().unwrap_or_default());
    let r = copy_out_with(
        &archive,
        &inner,
        &tmp,
        password_for(&archive, password).as_deref(),
        Copy {
            whole,
            ..Copy::default()
        },
    );
    // Nothing but links below it: they are left out, and nothing was made.
    let nothing = r.is_ok() && std::fs::symlink_metadata(&tmp).is_err();
    // Stopped, what came out so far gets its name, unless it all must come (a move).
    if !nothing && (r.is_ok() || (!whole && crate::stop::asked() && std::fs::symlink_metadata(&tmp).is_ok())) {
        match dir.name(crate::fs::SHORT, &tmp, &to) {
            // Taken meanwhile: the archive still has it.
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => return dir.end(r.and(Err(e))).map(|()| to),
            Err(e) => return Err(dir.keep(e)),
            Ok(()) => {}
        }
        *made = Some(to.clone());
    }
    dir.end(r).map(|()| to)
}

/// Files larger than this inside an archive are not copied out just to be looked at.
pub const PEEK_MAX: u64 = 256 * 1024 * 1024;

/// `name` is too large to be copied out just to be looked at (also a history's).
pub(crate) fn too_large(name: &str) -> io::Error {
    io::Error::new(
        io::ErrorKind::FileTooLarge,
        crate::t!("archive.too_large", "name" => name),
    )
}

/// A copy of the file at `path` (a path through an archive), to look at: the
/// preview pane, F3. It keeps the file's name, so it is previewed by its kind. The copy before
/// it goes, and copies left by earlier runs go after a day. A locked file needs its password
/// remembered: `LOCKED` without it.
pub fn peek(path: &Path) -> io::Result<PathBuf> {
    let copy = peek_copy(path)?;
    let mut from = PEEKED_FROM.lock().unwrap_or_else(|e| e.into_inner());
    from.retain(|(c, _)| *c != copy);
    from.push((copy.clone(), path.to_path_buf()));
    // The last few are enough: a view keeps its copy only until the next previews.
    if from.len() > 32 {
        from.remove(0);
    }
    Ok(copy)
}

/// Each copy `peek` made, and the path through the archive it came from.
static PEEKED_FROM: std::sync::Mutex<Vec<(PathBuf, PathBuf)>> = std::sync::Mutex::new(Vec::new());

/// The path through an archive that `copy` (made by `peek`) came from.
pub fn peeked_from(copy: &Path) -> Option<PathBuf> {
    let from = PEEKED_FROM.lock().unwrap_or_else(|e| e.into_inner());
    from.iter().find(|(c, _)| c == copy).map(|(_, p)| p.clone())
}

/// A new file with `text` in the folder `folder` ("" for the top) of `archive`, under the first
/// of `name(1)`, `name(2)` … that is free there: never over a file. The name it got.
pub fn add_text(archive: &Path, folder: &str, name: &dyn Fn(u32) -> String, text: &str) -> io::Result<String> {
    let have: std::collections::HashSet<String> = items(archive)?.iter().map(|it| it.name.to_string()).collect();
    let at = |n: &str| if folder.is_empty() { n.to_string() } else { format!("{folder}/{n}") };
    let n = (1..10_000).find(|&n| !have.contains(&at(&name(n)))).ok_or_else(|| io::Error::other("no free name"))?;
    let (short, full) = (name(n), at(&name(n)));
    if !one_name(&short) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, short));
    }
    let tmp = run_folder("save-pgn", false)?.join(&short);
    std::fs::write(&tmp, text)?;
    let done = add(archive, &[(full, tmp.clone())], password_for(archive, None).as_deref());
    let _ = std::fs::remove_file(&tmp);
    done.map(|()| short)
}

fn peek_copy(path: &Path) -> io::Result<PathBuf> {
    let (archive, inner) = split(path).filter(|(_, i)| !i.is_empty()).ok_or_else(|| {
        io::Error::new(io::ErrorKind::InvalidInput, crate::t!("err.not_in_archive"))
    })?;
    // Where it comes from: the path through the archive on the disk, as that archive is now (a
    // copy of an archive inside it made again has another path, the same file).
    let origin = (path.to_path_buf(), stamp(&archive)?);
    let (archive, inner, mut chain) = resolve(&archive, &inner, false)?;
    let it = items(&archive)?
        .iter()
        .find(|it| it.name == inner)
        .map(ItemRef::owned)
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                crate::t!("err.not_in_the_archive", "name" => inner),
            )
        })?;
    if it.dir {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            crate::t!("err.is_folder", "name" => inner),
        ));
    }
    // The first part of a 7z split into parts: looked at with all its parts beside it, from
    // the copy opening it makes (`spilled`).
    let zipped = || {
        let all = items(&archive).unwrap_or_default();
        !zip_parts(&inner, |n| all.iter().any(|it| it.name == n && !it.dir)).is_empty()
    };
    if in_parts(Path::new(&inner)) || zipped() {
        // Held until the next such preview (`PEEKED`), with the copies on its way: a parent
        // evicted would take the leaf with it (#1388).
        let mut held = spilled(&archive, &inner)?;
        held.0.append(&mut chain.0);
        let copy = held.0[0].clone();
        *PEEKED.lock().unwrap_or_else(|e| e.into_inner()) = Some(held);
        return Ok(copy);
    }
    if it.size > PEEK_MAX {
        return Err(too_large(&inner));
    }
    // One at a time: each starts in a fresh folder, which would take away the copy of one
    // still being looked at, and peeks piling up while the cursor moves each unpack.
    let _one = PEEK_ONE.lock().unwrap_or_else(|e| e.into_inner());
    // A folder for each file of each archive as it is now: what is kept by a copy's path, size
    // and date (a ChessBase archive unpacked, a listing, a preview) is never taken for another
    // archive's file of the same name, size and date.
    let folder = peek_folder_of((&origin, it.size, it.modified))?;
    let to = folder.join(inner.rsplit('/').next().filter(|n| one_name(n)).unwrap_or("file"));
    // What comes out is counted too: a size the archive claims may be a lie.
    copy_out_with(
        &archive,
        &inner,
        &to,
        password_for(&archive, None).as_deref(),
        Copy {
            limit: PEEK_MAX,
            ..Copy::default()
        },
    )?;
    // The copy has the date of the file in the archive (else the archive's), so what is made
    // from it and kept by its date (a LaTeX or LibreOffice preview) is found again next time.
    let when = if it.modified > 0 {
        Some(crate::fs::epoch(it.modified))
    } else {
        std::fs::metadata(&archive).and_then(|m| m.modified()).ok()
    };
    if let Some(when) = when {
        let _ = File::options()
            .write(true)
            .open(&to)
            .and_then(|f| f.set_modified(when));
    }
    // A ChessBase or SCID database is read with the files beside it under its name (`.cbg`,
    // `.sg4` …): those come along, so its games show as outside.
    if (crate::chess::cbh::is_cbh(&to) && !crate::chess::cbv::is_cbv(&to)) || crate::chess::scid::is_scid(&to) {
        let (within, stem) = match inner.rsplit_once('/') {
            Some((f, n)) => (format!("{f}/"), n),
            None => (String::new(), inner.as_str()),
        };
        let stem = stem.rsplit_once('.').map_or(stem, |(s, _)| s);
        let all = items(&archive)?;
        let beside: Vec<ItemRef> = all
            .iter()
            .filter(|i| {
                !i.dir
                    && i.name != inner
                    && i.name.strip_prefix(&within).is_some_and(|n| {
                        one_name(n)
                            && n.rsplit_once('.').is_some_and(|(s, _)| s.eq_ignore_ascii_case(stem))
                    })
            })
            .collect();
        if beside.iter().map(|i| i.size).sum::<u64>() > PEEK_MAX {
            return Err(too_large(&inner));
        }
        for i in beside {
            let at = folder.join(&i.name[within.len()..]);
            // Never outside the peek folder, whatever the name says.
            if at.parent() != Some(folder.as_path()) {
                continue;
            }
            copy_out_with(
                &archive,
                &i.name,
                &at,
                password_for(&archive, None).as_deref(),
                Copy {
                    limit: PEEK_MAX,
                    ..Copy::default()
                },
            )?;
        }
    }
    Ok(to)
}

/// The file `path` inside an archive, found: the archive and the name inside it (as `resolve`
/// makes them, with what holds a nested archive's copy) and its listing.
fn entry_of(path: &Path) -> io::Result<(PathBuf, String, Item, Held)> {
    let (archive, inner) = split(path).filter(|(_, i)| !i.is_empty()).ok_or_else(|| {
        io::Error::new(io::ErrorKind::InvalidInput, crate::t!("err.not_in_archive"))
    })?;
    let (archive, inner, held) = resolve(&archive, &inner, false)?;
    // A name given twice: its later file, as every way one file comes out reads it.
    let all = items(&archive)?;
    let file = all.iter().filter(|it| it.name == inner && !it.dir && !it.link).last();
    let it = file.or_else(|| all.iter().find(|it| it.name == inner)).map(ItemRef::owned).ok_or_else(|| {
        io::Error::new(io::ErrorKind::NotFound, crate::t!("err.not_in_the_archive", "name" => inner))
    })?;
    if it.dir {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, crate::t!("err.is_folder", "name" => inner)));
    }
    Ok((archive, inner, it, held))
}

/// The size of the file `path` inside an archive, as the archive lists it.
pub fn entry_size(path: &Path) -> io::Result<u64> {
    entry_of(path).map(|(_, _, it, _)| it.size)
}

/// The first `max` bytes of the file `path` inside an archive, read as it is unpacked with
/// nothing written to the disk (an archive inside it read in place, or through its copy as
/// browsing does), and whether it has more: the preview's and the viewer's text and pictures.
/// A locked one wants its password (`LOCKED`) unless it was given in this run.
pub fn head(path: &Path, max: u64) -> io::Result<(Vec<u8>, bool)> {
    head_in(path, max, &Work::default())
}

/// `head`, counted in `work`: an item for each pass through the archive (one, unpacking the
/// file) and for each tar header read, and the bytes it gives as bytes read.
pub fn head_in(path: &Path, max: u64, work: &Work) -> io::Result<(Vec<u8>, bool)> {
    let (archive, inner, it, _held) = entry_of(path)?;
    // 7-Zip reads a disk image's file whole: a part of it is no head, so the caller copies it.
    if kind(&archive) == Some(Kind::Disk) && it.size > max {
        return Err(too_large(&inner));
    }
    // A locked zip entry is read to its end all the same, up to `PEEK_MAX`: ZipCrypto's check
    // byte lets one wrong password in 256 through, and only the checksum at the end tells.
    let got = std::cell::RefCell::new((Vec::new(), false));
    let keep = |from: &mut dyn Read| -> io::Result<()> {
        let (bytes, more) = &mut *got.borrow_mut();
        bytes.clear();
        let n = crate::stop::Reader(from.take(max.saturating_add(1))).read_to_end(bytes)?;
        *more = n as u64 > max;
        bytes.truncate(max as usize);
        Ok(())
    };
    // Nothing lands anywhere: the sink keeps the bytes, so the path is never made.
    let nowhere = Path::new("");
    copy_out_with(&archive, &inner, nowhere, password_for(&archive, None).as_deref(), Copy { limit: max, head: Some(&keep), work: Some(work), ..Copy::default() })?;
    let got = got.into_inner();
    work.read(got.0.len() as u64);
    Ok(got)
}

/// Whether the file `path` inside an archive is unpacked without unpacking others before it: a
/// zip's (each packed on its own), a disk image's (7-Zip reads its one file) or a 7z's that
/// starts its block. Not one further into a solid 7z's block, nor a tar's, a package's, a
/// cabinet's, a mailbox's or a container image's, read from the start up to it: a grid asks
/// for many tiles, and each would unpack all before it again.
pub fn reached_alone(path: &Path) -> bool {
    entry_of(path).is_ok_and(|(archive, _, it, _held)| matches!(kind(&archive), Some(Kind::Zip | Kind::Disk | Kind::SevenZ)) && !it.further)
}

/// Whether `stream` reads the file `path` inside an archive: not a locked one, nor one in a
/// disk image.
pub fn streamable(path: &Path) -> bool {
    entry_of(path).is_ok_and(|(archive, _, it, _)| !it.locked && kind(&archive) != Some(Kind::Disk))
}

/// `f` given the file `path` inside an archive as a reader, its bytes as they are unpacked and
/// never written anywhere (a viewer that pages through a long entry: `logs`, the games). When
/// `f` fails or stops reading early, so does the unpacking. A locked file is refused (its
/// password is only proved by the checksum at the end, so a copy is read instead), and so is
/// one in a disk image (7-Zip reads those whole).
pub fn stream<T>(path: &Path, f: impl FnOnce(&mut dyn Read) -> io::Result<T>) -> io::Result<T> {
    stream_in(path, f, false)
}

/// Whether `stream_in` with `known` reads the file `path`: `streamable`, or a locked file of a 7z
/// (without the password it fails with `LOCKED`, which the apps ask the password for).
pub fn streamable_known(path: &Path) -> bool {
    entry_of(path).is_ok_and(|(archive, _, it, _)| {
        kind(&archive) != Some(Kind::Disk) && (!it.locked || kind(&archive) == Some(Kind::SevenZ))
    })
}

/// `stream`, also for a locked file of a 7z whose password was given in this run when `known`.
/// The password is only proved by the checksum at the end, so `f` must read to the end and treat
/// a failure as no data (the games table does: a table that failed is never kept).
pub fn stream_in<T>(path: &Path, f: impl FnOnce(&mut dyn Read) -> io::Result<T>, known: bool) -> io::Result<T> {
    let (archive, inner, it, _held) = entry_of(path)?;
    let seven = known && kind(&archive) == Some(Kind::SevenZ);
    if it.locked && seven && password_for(&archive, None).is_none() {
        return Err(locked());
    }
    if (it.locked && !seven) || kind(&archive) == Some(Kind::Disk) {
        return Err(io::Error::new(io::ErrorKind::Unsupported, inner));
    }
    let (f, out) = (std::cell::RefCell::new(Some(f)), std::cell::RefCell::new(None));
    let sink = |from: &mut dyn Read| -> io::Result<()> {
        let f = f.borrow_mut().take().ok_or_else(|| io::Error::other("read twice"))?;
        *out.borrow_mut() = Some(f(from)?);
        Ok(())
    };
    copy_out_with(&archive, &inner, Path::new(""), password_for(&archive, None).as_deref(), Copy { head: Some(&sink), unchecked: known, ..Copy::default() })?;
    out.into_inner().ok_or_else(|| io::Error::other("nothing read"))
}

/// `stream`, with the reader at byte `offset` of the file, and `f` told how many bytes were
/// unpacked to get there. A tar is read from a kept place before `offset` (`tar_index::entry_from`)
/// where there is one; any other archive unpacks the entry from its start up to `offset`
/// (zip's deflate, 7-Zip's LZMA and the like keep no decoder state to restart from). `known`: as
/// for `stream_in`.
pub fn stream_at<T>(path: &Path, offset: u64, f: impl FnOnce(&mut dyn Read, u64) -> io::Result<T>, known: bool) -> io::Result<T> {
    if offset > 0 {
        let (archive, inner, it, _held) = entry_of(path)?;
        if !it.locked
            && let Some(Kind::Tar(pack)) = kind(&archive)
            && let Some((mut r, unpacked)) = crate::tar_index::entry_from(&archive, pack, &inner, offset)?
        {
            return f(&mut r, unpacked);
        }
    }
    stream_in(
        path,
        |r| {
            let skipped = io::copy(&mut r.take(offset), &mut io::sink())?;
            f(r, skipped)
        },
        known,
    )
}

/// A name that is one file's in a folder: no `/` or `..`, and on Windows no `\\`, `:` (a drive
/// or a stream) or device name, which are only characters elsewhere.
fn one_name(n: &str) -> bool {
    !n.contains('/')
        && !(cfg!(windows) && (n.contains(['\\', ':']) || device(n)))
        && matches!(
            Path::new(n).components().collect::<Vec<_>>()[..],
            [std::path::Component::Normal(_)]
        )
}

/// A fresh folder of its own in `peek_folder` for what comes from `origin`: what is kept by a
/// copy's path, size and date (a listing, a preview, a ChessBase archive unpacked) is never
/// taken for a copy of something else of the same name, size and date (another commit's file,
/// another snapshot's, another archive's).
fn peek_folder_of(origin: impl std::hash::Hash) -> io::Result<PathBuf> {
    use std::hash::Hasher;
    let mut h = std::collections::hash_map::DefaultHasher::new();
    origin.hash(&mut h);
    let folder = peek_folder()?.join(format!("{:016x}", h.finish()));
    crate::fs::private_dir(&folder)?;
    Ok(folder)
}

/// One copy to look at made at a time: each starts in a fresh folder, which would take away
/// one still being written.
static PEEK_ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// `bytes`, from `origin`, written as a copy to look at named `name` (one name, else "file"),
/// in a fresh folder of its own for the origin and the bytes (`peek_folder_of`): a history's
/// file, a snapshot's diff, a report's text.
pub(crate) fn peek_write(origin: impl std::hash::Hash, name: &str, bytes: &[u8]) -> io::Result<PathBuf> {
    let _one = PEEK_ONE.lock().unwrap_or_else(|e| e.into_inner());
    let to = peek_folder_of((origin, bytes))?.join(if one_name(name) { name } else { "file" });
    std::fs::write(&to, bytes)?;
    Ok(to)
}

/// A fresh folder for this run's copy to look at (also a history's, `history::peek`): the copy
/// before it goes, and copies left by earlier runs go after a day.
pub(crate) fn peek_folder() -> io::Result<PathBuf> {
    // Tests run side by side in one process, each on its own thread: a folder each, so one
    // test's fresh folder never takes away the copy another is still reading.
    #[cfg(test)]
    return run_folder(&format!("peek-{:?}", std::thread::current().id()), true);
    #[cfg(not(test))]
    run_folder("peek", true)
}

/// This run's folder for what is made to show a locked file (an old picture's PNG): gone when
/// the run ends, never in the lasting preview cache.
pub fn locked_previews() -> io::Result<PathBuf> {
    run_folder("locked", false)
}

/// The runs' folders in `base` last written more than `age` ago, removed.
pub(crate) fn sweep(base: &Path, age: std::time::Duration) {
    sweep_but(base, age, None);
}

/// `sweep`, leaving the folder named `keep` (this run's own) whatever its age, and any a run
/// still alive holds (`spill::in_use`: a desktop app open for days keeps what it opened).
fn sweep_but(base: &Path, age: std::time::Duration, keep: Option<&str>) {
    for old in std::fs::read_dir(base).into_iter().flatten().flatten() {
        if keep.is_none_or(|k| old.file_name() != k)
            && crate::spill::alive_by_name(&old.file_name().to_string_lossy()) != Some(true)
            && old
            .metadata()
            .and_then(|m| m.modified())
            .is_ok_and(|t| t.elapsed().unwrap_or_default() > age)
        {
            let _ = std::fs::remove_dir_all(old.path());
        }
    }
}

/// This run's own folder in the cache's `sub`, for this user's eyes only (a copy may be of a
/// locked file). Folders left by runs that ended go after a day; `fresh` empties this run's too.
pub(crate) fn run_folder(sub: &str, fresh: bool) -> io::Result<PathBuf> {
    let base = crate::helper::folder()
        .ok_or_else(|| io::Error::other(crate::t!("err.no_cache_folder")))?
        .join(sub);
    // This run's own folder stays however long ago it last changed: what is in it may be in use.
    let me = crate::spill::run();
    sweep_but(&base, std::time::Duration::from_secs(24 * 3600), Some(me));
    let run = base.join(me);
    if fresh {
        let _ = std::fs::remove_dir_all(&run);
    }
    crate::fs::private_dir(&run)?;
    Ok(run)
}

/// `inner` (everything with "") out of `archive` to `to`, which is where it lands: the file, or
/// the folder it is unpacked into. What was written before it failed is the caller's to remove, who
/// made the folder `to` is in and knows whether others may write there. A password
/// that opened a locked file is kept for the rest of this run.
fn copy_out_with(
    archive: &Path,
    inner: &str,
    to: &Path,
    password: Option<&str>,
    how: Copy,
) -> io::Result<()> {
    // A move of a name the archive gives twice (a tar's, a 7z's) would take both entries out of
    // it and keep one: refused before anything is written (#1021).
    if how.whole && how.head.is_none() && !inner.is_empty() {
        let prefix = format!("{inner}/");
        let all = items(archive)?;
        let mut seen = std::collections::HashSet::new();
        if let Some(it) = all
            .iter()
            .filter(|it| !it.dir && (it.name == inner || it.name.starts_with(&prefix)))
            .find(|it| !seen.insert(it.name))
        {
            // Said as it is, not as a file in the way that is not there (#1269).
            return Err(io::Error::new(io::ErrorKind::AlreadyExists, crate::t!("archive.name_twice_move", "name" => it.name)));
        }
        // A zip's list can hide it: the zip crate reads such a name once.
        if kind(archive) == Some(Kind::Zip) {
            let z = zip::ZipArchive::new(BufReader::new(Joined::open(archive)?)).map_err(io::Error::other)?;
            zip_read_whole(archive, &z)?;
        }
    }
    let (mut any, mut used) = (false, false);
    copy_entries(archive, inner, to, password, how, &mut any, &mut used)?;
    if !any && !inner.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("{inner} is not in {}", archive.display()),
        ));
    }
    if let (true, Some(pw)) = (used, password) {
        remember(archive, pw);
    }
    Ok(())
}

/// How `copy_out_with` copies: `whole`, an entry below it that cannot come out is an error, not
/// left behind; `limit`, the most bytes it writes in all; `head`, where one file's bytes go
/// instead of the disk, nothing written (`head` keeps its first bytes, `stream` hands it on).
#[derive(Clone, Copy)]
struct Copy<'a> {
    whole: bool,
    limit: u64,
    head: Option<&'a dyn Fn(&mut dyn Read) -> io::Result<()>>,
    /// A locked 7z's file handed on as it unpacks, without the up-front read to its end that
    /// proves the password: the reader reads to the end itself and the checksum fails there.
    unchecked: bool,
    /// Only the entries it names come out, the rest are read past (`copy_out_files`).
    only: Option<&'a std::collections::HashSet<String>>,
    /// Told each file written whole: the path asked for, and the one it took (`name (2)` beside
    /// a name that differs only in case, on a file system that ignores it).
    wrote: Option<&'a dyn Fn(&Path, &Path)>,
    /// Where each pass through the archive and each tar header read is counted, as items.
    work: Option<&'a Work>,
}

impl Default for Copy<'_> {
    fn default() -> Self {
        Copy {
            whole: false,
            limit: u64::MAX,
            head: None,
            unchecked: false,
            only: None,
            wrote: None,
            work: None,
        }
    }
}

fn copy_entries(
    archive: &Path,
    inner: &str,
    to: &Path,
    password: Option<&str>,
    how: Copy,
    any: &mut bool,
    used: &mut bool,
) -> io::Result<()> {
    let none = Work::default();
    let work = how.work.unwrap_or(&none);
    // A pass through the archive.
    work.made(1);
    #[cfg(test)]
    PASSES.with(|n| n.set(n.get() + 1));
    let prefix = format!("{inner}/");
    let below = |name: &str| inner.is_empty() || name == inner || name.starts_with(&prefix);
    // Where an entry lands, never outside `to`: `..` and absolute parts are refused (on Windows
    // also a drive or a `\\`, which are only characters elsewhere).
    let place = |name: &str| -> Option<PathBuf> {
        if how.only.is_some_and(|only| !only.contains(name)) {
            return None;
        }
        let rest = if inner.is_empty() {
            name
        } else if name == inner {
            ""
        } else {
            name.strip_prefix(&prefix)?
        };
        let mut p = to.to_path_buf();
        for part in rest.split('/').filter(|p| !p.is_empty()) {
            if part == ".." || (cfg!(windows) && (part.contains(['\\', ':']) || device(part))) {
                return None;
            }
            p.push(part);
        }
        Some(p)
    };
    // The folders an entry lands in, never through a link put there meanwhile; `to` itself may be
    // one only where the caller names a folder that is there.
    let root = if inner.is_empty() || how.only.is_some() { to } else { to.parent().unwrap_or(to) };
    let folders = |dir: &Path| std::fs::create_dir_all(root).and_then(|()| folders_in(root, dir));
    // An entry below `inner` that is not copied: left out, or for `whole` the copy fails.
    let skip = |name: &str| -> io::Result<()> {
        if how.whole && below(name) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("{name} cannot come out of the archive here, so nothing was moved"),
            ));
        }
        Ok(())
    };
    let left = std::cell::Cell::new(how.limit);
    // Files written whole, and whether all those `only` names are: nothing after them is read.
    let out = std::cell::Cell::new(0usize);
    let all_out = || how.only.is_some_and(|only| out.get() >= only.len());
    let written = std::cell::RefCell::new(Written::default());
    // `secs`: the entry's modified time, which the file out of the archive keeps (0: none).
    // Written under a passing name (noted, so a kill leaves nothing that looks whole) and given
    // its own only when whole.
    // `fill` writes the file into the new one beside it and says how large it is.
    let write_as = |path: &Path, secs: u64, fill: &mut dyn FnMut(&mut File) -> io::Result<u64>| -> io::Result<()> {
        if let Some(parent) = path.parent() {
            folders(parent)?;
        }
        // A name given twice: the later entry takes the earlier one's place, as tar does.
        let again = written.borrow().took(path).cloned();
        let asked = path;
        let free;
        let path = match &again {
            // A move takes the name out of the archive next, both entries: the earlier one
            // would be lost, so it is refused as before.
            Some(_) if how.whole => return Err(crate::fs::exists(path)),
            Some(took) => took.as_path(),
            None if std::fs::symlink_metadata(path).is_err() => path,
            // Only its case (or Unicode form) differs from one written here, on a file system
            // that ignores those: both kept, the later as `name (2).ext`, as a copy keeps both.
            None if written.borrow().like_one_written(path) => {
                free = written.borrow_mut().free(path);
                &free
            }
            None => return Err(crate::fs::exists(path)),
        };
        let tmp = crate::fs::beside(path);
        let mut f = File::create_new(&tmp)?;
        // A file stopped or failed half way goes.
        let n = fill(&mut f).inspect_err(|_| crate::fs::remove_passing(&tmp))?;
        if n > left.get() {
            drop(f);
            crate::fs::remove_passing(&tmp);
            return Err(too_large(
                &path.file_name().unwrap_or_default().to_string_lossy(),
            ));
        }
        left.set(left.get() - n);
        if secs > 0 {
            let _ = f.set_modified(crate::fs::epoch(secs));
        }
        // A move takes it out of the archive next: on the disk first, as a move across disks.
        if how.whole {
            crate::fs::sync_file(&f).inspect_err(|_| crate::fs::remove_passing(&tmp))?;
        }
        drop(f);
        if again.is_some() {
            // The one written before it may forbid its deleting, as `tmp` may (ZFS).
            crate::fs::acl_aside(path, || crate::fs::acl_aside(&tmp, || crate::fs::replace_held(&tmp, path)))
        } else {
            crate::fs::put(&tmp, path)
        }
        .inspect_err(|_| crate::fs::remove_passing(&tmp))?;
        if again.is_none() {
            written.borrow_mut().note(asked, path);
            out.set(out.get() + 1);
            if let Some(wrote) = how.wrote {
                wrote(asked, path);
            }
        }
        Ok(())
    };
    let write = |path: &Path, from: &mut dyn Read, secs: u64| -> io::Result<()> {
        if let Some(sink) = how.head {
            return sink(from);
        }
        // Stop is looked at on every read.
        write_as(path, secs, &mut |f| io::copy(&mut crate::stop::Reader((&mut *from).take(left.get().saturating_add(1))), f))
    };
    // The path a file asked for at `path` was written to: `name (2)` where only its case differs.
    #[cfg(unix)]
    let took = |path: &Path| written.borrow().took(path).cloned().unwrap_or_else(|| path.to_path_buf());
    let k = kind(archive).ok_or_else(|| not_archive(archive))?;
    if k == Kind::Image {
        // Folders made here, files read out of their layers, each layer once at most.
        let tree = crate::container_image::tree(archive)?;
        let mut files = vec![];
        for (name, n) in tree.files.iter().filter(|(name, _)| below(name)) {
            let Some(path) = place(name) else {
                skip(name)?;
                continue;
            };
            *any = true;
            match n.src {
                None => folders(&path)?,
                Some(src) => files.push((src, path, n.mode, n.modified)),
            }
        }
        let wanted: Vec<_> = files.iter().map(|(src, path, _, secs)| (*src, path.clone(), *secs)).collect();
        crate::container_image::read_out(archive, &wanted, &write)?;
        // A script stays one; nothing but the permission bits is taken.
        #[cfg(unix)]
        for (_, path, mode, _) in files.iter().filter(|(_, _, m, _)| how.head.is_none() && m & 0o111 != 0) {
            keep_mode(&took(path), *mode)?;
        }
        return Ok(());
    }
    if k == Kind::Mbox {
        // Each message is its bytes in the mailbox, under the name it is listed by.
        let all = messages(archive)?;
        let digits = all.len().to_string().len().max(3);
        let mut f = File::open(archive)?;
        // All of it: a message that cannot be written is left out and counted, the rest come.
        let mut skipped = 0u64;
        for (i, m) in all.iter().enumerate() {
            let name = message_name(i, digits, m);
            if !below(&name) {
                continue;
            }
            let Some(path) = place(&name) else { continue };
            *any = true;
            f.seek(io::SeekFrom::Start(m.start))?;
            match write(&path, &mut (&mut f).take(m.len), m.secs.max(0) as u64) {
                Err(e) if inner.is_empty() && !crate::stop::asked() => {
                    let _ = (e, std::fs::remove_file(&path));
                    skipped += 1;
                }
                r => r?,
            }
        }
        if skipped > 0 {
            return Err(io::Error::other(crate::tn!("archive.messages_skipped", skipped)));
        }
        return Ok(());
    }
    if k == Kind::Disk {
        // What is listed decides (the names 7-Zip would take as they are): a file is streamed
        // out, a folder (or all of it) unpacked through a folder of its own.
        let all = items(archive)?;
        let file = all.iter().find(|it| it.name == inner && !it.dir);
        if let Some(it) = file {
            *any = true;
            let path = place(it.name).ok_or_else(|| io::Error::other(crate::t!("disk_image.read_only")))?;
            return crate::disk_image::read_file(archive, inner, it.size, &mut |r| write(&path, r, it.modified));
        }
        if !inner.is_empty() && !all.iter().any(|it| it.name.starts_with(&prefix)) {
            return Ok(());
        }
        *any = true;
        if inner.is_empty() {
            // `to` is the folder made for it (`extract`): unpacked next to it, then in its place.
            std::fs::remove_dir(to)?;
        }
        // p7zip takes them one by one, from what is listed (no links: they are left out).
        let entries: Vec<crate::disk_image::Entry> = all
            .iter()
            .filter(|it| below(it.name))
            .map(|it| crate::disk_image::Entry {
                name: it.name.to_string(),
                size: it.size,
                dir: it.dir,
                modified: it.modified,
                link: false,
            })
            .collect();
        return crate::disk_image::copy_tree(archive, inner, &entries, to);
    }
    if let Kind::Ro(format) = k {
        // Each entry below `inner` in order; a file read only when it comes out.
        let pick = |e: &crate::archive_ro::Entry| e.file && below(&e.name) && how.only.is_none_or(|only| only.contains(&e.name));
        let mut done = false;
        crate::archive_ro::each(open_raw(archive)?, archive, format, &pick, &mut |e, from| {
            if !below(&e.name) {
                return Ok(true);
            }
            let Some(path) = place(&e.name) else {
                skip(&e.name)?;
                return Ok(true);
            };
            *any = true;
            if e.dir {
                // A file read for its bytes makes nothing, a crafted folder below it neither.
                if how.head.is_none() {
                    folders(&path)?;
                }
            } else if e.file {
                let mut from = Noting { from, left: e.size, failed: false };
                write(&path, &mut from, e.modified).map_err(|err| copy_error(err, &from, false))?;
                // A program stays one; nothing but the permission bits is taken.
                #[cfg(unix)]
                if how.head.is_none() && e.mode & 0o111 != 0 {
                    keep_mode(&took(&path), e.mode)?;
                }
                // The one file asked for is out (or all those `only` names): nothing after it is read.
                done = e.name == inner || all_out();
            } else {
                // A link or a device: not made here.
                skip(&e.name)?;
            }
            Ok(!done)
        })?;
        return Ok(());
    }
    if k == Kind::Zip {
        // One file, not locked: found in the directory as it is gone through, and unpacked from
        // its place, without building the whole directory (`zip_dir`).
        let mut file = BufReader::new(Joined::open(archive)?);
        // Not for a list of files (`only`): `inner` is then their folder, never one file.
        let one = match (!inner.is_empty() && how.only.is_none()).then(|| crate::zip_dir::find(&mut file, inner, listed_twice(archive, &|n| n == inner)?)) {
            Some(Ok(c)) => c.filter(|c| !c.encrypted()),
            Some(Err(e)) if !crate::zip_dir::is_unsure(&e) => return Err(e),
            _ => None,
        };
        if let Some(c) = one {
            let Some(path) = place(&c.name) else {
                return skip(&c.name);
            };
            *any = true;
            let mut e = c.open(&mut file)?;
            let mut from = Noting {
                from: &mut e,
                left: c.size,
                failed: false,
            };
            if let Err(err) = write(&path, &mut from, c.modified().map_or(0, unix)) {
                return Err(copy_error(err, &from, false));
            }
            #[cfg(unix)]
            if let Some(m) = c.unix_mode().filter(|m| how.head.is_none() && m & 0o111 != 0) {
                keep_mode(&took(&path), m)?;
            }
            return Ok(());
        }
        let mut z = zip::ZipArchive::new(file).map_err(io::Error::other)?;
        // One file asked for: that entry alone, never the entries below a folder of its name.
        let one = (!inner.is_empty())
            .then(|| z.index_for_name(inner))
            .flatten()
            .filter(|&i| z.by_index_raw(i).is_ok_and(|e| !e.is_dir()));
        // Files that share their packed bytes unpack to many times the zip (a few kilobytes to
        // gigabytes): one file of such a zip may come out, not a folder of them.
        // Files named one by one (`only`) come out as each alone would.
        if one.is_none() && how.only.is_none() && z.has_overlapping_files().map_err(io::Error::other)? {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                crate::t!("archive.overlapping"),
            ));
        }
        for i in one.map_or(0..z.len(), |i| i..i + 1) {
            let (name, dir, encrypted, mode, secs) = {
                let e = z.by_index_raw(i).map_err(io::Error::other)?;
                (
                    e.name()
                        .map_err(io::Error::other)?
                        .trim_end_matches('/')
                        .to_string(),
                    e.is_dir(),
                    e.encrypted(),
                    e.unix_mode(),
                    e.last_modified().map_or(0, unix),
                )
            };
            let Some(path) = place(&name) else {
                skip(&name)?;
                continue;
            };
            *any = true;
            if dir {
                if how.head.is_none() {
                    folders(&path)?;
                }
                continue;
            }
            let mut e = match (encrypted, password) {
                (true, None) => return Err(locked()),
                (true, Some(pw)) => z.by_index_decrypt(i, pw.as_bytes()).map_err(|e| match e {
                    zip::result::ZipError::InvalidPassword => locked(),
                    e => io::Error::other(e),
                })?,
                (false, _) => z.by_index(i).map_err(io::Error::other)?,
            };
            crate::zip_dir::readable(&e)?;
            // A wrong ZipCrypto password is only seen in what comes out: the check fails.
            let size = e.size();
            if encrypted && how.head.is_some() && size > PEEK_MAX {
                return Err(too_large(&name));
            }
            let mut from = Noting {
                from: &mut e,
                left: size,
                failed: false,
            };
            if let Err(err) = write(&path, &mut from, secs) {
                return Err(copy_error(err, &from, encrypted));
            }
            // Only a head kept: the rest read too, so the checksum at the end is checked.
            if encrypted
                && how.head.is_some()
                && let Err(err) = io::copy(&mut crate::stop::Reader(&mut from), &mut io::sink())
            {
                return Err(copy_error(err, &from, encrypted));
            }
            // A script stays one; nothing but the permission bits is taken.
            #[cfg(unix)]
            if let Some(m) = mode.filter(|m| how.head.is_none() && m & 0o111 != 0) {
                keep_mode(&took(&path), m)?;
            }
            #[cfg(not(unix))]
            let _ = mode;
            *used |= encrypted;
            if name == inner || all_out() {
                break;
            }
        }
    } else if k == Kind::SevenZ {
        // One file, not locked: through the list read as it is unpacked, its block unpacked
        // up to it (`seven_list`), however long the list; else by the crate.
        if !inner.is_empty() && how.only.is_none() {
            // Through Stop: the block is unpacked up to the file, which a Stop ends (#1449).
            let mut file = BufReader::new(crate::stop::Reader(Joined::open(archive)?));
            match crate::seven_list::find(&mut file, inner) {
                Ok(Some((l, i))) if !l.locked() => {
                    let e = &l.entries[i];
                    if let Ok(mut from) = l.open(&mut file, e) {
                        let Some(path) = place(inner) else {
                            return skip(inner);
                        };
                        *any = true;
                        let mut from = Noting {
                            from: &mut from,
                            left: e.size,
                            failed: false,
                        };
                        return write(&path, &mut from, e.modified).map_err(|err| copy_error(err, &from, false));
                    }
                }
                Err(e) if crate::stop::is(&e) => return Err(e),
                // Not read there (or found broken there): the crate's say.
                _ => {}
            }
        }
        let mut r = seven(archive, password)?;
        let locked = seven_locked(r.archive());
        let mut failed = None;
        // Files named `inner` its block gives before the one asked for (its last): read past.
        let past = std::cell::Cell::new(0usize);
        let mut each = |e: &sevenz_rust2::ArchiveEntry,
                        from: &mut dyn Read|
         -> Result<bool, sevenz_rust2::Error> {
            if failed.is_some() || all_out() {
                return Ok(false);
            }
            let name = e.name.replace('\\', "/").trim_end_matches('/').to_string();
            let earlier = !e.is_directory && name == inner && past.get() > 0;
            past.set(past.get() - usize::from(earlier));
            // Read past, not skipped: in a solid 7z the next entry comes from the same stream.
            let Some(path) = place(&name).filter(|_| !earlier) else {
                if let Err(err) = if earlier { Ok(()) } else { skip(&name) } {
                    failed = Some(err);
                    return Ok(false);
                }
                // Stopped: said as Stop, not through the crate (which takes it for a wrong password).
                return match io::copy(&mut crate::stop::Reader(from), &mut io::sink()) {
                    Ok(_) => Ok(true),
                    Err(err) if crate::stop::is(&err) => {
                        failed = Some(err);
                        Ok(false)
                    }
                    Err(err) => Err(err.into()),
                };
            };
            *any = true;
            let mut from = Noting {
                from,
                left: e.size,
                failed: false,
            };
            // Locked, only a head asked for: read to its end too, as a zip's, since AES has no
            // check of the password but the checksum at the end.
            let check = locked && how.head.is_some() && !how.unchecked && !e.is_directory;
            if check && e.size > PEEK_MAX {
                failed = Some(too_large(&name));
                return Ok(false);
            }
            let done = if e.is_directory {
                if how.head.is_none() { folders(&path) } else { Ok(()) }
            } else {
                write(&path, &mut from, seven_secs(e))
            }
            .and_then(|()| if check { io::copy(&mut crate::stop::Reader(&mut from), &mut io::sink()).map(drop) } else { Ok(()) });
            if let Err(err) = done {
                failed = Some(copy_error(err, &from, locked));
                return Ok(false);
            }
            // The one file asked for is out (or all those `only` names): nothing after it is unpacked.
            Ok((e.is_directory || name != inner) && !all_out())
        };
        // One file: only its own block is unpacked, not those before it (a 7z in many blocks).
        let a = r.archive();
        let pw = seven_password(password);
        // Files of a list: only their blocks are unpacked, each once, in order.
        if let Some(only) = how.only {
            let wanted: Vec<usize> = (0..a.files.len()).filter(|&i| !a.files[i].is_directory && only.contains(&a.files[i].name.replace('\\', "/"))).collect();
            let mut blocks: Vec<usize> = wanted.iter().filter_map(|&i| a.stream_map.file_block_index[i]).collect();
            blocks.sort_unstable();
            blocks.dedup();
            // Failed, stopped or all out: `each` said so, no block after is unpacked.
            for b in blocks {
                if !sevenz_rust2::BlockDecoder::new(1, b, a, &pw, &mut Joined::open(archive)?).for_each_entries(&mut each).map_err(seven_error)? {
                    break;
                }
            }
            // An empty file is in no block.
            for i in wanted.into_iter().filter(|&i| a.stream_map.file_block_index[i].is_none()) {
                each(&a.files[i], &mut io::empty()).map_err(seven_error)?;
            }
            if let Some(err) = failed {
                return Err(err);
            }
            *used |= locked;
            return Ok(());
        }
        // A name given twice: its later file, as an extract leaves it.
        let named = |f: &sevenz_rust2::ArchiveEntry| !f.is_directory && f.name.replace('\\', "/").trim_end_matches('/') == inner;
        let one = a.files.iter().rposition(named);
        match one.map(|i| (i, a.stream_map.file_block_index[i])) {
            Some((i, Some(b))) => {
                past.set((0..i).filter(|&j| named(&a.files[j]) && a.stream_map.file_block_index[j] == Some(b)).count());
                sevenz_rust2::BlockDecoder::new(1, b, a, &pw, &mut Joined::open(archive)?)
                    .for_each_entries(&mut each)
                    .map(drop)
            }
            // An empty file is in no block.
            Some((i, None)) => each(&a.files[i], &mut io::empty()).map(drop),
            None => r.for_each_entries(each),
        }
        .map_err(seven_error)?;
        if let Some(err) = failed {
            return Err(err);
        }
        *used |= locked;
    } else {
        // One file of a compressed tar: from a place before it, when its place is known and the
        // file can be unpacked from there (an xz in blocks, a gzip or a zstd of frames listed
        // whole before), not from the start.
        let Kind::Tar(pack) = k else { unreachable!() };
        // A name given twice: only its last file comes out, as tar gives it. How many files of
        // each name wanted this pass still meets (none wanted: a folder or all of it, where the
        // later takes the earlier's place as it is written).
        let wanted = |n: &str| how.only.map_or(!inner.is_empty() && n == inner, |only| only.contains(n));
        let kept = crate::tar_index::load(archive, work);
        let mut left = match &kept {
            Some(all) => {
                let mut left = std::collections::HashMap::<String, usize>::new();
                for l in all.iter().filter(|l| l.file && wanted(&l.name)) {
                    *left.entry(l.name.clone()).or_default() += 1;
                }
                left
            }
            // Counted only when the list gives one twice: else one file is read up to it and no
            // further, as before.
            None if (how.only.is_some() || !inner.is_empty()) && listed_twice(archive, &wanted)? => {
                tar_files_named(archive, k, &wanted, work)?
            }
            None => Default::default(),
        };
        // From a place before the one file (its last), or before the first of a list's files, when
        // all their places are known.
        let start = kept.and_then(|all| match how.only {
            None => all.iter().rfind(|l| l.name == inner && l.file).map(|l| (l.at, true)),
            Some(only) => {
                let wanted: Vec<_> = all.iter().filter(|l| l.file && only.contains(&l.name)).collect();
                let all_known = only.iter().all(|n| left.contains_key(n));
                if all_known { wanted.into_iter().map(|l| (l.at, false)).min() } else { None }
            }
        });
        let from = start
            .map(|(at, last)| -> io::Result<Option<(Box<dyn Read>, u64)>> {
                Ok(match crate::tar_index::from(archive, pack, at)? {
                    Some((mut r, skip)) => {
                        if io::copy(&mut (&mut r).take(skip), &mut io::sink())? != skip {
                            return Err(io::ErrorKind::UnexpectedEof.into());
                        }
                        // From the last file of that name: the only one this pass meets.
                        if last {
                            left.insert(inner.to_string(), 1);
                        }
                        Some((r, at))
                    }
                    None => None,
                })
            })
            .transpose()?
            .flatten();
        // Where the stream starts in the tar as stored, for a sparse file's data.
        let stored = std::cell::RefCell::new(Stored::new(archive, pack));
        let (mut tar, spot, base) = match from {
            Some((r, at)) => {
                let r = PaxSized::new(Fwd(r));
                let spot = r.spot();
                (tar::Archive::new(Box::new(r) as Box<dyn ReadSeek>), spot, at)
            }
            None => {
                let (tar, spot) = tar_reader_noting(archive, k, None, work)?;
                (tar, spot, 0)
            }
        };
        tar_named(tar.entries_with_seek()?, work, |name, _, e| {
            let Some(path) = place(&name) else {
                skip(&name)?;
                return Ok(true);
            };
            *any = true;
            let t = e.header().entry_type();
            if t.is_dir() {
                if how.head.is_none() {
                    folders(&path)?;
                }
            } else if t.is_file() {
                // Read past: a later file of this name comes out instead.
                if let Some(n) = left.get_mut(&name) {
                    *n = n.saturating_sub(1);
                    if *n > 0 {
                        return Ok(true);
                    }
                }
                let (secs, mode) = (e.header().mtime().unwrap_or(0), e.header().mode().ok());
                match spot.sparse().filter(|_| how.head.is_none()) {
                    // Its holes kept as holes, if the disk has room for it; its data read where
                    // it is stored, and the entry passed over.
                    Some(s) => write_as(&path, secs, &mut |f| {
                        if s.real <= how.limit {
                            let name = path.file_name().unwrap_or_default().to_string_lossy();
                            stored.borrow_mut().sparse_into(f, path.parent().unwrap_or(Path::new(".")), &name, &s, base + s.data)?;
                        }
                        Ok(s.real)
                    })?,
                    None => write(&path, e, secs)?,
                }
                // A program stays one, as Extract keeps it; nothing but the permission bits is
                // taken.
                #[cfg(unix)]
                if let Some(m) = mode.filter(|m| how.head.is_none() && m & 0o111 != 0) {
                    keep_mode(&took(&path), m)?;
                }
                #[cfg(not(unix))]
                let _ = mode;
                // The one file asked for is out (or all those `only` names): nothing after it is unpacked.
                if name == inner || all_out() {
                    return Ok(false);
                }
            } else {
                // A link or a device: not made here.
                skip(&name)?;
            }
            Ok(true)
        })?;
    }
    Ok(())
}

/// A zip that gives a file's name twice, which the zip crate reads once: written anew (or with
/// the name taken out) it would lose one, so that is refused. A folder given twice loses nothing.
fn zip_read_whole<R: Read + Seek>(archive: &Path, z: &zip::ZipArchive<R>) -> io::Result<()> {
    if !z.has_duplicate_names() || crate::zip_dir::only_folders_twice(&mut BufReader::new(Joined::open(archive)?), z.len())? {
        return Ok(());
    }
    Err(io::Error::new(io::ErrorKind::InvalidData, crate::t!("archive.zip_name_twice")))
}

/// `p` as a file system that ignores case (and Unicode form) sees it.
pub(crate) fn fold(p: &Path) -> String {
    use unicode_normalization::UnicodeNormalization;
    p.to_string_lossy().nfc().collect::<String>().to_lowercase()
}

#[cfg(test)]
thread_local! {
    /// The archive's list goes from memory just before `listed_twice` looks, as another
    /// archive's list pushes it out (`LAST_KEPT`).
    static PUSHED_OUT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Whether the archive's list gives a name `wanted` twice (a file, a link or a device; not a
/// folder). Known without reading when it was listed whole in this run (`TWICE`, which outlives
/// the list in memory); else listed again (a compressed tar from its kept list, if any): never
/// taken for "no", so one file of an archive not yet listed reads all its headers once.
pub(crate) fn listed_twice(archive: &Path, wanted: &dyn Fn(&str) -> bool) -> io::Result<bool> {
    #[cfg(test)]
    if PUSHED_OUT.get() {
        uncache(archive);
    }
    let stamp = stamp(archive)?;
    let known = TWICE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .find(|(p, s, ..)| p == archive && *s == stamp)
        .map(|(_, _, names, _)| names.clone());
    if let Some(names) = known {
        return Ok(names.iter().any(|n| wanted(n)));
    }
    let all = items(archive)?;
    let mut seen = std::collections::HashSet::new();
    Ok(all.iter().filter(|it| !it.dir && wanted(it.name)).any(|it| !seen.insert(it.name)))
}

/// How many files (not folders, links or devices) of each name `wanted` a tar holds: a pass
/// over its headers, past the data (a plain tar's by seeking).
fn tar_files_named(archive: &Path, k: Kind, wanted: &dyn Fn(&str) -> bool, work: &Work) -> io::Result<std::collections::HashMap<String, usize>> {
    let mut left = std::collections::HashMap::<String, usize>::new();
    let mut count = |name: String, file: bool| {
        if file && wanted(&name) {
            *left.entry(name).or_default() += 1;
        }
        Ok(true)
    };
    if k == Kind::Tar(Pack::None) {
        let mut tar = tar::Archive::new(PaxSized::new(BufReader::new(File::open(archive)?)));
        tar_named(tar.entries_with_seek()?, work, |n, _, e| count(n, e.header().entry_type().is_file()))?;
    } else {
        let mut tar = tar_reader(archive, k)?;
        tar_named(tar.entries_with_seek()?, work, |n, _, e| count(n, e.header().entry_type().is_file()))?;
    }
    Ok(left)
}

/// What goes into an archive being written: a file from disk, or a folder with its own time
/// (none: a folder made in the archive, dated now).
#[derive(Clone)]
enum New {
    File(PathBuf),
    Dir(Option<std::time::SystemTime>),
}

/// A zip's date and time (local, without a zone) from seconds since the Unix epoch.
fn zip_time(secs: u64) -> zip::DateTime {
    let Some(l) = jiff::Timestamp::from_second(secs as i64).ok().map(|t| t.to_zoned_datetime(jiff::tz::TimeZone::system())) else {
        return zip::DateTime::default();
    };
    zip::DateTime::from_date_and_time(
        l.year() as u16,
        l.month() as u8,
        l.day() as u8,
        l.hour() as u8,
        l.minute() as u8,
        l.second() as u8,
    )
    .unwrap_or_default()
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// A folder's time for an entry: its own, or now.
fn dir_secs(t: Option<std::time::SystemTime>) -> u64 {
    t.and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or_else(now_secs, |d| d.as_secs())
}

fn modified(path: &Path) -> u64 {
    std::fs::metadata(path)
        .ok()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs())
}

/// How a 7z is locked with `pw`: AES-256, its key made with 2^19 rounds as 7-Zip makes it (the
/// crate's default since 0.30, set here all the same: before, its 2^8 made guessing the password
/// two thousand times cheaper), then LZMA2.
pub(crate) fn seven_locking(pw: &str) -> Vec<sevenz_rust2::EncoderConfiguration> {
    let mut aes =
        sevenz_rust2::encoder_options::AesEncoderOptions::new(sevenz_rust2::Password::from(pw));
    aes.num_cycles_power = 19;
    vec![aes.into(), sevenz_rust2::EncoderMethod::LZMA2.into()]
}

/// One archive is written at a time: two changes to one archive at once would each write it
/// anew from the same old one, and the change done last would drop the other.
// ponytail: one lock for all archives; a lock per archive if two panes ever wait on each other.
static WRITING: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// The same across processes (the desktop app and the terminal app, two windows): a lock on a
/// file in Coxswain's cache folder, held while the returned file is open. `None` when there is
/// no cache folder to hold it.
fn writing_lock() -> io::Result<Option<File>> {
    let Some(dir) = crate::helper::folder() else {
        return Ok(None);
    };
    crate::fs::private_dir(&dir)?;
    let f = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(dir.join("archive-writing.lock"))?;
    f.lock()?;
    Ok(Some(f))
}

/// What the pack and copy dialogs say when the disk may be short of room to write `sources`
/// into `archive` (a new one, or one that is there): it is written beside it first, and one that
/// is there takes a second copy of itself while that runs. `None`: room enough, or not known.
pub fn short_of_room(archive: &Path, sources: &[PathBuf]) -> Option<String> {
    // Written beside the archive a link leads to, as `rewrite` writes it.
    let real = crate::fs::canonical(archive).unwrap_or_else(|_| archive.to_path_buf());
    let free = crate::fs::free_space(real.parent()?)?;
    let have = std::fs::metadata(archive).map_or(0, |m| m.len());
    // ponytail: walks the sources when the dialog opens; the sizes kept by `sizes` if a huge
    // tree makes that slow.
    let new: u64 = sources.iter().map(|s| crate::fs::dir_size(s).0).sum();
    let need = have.saturating_add(new);
    (need > free).then(|| {
        crate::t!("archive.room_short", "need" => crate::settings::human(need), "free" => crate::settings::human(free))
    })
}

/// Date `tmp`, the archive written anew, after `archive` as it was. Every list kept of an
/// archive (this run's, the compressed tars' index kept between runs, another app's) is told
/// apart by its size and modified time; Windows dates a file by a clock that moves in ticks of
/// up to 16 ms, so a rewrite of the same size within one (a renamed tar, a short name moved)
/// looked unchanged and showed its old contents. Up a millisecond, or two seconds where the
/// file system keeps no finer time (FAT).
fn dated_after(tmp: &Path, archive: &Path) {
    let Ok(old) = std::fs::metadata(archive).and_then(|m| m.modified()) else {
        return;
    };
    let Ok(f) = File::options().write(true).open(tmp) else {
        return;
    };
    for step in [1, 2000] {
        if f.metadata().and_then(|m| m.modified()).is_ok_and(|t| t > old) {
            break;
        }
        let _ = f.set_modified(old + std::time::Duration::from_millis(step));
    }
}

/// Write `archive` anew: each old entry by what `keep` says of its name (`None`: left out,
/// `Some(name)`: kept under that name, as it was, locked or not), then `add`. Into a new
/// file first, which then takes the old one's place, so a failure leaves the archive whole.
/// A 7z with locked contents is read with `password` (or the one remembered), which is then
/// kept for this run. A new archive (`create`) is locked with `password`, if any, and a new
/// 7z's names too with `hide_names`. `names`, when given, checks the entries the archive has
/// once no other program writes it, and refuses as its caller's own check did; a folder in
/// `add` that is there by then is not written twice.
fn rewrite(
    archive: &Path,
    keep: &dyn Fn(&str) -> Option<String>,
    add: &[(String, New)],
    password: Option<&str>,
    hide_names: bool,
    names: Option<&dyn Fn(&Items) -> io::Result<()>>,
) -> io::Result<()> {
    let k = kind(archive).ok_or_else(|| not_archive(archive))?;
    // As `read_only` says: a container image is a tar written by its own rules, never anew.
    if matches!(k, Kind::Disk | Kind::Mbox | Kind::Image | Kind::Ro(_)) || in_parts(archive) || split_zip(archive) {
        return Err(crate::disk_image::read_only());
    }
    #[cfg(test)]
    if let Some(meanwhile) = BEFORE_WRITING.take() {
        meanwhile();
    }
    let _one = WRITING.lock().unwrap_or_else(|e| e.into_inner());
    let _all = writing_lock()?;
    #[cfg(test)]
    REWRITES.with(|n| n.set(n.get() + 1));
    // Checked again here, as the archive is now: two adds of one name could both pass their
    // check before the lock, and the second then wrote the name twice (#1714).
    let exists = archive.exists();
    // Written where a link to it leads: the link stays a link, and the archive it names is the
    // one changed (#1811). Read by that path too, so a link changed meanwhile cannot make what
    // is read and what is written two files; passwords are kept by the path it was given.
    let real = if exists { crate::fs::canonical(archive).unwrap_or_else(|_| archive.to_path_buf()) } else { archive.to_path_buf() };
    let was = if exists { Some(file_id(&real)?) } else { None };
    let add: Vec<&(String, New)> = match names {
        Some(check) if exists => {
            // By the name it was given, as its kind was told (`still_there` guards the swap).
            let now = items(archive)?;
            check(&now)?;
            let have: std::collections::HashSet<&str> = now.iter().map(|it| it.name).collect();
            add.iter().filter(|(n, new)| !(matches!(new, New::Dir(_)) && have.contains(n.as_str()))).collect()
        }
        _ => add.iter().collect(),
    };
    let name = real.file_name().unwrap_or_default().to_string_lossy();
    // Passing names with the run's own name: apps that do not share the lock above (a Flatpak's
    // own cache folder, another user or machine on a shared folder) never write into each
    // other's. Noted in this run's list, so what a crash left goes at the next start.
    let me = crate::spill::run();
    crate::spill::staging_in(real.parent().unwrap_or(Path::new(".")));
    let tmp = real.with_file_name(format!(".{name}.{me}.coxswain-tmp"));
    let mut used = false;
    let written = (|| -> io::Result<()> {
        if k == Kind::Zip {
            let mut w = zip::ZipWriter::new(create_fresh(&tmp, exists.then_some(&real))?);
            // New files go into a locked zip locked too, with its password; a wrong one, or
            // none, is refused, so the apps ask.
            let mut pw = if exists {
                None
            } else {
                password.map(String::from)
            };
            used = pw.is_some();
            if exists {
                let mut z = zip::ZipArchive::new(BufReader::new(Joined::open(&real)?))
                    .map_err(io::Error::other)?;
                zip_read_whole(&real, &z)?;
                let mut first_locked = None;
                for i in 0..z.len() {
                    crate::stop::check()?;
                    let e = z.by_index_raw(i).map_err(io::Error::other)?;
                    if e.encrypted() && !e.is_dir() {
                        first_locked.get_or_insert(i);
                    }
                    let full = e.name().map_err(io::Error::other)?;
                    let old = full.trim_end_matches('/').to_string();
                    let slash = full.ends_with('/');
                    // Locked the old way (ZipCrypto): the crate's raw copy drops that lock and
                    // leaves the bytes scrambled, so the file is read with the password and
                    // locked anew with AES-256 (as new files are). Without one: ask.
                    let old_lock = e.encrypted()
                        && !e.is_dir()
                        && zip::read::HasZipMetadata::get_metadata(&e)
                            .aes_settings()
                            .is_none();
                    match keep(&old) {
                        Some(new) if old_lock => {
                            drop(e);
                            let given = password_for(archive, password).ok_or_else(locked)?;
                            let mut from =
                                z.by_index_decrypt(i, given.as_bytes()).map_err(|e| {
                                    if matches!(e, zip::result::ZipError::InvalidPassword) {
                                        locked()
                                    } else {
                                        io::Error::other(e)
                                    }
                                })?;
                            crate::zip_dir::readable(&from)?;
                            let opts = zip::write::SimpleFileOptions::default()
                                .compression_method(zip::CompressionMethod::Deflated)
                                .last_modified_time(from.last_modified().unwrap_or_default())
                                .with_aes_encryption(zip::AesMode::Aes256, &given);
                            #[cfg(unix)]
                            let opts = match from.unix_mode() {
                                Some(m) => opts.unix_permissions(m),
                                None => opts,
                            };
                            w.start_file(new, opts).map_err(io::Error::other)?;
                            // A wrong password the check byte let through fails the checksum here.
                            io::copy(&mut from, &mut w).map_err(|_| locked())?;
                            used = true;
                            Ok(())
                        }
                        Some(new) if new == old => w.raw_copy_file(e).map_err(io::Error::other),
                        Some(new) => w
                            .raw_copy_file_rename(e, if slash { format!("{new}/") } else { new.clone() })
                            .map_err(|e| zip_error(e, &new, archive)),
                        None => Ok(()),
                    }?;
                }
                if let (Some(i), true) = (
                    first_locked,
                    add.iter().any(|(_, n)| matches!(n, New::File(_))),
                ) {
                    let given = password_for(archive, password).ok_or_else(locked)?;
                    let mut e = z.by_index_decrypt(i, given.as_bytes()).map_err(|e| {
                        if matches!(e, zip::result::ZipError::InvalidPassword) {
                            locked()
                        } else {
                            io::Error::other(e)
                        }
                    })?;
                    crate::zip_dir::readable(&e)?;
                    // ZipCrypto's own check lets about one wrong password in 256 through: the
                    // file is read to its end, where its checksum tells.
                    io::copy(&mut e, &mut io::sink()).map_err(|_| locked())?;
                    pw = Some(given);
                }
            }
            let opts = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Deflated);
            for (name, new) in add {
                match new {
                    // A zip's default is 1980.
                    New::Dir(t) => w
                        .add_directory(format!("{name}/"), opts.last_modified_time(zip_time(dir_secs(*t))))
                        .map_err(|e| zip_error(e, name, archive))?,
                    New::File(path) => {
                        let opts = opts.last_modified_time(zip_time(modified(path)));
                        let opts = match &pw {
                            Some(pw) => opts.with_aes_encryption(zip::AesMode::Aes256, pw),
                            None => opts,
                        };
                        #[cfg(unix)]
                        let opts = opts.unix_permissions(std::os::unix::fs::PermissionsExt::mode(
                            &std::fs::metadata(path)?.permissions(),
                        ));
                        w.start_file(name.as_str(), opts)
                            .map_err(|e| zip_error(e, name, archive))?;
                        io::copy(&mut crate::stop::Reader(File::open(path)?), &mut w)?;
                    }
                }
            }
            w.finish().map_err(io::Error::other)?;
        } else if k == Kind::SevenZ {
            // 7z has no copying of entries as they are: each is unpacked and packed again on
            // its way from the old file to the new, as it was but for its name.
            let mut w =
                sevenz_rust2::ArchiveWriter::new(create_fresh(&tmp, exists.then_some(&real))?).map_err(io::Error::other)?;
            if exists {
                // Names that were locked (the header encrypted) stay locked; open ones stay open.
                let names_locked = seven(&real, None).is_err_and(|e| e.to_string() == LOCKED);
                let mut r = seven(&real, password_for(archive, password).as_deref())?;
                let locked = seven_locked(r.archive());
                // A locked archive stays locked, with the password that opened it.
                if locked {
                    let pw = password_for(archive, password).unwrap_or_default();
                    w.set_content_methods(seven_locking(&pw));
                    w.set_encrypt_header(names_locked);
                }
                let mut failed = None;
                r.for_each_entries(|e, from| {
                    let old = e.name.replace('\\', "/").trim_end_matches('/').to_string();
                    // Read past, not skipped: in a solid 7z the next entry is in the same stream.
                    let Some(new) = keep(&old) else {
                        return io::copy(from, &mut io::sink())
                            .map(|_| true)
                            .map_err(Into::into);
                    };
                    let mut entry = e.clone();
                    entry.name = new;
                    let mut from = Noting {
                        from,
                        left: e.size,
                        failed: false,
                    };
                    let pushed = if e.is_directory {
                        w.push_archive_entry::<File>(entry, None)
                    } else {
                        w.push_archive_entry(entry, Some(crate::stop::Reader(&mut from)))
                    };
                    if let Err(err) = pushed {
                        failed = Some(copy_error(io::Error::other(err), &from, locked));
                        return Ok(false);
                    }
                    Ok(true)
                })
                .map_err(seven_error)?;
                if let Some(err) = failed {
                    return Err(err);
                }
                used = locked;
            } else if let Some(pw) = password {
                w.set_content_methods(seven_locking(pw));
                w.set_encrypt_header(hide_names);
                used = true;
            }
            for (name, new) in add {
                match new {
                    New::Dir(t) => w.push_archive_entry::<File>(
                        {
                            let mut d = sevenz_rust2::ArchiveEntry::new_directory(name);
                            if let Ok(t) = sevenz_rust2::NtTime::try_from(t.unwrap_or_else(std::time::SystemTime::now)) {
                                (d.last_modified_date, d.has_last_modified_date) = (t, true);
                            }
                            d
                        },
                        None,
                    ),
                    New::File(path) => w.push_archive_entry(
                        sevenz_rust2::ArchiveEntry::from_path(path, name.clone()),
                        Some(crate::stop::Reader(File::open(path)?)),
                    ),
                }
                .map_err(io::Error::other)?;
            }
            w.finish().map(drop).map_err(io::Error::other)?;
        } else {
            let Kind::Tar(pack) = k else { unreachable!() };
            // Compressed as it is written: no plain tar on the disk.
            let mut b = tar::Builder::new(Packer::new(create_fresh(&tmp, exists.then_some(&real))?, pack)?);
            if exists {
                // Names and link targets written whole: past 100 bytes they take a GNU long
                // name of their own, which `append` with the old header would drop. An entry
                // kept under its name keeps that name's bytes as they were, not UTF-8 ones, and
                // `./` or a name with `..` too, which `append_data` refuses (#1811).
                let (mut tar, spot) = tar_reader_noting(&real, k, None, &Work::default())?;
                let mut stored = Stored::new(&real, pack);
                tar_raw_named_at(tar.entries_with_seek()?, &Work::default(), |n, e, _| {
                    let Some(new) = keep(&n.name) else {
                        return Ok(true);
                    };
                    let same = new == n.name;
                    let mut header = e.header().clone();
                    let t = header.entry_type();
                    let is_link = t.is_symlink() || t.is_hard_link();
                    // The bytes it is written with: its own, or for an entry in a folder renamed
                    // the new folder's name before the bytes of the rest of its own.
                    let raw = if same { Some(n.raw_name.clone()) } else { renamed_raw(&n.name, &new, &n.raw_name) };
                    // A link renamed keeps its target's bytes too: written by bytes as well.
                    let raw = if is_link { raw.or_else(|| Some(new.as_bytes().to_vec())) } else { raw };
                    // Checked as `append_data` checks a new name.
                    if raw.is_some() && !same && Path::new(&new).components().any(|c| !matches!(c, std::path::Component::Normal(_))) {
                        return Err(io::Error::new(io::ErrorKind::InvalidInput, format!("{new}: not a name in an archive")));
                    }
                    if is_link {
                        // A link has no data, whatever size its header says: what follows it in
                        // the old tar is never written as entries of the new one.
                        header.set_size(0);
                        header.set_cksum();
                    }
                    // Exactly the bytes the header says: more or fewer would be read as headers.
                    let size = header.entry_size()?;
                    let e = Exact { r: e.take(size), left: size };
                    // A sparse file stays one, as GNU tar's own: its pieces' data read where it
                    // is stored, the entry passed over. (No `if let` guard: OpenBSD's Rust 1.94
                    // has none.)
                    match (is_link, spot.sparse().filter(|_| t.is_file()), raw) {
                        // Kept as it was, its name in its own header: that header as it is.
                        (false, None, Some(_)) if same && n.in_header => b.append(&header, e)?,
                        (true, _, raw) => append_as_was(&mut b, &mut header, &raw.unwrap_or_default(), n.raw_link.as_deref(), io::empty())?,
                        (false, Some(s), raw) => {
                            let (mut h, ext) = gnu_sparse(&header, &s)?;
                            stored.read(s.data, s.stored(), |r| {
                                let r = io::Cursor::new(ext).chain(r);
                                match &raw {
                                    Some(raw) => append_as_was(&mut b, &mut h, raw, None, r),
                                    None => b.append_data(&mut h, &new, r),
                                }
                            })?
                        }
                        (false, None, Some(raw)) => append_as_was(&mut b, &mut header, &raw, None, e)?,
                        (false, None, None) => b.append_data(&mut header, &new, e)?,
                    }
                    Ok(true)
                })?;
            }
            for (name, new) in add {
                match new {
                    New::Dir(t) => {
                        let mut h = tar::Header::new_gnu();
                        h.set_entry_type(tar::EntryType::Directory);
                        h.set_mode(0o755);
                        h.set_size(0);
                        h.set_mtime(dir_secs(*t));
                        b.append_data(&mut h, name, io::empty())?;
                    }
                    // As `append_path_with_name` would, read through Stop.
                    New::File(path) => {
                        let mut h = tar::Header::new_gnu();
                        h.set_metadata(&std::fs::metadata(path)?);
                        b.append_data(&mut h, name, crate::stop::Reader(File::open(path)?))?
                    }
                }
            }
            b.into_inner()?.finish()?;
        }
        Ok(())
    })();
    let done = match written {
        // As private as the archive was.
        Ok(()) => {
            dated_after(&tmp, &real);
            // On the disk before it takes the old one's place (a rename can be kept by a crash
            // before the bytes are), and so before a move deletes what went into it. Synced
            // through a handle that writes: Windows flushes no other.
            File::options()
                .write(true)
                .open(&tmp)
                .and_then(|f| crate::fs::sync_file(&f))
                // On unix `over_as_it_was` gives it the old one's.
                .and_then(|_| if exists && cfg!(not(unix)) { std::fs::set_permissions(&tmp, std::fs::metadata(&real)?.permissions()) } else { Ok(()) })
                // Stopped while it was synced: the old one stays.
                .and_then(|_| crate::stop::check())
                .and_then(|_| still_there(archive, &real, was))
                // The old one may forbid its deleting (ZFS, macOS), not that it is changed. A new
                // one never over what came at its name while it was written.
                .and_then(|_| if exists { crate::fs::over_as_it_was(&tmp, &real, || crate::fs::while_held(crate::fs::LONG, || std::fs::rename(&tmp, &real))) } else { crate::fs::put(&tmp, &real) })
                .inspect_err(|_| crate::fs::remove_passing(&tmp))
                .inspect(|_| crate::fs::sync_dir(real.parent().unwrap_or(Path::new(""))))
        }
        Err(e) => {
            crate::fs::remove_passing(&tmp);
            Err(e)
        }
    };
    uncache(archive);
    if real != archive {
        uncache(&real);
    }
    if let (Ok(()), true, Some(pw)) = (&done, used, password) {
        remember(archive, pw);
    }
    done
}

/// `r`, which must give `left` bytes more: fewer is an error, never a short entry.
struct Exact<R> {
    r: R,
    left: u64,
}

impl<R: Read> Read for Exact<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.left == 0 || buf.is_empty() {
            return Ok(0);
        }
        let n = self.r.read(buf)?;
        if n == 0 {
            return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "an entry of the tar is shorter than its header says"));
        }
        self.left -= n as u64;
        Ok(n)
    }
}

/// The bytes an entry named `old` (its bytes `raw`) is written with as `new`, when only the
/// folders it is in were renamed and the rest of its name is not UTF-8: `new`'s renamed part,
/// then the bytes of the rest as they were. `None`: written by `new` itself.
fn renamed_raw(old: &str, new: &str, raw: &[u8]) -> Option<Vec<u8>> {
    if !old.contains('\u{FFFD}') {
        return None;
    }
    // Trimmed as `tar_named` trims the name.
    let mut trimmed = raw;
    while let Some(t) = trimmed.strip_prefix(b"./") {
        trimmed = t;
    }
    let slash = trimmed.ends_with(b"/");
    while let Some(t) = trimmed.strip_suffix(b"/") {
        trimmed = t;
    }
    let raw_parts: Vec<&[u8]> = trimmed.split(|&c| c == b'/').collect();
    let old_parts: Vec<&str> = old.split('/').collect();
    let new_parts: Vec<&str> = new.split('/').collect();
    if raw_parts.len() != old_parts.len() {
        return None;
    }
    let same = old_parts.iter().rev().zip(new_parts.iter().rev()).take_while(|(a, b)| a == b).count();
    if same == 0 {
        return None;
    }
    let mut out = new_parts[..new_parts.len() - same].join("/").into_bytes();
    for p in &raw_parts[raw_parts.len() - same..] {
        if !out.is_empty() {
            out.push(b'/');
        }
        out.extend_from_slice(p);
    }
    if slash {
        out.push(b'/');
    }
    Some(out)
}

/// `header` written with `name` (and `link`, a link's target) as the bytes they were in the tar,
/// each in a GNU long name or link record of its own before it when it does not fit, then
/// `data`.
fn append_as_was<W: Write, R: Read>(
    b: &mut tar::Builder<W>,
    header: &mut tar::Header,
    name: &[u8],
    link: Option<&[u8]>,
    data: R,
) -> io::Result<()> {
    let mut field = |to: &mut [u8; 100], bytes: &[u8], kind: tar::EntryType| -> io::Result<()> {
        if bytes.len() > to.len() || bytes.contains(&0) {
            let mut h = tar::Header::new_gnu();
            h.as_gnu_mut().expect("a GNU header").name[..13].copy_from_slice(b"././@LongLink");
            h.set_mode(0o644);
            h.set_uid(0);
            h.set_gid(0);
            h.set_mtime(0);
            h.set_size(bytes.len() as u64 + 1);
            h.set_entry_type(kind);
            h.set_cksum();
            b.append(&h, bytes.chain(&[0u8][..]))?;
        }
        let n = bytes.iter().position(|&c| c == 0).unwrap_or(bytes.len()).min(to.len());
        to.fill(0);
        to[..n].copy_from_slice(&bytes[..n]);
        Ok(())
    };
    if let Some(link) = link {
        field(&mut header.as_old_mut().linkname, link, tar::EntryType::GNULongLink)?;
    }
    field(&mut header.as_old_mut().name, name, tar::EntryType::GNULongName)?;
    // The whole name is in `name` or its record now: a ustar's prefix of it would be read too.
    if let Some(u) = header.as_ustar_mut() {
        u.prefix = [0; 155];
    }
    header.set_cksum();
    b.append(header, data)
}

/// Which file is at `path`: its device and inode (on Unix; elsewhere its size and date).
fn file_id(path: &Path) -> io::Result<(u64, u64)> {
    let m = std::fs::metadata(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Ok((m.dev(), m.ino()))
    }
    #[cfg(not(unix))]
    Ok((m.len(), m.modified()?.duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos() as u64)))
}

/// Refused when `archive` no longer leads to `real`, or another file is at `real` than the one
/// read (`was`, by `file_id`): a link changed while the archive was written anew never has the
/// new archive put over a file that was not read.
fn still_there(archive: &Path, real: &Path, was: Option<(u64, u64)>) -> io::Result<()> {
    #[cfg(test)]
    if let Some(meanwhile) = BEFORE_PUTTING.take() {
        meanwhile();
    }
    let Some(was) = was else { return Ok(()) };
    let same = crate::fs::canonical(archive).is_ok_and(|p| p == real) && file_id(real).is_ok_and(|id| id == was);
    if same {
        Ok(())
    } else {
        Err(io::Error::other(format!("{} changed while it was written anew; it was left as it is", archive.display())))
    }
}

/// The zip crate's refusal of a name the new zip has already, said as `add` says it.
fn zip_error(e: zip::result::ZipError, name: &str, archive: &Path) -> io::Error {
    match &e {
        zip::result::ZipError::InvalidArchive(m) if m.starts_with("Duplicate filename") => {
            already_in(name, archive)
        }
        _ => io::Error::other(e),
    }
}

fn already_in(name: &str, archive: &Path) -> io::Error {
    io::Error::new(io::ErrorKind::AlreadyExists, format!("{name} exists in {}", archive.display()))
}

#[cfg(test)]
thread_local! {
    /// A test's other change, made after a change's own check and before it takes the lock.
    static BEFORE_WRITING: std::cell::Cell<Option<Box<dyn FnOnce()>>> = const { std::cell::Cell::new(None) };
}

#[cfg(test)]
thread_local! {
    /// Archives written anew on this thread (`rewrite`): one for all a job's items in one archive.
    pub(crate) static REWRITES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// Passes through an archive to copy out of it on this thread (`copy_entries`).
    pub(crate) static PASSES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
thread_local! {
    /// A test's other change, made after the archive is written anew and before it is put in place.
    pub(crate) static BEFORE_PUTTING: std::cell::Cell<Option<Box<dyn FnOnce()>>> = const { std::cell::Cell::new(None) };
}

/// Take `inner` (files, or folders and everything in them) out of the archive: it is written
/// anew without them, the rest as it was (a zip file locked with AES stays locked and needs
/// no password; one locked the old way, or a locked 7z, needs its `password`, or the one
/// remembered).
pub fn remove(archive: &Path, inner: &[String], password: Option<&str>) -> io::Result<()> {
    if inner.iter().any(|i| nested(archive, i, false)) {
        return Err(nested_read_only());
    }
    // The name, or a folder it is in, among those taken out: looked up, not compared with each.
    let out: std::collections::HashSet<&str> = inner.iter().map(String::as_str).collect();
    let gone = |name: &str| out.contains(name) || name.match_indices('/').any(|(i, _)| out.contains(&name[..i]));
    rewrite(
        archive,
        &|name| (!gone(name)).then(|| name.to_string()),
        &[],
        password,
        false,
        None,
    )
}

/// The entries each `source` (a file, or a folder and everything in it) becomes under its name.
fn entries_of(into: &[(String, PathBuf)]) -> io::Result<Vec<(String, New)>> {
    let mut out = vec![];
    fn walk(path: &Path, name: String, out: &mut Vec<(String, New)>) -> io::Result<()> {
        let meta = std::fs::symlink_metadata(path)?;
        if meta.is_dir() {
            out.push((name.clone(), New::Dir(meta.modified().ok())));
            let mut kids: Vec<_> = std::fs::read_dir(path)?.flatten().collect();
            kids.sort_by_key(|k| k.file_name());
            for k in kids {
                walk(
                    &k.path(),
                    format!("{name}/{}", k.file_name().to_string_lossy()),
                    out,
                )?;
            }
        } else if meta.is_file() {
            out.push((name, New::File(path.to_path_buf())));
        }
        // Symlinks are left out: what they point at may be anywhere.
        Ok(())
    }
    for (name, src) in into {
        walk(src, name.clone(), &mut out)?;
    }
    Ok(out)
}

/// The sources each under their own name.
fn named(sources: &[PathBuf]) -> io::Result<Vec<(String, PathBuf)>> {
    sources
        .iter()
        .map(|src| {
            let name = src
                .file_name()
                .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "nothing to add"))?;
            Ok((name.to_string_lossy().into_owned(), src.clone()))
        })
        .collect()
}

/// Copy files from disk into `archive`, each source under the name given for it inside
/// (`docs/a.txt`). What is there by a name already is kept and the copy refused, as a copy
/// between folders never overwrites.
pub fn add(archive: &Path, into: &[(String, PathBuf)], password: Option<&str>) -> io::Result<()> {
    if into.iter().any(|(name, _)| nested(archive, name, false)) {
        return Err(nested_read_only());
    }
    let new = entries_of(into)?;
    // Once now, for a quick answer, and again in `rewrite` once no other program writes it.
    // A folder the archive has already is not written twice.
    let check = |have: &Items| {
        let have: std::collections::HashSet<&str> = have.iter().map(|it| it.name).collect();
        match new.iter().find(|(name, n)| !matches!(n, New::Dir(_)) && have.contains(name.as_str())) {
            Some((name, _)) => Err(already_in(name, archive)),
            None => Ok(()),
        }
    };
    check(&*items(archive)?)?;
    rewrite(archive, &|name| Some(name.to_string()), &new, password, false, Some(&check))
}

/// `add`, each source on its own, all in one writing of the archive (#1821): one whose name
/// the archive has, or an earlier source's, is refused alone and the rest go in. Each source's
/// answer, in order; `Err` when the archive could not be written, which none went into. When
/// that one writing fails for one source's sake (a file that cannot be read), each is added
/// alone, so the others still go in and that one says why.
pub fn add_each(archive: &Path, into: &[(String, PathBuf)], password: Option<&str>) -> io::Result<Vec<io::Result<()>>> {
    if into.iter().any(|(name, _)| nested(archive, name, false)) {
        return Err(nested_read_only());
    }
    let mut taken: std::collections::HashSet<String> = items(archive)?.iter().map(|it| it.name.to_string()).collect();
    let mut each = vec![];
    // The sources taken, by their place in `each`, with the entries each adds.
    let mut taken_in: Vec<(usize, Vec<(String, New)>)> = vec![];
    for src in into {
        let entries = match entries_of(std::slice::from_ref(src)) {
            Ok(entries) => entries,
            Err(e) => {
                each.push(Err(e));
                continue;
            }
        };
        if let Some((name, _)) = entries.iter().find(|(name, n)| !matches!(n, New::Dir(_)) && taken.contains(name)) {
            each.push(Err(already_in(name, archive)));
            continue;
        }
        // A folder there already, or made by an earlier source, is not written twice.
        taken_in.push((each.len(), entries.into_iter().filter(|(name, _)| taken.insert(name.clone())).collect()));
        each.push(Ok(()));
    }
    let write = |new: &[(String, New)]| -> io::Result<()> {
        if new.is_empty() {
            return Ok(());
        }
        // Again once no other program writes it, as `add` checks.
        let check = |have: &Items| {
            let have: std::collections::HashSet<&str> = have.iter().map(|it| it.name).collect();
            match new.iter().find(|(name, n)| !matches!(n, New::Dir(_)) && have.contains(name.as_str())) {
                Some((name, _)) => Err(already_in(name, archive)),
                None => Ok(()),
            }
        };
        rewrite(archive, &|name| Some(name.to_string()), new, password, false, Some(&check))
    };
    let all: Vec<(String, New)> = taken_in.iter().flat_map(|(_, e)| e.iter().cloned()).collect();
    let e = match write(&all) {
        Ok(()) => return Ok(each),
        Err(e) => e,
    };
    if taken_in.len() < 2 || crate::stop::is(&e) {
        return Err(e);
    }
    // Failed for one source's sake (a file that cannot be read)? Those fail alone, found by
    // opening their files, and the rest are written in one more try. Failed for the archive's
    // or the disk's (full, read-only): said once for all, never tried once per source.
    let (mut rest, tried) = (vec![], taken_in.len());
    for (i, entries) in taken_in {
        match entries.iter().find_map(|(_, n)| match n {
            // Named by the file, which may be deep in a folder that was the source.
            New::File(p) => File::open(p).err().map(|e| io::Error::new(e.kind(), format!("{}: {e}", p.display()))),
            New::Dir(_) => None,
        }) {
            Some(bad) => each[i] = Err(bad),
            None => rest.push((i, entries)),
        }
    }
    if rest.len() == tried {
        return Err(e);
    }
    let all: Vec<(String, New)> = rest.iter().flat_map(|(_, e)| e.iter().cloned()).collect();
    match write(&all) {
        Ok(()) => Ok(each),
        Err(e) if crate::stop::is(&e) => Err(e),
        Err(e) => {
            for (i, _) in &rest {
                each[*i] = Err(io::Error::new(e.kind(), e.to_string()));
            }
            Ok(each)
        }
    }
}

/// A new, empty folder inside the archive.
pub fn mkdir(archive: &Path, inner: &str, password: Option<&str>) -> io::Result<()> {
    if nested(archive, inner, false) {
        return Err(nested_read_only());
    }
    let check = |have: &Items| {
        if have.iter().any(|it| it.name == inner) {
            return Err(io::Error::new(io::ErrorKind::AlreadyExists, format!("{inner} exists")));
        }
        Ok(())
    };
    check(&*items(archive)?)?;
    rewrite(
        archive,
        &|name| Some(name.to_string()),
        &[(inner.to_string(), New::Dir(None))],
        password,
        false,
        Some(&check),
    )
}

/// Rename or move `from` (a file, or a folder and all in it) to `to`, inside the archive.
pub fn rename_in(archive: &Path, from: &str, to: &str, password: Option<&str>) -> io::Result<()> {
    if nested(archive, from, false) || nested(archive, to, false) {
        return Err(nested_read_only());
    }
    if to == from || to.starts_with(&format!("{from}/")) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            crate::t!("err.move_into_itself"),
        ));
    }
    let inside = format!("{to}/");
    let prefix = format!("{from}/");
    // `from` taken away or renamed meanwhile: refused, not a rename of nothing said as done.
    let check = |have: &Items| {
        if !have.iter().any(|it| it.name == from || it.name.starts_with(&prefix)) {
            return Err(io::Error::new(io::ErrorKind::NotFound, format!("{from} is not in {}", archive.display())));
        }
        if have.iter().any(|it| it.name == to || it.name.starts_with(&inside)) {
            return Err(io::Error::new(io::ErrorKind::AlreadyExists, format!("{to} exists")));
        }
        Ok(())
    };
    check(&*items(archive)?)?;
    rewrite(
        archive,
        &|name| {
            Some(if name == from {
                to.to_string()
            } else if let Some(rest) = name.strip_prefix(&prefix) {
                format!("{to}/{rest}")
            } else {
                name.to_string()
            })
        },
        &[],
        password,
        false,
        Some(&check),
    )
}

/// A new archive at `path` (its kind by its name: .zip, .7z, .tar, .tar.gz / .tgz, ...) with
/// `sources`.
pub fn create(path: &Path, sources: &[PathBuf]) -> io::Result<()> {
    create_locked(path, sources, None, false)
}

/// Whether an archive by this name can have a password: a zip or a 7z (a tar cannot).
pub fn takes_password(path: &Path) -> bool {
    matches!(kind(path), Some(Kind::Zip | Kind::SevenZ))
}

/// Every ending an archive is known by, longest first where one ends another, and those of
/// the archives that can have a password (`takes_password`): for the desktop app's page.
pub fn endings() -> (Vec<&'static str>, Vec<&'static str>) {
    let all = ENDINGS.iter().chain(OPEN_ONLY).map(|(e, _)| *e).collect();
    let locked = ENDINGS
        .iter()
        .chain(OPEN_ONLY)
        .filter(|(_, k)| matches!(k, Kind::Zip | Kind::SevenZ))
        .map(|(e, _)| *e)
        .collect();
    (all, locked)
}

/// A format Pack writes: its name, the endings that pick it (the one suggested first), and
/// whether it can be locked with a password. `id` names its hint (`archive.format_<id>`).
#[derive(Clone, Copy, Debug, Serialize, PartialEq)]
pub struct PackFormat {
    pub id: &'static str,
    pub label: &'static str,
    pub endings: &'static [&'static str],
    pub password: bool,
}

/// What Pack can write, in the order offered.
pub const PACK_FORMATS: &[PackFormat] = &[
    PackFormat {
        id: "zip",
        label: "Zip",
        endings: &[".zip"],
        password: true,
    },
    PackFormat {
        id: "7z",
        label: "7z",
        endings: &[".7z"],
        password: true,
    },
    PackFormat {
        id: "tar",
        label: "tar",
        endings: &[".tar"],
        password: false,
    },
    PackFormat {
        id: "tar_gz",
        label: "tar.gz",
        endings: &[".tar.gz", ".tgz"],
        password: false,
    },
    PackFormat {
        id: "tar_bz2",
        label: "tar.bz2",
        endings: &[".tar.bz2", ".tbz2", ".tbz"],
        password: false,
    },
    PackFormat {
        id: "tar_xz",
        label: "tar.xz",
        endings: &[".tar.xz", ".txz"],
        password: false,
    },
    PackFormat {
        id: "tar_zst",
        label: "tar.zst",
        endings: &[".tar.zst", ".tzst"],
        password: false,
    },
];

/// The pack format a name's ending picks, if any.
pub fn pack_format(name: &str) -> Option<&'static PackFormat> {
    let lower = name.to_ascii_lowercase();
    PACK_FORMATS
        .iter()
        .find(|f| f.endings.iter().any(|e| lower.ends_with(e)))
}

/// The format `dest`'s name picks, kept in `st` to be suggested next time, in both apps.
/// Says whether `st` changed, to save it.
pub fn remember_format(st: &mut crate::state::AppState, dest: &str) -> bool {
    match pack_format(dest) {
        Some(f) if st.pack_ending != f.endings[0] => {
            st.pack_ending = f.endings[0].into();
            true
        }
        _ => false,
    }
}

/// `name` with its archive ending (`.tar.gz` whole) swapped for `ending`, or `ending` added.
pub fn with_ending(name: &str, ending: &str) -> String {
    let lower = name.to_ascii_lowercase();
    let cut = ENDINGS
        .iter()
        .map(|(e, _)| *e)
        .find(|e| lower.ends_with(e))
        .map_or(name.len(), |e| name.len() - e.len());
    format!("{}{ending}", &name[..cut])
}

/// `name` with the next pack format's ending (`back`: the previous one), round the list; a
/// name with no pack format's ending gets the first (`back`: the last).
pub fn cycle_ending(name: &str, back: bool) -> String {
    let n = PACK_FORMATS.len();
    let i = pack_format(name).and_then(|f| PACK_FORMATS.iter().position(|g| g == f));
    let next = match (i, back) {
        (Some(i), false) => (i + 1) % n,
        (Some(i), true) => (i + n - 1) % n,
        (None, false) => 0,
        (None, true) => n - 1,
    };
    with_ending(name, PACK_FORMATS[next].endings[0])
}

/// `create`, locked with `password` (AES-256: every zip entry, a 7z's contents, and with
/// `hide_names` a 7z's names too). The password is kept for this run, to look in without it.
pub fn create_locked(
    path: &Path,
    sources: &[PathBuf],
    password: Option<&str>,
    hide_names: bool,
) -> io::Result<()> {
    if path.exists() {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            format!("{} exists", path.display()),
        ));
    }
    ending_kind(path).ok_or_else(|| not_archive(path))?;
    // A list kept of an archive once at this path is not this one's.
    uncache(path);
    let password = password.filter(|p| !p.is_empty());
    if password.is_some() && !takes_password(path) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "tar archives have no passwords",
        ));
    }
    rewrite(
        path,
        &|_| None,
        &entries_of(&named(sources)?)?,
        password,
        hide_names,
        None,
    )
}

// ---------------------------------------------------------------- a game database unpacked beside its archive

/// A game file in an archive too large to look at there (past `PEEK_MAX`, with the files of
/// its database beside it): Lumbra's Gigabase, 4.9 GB of SCID 5 in a 7z of 1.4 GB. Instead of
/// only refusing, the apps offer to unpack it into a folder beside the archive and open it
/// there (the Copy job, `Beside::missing`, in one pass: `copy_out_files`): a copy of the user's own, not one in the cache.
#[derive(Clone, Debug, PartialEq, Serialize, serde::Deserialize)]
pub struct Beside {
    /// The archive, on the disk.
    pub archive: PathBuf,
    /// What comes out, by their names in it: the file, then its database's others.
    pub files: Vec<String>,
    /// Where they go: a folder beside the archive, named after it.
    pub folder: PathBuf,
    /// The file to open once they are out.
    pub open: PathBuf,
    /// Their size in all.
    pub bytes: u64,
    /// Each one's size, as `files`.
    pub sizes: Vec<u64>,
}

impl Beside {
    /// The paths through the archive of the files not in the folder whole yet: what a copy
    /// into the folder brings out.
    pub fn missing(&self) -> Vec<PathBuf> {
        self.files
            .iter()
            .zip(&self.sizes)
            .filter(|(f, size)| !self.whole(f, **size))
            .map(|(f, _)| f.split('/').fold(self.archive.clone(), |p, s| p.join(s)))
            .collect()
    }

    /// The file `f` of the archive is in the folder, a file (not a link) of its size (any size
    /// when the archive does not say it).
    fn whole(&self, f: &str, size: u64) -> bool {
        let name = f.rsplit('/').next().unwrap_or(f);
        one_name(name) && std::fs::symlink_metadata(self.folder.join(name)).is_ok_and(|m| m.is_file() && (m.len() == size || size == 0))
    }

    /// Every file is in the folder already, whole: unpacked before, opened as it is.
    pub fn unpacked(&self) -> bool {
        !self.files.is_empty() && self.files.iter().zip(&self.sizes).all(|(f, size)| self.whole(f, *size))
    }
}

/// The archive's name without its ending: `Lumbras_si5.7z` → `Lumbras_si5`, `games.tar.gz`
/// → `games`.
fn bare_name(archive: &Path) -> String {
    let name = archive.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let lower = name.to_ascii_lowercase();
    let cut = ENDINGS.iter().map(|(e, _)| *e).chain([".7z", ".zip", ".rar", ".tar"]).filter(|e| lower.ends_with(e) && lower.len() > e.len()).map(str::len).max();
    let bare = match cut {
        Some(n) => name[..name.len() - n].to_string(),
        None => name.rsplit_once('.').map_or(name.clone(), |(s, _)| s.to_string()),
    };
    // An archive named by its ending alone (`.7z`): a folder of its whole name.
    if bare.is_empty() { name } else { bare }
}

/// The offer for the game file `path` (through an archive on the disk), when it is one and too
/// large to look at in place; `None` otherwise (`peek` takes it, or it is no game file).
pub fn beside(path: &Path) -> Option<Beside> {
    beside_past(path, PEEK_MAX)
}

fn beside_past(path: &Path, most: u64) -> Option<Beside> {
    let (archive, inner) = split(path).filter(|(a, i)| !i.is_empty() && a.is_file())?;
    if !matches!(crate::chess::format(Path::new(&inner)), Some(crate::chess::Format::Pgn | crate::chess::Format::Pdn | crate::chess::Format::Kif | crate::chess::Format::Csa | crate::chess::Format::Pbn)) {
        return None;
    }
    let all = items(&archive).ok()?;
    let it = all.iter().find(|i| i.name == inner && !i.dir)?;
    let (within, name) = match inner.rsplit_once('/') {
        Some((f, n)) => (format!("{f}/"), n.to_string()),
        None => (String::new(), inner.clone()),
    };
    if !one_name(&name) {
        return None;
    }
    let mut files = vec![(inner.clone(), it.size)];
    // A SCID or ChessBase database: the files beside it under its name come too.
    let open_as = Path::new(&name);
    if (crate::chess::cbh::is_cbh(open_as) && !crate::chess::cbv::is_cbv(open_as)) || crate::chess::scid::is_scid(open_as) {
        let stem = name.rsplit_once('.').map_or(name.as_str(), |(s, _)| s);
        for i in all.iter() {
            let rest = i.name.strip_prefix(&within).filter(|n| one_name(n));
            if !i.dir && i.name != inner && rest.is_some_and(|n| n.rsplit_once('.').is_some_and(|(s, _)| s.eq_ignore_ascii_case(stem))) {
                files.push((i.name.to_string(), i.size));
            }
        }
    }
    let bytes: u64 = files.iter().map(|f| f.1).sum();
    if bytes <= most {
        return None;
    }
    // The first folder of the archive's name whose files are not there, or are there whole
    // (unpacked before: opened as they are).
    let parent = archive.parent()?.to_path_buf();
    let bare = bare_name(&archive);
    let folder = (1..100).map(|n| parent.join(if n == 1 { bare.clone() } else { format!("{bare} ({n})") })).find(|f| {
        std::fs::symlink_metadata(f).is_ok_and(|m| m.is_dir())
            && files.iter().all(|(n, size)| std::fs::symlink_metadata(f.join(&n[within.len()..])).map_or(true, |m| m.is_file() && (m.len() == *size || *size == 0)))
            || std::fs::symlink_metadata(f).is_err()
    })?;
    let open = folder.join(&name);
    let (files, sizes) = files.into_iter().unzip();
    Some(Beside { archive, files, folder, open, bytes, sizes })
}

/// Whether `archive`'s entries are read apart from each other (a zip, a plain tar, a container
/// image), so one that cannot be read leaves the others readable; in a solid 7z or a compressed
/// stream a break ends everything after it.
pub fn entries_apart(archive: &Path) -> bool {
    matches!(kind(archive), Some(Kind::Zip | Kind::Tar(Pack::None) | Kind::Image))
}

/// Several files of one folder of an archive (`paths`, any kind but a disk image or a mailbox), copied into
/// the folder `dest`, none there yet: the archive and their names in it, for `copy_out_files`
/// to unpack them in one pass, not each from the archive's start or by a walk of a zip's
/// directory (#1821). `None` for any other copy, which goes a file at a time.
pub fn one_pass(paths: &[PathBuf], dest: &Path) -> Option<(PathBuf, Vec<String>)> {
    if paths.len() < 2 || !dest.is_dir() {
        return None;
    }
    let mut out: Option<(PathBuf, Vec<String>)> = None;
    for p in paths {
        let (archive, inner) = split(p).filter(|_| std::fs::symlink_metadata(p).is_err())?;
        let name = inner.rsplit('/').next().filter(|n| one_name(n))?;
        if std::fs::symlink_metadata(dest.join(name)).is_ok() {
            return None;
        }
        match &mut out {
            None => {
                // Every kind that copies out a list of its files in one pass; a disk image goes
                // through 7-Zip a file at a time, and a mailbox's messages each on their own (its
                // pass skips a message it cannot write, which a copy must not).
                if !archive.is_file() || matches!(kind(&archive), None | Some(Kind::Disk | Kind::Mbox)) || nested(&archive, &inner, false) {
                    return None;
                }
                out = Some((archive, vec![inner]));
            }
            Some((a, names)) => {
                let folder = |n: &str| n.rsplit_once('/').map(|(f, _)| f.to_string());
                if *a != archive || folder(&names[0]) != folder(&inner) {
                    return None;
                }
                names.push(inner);
            }
        }
    }
    let (archive, names) = out?;
    let set: std::collections::HashSet<&str> = names.iter().map(String::as_str).collect();
    let files = items(&archive).ok()?.iter().filter(|it| !it.dir && set.contains(it.name)).count();
    // Each a file of the archive, none twice.
    (set.len() == names.len() && files == names.len()).then_some((archive, names))
}

#[cfg(test)]
thread_local! {
    /// Zeros of sparse files' holes given out on this thread.
    static ZEROS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// The files `names` of one folder of `archive` (`one_pass`) out into the folder `dest`, in one
/// pass through it, rather than each from the archive's start, as a solid 7z or a compressed tar
/// unpacks one file (a game database's three files: once, not three times). Each is written
/// under a passing name and gets its own when whole, never over a file; stopped or failed, the
/// files whole so far stay. The files it wrote, each as the path asked for and the one it took
/// (`name (2)` beside a name that differs only in case, on a file system that ignores it), and
/// how it ended.
pub fn copy_out_files(archive: &Path, names: &[String], dest: &Path, password: Option<&str>) -> (Vec<(PathBuf, PathBuf)>, io::Result<()>) {
    copy_out_files_in(archive, names, dest, password, &Work::default())
}

/// `copy_out_files`, its passes through the archive and the tar headers read counted in `work`.
fn copy_out_files_in(archive: &Path, names: &[String], dest: &Path, password: Option<&str>, work: &Work) -> (Vec<(PathBuf, PathBuf)>, io::Result<()>) {
    let wrote = std::cell::RefCell::new(vec![]);
    let r = (|| {
        let within = names.first().and_then(|n| n.rsplit_once('/')).map_or("", |(f, _)| f);
        let only: std::collections::HashSet<String> = names.iter().cloned().collect();
        let all = items(archive)?;
        crate::stop::expect(all.iter().filter(|it| only.contains(it.name)).map(|it| it.size).sum());
        let password = password_for(archive, password);
        let (mut any, mut used) = (false, false);
        let note = |asked: &Path, took: &Path| wrote.borrow_mut().push((asked.to_path_buf(), took.to_path_buf()));
        copy_entries(archive, within, dest, password.as_deref(), Copy { only: Some(&only), wrote: Some(&note), work: Some(work), ..Copy::default() }, &mut any, &mut used)?;
        if let (true, Some(pw)) = (used, &password) {
            remember(archive, pw);
        }
        let asked: std::collections::HashSet<PathBuf> = wrote.borrow().iter().map(|(asked, _)| asked.clone()).collect();
        match names.iter().find(|n| !asked.contains(&dest.join(n.rsplit('/').next().unwrap_or(n)))) {
            Some(n) => Err(io::Error::new(io::ErrorKind::NotFound, format!("{n} is not in {}", archive.display()))),
            None => Ok(()),
        }
    })();
    (wrote.into_inner(), r)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// What is at a name Extract writes and was not written there by it is a clash, whatever the
    /// disk's rule of case (NTFS takes `ı` for `i`, `fold` does not), or a folder made for a file
    /// inside it: both kept, the later as `name (2)` (#1132). Case variants of one name, out by
    /// Extract or F5, each find a free name in about one try, not from (2) each time (#1133).
    #[test]
    fn windows_device_names_are_known_with_any_ending() {
        for d in ["CON", "nul.txt", "Aux.tar.gz", "COM1", "com0", "LPT9.x", "lpt0", "COM¹", "LPT³.txt", "CONIN$", "conout$.log", "PRN "] {
            assert!(device(d), "{d}");
        }
        for n in ["CONSOLE", "COM10", "COM", "LPT", "COMx", "nul_", "x.con", "COM⁴"] {
            assert!(!device(n), "{n}");
        }
    }

    /// A file another program makes at a new archive's name while it is packed stays (#1526), and
    /// the pack is refused; an archive that is there is still written anew in its place.
    #[test]
    fn a_new_archive_never_replaces_a_file_made_meanwhile() {
        let d = crate::fs::Scratch::named("pack-meanwhile");
        std::fs::write(d.join("a.txt"), "a").unwrap();
        for name in ["new.zip", "new.tar.gz"] {
            let to = d.join(name);
            crate::fs::MEANWHILE.set(Some(|to| std::fs::write(to, "theirs").unwrap()));
            let r = create(&to, &[d.join("a.txt")]);
            crate::fs::MEANWHILE.set(None);
            assert_eq!(r.unwrap_err().to_string(), crate::fs::exists(&to).to_string());
            assert_eq!(std::fs::read_to_string(&to).unwrap(), "theirs");
            std::fs::remove_file(&to).unwrap();
            create(&to, &[d.join("a.txt")]).unwrap();
            remove(&to, &["a.txt".into()], None).unwrap();
            assert!(items(&to).unwrap().names.is_empty());
        }
        assert_eq!(std::fs::read_dir(&*d).unwrap().count(), 3, "no passing file left");
    }

    #[test]
    fn what_the_disk_takes_for_one_name_comes_out_twice() {
        let d = std::env::temp_dir().join(format!("coxswain-disk-rule-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let tar = |p: &Path, entries: &[(String, String)]| {
            let mut t = tar::Builder::new(File::create(p).unwrap());
            for (name, text) in entries {
                let mut h = tar::Header::new_gnu();
                h.set_size(text.len() as u64);
                h.set_mode(0o644);
                t.append_data(&mut h, name, text.as_bytes()).unwrap();
            }
            t.into_inner().unwrap();
        };
        fn texts(dir: &Path, out: &mut Vec<String>) {
            for e in std::fs::read_dir(dir).unwrap() {
                let p = e.unwrap().path();
                if p.is_dir() { texts(&p, out) } else { out.push(std::fs::read_to_string(&p).unwrap()) }
            }
        }
        let pairs = |v: &[(&str, &str)]| v.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect::<Vec<_>>();
        let rule = d.join("rule.tar");
        tar(&rule, &pairs(&[("i.txt", "dotted"), ("ı.txt", "dotless"), ("x/y.txt", "in"), ("x", "file")]));
        // Named `.`, which is left out, and `/I.TXT`, which goes below the folder as `I.TXT`
        // does (written raw: the crate's builder refuses both).
        let mut raw = std::fs::read(&rule).unwrap();
        raw.truncate(raw.len() - 1024);
        for (name, text) in [(&b"."[..], "dot"), (b"/I.TXT", "upper")] {
            let mut h = tar::Header::new_gnu();
            h.as_gnu_mut().unwrap().name[..name.len()].copy_from_slice(name);
            h.set_size(text.len() as u64);
            h.set_mode(0o644);
            h.set_cksum();
            raw.extend_from_slice(h.as_bytes());
            raw.extend_from_slice(text.as_bytes());
            raw.resize(raw.len().next_multiple_of(512), 0);
        }
        raw.resize(raw.len() + 1024, 0);
        std::fs::write(&rule, raw).unwrap();
        let to = extract(&rule, &d).unwrap();
        let mut got = vec![];
        texts(&to, &mut got);
        got.sort();
        assert_eq!(got, ["dotless", "dotted", "file", "in", "upper"]);
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 2, "nothing beside the folder: {:?}", std::fs::read_dir(&d).unwrap().collect::<Vec<_>>());
        assert_eq!(std::fs::read_to_string(to.join("x (2)")).unwrap(), "file");
        // 256 case variants of one name.
        let names: Vec<String> = (0..256u32)
            .map(|m| "abcdefgh".chars().enumerate().map(|(i, c)| if m >> i & 1 == 1 { c.to_ascii_uppercase() } else { c }).collect::<String>() + ".txt")
            .collect();
        let many = d.join("many.tar");
        tar(&many, &names.iter().map(|n| (format!("v/{n}"), n.clone())).collect::<Vec<_>>());
        let out = d.join("out");
        std::fs::create_dir_all(&out).unwrap();
        for f5 in [false, true] {
            crate::fs::PROBED.with(|n| n.set(0));
            let to = if f5 { copy_out(&many, "v", &out, None, false).unwrap() } else { extract(&many, &d).unwrap().join("v") };
            let probed = crate::fs::PROBED.with(|n| n.get());
            let mut got = vec![];
            texts(&to, &mut got);
            got.sort();
            let mut want = names.clone();
            want.sort();
            assert_eq!(got, want, "F5 {f5}: every one out");
            assert!(probed <= 2 * names.len(), "F5 {f5}: {probed} names tried for {} files", names.len());
        }
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// A name given twice comes out once, the later entry's; names that differ only in case
    /// both come out, the later as `name (2)` where the file system ignores case (#966).
    #[test]
    fn a_name_twice_or_in_two_cases_comes_out() {
        use zip::write::SimpleFileOptions;
        let d = std::env::temp_dir().join(format!("coxswain-name-twice-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("probe"), b"").unwrap();
        let ignores_case = d.join("PROBE").exists();
        // Names that differ only in case, in a zip (the zip crate reads a name given twice once).
        let zp = d.join("case.zip");
        let mut w = zip::ZipWriter::new(File::create(&zp).unwrap());
        // The later a program: its permission bits go to the name it took (#994).
        for (name, text, mode) in [("x.h", "lower", 0o644), ("X.h", "upper", 0o755)] {
            w.start_file(name, SimpleFileOptions::default().unix_permissions(mode)).unwrap();
            io::Write::write_all(&mut w, text.as_bytes()).unwrap();
        }
        w.finish().unwrap();
        // A tar of the same: its Extract (Ctrl+E) gives what the zip's and F5 give (#994).
        let cp = d.join("case.tar");
        let mut t = tar::Builder::new(File::create(&cp).unwrap());
        // Named `./x.h`, as `tar cf x.tar .` names them (written raw: the crate drops the `./`).
        for (name, text, mode) in [(&b"./x.h"[..], "lower", 0o644), (b"./X.h", "upper", 0o755)] {
            let mut h = tar::Header::new_gnu();
            h.as_gnu_mut().unwrap().name[..name.len()].copy_from_slice(name);
            h.set_size(5);
            h.set_mode(mode);
            h.set_cksum();
            t.append(&h, text.as_bytes()).unwrap();
        }
        t.into_inner().unwrap();
        for p in [&zp, &cp] {
            let to = extract(p, &d.join(format!("x-{}", p.file_name().unwrap().to_string_lossy()))).unwrap();
            let mut got: Vec<_> = std::fs::read_dir(&to).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
            got.sort();
            let read = |n: &str| std::fs::read_to_string(to.join(n)).unwrap();
            let upper = if ignores_case { "X (2).h" } else { "X.h" };
            let mut want = [upper, "x.h"];
            want.sort();
            assert_eq!(got, want, "{}", p.display());
            assert_eq!((read("x.h"), read(upper)), ("lower".into(), "upper".into()), "{}", p.display());
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let mode = |n: &str| std::fs::metadata(to.join(n)).unwrap().permissions().mode() & 0o111;
                assert_eq!((mode("x.h"), mode(upper)), (0, 0o111), "{}", p.display());
            }
        }
        // A tar's folder copied out (F5) gives what Extract gives: the later one.
        let tp = d.join("twice.tar");
        let mut t = tar::Builder::new(File::create(&tp).unwrap());
        for text in ["old", "new"] {
            let mut h = tar::Header::new_gnu();
            h.set_size(3);
            h.set_mode(0o644);
            t.append_data(&mut h, "docs/a.txt", text.as_bytes()).unwrap();
        }
        t.into_inner().unwrap();
        let out = copy_out(&tp, "docs", &d.join("f5"), None, false).unwrap();
        assert_eq!(std::fs::read_to_string(out.join("a.txt")).unwrap(), "new");
        let to = extract(&tp, &d.join("e")).unwrap();
        assert_eq!(std::fs::read_to_string(to.join("docs/a.txt")).unwrap(), "new");
        // Moved out (F6), the name is refused: taking it out would take both entries.
        assert!(copy_out(&tp, "docs", &d.join("f6"), None, true).is_err());
        assert_eq!(list(&tp, 10).unwrap().0.len(), 2, "nothing taken out");
        // One file named twice, appended as `tar -r` does: F5 gives the later, F6 is refused
        // before anything is written, and the tar keeps both (a move once took the older out
        // and deleted both).
        let one = d.join("one.tar");
        let mut t = tar::Builder::new(File::create(&one).unwrap());
        for text in ["old", "newer"] {
            let mut h = tar::Header::new_gnu();
            h.set_size(text.len() as u64);
            h.set_mode(0o644);
            t.append_data(&mut h, "a.txt", text.as_bytes()).unwrap();
        }
        t.into_inner().unwrap();
        let held = std::fs::read(&one).unwrap();
        // Before it was ever listed and after.
        for pass in ["fresh", "listed"] {
            let out = d.join(format!("one-{pass}"));
            std::fs::create_dir_all(&out).unwrap();
            let got = copy_out(&one, "a.txt", &out, None, false).unwrap();
            assert_eq!(std::fs::read_to_string(got).unwrap(), "newer", "{pass}");
            let err = crate::fs::rename(&one.join("a.txt"), &out.join("moved.txt")).unwrap_err();
            assert_eq!(err.kind(), io::ErrorKind::AlreadyExists, "{pass}");
            assert_eq!(err.to_string(), crate::t!("archive.name_twice_move", "name" => "a.txt"), "{pass}");
            assert!(!out.join("moved.txt").exists(), "{pass}: nothing written");
            assert_eq!(std::fs::read(&one).unwrap(), held, "{pass}: the tar as it was");
            list(&one, 10).unwrap();
        }
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// A name a zip or a 7z gives twice: one file of it (F5, F3, the preview) is the later
    /// entry, as Extract leaves it; also from a locked 7z, which the crate unpacks (#994).
    #[test]
    fn a_name_twice_in_a_zip_or_7z_reads_the_later_file() {
        let d = crate::fs::Scratch::named("zip-7z-twice");
        let text = |r: &mut dyn Read| {
            let mut s = String::new();
            r.read_to_string(&mut s)?;
            Ok(s)
        };
        let zp = d.join("twice.zip");
        std::fs::write(&zp, hand_zip(&[("d/a.txt", b"old", b""), ("d/b.txt", b"bee", b""), ("d/a.txt", b"newer", b"")])).unwrap();
        let open = d.join("twice.7z");
        let locked = d.join("locked.7z");
        for (p, pw) in [(&open, None), (&locked, Some("pw"))] {
            // Solid: both in one block, the earlier read past on the way to the later.
            let mut w = sevenz_rust2::ArchiveWriter::create(p).unwrap();
            if let Some(pw) = pw {
                w.set_content_methods(seven_locking(pw));
                w.set_encrypt_header(false);
            }
            let all = [("d/a.txt", "old"), ("d/b.txt", "bee"), ("d/a.txt", "newer")];
            let entries = all.iter().map(|(n, t)| {
                let mut e = sevenz_rust2::ArchiveEntry::new_file(n);
                e.size = t.len() as u64;
                e
            });
            let readers = all.iter().map(|(_, t)| sevenz_rust2::SourceReader::new(io::Cursor::new(t.as_bytes().to_vec()))).collect();
            w.push_archive_entries(entries.collect(), readers).unwrap();
            w.finish().unwrap();
        }
        for (p, pw) in [(&zp, None), (&open, None), (&locked, Some("pw"))] {
            let at = p.display();
            let out = d.join(format!("out-{}", p.file_name().unwrap().to_string_lossy()));
            std::fs::create_dir_all(&out).unwrap();
            let got = copy_out(p, "d/a.txt", &out, pw, false).unwrap();
            assert_eq!(std::fs::read_to_string(got).unwrap(), "newer", "{at}");
            assert_eq!(entry_size(&p.join("d/a.txt")).unwrap(), 5, "{at}");
            if pw.is_none() {
                assert_eq!(stream(&p.join("d/a.txt"), text).unwrap(), "newer", "{at}");
                let to = extract(p, &out).unwrap();
                assert_eq!(std::fs::read_to_string(to.join("d/a.txt")).unwrap(), "newer", "{at}: Extract");
            }
        }
    }

    /// A name a tar gives twice is read as tar gives it, the later file, by every way one file
    /// comes out (a stream, from a byte on, a list of files), from a plain tar and from a listed
    /// tar.gz (from its kept places); a link of that name after the file is no file to it.
    #[test]
    fn a_name_twice_in_a_tar_reads_the_later_file() {
        let d = std::env::temp_dir().join(format!("coxswain-tar-twice-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let build = |w: &mut dyn io::Write, link: bool| {
            let mut t = tar::Builder::new(w);
            for (name, text) in [("a.txt", "old"), ("b.txt", "bee"), ("a.txt", "newer"), ("c.txt", "sea")] {
                let mut h = tar::Header::new_gnu();
                h.set_size(text.len() as u64);
                h.set_mode(0o644);
                t.append_data(&mut h, name, text.as_bytes()).unwrap();
            }
            if link {
                let mut h = tar::Header::new_gnu();
                h.set_entry_type(tar::EntryType::Symlink);
                h.set_size(0);
                t.append_link(&mut h, "a.txt", "c.txt").unwrap();
            }
            t.finish().unwrap();
        };
        let plain = d.join("twice.tar");
        build(&mut File::create(&plain).unwrap(), false);
        let gz = d.join("twice.tar.gz");
        let mut z = flate2::write::GzEncoder::new(File::create(&gz).unwrap(), flate2::Compression::default());
        build(&mut z, true);
        z.finish().unwrap();
        let text = |r: &mut dyn Read| {
            let mut s = String::new();
            r.read_to_string(&mut s)?;
            Ok(s)
        };
        for p in [&plain, &gz] {
            // "pushed out": other archives' lists push this one's out of memory between the
            // look that lists it and the read (a nightly run on NetBSD read "old" so).
            for pass in ["fresh", "listed", "pushed out"] {
                PUSHED_OUT.set(pass == "pushed out");
                let at = format!("{} {pass}", p.display());
                // Copied out first: "fresh", with no list of it made before.
                let out = d.join(format!("out-{}-{pass}", p.file_name().unwrap().to_string_lossy()));
                std::fs::create_dir_all(&out).unwrap();
                let got = copy_out(p, "a.txt", &out, None, false).unwrap();
                assert_eq!(std::fs::read_to_string(got).unwrap(), "newer", "{at}");
                assert_eq!(stream(&p.join("a.txt"), text).unwrap(), "newer", "{at}");
                assert_eq!(stream_at(&p.join("a.txt"), 2, |r, _| text(r), false).unwrap(), "wer", "{at}");
                let many = out.join("many");
                std::fs::create_dir_all(&many).unwrap();
                let (made, r) = copy_out_files(p, &["a.txt".into(), "b.txt".into()], &many, None);
                r.unwrap();
                assert_eq!(made.len(), 2, "{at}");
                assert_eq!(std::fs::read_to_string(many.join("a.txt")).unwrap(), "newer", "{at}");
                assert_eq!(std::fs::read_to_string(many.join("b.txt")).unwrap(), "bee", "{at}");
                list(p, 10).unwrap();
            }
        }
        PUSHED_OUT.set(false);
        assert!(crate::tar_index::load(&gz, &Work::default()).is_some(), "the tar.gz's places are kept");
        // Listed, then pushed out of memory by other archives' lists: still known to give a.txt
        // twice (and c.txt once), with no header read again.
        items(&plain).unwrap();
        LAST.lock().unwrap().retain(|(a, ..)| a != &plain);
        assert!(listed_twice(&plain, &|n| n == "a.txt").unwrap());
        assert!(!listed_twice(&plain, &|n| n == "c.txt").unwrap());
        // A list read again would be kept again.
        assert!(!LAST.lock().unwrap().iter().any(|(a, ..)| a == &plain), "no header read again");
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// A zip that gives a name twice, read by the zip crate (an Info-ZIP Unicode path makes it
    /// so), which reads that name once: a move of it, or of its folder, is refused, and so is
    /// anything that writes the zip anew; the zip stays byte for byte as it was.
    #[test]
    fn a_zip_with_a_name_twice_is_not_written_anew() {
        let d = std::env::temp_dir().join(format!("coxswain-zip-twice-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let mut unicode = vec![1u8];
        unicode.extend(flate2_crc(b"b.txt").to_le_bytes());
        unicode.extend(b"b.txt");
        let mut extra = 0x7075u16.to_le_bytes().to_vec();
        extra.extend((unicode.len() as u16).to_le_bytes());
        extra.extend(&unicode);
        let zip = hand_zip(&[("d/a.txt", b"old", b""), ("d/a.txt", b"newer", b""), ("b.txt", b"bee", &extra)]);
        let zp = d.join("twice.zip");
        std::fs::write(&zp, &zip).unwrap();
        assert_eq!(zip::ZipArchive::new(File::open(&zp).unwrap()).unwrap().len(), 2, "the zip crate reads it once");
        let out = d.join("out");
        std::fs::create_dir_all(&out).unwrap();
        for inner in ["d/a.txt", "d"] {
            assert!(crate::fs::rename(&zp.join(inner), &out.join("moved")).is_err(), "{inner}");
            assert!(!out.join("moved").exists(), "{inner}: nothing written");
            assert_eq!(std::fs::read(&zp).unwrap(), zip, "{inner}: the zip as it was");
        }
        std::fs::write(d.join("c.txt"), "c").unwrap();
        assert!(crate::fs::copy(&d.join("c.txt"), &zp).is_err(), "nothing added");
        assert_eq!(std::fs::read(&zp).unwrap(), zip, "the zip as it was");
        // A folder given again whose Unicode path names a file: the raw names cannot say what the
        // crate hides, so the zip is refused as any with a name twice.
        let mut xt = vec![1u8];
        xt.extend(flate2_crc(b"d/").to_le_bytes());
        xt.extend(b"x.txt");
        let mut extra = 0x7075u16.to_le_bytes().to_vec();
        extra.extend((xt.len() as u16).to_le_bytes());
        extra.extend(&xt);
        let crafted = hand_zip(&[("d/", b"", b""), ("d/", b"", &extra), ("a.txt", b"old", b""), ("a.txt", b"newer", b"")]);
        let cp = d.join("crafted.zip");
        std::fs::write(&cp, &crafted).unwrap();
        assert!(crate::fs::copy(&d.join("c.txt"), &cp).is_err(), "nothing added");
        assert!(crate::fs::rename(&cp.join("a.txt"), &out.join("moved")).is_err(), "not moved");
        assert!(!out.join("moved").exists());
        assert_eq!(std::fs::read(&cp).unwrap(), crafted, "the crafted zip as it was");
        // A folder given twice (as in some jars) loses nothing: still written to.
        let jar = d.join("folder-twice.zip");
        std::fs::write(&jar, hand_zip(&[("d/", b"", b""), ("d/", b"", b""), ("d/a.txt", b"a", b"")])).unwrap();
        crate::fs::copy(&d.join("c.txt"), &jar).unwrap();
        let names: Vec<_> = list(&jar, 10).unwrap().0.into_iter().map(|e| e.name).collect();
        assert!(names.iter().any(|n| n == "c.txt") && names.iter().any(|n| n == "d/a.txt"), "{names:?}");
        std::fs::remove_dir_all(&d).unwrap();
    }

    fn flate2_crc(b: &[u8]) -> u32 {
        let mut c = flate2::Crc::new();
        c.update(b);
        c.sum()
    }

    /// A zip of stored entries (name, data, extra field), written by hand: the zip crate will not
    /// write a name twice.
    fn hand_zip(entries: &[(&str, &[u8], &[u8])]) -> Vec<u8> {
        let (mut zip, mut central) = (vec![], vec![]);
        for &(name, data, x) in entries {
            let at = zip.len() as u32;
            let head = |sig: u32| {
                let mut h = sig.to_le_bytes().to_vec();
                if sig == 0x0201_4b50 {
                    h.extend(20u16.to_le_bytes());
                }
                for v in [20u16, 0, 0, 0, 0x21] {
                    h.extend(v.to_le_bytes());
                }
                h.extend(flate2_crc(data).to_le_bytes());
                h.extend((data.len() as u32).to_le_bytes());
                h.extend((data.len() as u32).to_le_bytes());
                h.extend((name.len() as u16).to_le_bytes());
                h.extend((x.len() as u16).to_le_bytes());
                h
            };
            zip.extend(head(0x0403_4b50));
            zip.extend(name.as_bytes());
            zip.extend(x);
            zip.extend(data);
            central.extend(head(0x0201_4b50));
            central.extend([0u8; 10]);
            central.extend(at.to_le_bytes());
            central.extend(name.as_bytes());
            central.extend(x);
        }
        let start = zip.len() as u32;
        zip.extend(&central);
        zip.extend(0x0605_4b50u32.to_le_bytes());
        zip.extend([0u8; 4]);
        zip.extend((entries.len() as u16).to_le_bytes());
        zip.extend((entries.len() as u16).to_le_bytes());
        zip.extend((central.len() as u32).to_le_bytes());
        zip.extend(start.to_le_bytes());
        zip.extend([0u8; 2]);
        zip
    }

    /// One file early in a large tar is read (a stream, from a byte on, copied out) with as many
    /// headers read as in a tar 8 times as large: never through the rest of the tar. A plain tar
    /// with its list in memory, as a panel holds it (pinned there: other tests push lists out at
    /// any time); a tar.gz with nothing of it in memory, its list kept on disk. And whether a name
    /// is given twice is known with no header read once the list was pushed out of memory by
    /// other archives' lists (`LAST_KEPT`), as a user's previews of other archives do.
    #[test]
    fn an_early_file_of_a_large_tar_is_read_without_the_rest() {
        let d = std::env::temp_dir().join(format!("coxswain-tar-early-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let headers = |n: usize, gz: bool| {
            let p = d.join(format!("{n}.tar{}", if gz { ".gz" } else { "" }));
            let w: Box<dyn io::Write> = if gz {
                Box::new(flate2::write::GzEncoder::new(File::create(&p).unwrap(), flate2::Compression::fast()))
            } else {
                Box::new(File::create(&p).unwrap())
            };
            let mut t = tar::Builder::new(w);
            for i in 0..=n {
                let name = if i == 0 { "first.txt".to_string() } else { format!("f{i}.txt") };
                let mut h = tar::Header::new_gnu();
                h.set_size(5);
                h.set_mode(0o644);
                t.append_data(&mut h, name, &b"hello"[..]).unwrap();
            }
            // The gzip ends as the encoder goes.
            drop(t.into_inner().unwrap());
            PINNED.lock().unwrap().push(p.clone());
            items(&p).unwrap();
            if gz {
                PINNED.lock().unwrap().retain(|a| a != &p);
                uncache(&p);
            }
            let text = |r: &mut dyn Read| {
                let mut s = String::new();
                r.read_to_string(&mut s)?;
                Ok(s)
            };
            assert_eq!(stream(&p.join("first.txt"), text).unwrap(), "hello", "{}", p.display());
            assert_eq!(stream_at(&p.join("first.txt"), 1, |r, _| text(r), false).unwrap(), "ello", "{}", p.display());
            let out = d.join(format!("out-{n}-{gz}"));
            std::fs::create_dir_all(&out).unwrap();
            copy_out(&p, "first.txt", &out, None, false).unwrap();
            // Counted: its head and a copy out, each a pass and the headers it read.
            let work = Work::new();
            assert_eq!(head_in(&p.join("first.txt"), 5, &work).unwrap().0, b"hello");
            copy_out_with(&p, "first.txt", &out.join("again.txt"), None, Copy { work: Some(&work), ..Copy::default() }).unwrap();
            if !gz {
                PINNED.lock().unwrap().retain(|a| a != &p);
                LAST.lock().unwrap().retain(|(a, ..)| a != &p);
                assert!(!listed_twice(&p, &|n| n == "first.txt").unwrap());
                // A list read again would be kept again.
                assert!(!LAST.lock().unwrap().iter().any(|(a, ..)| a == &p), "pushed out of memory: no header read to know");
            }
            work.items()
        };
        for gz in [false, true] {
            let (one, eight) = (headers(500, gz), headers(4000, gz));
            assert_eq!(one, eight, "gz {gz}: as many headers read in a tar 8 times as large");
            assert!(one < 20, "gz {gz}: {one} headers read for the first file");
        }
        assert!(crate::tar_index::load(&d.join("4000.tar.gz"), &Work::default()).is_some(), "the tar.gz's list is kept");
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// Names given twice are kept within their bytes, counted with what each `String` takes: an
    /// archive of hundreds of thousands of one-letter-ish names given twice keeps nothing (it is
    /// listed again when asked), and many archives together never pass `TWICE_ALL`.
    #[test]
    fn names_given_twice_are_kept_within_their_bytes() {
        // A list of its own, not `TWICE`: other tests keep theirs there meanwhile.
        let (mut kept, stamp) = (vec![], (0, None, 0));
        let tiny: Vec<String> = (0..TWICE_BYTES / 32).map(|i| format!("{i:x}")).collect();
        let tiny: Vec<&str> = tiny.iter().map(String::as_str).collect();
        assert!(tiny.iter().map(|n| n.len()).sum::<usize>() < TWICE_BYTES, "short names, under the cap by length alone");
        twice_into(&mut kept, Path::new("hostile.tar"), stamp, &tiny);
        assert!(kept.is_empty(), "too many to keep");
        // Kept once, then too many: nothing of it is left to answer "no" for a name now twice.
        twice_into(&mut kept, Path::new("a.tar"), stamp, &["x"]);
        assert_eq!(kept.len(), 1);
        twice_into(&mut kept, Path::new("a.tar"), stamp, &tiny);
        assert!(kept.is_empty(), "nothing stale kept of an archive now too large");
        let some = &tiny[..tiny.len() / 8];
        for n in 0..TWICE_KEPT {
            twice_into(&mut kept, Path::new(&format!("{n}.tar")), stamp, some);
            assert!(kept.iter().map(|t| t.3).sum::<usize>() <= TWICE_ALL);
        }
        assert!(kept.len() < TWICE_KEPT, "pushed out by bytes before by count");
        assert_eq!(kept.last().unwrap().0, Path::new(&format!("{}.tar", TWICE_KEPT - 1)), "the newest kept");
        // Archives without names given twice: pushed out by count.
        kept.clear();
        for n in 0..=TWICE_KEPT {
            twice_into(&mut kept, Path::new(&format!("{n}.tar")), stamp, &[]);
        }
        assert_eq!(kept.len(), TWICE_KEPT);
        assert_eq!(kept[0].0, Path::new("1.tar"), "the oldest went");
    }

    /// A SCID database in a 7z, too large to look at there: offered to be unpacked beside the
    /// 7z, in a folder of its name, all three files; unpacked whole by the Copy job in one pass
    /// through the 7z (#907), as it can be undone, and opened from there; offered again, the same
    /// folder, nothing unpacked twice; never over another file.
    #[test]
    #[cfg(feature = "games")]
    fn a_game_database_unpacked_beside_its_archive() {
        let d = std::env::temp_dir().join(format!("coxswain-beside-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("src/db")).unwrap();
        let test = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/chess/scid-test");
        for e in ["si5", "sg5", "sn5"] {
            std::fs::copy(test.join(format!("test.{e}")), d.join(format!("src/db/club.{e}"))).unwrap();
        }
        std::fs::write(d.join("src/db/other.pgn"), "1.e4 *\n").unwrap();
        let zip = d.join("Big base.7z");
        create(&zip, &[d.join("src/db")]).unwrap();
        // As both apps do it: the folder made, the files missing copied into it by the job.
        let unpack = |b: &Beside| {
            std::fs::create_dir_all(&b.folder).unwrap();
            crate::undo::run(crate::undo::Op::Copy, &b.missing(), &b.folder, None, &Default::default(), |_| {})
        };
        let path = zip.join("db/club.si5");
        for (n, bare) in [("Lumbras_si5.7z", "Lumbras_si5"), ("games.tar.gz", "games"), ("a.b.zip", "a.b"), ("noend", "noend"), (".7z", ".7z")] {
            assert_eq!(bare_name(Path::new(n)), bare);
        }
        assert_eq!(beside(&path), None, "small: looked at in place");
        assert_eq!(beside_past(&zip.join("db/notes.txt"), 0), None, "no game file");
        let b = beside_past(&path, 0).unwrap();
        assert!(!b.unpacked());
        assert_eq!(b.missing().len(), 3);
        assert_eq!(split(&b.missing()[0]), Some((zip.clone(), "db/club.si5".to_string())));
        assert_eq!((b.folder.clone(), b.files.len(), b.open.clone()), (d.join("Big base"), 3, d.join("Big base/club.si5")));
        assert!(!b.files.iter().any(|f| f.ends_with("other.pgn")));
        let ran = unpack(&b);
        assert!(ran.failed.is_empty() && ran.stopped.is_none(), "{:?}", ran.failed);
        let open = b.open.clone();
        let games = |p: &Path| {
            let l = crate::chess::Library::open(p).unwrap();
            while !l.progress().done {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            l.progress().games
        };
        assert!(games(&open) > 0);
        assert_eq!(games(&open), games(&d.join("src/db/club.si5")));
        // No passing name left beside them.
        assert_eq!(std::fs::read_dir(&b.folder).unwrap().count(), 3);
        // Again: the same folder, its files whole, nothing copied over them.
        assert_eq!(beside_past(&path, 0).unwrap().folder, b.folder);
        assert!(b.unpacked());
        assert!(b.missing().is_empty());
        // Undone as a copy is (not run here: it goes to the bin).
        let touched = ran.rec.touched();
        assert_eq!(touched.iter().filter(|p| p.parent() == Some(b.folder.as_path())).count(), 3, "{touched:?}");
        // A file of the same name and another size there: the next folder.
        std::fs::write(b.folder.join("club.sg5"), "mine").unwrap();
        let c = beside_past(&path, 0).unwrap();
        assert_eq!(c.folder, d.join("Big base (2)"));
        assert!(!unpack(&b).failed.is_empty(), "never over the file that came");
        assert_eq!(std::fs::read(b.folder.join("club.sg5")).unwrap(), b"mine");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Files of one folder of a 7z or a tar.gz out in one pass: what was there is never written
    /// over nor said to be written (the job would record it, and undo would bin it), the rest
    /// come out, and the error says so (#907).
    #[test]
    fn files_of_one_folder_come_out_in_one_pass_never_over_a_file() {
        let d = std::env::temp_dir().join(format!("coxswain-one-pass-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("src/db")).unwrap();
        for n in ["a.pgn", "b.pgn", "c.pgn"] {
            std::fs::write(d.join("src/db").join(n), format!("[Event \"{n}\"]\n1.e4 *\n")).unwrap();
        }
        for name in ["games.7z", "games.tar.gz"] {
            let archive = d.join(name);
            create(&archive, &[d.join("src/db")]).unwrap();
            let out = d.join(format!("out-{name}"));
            std::fs::create_dir_all(&out).unwrap();
            let paths: Vec<PathBuf> = ["a.pgn", "c.pgn"].iter().map(|n| archive.join("db").join(n)).collect();
            let (a, names) = one_pass(&paths, &out).unwrap();
            assert_eq!((a, names.clone()), (archive.clone(), vec!["db/a.pgn".to_string(), "db/c.pgn".to_string()]));
            // A file of that name came while it ran.
            std::fs::write(out.join("c.pgn"), "mine").unwrap();
            let work = Work::new();
            let (wrote, r) = copy_out_files_in(&archive, &names, &out, None, &work);
            // One pass (an item), and a tar's headers each an item once: no second pass.
            let entries = items(&archive).unwrap().len() as u64;
            let most = if name.ends_with(".7z") { 1 } else { 1 + entries };
            assert!((1..=most).contains(&work.items()), "{name}: {} items, at most {most}", work.items());
            assert_eq!(wrote, [(out.join("a.pgn"), out.join("a.pgn"))], "{name}");
            assert!(r.is_err(), "{name}");
            assert_eq!(std::fs::read(out.join("c.pgn")).unwrap(), b"mine");
            assert_eq!(std::fs::read(out.join("a.pgn")).unwrap(), std::fs::read(d.join("src/db/a.pgn")).unwrap());
            assert!(!out.join("b.pgn").exists());
            // There already: no one pass, the job goes a file at a time.
            assert!(one_pass(&paths, &out).is_none());
            // Not of one folder, or one file: no one pass either.
            assert!(one_pass(&paths[..1], &out).is_none());
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A list kept compact: names one after another, unsound ones left out but counted; and
    /// a large one pushes the others out, so one list of millions is all that is kept.
    #[test]
    fn kept_lists_are_compact_and_one_large_one_is_kept_alone() {
        let item = |name: &str| Item { name: name.into(), size: 1, dir: false, modified: 2, locked: false, link: false, further: false };
        let items: Items = [item("a/b.txt"), item("../out"), item("c")].into_iter().collect();
        assert_eq!((items.len(), items.seen), (2, 3));
        let names: Vec<&str> = items.iter().map(|it| it.name).collect();
        assert_eq!(names, ["a/b.txt", "c"]);
        let big = |n: usize| {
            let mut i = Items::default();
            i.push(Item { name: "x".repeat(n), ..item("") });
            Arc::new(i.done())
        };
        // A list of its own, not `LAST`: other tests keep theirs there meanwhile.
        let (mut last, stamp) = (vec![], (0, None, 0));
        let names = |last: &Vec<Looked>| last.iter().map(|(p, ..)| p.to_string_lossy().into_owned()).collect::<Vec<_>>();
        kept_with(&mut last, Path::new("small.zip"), stamp, big(10));
        kept_with(&mut last, Path::new("one.7z"), stamp, big(LAST_BYTES * 3 / 4));
        assert_eq!(names(&last), ["small.zip", "one.7z"]);
        kept_with(&mut last, Path::new("two.7z"), stamp, big(LAST_BYTES * 3 / 4));
        assert_eq!(names(&last), ["two.7z"], "the older went to make room for the newest");
    }

    /// A list a panel holds is not pushed out by the lists of more archives than `LAST_KEPT`
    /// (previews of other archives, a search), only by their bytes (#1127).
    #[test]
    fn a_held_list_outlasts_other_archives_lists() {
        let one = |n: usize| {
            let mut i = Items::default();
            i.push(Item { name: "x".repeat(n), size: 1, dir: false, modified: 2, locked: false, link: false, further: false });
            Arc::new(i.done())
        };
        let (mut last, stamp) = (vec![], (0, None, 0));
        kept_with(&mut last, Path::new("browsed.zip"), stamp, one(10));
        let _panel = last[0].3.clone();
        for n in 0..LAST_KEPT * 2 {
            kept_with(&mut last, Path::new(&format!("{n}.zip")), stamp, one(10));
        }
        assert_eq!(last[0].0, Path::new("browsed.zip"), "held: kept");
        assert_eq!(last.len(), LAST_KEPT + 1, "the others are pushed out past LAST_KEPT");
        // Read anew (changed, or pushed out by bytes), it is held still.
        kept_with(&mut last, Path::new("browsed.zip"), stamp, one(10));
        assert_eq!(last.len(), LAST_KEPT + 1, "a new read of the held one pushes out no other");
        for n in 0..LAST_KEPT * 2 {
            kept_with(&mut last, Path::new(&format!("{n}.zip")), stamp, one(10));
        }
        assert!(last.iter().any(|(p, ..)| p == Path::new("browsed.zip")), "held after a new read");
        let paths = |last: &Vec<Looked>| last.iter().map(|(p, ..)| p.to_str().unwrap().to_string()).collect::<Vec<_>>();
        // Room for the held list beside it, none for another.
        let big = one(LAST_BYTES - last[0].2.bytes() - std::mem::size_of::<Row>());
        kept_with(&mut last, Path::new("big.7z"), stamp, big);
        assert_eq!(paths(&last), ["browsed.zip", "big.7z"], "past the bytes, the lists not held go first");
        kept_with(&mut last, Path::new("huge.7z"), stamp, one(LAST_BYTES));
        assert_eq!(last.iter().map(|(p, ..)| p.to_str().unwrap()).collect::<Vec<_>>(), ["huge.7z"], "by bytes, held or not");
    }

    /// A list of over a million entries keeps its "none given twice" (#1134): a one-file read of
    /// a huge zip, its list gone from memory with the panel, does not list it again to know.
    #[test]
    fn a_huge_list_keeps_none_given_twice() {
        let mut items = Items::default();
        for i in 0..(1 << 20) + 1 {
            items.push(Item { name: format!("{i:x}"), size: 1, dir: false, modified: 2, locked: false, link: false, further: false });
        }
        let (mut kept, stamp) = (vec![], (0, None, 0));
        twice_into(&mut kept, Path::new("huge.zip"), stamp, &twice_of(&items));
        assert_eq!(kept.len(), 1, "kept");
        assert!(kept[0].2.is_empty(), "none given twice");
    }

    /// An archive put in another's place with the same size and modified time (a copy keeping the
    /// time; FAT dates in steps of 2 s) is listed anew, not taken for the one listed before (#1135).
    #[test]
    fn an_archive_in_anothers_place_with_its_size_and_time_is_listed_anew() {
        use zip::write::SimpleFileOptions;
        let d = std::env::temp_dir().join(format!("coxswain-same-stamp-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let zip = |p: &Path, name: &str| {
            let mut w = zip::ZipWriter::new(File::create(p).unwrap());
            w.start_file(name, SimpleFileOptions::default().last_modified_time(zip::DateTime::default())).unwrap();
            io::Write::write_all(&mut w, b"same").unwrap();
            w.finish().unwrap();
        };
        let (a, b) = (d.join("a.zip"), d.join("b.zip"));
        zip(&a, "a.txt");
        zip(&b, "b.txt");
        let names = |p: &Path| list(p, 10).unwrap().0.into_iter().map(|e| e.name).collect::<Vec<_>>();
        assert_eq!(names(&a), ["a.txt"]);
        let was = std::fs::metadata(&a).unwrap();
        File::options().write(true).open(&b).unwrap().set_modified(was.modified().unwrap()).unwrap();
        std::fs::rename(&b, &a).unwrap();
        let m = std::fs::metadata(&a).unwrap();
        assert_eq!((m.len(), m.modified().unwrap()), (was.len(), was.modified().unwrap()), "same size and time");
        assert_eq!(names(&a), ["b.txt"]);
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// A large list goes when the last panel holding it leaves; a small one stays for the next
    /// look, and so does a large one another panel still holds.
    #[test]
    fn a_large_list_goes_with_its_last_hold() {
        let big = |n: usize| {
            let mut i = Items::default();
            i.push(Item { name: "x".repeat(n), size: 1, dir: false, modified: 2, locked: false, link: false, further: false });
            Arc::new(i.done())
        };
        let (mut last, stamp) = (vec![], (0, None, 0));
        kept_with(&mut last, Path::new("small.zip"), stamp, big(10));
        kept_with(&mut last, Path::new("large.7z"), stamp, big(HELD_ONLY + 1));
        let token = |i: usize| last[i].3.clone();
        let (small, other, panel) = (token(0), token(1), token(1));
        // A preview still reading the large list does not keep it.
        let reader = last[1].2.clone();
        let_go(&mut last, small);
        let_go(&mut last, panel);
        assert_eq!(last.len(), 2, "the other panel still holds the large one");
        let_go(&mut last, other);
        assert_eq!(last.iter().map(|(p, ..)| p.to_str().unwrap()).collect::<Vec<_>>(), ["small.zip"]);
        assert_eq!(reader.len(), 1, "what reads it keeps its own");
    }

    thread_local! {
        /// Whether this thread holds `nested_alone`.
        static ALONE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }

    /// `nested_alone`, held: let go when dropped.
    pub(crate) struct Alone {
        _one: std::sync::MutexGuard<'static, ()>,
    }

    impl Drop for Alone {
        fn drop(&mut self) {
            ALONE.with(|a| a.set(false));
        }
    }

    /// Held by every test that makes copies of archives inside archives: they share `NESTED`
    /// and its folder, which `clean_up` empties, so they run one at a time. `clean_up` in a
    /// test that does not hold it panics (#1752).
    pub(crate) fn nested_alone() -> Alone {
        static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        ALONE.with(|a| a.set(true));
        Alone { _one: one }
    }

    /// Whether this thread holds `nested_alone`.
    pub(crate) fn alone() -> bool {
        ALONE.with(std::cell::Cell::get)
    }

    /// How many files named one of `names` there are in this run's folders `subs` of copies of
    /// archives inside archives (`nested`, `search-nested`), and their bytes. Other tests make
    /// and remove copies there at the same time, so a test counts only its own archives'
    /// copies, never the whole folder (#1884): their names must be used by no other test of
    /// the binary. Earlier runs' folders (one killed may have left copies) are not looked at.
    pub(crate) fn copies_named(subs: &[&str], names: &[&str]) -> (usize, u64) {
        fn walk(p: &Path, names: &[&str], found: &mut (usize, u64)) {
            for e in std::fs::read_dir(p).into_iter().flatten().flatten() {
                let Ok(m) = e.metadata() else { continue };
                if m.is_dir() {
                    walk(&e.path(), names, found);
                } else if names.iter().any(|n| e.file_name() == *n) {
                    *found = (found.0 + 1, found.1 + m.len());
                }
            }
        }
        let mut found = (0, 0);
        if let Some(f) = crate::helper::folder() {
            for sub in subs {
                walk(&f.join(sub).join(crate::spill::run()), names, &mut found);
            }
        }
        found
    }

    /// FAT keeps a file's time in steps of two seconds, exFAT in steps of 10 ms: an archive
    /// written anew within one step of the old one is still dated after it, so no list of the
    /// archive takes it for unchanged. CI makes such disks on Windows and names them in
    /// `COXSWAIN_FAT_DIRS` (`;` between them there, `:` elsewhere).
    #[test]
    #[ignore = "needs COXSWAIN_FAT_DIRS: folders on FAT32 or exFAT disks"]
    fn on_a_fat_disk_a_rewrite_is_dated_after_the_old_archive() {
        let dirs = std::env::var_os("COXSWAIN_FAT_DIRS").expect("COXSWAIN_FAT_DIRS");
        let mut seen = 0;
        for dir in std::env::split_paths(&dirs).filter(|d| !d.as_os_str().is_empty()) {
            let (archive, tmp) = (dir.join("old.zip"), dir.join("new.zip"));
            std::fs::write(&archive, "old").unwrap();
            std::fs::write(&tmp, "new").unwrap();
            // The same time, as a write within one step gives.
            let t = std::fs::metadata(&archive).unwrap().modified().unwrap();
            File::options().write(true).open(&tmp).unwrap().set_modified(t).unwrap();
            dated_after(&tmp, &archive);
            let (old, new) = (std::fs::metadata(&archive).unwrap().modified().unwrap(), std::fs::metadata(&tmp).unwrap().modified().unwrap());
            assert!(new > old, "{}: {new:?} is not after {old:?}", dir.display());
            // And no further than the step needs: two seconds at most.
            assert!(new.duration_since(old).unwrap() <= std::time::Duration::from_millis(2001), "{}", dir.display());
            // A whole rewrite there too: the archive renamed into, dated after.
            let zip = dir.join("keep.zip");
            std::fs::write(dir.join("a.txt"), "a").unwrap();
            std::fs::write(dir.join("b.txt"), "b").unwrap();
            create(&zip, &[dir.join("a.txt"), dir.join("b.txt")]).unwrap();
            let before = std::fs::metadata(&zip).unwrap().modified().unwrap();
            remove(&zip, &["b.txt".to_string()], None).unwrap();
            let after = std::fs::metadata(&zip).unwrap().modified().unwrap();
            assert!(after > before, "{}: a rewrite kept its date", dir.display());
            for f in [archive, tmp, zip, dir.join("a.txt"), dir.join("b.txt")] {
                let _ = std::fs::remove_file(f);
            }
            seen += 1;
        }
        assert!(seen > 0, "no folder in COXSWAIN_FAT_DIRS");
    }

    #[test]
    #[cfg(feature = "documents")]
    fn a_mailbox_opens_like_a_folder_of_messages_read_only() {
        let d = crate::pictures::tests::folder("mbox");
        let mbox = d.join("Launch.mbox");
        let msg = |from: &str, date: &str, subject: &str, body: &str| {
            format!("From {from} Mon Sep 28 10:00:00 2026\nFrom: {from}\nDate: {date}\nSubject: {subject}\n\n{body}\n\n")
        };
        let text = [
            msg("ada@example.com", "Mon, 28 Sep 2026 10:00:00 +0000", "Go/no-go", "Go for launch."),
            msg("bob@example.com", "Tue, 29 Sep 2026 11:00:00 +0000", "Weather: fine", "Clear skies.\nFrom here it looks good."),
        ]
        .concat();
        std::fs::write(&mbox, &text).unwrap();
        assert!(opens(&mbox) && read_only(&mbox) && !is_archive(&mbox), "opens, but search reads it as mail");
        let (list, more) = list(&mbox, 100).unwrap();
        assert!(!more);
        let names: Vec<&str> = list.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["001 2026-09-28 - ada@example.com - Go_no-go.eml", "002 2026-09-29 - bob@example.com - Weather_ fine.eml"]);
        let copy = peek(&mbox.join(names[1])).unwrap();
        let got = std::fs::read_to_string(&copy).unwrap();
        assert!(got.starts_with("From: bob@example.com") && got.contains("From here it looks good."), "{got}");
        let m = crate::extract::mail::summary(&copy, u64::MAX).unwrap();
        assert_eq!(m.subject, "Weather: fine");
        // Out, all of it: one file a message.
        let out = extract(&mbox, &d).unwrap();
        assert_eq!(std::fs::read_dir(&out).unwrap().count(), 2);
        assert!(add(&mbox, &[("x.txt".into(), copy.clone())], None).is_err(), "never written");
        assert!(split(&mbox.join(names[0])).is_some());
        let (all, _) = endings();
        assert!(all.contains(&".mbox") && all.contains(&".cbz"));
        // A long subject in a script of three bytes a letter, with a character that turns text
        // around: a name of at most 100 bytes in all but its number, and no such character.
        let long = crate::extract::mail::Listed { start: 0, len: 1, secs: 0, from: "\u{202e}gpj.exe".into(), subject: "発射".repeat(80) };
        // A message that cannot be written is left out, counted, and the others come.
        let to = d.join("some");
        std::fs::create_dir_all(to.join(names[0])).unwrap();
        let err = copy_out_with(&mbox, "", &to, None, Copy::default()).unwrap_err();
        assert!(err.to_string().contains('1'), "{err}");
        assert!(to.join(names[1]).is_file());
        let name = message_name(0, 3, &long);
        assert!(name.len() <= 3 + 1 + 100 + 4 && !name.contains('\u{202e}'), "{name}");
        assert!(is_comic(Path::new("a.CBZ")) && !is_comic(&mbox));
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn a_zip_split_into_parts_opens_as_one_read_only() {
        let d = crate::pictures::tests::folder("zip-cut-parts");
        let src = d.join("src");
        std::fs::create_dir_all(&src).unwrap();
        // Bytes that do not pack, so the parts hold the entries' data too.
        let noise: Vec<u8> = (0..60_000u32).map(|i| (i.wrapping_mul(2654435761) >> 13) as u8).collect();
        std::fs::write(src.join("noise.bin"), &noise).unwrap();
        std::fs::write(src.join("note.txt"), b"in parts").unwrap();
        let whole = d.join("whole.zip");
        create(&whole, &[src.join("noise.bin"), src.join("note.txt")]).unwrap();
        let bytes = std::fs::read(&whole).unwrap();
        for (i, part) in bytes.chunks(25_000).enumerate() {
            std::fs::write(d.join(format!("split.zip.{:03}", i + 1)), part).unwrap();
        }
        let first = d.join("split.zip.001");
        assert!(opens(&first) && read_only(&first));
        let names: Vec<String> = crate::fs::list(&first, true).unwrap().into_iter().map(|e| e.name).collect();
        assert_eq!(names, ["..", "noise.bin", "note.txt"]);
        assert_eq!(std::fs::read(peek(&first.join("note.txt")).unwrap()).unwrap(), b"in parts");
        assert_eq!(std::fs::read(peek(&first.join("noise.bin")).unwrap()).unwrap(), noise);
        assert_eq!(crate::enter::enter(&first, false, crate::enter::Place::Disk), crate::enter::Enter::Archive);
        std::fs::remove_dir_all(d).unwrap();
    }

    /// Two archives each holding a file of the same name, size and date: each look gets its
    /// own copy, so nothing kept by a copy's path (a listing, a ChessBase archive unpacked) is
    /// taken for the other's. The same file looked at again gets the same copy.
    #[test]
    fn same_name_size_and_date_in_two_archives_are_two_copies() {
        let _alone = nested_alone();
        let d = crate::pictures::tests::folder("peek-origin");
        let when = crate::fs::epoch(1_700_000_000);
        let mut outers = vec![];
        for (n, inside) in [(1, "a"), (2, "b")] {
            let src = d.join(format!("src{n}"));
            std::fs::create_dir_all(&src).unwrap();
            let file = src.join(inside);
            std::fs::write(&file, inside).unwrap();
            File::options().write(true).open(&file).unwrap().set_modified(when).unwrap();
            let inner = src.join("games.zip");
            create(&inner, &[file]).unwrap();
            File::options().write(true).open(&inner).unwrap().set_modified(when).unwrap();
            let outer = d.join(format!("outer{n}.zip"));
            create(&outer, &[inner]).unwrap();
            outers.push(outer);
        }
        let it = |o: &Path| items(o).unwrap().iter().find(|i| i.name == "games.zip").map(|i| (i.size, i.modified)).unwrap();
        assert_eq!(it(&outers[0]), it(&outers[1]), "the same name, size and date");
        let names = |o: &Path| {
            let copy = peek(&o.join("games.zip")).unwrap();
            (copy.clone(), list(&copy, 10).unwrap().0.into_iter().map(|e| e.name).collect::<Vec<_>>())
        };
        let (first, one) = names(&outers[0]);
        let (second, two) = names(&outers[1]);
        assert_ne!(first, second);
        assert_eq!((one, two), (vec!["a".to_string()], vec!["b".to_string()]));
        assert_eq!(names(&outers[0]).0, first, "the same file, the same copy");
        std::fs::remove_dir_all(d).unwrap();
    }

    /// The other copies to look at (a history's file, a snapshot's diff, a report): one folder
    /// for each origin, so two commits' files of the same name, size and date never share what
    /// is kept by a copy's path; a crafted name stays inside.
    #[test]
    fn copies_of_two_origins_of_the_same_name_are_two_files() {
        let a = peek_write("x@1", "notes.txt", b"same").unwrap();
        assert_eq!(std::fs::read(&a).unwrap(), b"same");
        let b = peek_write("x@2", "notes.txt", b"same").unwrap();
        assert!(a != b && !a.exists(), "a fresh folder, the one before gone");
        assert_eq!(a.file_name(), b.file_name());
        assert_eq!(peek_write("x@1", "notes.txt", b"same").unwrap(), a, "the same origin, the same copy");
        assert_ne!(peek_write("x@1", "notes.txt", b"later").unwrap(), a, "other text, another copy");
        for bad in ["../evil", "a/b", ""] {
            let c = peek_write("y", bad, b"").unwrap();
            assert_eq!((c.file_name().unwrap(), c.parent().and_then(Path::parent)), ("file".as_ref(), a.parent().and_then(Path::parent)), "{bad}");
        }
    }

    #[test]
    fn a_games_database_looked_at_inside_an_archive_brings_the_files_beside_it() {
        let _alone = nested_alone();
        let d = crate::pictures::tests::folder("peek-base");
        let src = d.join("src");
        std::fs::create_dir_all(&src).unwrap();
        for n in ["Club.cbh", "Club.cbg", "Club.CBA", "club.si4", "club.sg4", "club.sn4", "other.cbg"] {
            std::fs::write(src.join(n), n).unwrap();
        }
        // On its own in a zip, and two levels down (zip in tar.gz in zip).
        let zip = d.join("games.zip");
        create(&zip, &[src.clone()]).unwrap();
        let mid = d.join("mid.tar.gz");
        create(&mid, std::slice::from_ref(&zip)).unwrap();
        let outer = d.join("outer.zip");
        create(&outer, std::slice::from_ref(&mid)).unwrap();
        for at in [zip.join("src"), outer.join("mid.tar.gz/games.zip/src")] {
            let cbh = peek(&at.join("Club.cbh")).unwrap();
            let beside = |n: &str| cbh.with_file_name(n);
            assert_eq!(std::fs::read(beside("Club.cbg")).unwrap(), b"Club.cbg", "{at:?}");
            assert!(beside("Club.CBA").is_file() && !beside("other.cbg").exists());
            let si4 = peek(&at.join("club.si4")).unwrap();
            assert!(si4.with_file_name("club.sg4").is_file() && si4.with_file_name("club.sn4").is_file());
            // Any other file comes alone.
            let one = peek(&at.join("other.cbg")).unwrap();
            assert_eq!(std::fs::read_dir(one.parent().unwrap()).unwrap().count(), 1);
        }
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn an_archive_stored_as_it_is_inside_another_is_read_in_place_whatever_its_size() {
        let _alone = nested_alone();
        let d = crate::pictures::tests::folder("in-place");
        // A 7z over the copy limit (stored, its bytes as they are), with a note and a game.
        let src = d.join("src");
        std::fs::create_dir_all(src.join("games")).unwrap();
        let mut x = 9u64;
        let noise: Vec<u8> = (0..(NESTED_MAX as usize * 2)).map(|_| { x ^= x << 13; x ^= x >> 7; x ^= x << 17; x as u8 }).collect();
        std::fs::write(src.join("games/noise.bin"), &noise).unwrap();
        std::fs::write(src.join("games/note.txt"), b"a game of go, black wins").unwrap();
        let seven = d.join("ranks.7z");
        let mut w = sevenz_rust2::ArchiveWriter::create(&seven).unwrap();
        w.set_content_methods(vec![sevenz_rust2::EncoderMethod::COPY.into()]);
        w.push_source_path(&src, |_| true).unwrap();
        w.finish().unwrap();
        assert!(std::fs::metadata(&seven).unwrap().len() > NESTED_MAX);
        let zip_of = |to: &Path, method: zip::CompressionMethod| {
            let mut z = zip::ZipWriter::new(File::create(to).unwrap());
            z.start_file("readme.txt", zip::write::SimpleFileOptions::default()).unwrap();
            z.write_all(b"the dataset").unwrap();
            z.start_file("ranks.7z", zip::write::SimpleFileOptions::default().compression_method(method)).unwrap();
            z.write_all(&std::fs::read(&seven).unwrap()).unwrap();
            z.finish().unwrap();
        };
        let (stored, packed) = (d.join("dataset.zip"), d.join("packed.zip"));
        zip_of(&stored, zip::CompressionMethod::Stored);
        zip_of(&packed, zip::CompressionMethod::Deflated);
        // Bytes written to the cache's copies of this test's archives inside archives.
        let nested_bytes = || copies_named(&["nested", "search-nested"], &["ranks.7z", "2d.7z.001", "2d.7z.002"]).1;
        let before = nested_bytes();
        // Browsed, previewed, copied out: from the zip's own bytes.
        let (listed, _) = listing(&stored, "ranks.7z/games").unwrap();
        let names: Vec<&str> = listed.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["..", "noise.bin", "note.txt"]);
        let note = stored.join("ranks.7z").join("games").join("note.txt");
        assert_eq!(std::fs::read(peek(&note).unwrap()).unwrap(), b"a game of go, black wins");
        let out = d.join("out");
        std::fs::create_dir_all(&out).unwrap();
        copy_out(&stored, "ranks.7z/games/noise.bin", &out, None, false).unwrap();
        assert!(std::fs::read(out.join("noise.bin")).unwrap() == noise);
        // Search knows its files, reading it in place too.
        let found = search_entries(&stored, std::fs::metadata(&stored).unwrap().len()).unwrap();
        assert!(found.iter().any(|e| e.name == "ranks.7z/games/note.txt"), "search lists it");
        let mut read = vec![];
        search_read(&stored, 0, &|n, _| n == "ranks.7z/games/note.txt", &|n| n == "ranks.7z", &mut |n, from| {
            let mut t = String::new();
            from.read_to_string(&mut t).unwrap();
            read.push((n[0].to_string(), t));
            true
        })
        .unwrap();
        assert_eq!(read, [("ranks.7z/games/note.txt".to_string(), "a game of go, black wins".to_string())]);
        assert_eq!(nested_bytes(), before, "nothing was copied into the cache");
        // Split into parts, each stored: its parts read in place, one after another.
        let bytes = std::fs::read(&seven).unwrap();
        let half = bytes.len() / 2;
        let split = d.join("split.zip");
        let mut z = zip::ZipWriter::new(File::create(&split).unwrap());
        for (n, part) in [("2d/2d.7z.001", &bytes[..half]), ("2d/2d.7z.002", &bytes[half..])] {
            z.start_file(n, zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored)).unwrap();
            z.write_all(part).unwrap();
        }
        z.finish().unwrap();
        let note = split.join("2d").join("2d.7z.001").join("games").join("note.txt");
        assert_eq!(std::fs::read(peek(&note).unwrap()).unwrap(), b"a game of go, black wins");
        assert_eq!(nested_bytes(), before, "nothing was copied into the cache for the parts either");
        // Search looks into it too, its parts read in place.
        let found = search_entries(&split, std::fs::metadata(&split).unwrap().len()).unwrap();
        assert!(found.iter().any(|e| e.name == "2d/2d.7z.001/games/note.txt"), "search lists it");
        assert!(found.iter().any(|e| e.name == "2d/2d.7z.002"), "the later part by its own name");
        let mut read = vec![];
        search_read(&split, 0, &|n, _| n == "2d/2d.7z.001/games/note.txt", &|n| n == "2d/2d.7z.001", &mut |n, from| {
            let mut t = String::new();
            from.read_to_string(&mut t).unwrap();
            read.push((n[0].to_string(), t));
            true
        })
        .unwrap();
        assert_eq!(read, [("2d/2d.7z.001/games/note.txt".to_string(), "a game of go, black wins".to_string())]);
        assert_eq!(nested_bytes(), before, "search copied nothing either");
        // Packed, it is still copied, and over the limit refused as before.
        let err = listing(&packed, "ranks.7z").unwrap_err();
        assert!(err.to_string().contains("ranks.7z"), "{err}");
        clean_up();
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn an_archive_inside_an_archive_opens_from_a_copy_and_is_never_changed() {
        let _alone = nested_alone();
        let d = crate::pictures::tests::folder("nested");
        // inner.tar.gz (deep/note.txt) in mid.zip, in outer.zip beside top.txt.
        let src = d.join("src");
        std::fs::create_dir_all(src.join("deep")).unwrap();
        std::fs::write(src.join("deep/note.txt"), b"three levels down").unwrap();
        let inner = d.join("inner.tar.gz");
        create(&inner, &[src.join("deep")]).unwrap();
        let mid = d.join("mid.zip");
        create(&mid, std::slice::from_ref(&inner)).unwrap();
        std::fs::write(d.join("top.txt"), b"top").unwrap();
        let outer = d.join("outer.zip");
        create(&outer, &[mid.clone(), d.join("top.txt")]).unwrap();
        let names = |dir: &Path| -> Vec<String> {
            crate::fs::list(dir, true).unwrap().into_iter().map(|e| e.name).collect()
        };
        assert_eq!(names(&outer), ["..", "mid.zip", "top.txt"]);
        // Each level lists as a folder, its paths through all of them.
        let at_mid = outer.join("mid.zip");
        assert!(opens_inside(&at_mid) && is_folder(&outer, "mid.zip").unwrap());
        assert_eq!(names(&at_mid), ["..", "inner.tar.gz"]);
        let at_inner = at_mid.join("inner.tar.gz");
        let (listed, _) = listing(&outer, "mid.zip/inner.tar.gz/deep").unwrap();
        assert_eq!(listed[1].path, at_inner.join("deep").join("note.txt"));
        assert_eq!(listed[0].path, at_inner);
        // Looked at, copied out: from the copies in the cache, as deep as they go.
        let note = at_inner.join("deep/note.txt");
        assert_eq!(std::fs::read(peek(&note).unwrap()).unwrap(), b"three levels down");
        let out = d.join("out");
        std::fs::create_dir_all(&out).unwrap();
        copy_out(&outer, "mid.zip/inner.tar.gz/deep", &out, None, false).unwrap();
        assert_eq!(std::fs::read(out.join("deep/note.txt")).unwrap(), b"three levels down");
        // The inner archive itself is still a file to copy out.
        copy_out(&outer, "mid.zip", &out, None, false).unwrap();
        assert_eq!(std::fs::read(out.join("mid.zip")).unwrap(), std::fs::read(&mid).unwrap());
        // Nothing inside is changed, by the archive's calls or by the file operations.
        let before = std::fs::read(&outer).unwrap();
        assert!(nested(&outer, "mid.zip/inner.tar.gz", false) && !nested(&outer, "mid.zip", false));
        assert!(nested_dir(&at_inner) && nested_dir(&at_mid) && !nested_dir(&outer));
        let err = add(&outer, &[("mid.zip/x.txt".into(), d.join("top.txt"))], None).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::PermissionDenied);
        assert!(remove(&outer, &["mid.zip/inner.tar.gz".into()], None).is_err());
        assert!(mkdir(&outer, "mid.zip/new", None).is_err());
        assert!(rename_in(&outer, "mid.zip/inner.tar.gz", "mid.zip/b.tar.gz", None).is_err());
        assert!(crate::fs::delete(&note).is_err() && crate::fs::copy(&d.join("top.txt"), &at_mid).is_err());
        assert_eq!(std::fs::read(&outer).unwrap(), before);
        // The archive inside itself can still go, as a file of the outer one.
        assert!(!nested(&outer, "top.txt", false));
        // A copy is made once while its archive does not change; the oldest go past the most kept.
        let copies = |n: &str| {
            NESTED.lock().unwrap().iter().filter(|k| k.copy.file_name().is_some_and(|f| f == n)).count()
        };
        let _ = listing(&outer, "mid.zip").unwrap();
        assert_eq!(copies("mid.zip"), 1);
        clean_up();
        assert_eq!(copies("mid.zip"), 0);
        assert_eq!(names(&at_mid), ["..", "inner.tar.gz"], "made again after clean_up");
        // Only so deep (in the same test: `clean_up` empties what all of them share).
        std::fs::write(d.join("a.txt"), b"a").unwrap();
        let mut last = d.join("a.txt");
        let mut path = String::new();
        for i in 0..=NESTED_DEPTH + 1 {
            let z = d.join(format!("l{i}.zip"));
            create(&z, std::slice::from_ref(&last)).unwrap();
            if i > 0 {
                path = format!("{}/{path}", last.file_name().unwrap().to_string_lossy());
            }
            last = z;
        }
        // The outermost holds NESTED_DEPTH + 1 archives inside each other.
        let path = path.trim_end_matches('/').to_string();
        let err = listing(&last, &path).unwrap_err();
        assert!(err.to_string().contains(&NESTED_DEPTH.to_string()), "{err}");
        let shallower = path.rsplit_once('/').unwrap().0;
        assert!(listing(&last, shallower).is_ok());
        assert!(NESTED.lock().unwrap().len() <= NESTED_KEPT, "the oldest copies went");
        // No copy is left whose archive went with an older one.
        assert!(NESTED.lock().unwrap().iter().all(|k| k.outer.is_file() && k.copy.is_file()));
        clean_up();
        // Too large: what it claims is refused before anything is unpacked, and all the copies
        // together stay within NESTED_ALL, the oldest going first.
        let noise = |n: usize, seed: u64| -> Vec<u8> {
            let mut x = seed | 1;
            (0..n).map(|_| { x ^= x << 13; x ^= x >> 7; x ^= x << 17; x as u8 }).collect()
        };
        let pack = |name: &str, bytes: &[u8]| -> PathBuf {
            let f = d.join(name);
            std::fs::write(&f, bytes).unwrap();
            let z = d.join(format!("{name}.zip"));
            create(&z, std::slice::from_ref(&f)).unwrap();
            z
        };
        let big = pack("big.bin", &noise(NESTED_MAX as usize + 1, 3));
        let parts: Vec<PathBuf> =
            (0..4).map(|i| pack(&format!("part{i}.bin"), &noise(NESTED_MAX as usize * 9 / 10, i + 5))).collect();
        let many = d.join("many.zip");
        create(&many, &[&[big.clone()][..], &parts].concat()).unwrap();
        let err = listing(&many, "big.bin.zip").unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::FileTooLarge, "{err}");
        assert!(NESTED.lock().unwrap().is_empty(), "nothing unpacked for it");
        for i in 0..4 {
            listing(&many, &format!("part{i}.bin.zip")).unwrap();
            let kept = NESTED.lock().unwrap();
            assert!(kept.iter().map(|k| k.size).sum::<u64>() <= NESTED_ALL);
        }
        assert!(copies("part0.bin.zip") == 0 && copies("part3.bin.zip") == 1, "the oldest went");
        // Held while an operation goes through it: part0's copy stays, however many come.
        let (_, _, held) = resolve(&many, "part0.bin.zip/part0.bin", false).unwrap();
        for i in [1, 2, 3, 1, 2] {
            listing(&many, &format!("part{i}.bin.zip")).unwrap();
        }
        assert_eq!(copies("part0.bin.zip"), 1, "held, kept");
        // Let go when dropped. Only this test's own copies are asked about (#1764): `HELD` is
        // the whole process's, and a preview another test has open holds its file there
        // (`hold_copy`, an archive or comic preview of a plain zip), without `nested_alone`.
        let mine = held.0.clone();
        assert!(!mine.is_empty() && mine.iter().all(|m| is_held(m)));
        drop(held);
        assert!(!mine.iter().any(|m| is_held(m)), "{mine:?} still held");
        clean_up();
        // Another file at the same path, the same size and time: never taken for the first.
        let same = |text: &[u8], to: &Path| {
            let f = d.join("same.txt");
            std::fs::write(&f, text).unwrap();
            let z = d.join("same.zip");
            let _ = std::fs::remove_file(&z);
            create(&z, std::slice::from_ref(&f)).unwrap();
            let o = d.join("o-new.zip");
            let _ = std::fs::remove_file(&o);
            create(&o, std::slice::from_ref(&z)).unwrap();
            std::fs::rename(&o, to).unwrap();
        };
        let twin = d.join("twin.zip");
        same(b"first", &twin);
        let when = std::fs::metadata(&twin).unwrap().modified().unwrap();
        let first = peek(&twin.join("same.zip/same.txt")).unwrap();
        assert_eq!(std::fs::read(first).unwrap(), b"first");
        same(b"other", &twin);
        File::options().write(true).open(&twin).unwrap().set_modified(when).unwrap();
        let again = peek(&twin.join("same.zip/same.txt")).unwrap();
        #[cfg(unix)]
        assert_eq!(std::fs::read(again).unwrap(), b"other");
        #[cfg(not(unix))]
        let _ = again;
        clean_up();
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn a_zip_whose_files_share_their_bytes_is_not_unpacked_whole() {
        // Two names for one packed file: twice its size out of one copy of it (Fifield's zip
        // bomb takes thousands, a few kilobytes to gigabytes).
        let d = crate::pictures::tests::folder("overlap");
        let data = vec![0u8; 1 << 16];
        let packed = {
            let mut e = flate2::write::DeflateEncoder::new(vec![], flate2::Compression::best());
            e.write_all(&data).unwrap();
            e.finish().unwrap()
        };
        let crc = {
            let mut h = flate2::Crc::new();
            h.update(&data);
            h.sum()
        };
        let mut z = vec![];
        let le16 = |v: &mut Vec<u8>, x: u16| v.extend_from_slice(&x.to_le_bytes());
        let le32 = |v: &mut Vec<u8>, x: u32| v.extend_from_slice(&x.to_le_bytes());
        le32(&mut z, 0x0403_4b50);
        for x in [20, 0, 8, 0, 0] {
            le16(&mut z, x);
        }
        for x in [crc, packed.len() as u32, data.len() as u32] {
            le32(&mut z, x);
        }
        le16(&mut z, 1);
        le16(&mut z, 0);
        z.push(b'a');
        z.extend_from_slice(&packed);
        let dir = z.len() as u32;
        for name in [&b"a"[..], b"b", b"b/c", b"f/x"] {
            le32(&mut z, 0x0201_4b50);
            for x in [20, 20, 0, 8, 0, 0] {
                le16(&mut z, x);
            }
            for x in [crc, packed.len() as u32, data.len() as u32] {
                le32(&mut z, x);
            }
            for x in [name.len() as u16, 0, 0, 0, 0] {
                le16(&mut z, x);
            }
            le32(&mut z, 0);
            le32(&mut z, 0);
            z.extend_from_slice(name);
        }
        let dir_len = z.len() as u32 - dir;
        le32(&mut z, 0x0605_4b50);
        for x in [0, 0, 4, 4] {
            le16(&mut z, x);
        }
        le32(&mut z, dir_len);
        le32(&mut z, dir);
        le16(&mut z, 0);
        let zip = d.join("bomb.zip");
        std::fs::write(&zip, &z).unwrap();
        assert_eq!(list(&zip, 10).unwrap().0.len(), 4, "listed as it is");
        let err = extract(&zip, &d).unwrap_err();
        assert_eq!(err.to_string(), crate::t!("archive.overlapping"));
        assert!(!d.join("bomb").exists(), "nothing left behind");
        // One file of it comes out, and only that one: not the entries named as below it.
        let one = copy_out(&zip, "b", &d, None, false).unwrap();
        assert_eq!(std::fs::read(&one).unwrap(), data);
        std::fs::remove_file(one).unwrap();
        assert_eq!(copy_out(&zip, "b/c", &d, None, false).map(|p| p.is_file()).ok(), Some(true));
        // A folder of it does not.
        let err = copy_out(&zip, "f", &d, None, false).unwrap_err();
        assert_eq!(err.to_string(), crate::t!("archive.overlapping"));
        assert!(!d.join("f").exists());
        std::fs::remove_dir_all(d).unwrap();
    }

    /// A file with a hole (GNU tar's `S`) as `name` in `b`: 512 bytes of `x` after 512 of nothing.
    /// `sized`: with its size in a record too, which `PaxSized` does not follow.
    #[cfg(unix)]
    fn with_a_hole(b: &mut tar::Builder<Vec<u8>>, name: &str, sized: bool) {
        if sized {
            b.append_pax_extensions([("size", &b"512"[..])]).unwrap();
        }
        let mut h = tar::Header::new_gnu();
        h.set_path(name).unwrap();
        h.set_mode(0o644);
        h.set_size(512);
        h.set_entry_type(tar::EntryType::GNUSparse);
        let g = h.as_gnu_mut().unwrap();
        g.sparse[0].offset.copy_from_slice(b"00000001000\0");
        g.sparse[0].numbytes.copy_from_slice(b"00000001000\0");
        g.realsize.copy_from_slice(b"00000002000\0");
        h.set_cksum();
        b.append(&h, &[b'x'; 512][..]).unwrap();
    }

    /// Nothing of a tar lands where a link leads that is put in its folder while it comes out.
    #[cfg(unix)]
    #[test]
    fn a_tar_s_entry_never_goes_through_a_link_in_its_folder() {
        let d = crate::pictures::tests::folder("tar-link");
        for kind in ["file", "hole", "folder", "file/deeper"] {
            let (name, rest) = kind.split_once('/').map_or(("sub/x", ""), |_| ("sub/x/y", "deeper"));
            let mut b = tar::Builder::new(vec![]);
            if kind == "hole" {
                with_a_hole(&mut b, name, false);
            } else {
                let mut h = tar::Header::new_gnu();
                h.set_mode(0o755);
                h.set_size(0);
                h.set_entry_type(if kind == "folder" { tar::EntryType::Directory } else { tar::EntryType::Regular });
                b.append_data(&mut h, name, &b""[..]).unwrap();
            }
            let a = d.join("a.tar");
            std::fs::write(&a, b.into_inner().unwrap()).unwrap();
            let (to, outside) = (d.join("to"), d.join("outside"));
            std::fs::create_dir_all(&to).unwrap();
            std::fs::create_dir_all(&outside).unwrap();
            std::os::unix::fs::symlink(&outside, to.join("sub")).unwrap();
            let k = super::kind(&a).unwrap();
            let Kind::Tar(pack) = k else { panic!("{k:?}") };
            let (tar, spot) = tar_reader_noting(&a, k, None, &Work::default()).unwrap();
            assert!(unpack_tar(tar, &spot, &a, pack, &to).is_err(), "{kind} {rest}");
            assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 0, "{kind} {rest}");
            std::fs::remove_dir_all(&to).unwrap();
        }
    }

    /// An archive of `top/x` and `top/sub/y`, the last with a byte changed: it fails once `x` is out.
    #[cfg(unix)]
    fn a_broken_zip(d: &Path) -> PathBuf {
        let p = d.join("broken.zip");
        let mut z = zip::ZipWriter::new(io::Cursor::new(vec![]));
        for (name, text) in [("top/x", "xxxx"), ("top/sub/y", "data")] {
            z.start_file(name, zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored)).unwrap();
            z.write_all(text.as_bytes()).unwrap();
        }
        let mut b = z.finish().unwrap().into_inner();
        let at = b.windows(4).position(|w| w == b"data").unwrap();
        b[at] = b'D';
        std::fs::write(&p, b).unwrap();
        p
    }

    /// An archive that fails half way leaves nothing; one that comes out has the permissions of any
    /// new folder (#2101).
    #[cfg(unix)]
    #[test]
    fn a_failed_extract_leaves_nothing_and_a_whole_one_its_usual_mode() {
        use std::os::unix::fs::PermissionsExt;
        let d = crate::pictures::tests::folder("extract-fails");
        let (a, into) = (a_broken_zip(&d), d.join("into"));
        std::fs::create_dir(&into).unwrap();
        extract(&a, &into).unwrap_err();
        copy_out(&a, "top", &into, None, false).unwrap_err();
        assert_eq!(std::fs::read_dir(&into).unwrap().count(), 0);
        let whole = d.join("whole.zip");
        create(&whole, &[into.clone()]).unwrap();
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode();
        assert_eq!(mode(&extract(&whole, &d).unwrap()), mode(&into));
    }

    /// An extract that ends half way (a panic here, as a crash) leaves nothing under the archive's
    /// name, only the passing folder, this user's alone, that the next start removes; and one whose
    /// name is taken meanwhile gets the next free one (#2101).
    #[test]
    fn an_extract_has_its_name_only_when_it_is_out() {
        let d = crate::pictures::tests::folder("extract-name");
        std::fs::create_dir(d.join("src")).unwrap();
        std::fs::write(d.join("src/x"), "x").unwrap();
        let (a, into) = (d.join("whole.zip"), d.join("into"));
        create(&a, &[d.join("src")]).unwrap();
        std::fs::create_dir(&into).unwrap();
        crate::fs::PASSING_MADE.set(Some(|p| {
            std::fs::create_dir(p.with_file_name("whole")).unwrap();
            std::fs::write(p.with_file_name("whole").join("theirs"), "t").unwrap();
        }));
        let to = extract(&a, &into).unwrap();
        assert_eq!(to, into.join("whole (2)"));
        assert_eq!(std::fs::read(to.join("src/x")).unwrap(), b"x");
        assert_eq!(std::fs::read(into.join("whole/theirs")).unwrap(), b"t");
        assert_eq!(std::fs::read_dir(&into).unwrap().count(), 2, "no passing folder left");
        std::fs::remove_dir_all(&into).unwrap();
        std::fs::create_dir(&into).unwrap();
        ENDS.set(true);
        assert!(std::panic::catch_unwind(|| extract(&a, &into)).is_err());
        let left: Vec<_> = std::fs::read_dir(&into).unwrap().map(|e| e.unwrap().path()).collect();
        assert!(left.len() == 1 && left[0].file_name().unwrap().to_string_lossy().starts_with(".whole.coxswain-tmp-"), "{left:?}");
        assert!(crate::spill::made_here(&left[0]), "noted for the next start");
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// Nothing that is copied out lands where a link leads that is put in the new folder, or in its
    /// place, while it is filled.
    #[cfg(unix)]
    #[test]
    fn a_copy_out_never_goes_through_a_link_in_its_folder() {
        let d = crate::pictures::tests::folder("copy-out-link");
        std::fs::create_dir_all(d.join("top/sub/deep")).unwrap();
        std::fs::write(d.join("top/sub/x"), "x").unwrap();
        for name in ["a.zip", "a.tar", "a.7z"] {
            let a = d.join(name);
            create(&a, &[d.join("top")]).unwrap();
            for link in ["to", "to/sub"] {
                let outside = d.join("outside");
                std::fs::create_dir(&outside).unwrap();
                let to = d.join("to");
                if link != "to" {
                    std::fs::create_dir(&to).unwrap();
                }
                std::os::unix::fs::symlink(&outside, d.join(link)).unwrap();
                assert!(copy_out_with(&a, "top", &to, None, Copy::default()).is_err(), "{name} {link}");
                assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 0, "{name} {link}");
                std::fs::remove_file(d.join(link)).unwrap();
                let _ = std::fs::remove_dir_all(&to);
                std::fs::remove_dir(&outside).unwrap();
            }
        }
    }

    /// An archive inside an archive that does not come out whole leaves no copy in the cache: one
    /// file, and an image's folder (#2101).
    #[cfg(unix)]
    #[test]
    fn an_archive_inside_that_fails_leaves_no_copy() {
        let _alone = nested_alone();
        let d = crate::pictures::tests::folder("nested-fails");
        let p = d.join("outer.zip");
        let mut z = zip::ZipWriter::new(io::Cursor::new(vec![]));
        let plain = || zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
        for (name, text) in [("nested-fails.tar.gz", "data"), ("nested-fails-image/oci-layout", "{}"), ("nested-fails-image/index.json", "data")] {
            z.start_file(name, plain()).unwrap();
            z.write_all(text.as_bytes()).unwrap();
        }
        let mut b = z.finish().unwrap().into_inner();
        for i in (0..b.len() - 4).filter(|i| &b[*i..*i + 4] == b"data").collect::<Vec<_>>() {
            b[i] = b'D';
        }
        std::fs::write(&p, b).unwrap();
        for inner in ["nested-fails.tar.gz", "nested-fails-image/index.json"] {
            let e = list_in(&p, inner).unwrap_err().to_string();
            assert!(e.to_lowercase().contains("checksum"), "{inner}: {e}");
        }
        for dir in std::fs::read_dir(run_folder("nested", false).unwrap()).unwrap().flatten() {
            let left = std::fs::read_dir(dir.path()).into_iter().flatten().flatten().any(|e| e.file_name().to_string_lossy().starts_with("nested-fails"));
            assert!(!left, "{}", dir.path().display());
        }
    }

    /// Where an ACL lets others add files to the new folder, one that fails stays and is named (ZFS,
    /// #2101): what is in it may be theirs.
    #[cfg(any(target_os = "freebsd", target_os = "netbsd", target_os = "illumos", target_os = "solaris"))]
    #[test]
    fn a_failed_extract_others_may_add_to_stays() {
        let Some((d, into)) = crate::fs::hands_down("extract-fails-open") else { return };
        assert!(crate::fs::gives(&into, "everyone@:write_data/append_data:fd:allow"));
        let a = a_broken_zip(&d);
        let e = extract(&a, &into).unwrap_err().to_string();
        assert!(e.contains(&crate::t!("err.not_only_ours").to_string()), "{e}");
        let stays = std::fs::read_dir(&into).unwrap().next().unwrap().unwrap().path();
        assert!(e.contains(&stays.display().to_string()), "{e}");
        assert_eq!(std::fs::read(stays.join("broken/top/x")).unwrap(), b"xxxx");
        let e = copy_out(&a, "top", &into, None, false).unwrap_err().to_string();
        assert!(e.contains(&crate::t!("err.not_only_ours").to_string()), "{e}");
        crate::fs::lost_entries(&into);
    }

    /// What comes out of an archive keeps the ACL entries its folder hands down (ZFS, #2100).
    #[cfg(any(target_os = "freebsd", target_os = "netbsd", target_os = "illumos", target_os = "solaris"))]
    #[test]
    fn what_comes_out_keeps_what_its_folder_hands_down() {
        let Some((d, into)) = crate::fs::hands_down("out-of-archives") else { return };
        std::fs::create_dir_all(d.join("src/sub")).unwrap();
        for (name, mode) in [("plain", 0o644), ("run.sh", 0o755), ("sub/run.sh", 0o755), ("sub/plain", 0o600)] {
            std::fs::write(d.join("src").join(name), name).unwrap();
            std::fs::set_permissions(d.join("src").join(name), std::os::unix::fs::PermissionsExt::from_mode(mode)).unwrap();
        }
        let mut lost = vec![];
        for name in ["a.zip", "a.tar", "a.tar.gz", "a.7z"] {
            let a = d.join(name);
            create(&a, &[d.join("src")]).unwrap();
            let (whole, some) = (into.join("whole"), into.join("some"));
            std::fs::create_dir(&whole).unwrap();
            std::fs::create_dir(&some).unwrap();
            extract(&a, &whole).unwrap();
            copy_out(&a, "src", &some, None, false).unwrap();
            copy_out(&a, "src/run.sh", &some, None, false).unwrap();
            // One that is there, written anew with one file more, twice: the second time over one
            // that may not be deleted.
            let there = into.join(name);
            // Not the system's copy, which sets a mode after and so drops them on ZFS.
            crate::fs::copy(&a, &there).unwrap();
            std::fs::write(d.join("more"), "m").unwrap();
            for more in ["more", "again"] {
                add(&there, &[(more.into(), d.join("more"))], None).unwrap();
            }
            if !crate::fs::handed_down(&File::open(&there).unwrap()) {
                lost.push(format!("{name} written anew"));
            }
            for (way, at) in [("extract", whole), ("copy", some)] {
                let (all, l) = crate::fs::lost_entries(&at);
                assert!(all >= 6, "{name} {way}: {all}");
                lost.extend(l.into_iter().map(|l| format!("{name} {way}: {l}")));
                std::fs::remove_dir_all(&at).unwrap();
            }
        }
        crate::fs::lost_entries(&into);
        assert!(lost.is_empty(), "{lost:#?}");
        // A name given twice: the later file, where the earlier one may not be deleted.
        let Some((d, into)) = crate::fs::hands_down("out-of-archives-twice") else { return };
        let mut b = tar::Builder::new(vec![]);
        for text in ["old", "new"] {
            let mut h = tar::Header::new_gnu();
            h.set_mode(0o644);
            h.set_size(3);
            b.append_data(&mut h, "top/twice", text.as_bytes()).unwrap();
        }
        std::fs::write(d.join("t.tar"), b.into_inner().unwrap()).unwrap();
        let whole = extract(&d.join("t.tar"), &into).unwrap();
        let some = copy_out(&d.join("t.tar"), "top", &into, None, false).unwrap();
        for at in [whole.join("top/twice"), some.join("twice")] {
            assert_eq!(std::fs::read_to_string(&at).unwrap(), "new", "{}", at.display());
        }
        assert!(crate::fs::lost_entries(&into).1.is_empty());
        // A file with a hole; one `PaxSized` does not follow is refused, so none reaches the tar crate.
        let Some((_d, into)) = crate::fs::hands_down("out-of-archives-holes") else { return };
        for sized in [false, true] {
            let mut b = tar::Builder::new(vec![]);
            with_a_hole(&mut b, "holes/one", sized);
            let a = d.join(format!("h-{sized}.tar"));
            std::fs::write(&a, b.into_inner().unwrap()).unwrap();
            let out = extract(&a, &into);
            assert_eq!(out.is_err(), sized);
            if let Ok(whole) = out {
                assert_eq!(std::fs::read(whole.join("holes/one")).unwrap(), [[0u8; 512], [b'x'; 512]].concat());
            }
        }
        assert_eq!(crate::fs::lost_entries(&into), (3, vec![]));
        // An old tar, whose folder is a file with `/` at the end of its name.
        let mut b = tar::Builder::new(vec![]);
        for (name, text) in [("dir/", ""), ("dir/a", "a")] {
            let mut h = tar::Header::new_old();
            h.set_mode(0o755);
            h.set_entry_type(tar::EntryType::new(0));
            h.set_size(text.len() as u64);
            b.append_data(&mut h, name, text.as_bytes()).unwrap();
        }
        std::fs::write(d.join("old.tar"), b.into_inner().unwrap()).unwrap();
        let old = extract(&d.join("old.tar"), &d).unwrap();
        assert_eq!(std::fs::read_to_string(old.join("dir/a")).unwrap(), "a");
    }

    #[cfg(unix)]
    #[test]
    fn nothing_comes_out_writable_by_others() {
        use std::os::unix::fs::PermissionsExt;
        let d = crate::pictures::tests::folder("modes");
        let mut b = tar::Builder::new(vec![]);
        for (name, mode, kind) in [("d", 0o777, tar::EntryType::Directory), ("d/run.sh", 0o4777, tar::EntryType::Regular)] {
            let mut h = tar::Header::new_gnu();
            h.set_entry_type(kind);
            h.set_mode(mode);
            h.set_size(u64::from(kind == tar::EntryType::Regular));
            b.append_data(&mut h, name, &b"x"[..u64::from(kind == tar::EntryType::Regular) as usize]).unwrap();
        }
        std::fs::write(d.join("a.tar"), b.into_inner().unwrap()).unwrap();
        let zip = d.join("b.zip");
        let mut z = zip::ZipWriter::new(File::create(&zip).unwrap());
        z.start_file("run.sh", zip::write::SimpleFileOptions::default().unix_permissions(0o4777)).unwrap();
        z.write_all(b"x").unwrap();
        z.finish().unwrap();
        let mode = |p: PathBuf| std::fs::metadata(p).unwrap().permissions().mode() & 0o7777;
        let t = extract(&d.join("a.tar"), &d).unwrap();
        assert_eq!((mode(t.join("d")), mode(t.join("d/run.sh"))), (0o755, 0o755));
        let z = extract(&zip, &d).unwrap();
        assert_eq!(mode(z.join("run.sh")), 0o755);
        std::fs::remove_dir_all(d).unwrap();
    }

    /// F5 out of a tar keeps a program a program, as Extract does (#1821), never writable by
    /// others.
    #[cfg(unix)]
    #[test]
    fn a_program_copied_out_of_a_tar_stays_one() {
        use std::os::unix::fs::PermissionsExt;
        let d = crate::pictures::tests::folder("f5-modes");
        let mut b = tar::Builder::new(vec![]);
        for (name, mode) in [("run.sh", 0o777), ("notes.txt", 0o644)] {
            let mut h = tar::Header::new_gnu();
            h.set_mode(mode);
            h.set_size(1);
            b.append_data(&mut h, name, &b"x"[..]).unwrap();
        }
        let tar = d.join("a.tar");
        std::fs::write(&tar, b.into_inner().unwrap()).unwrap();
        let mode = |p: PathBuf| std::fs::metadata(p).unwrap().permissions().mode() & 0o7777;
        let out = d.join("out");
        std::fs::create_dir(&out).unwrap();
        copy_out(&tar, "run.sh", &out.join("run.sh"), None, false).unwrap();
        copy_out(&tar, "notes.txt", &out.join("notes.txt"), None, false).unwrap();
        assert_eq!(mode(out.join("run.sh")), 0o755);
        assert_eq!(mode(out.join("notes.txt")) & 0o111, 0);
        std::fs::remove_dir_all(d).unwrap();
    }

    /// A compressed tar written anew is compressed as it is written: the only file beside it
    /// is the new archive, never the tar unpacked whole (#1821), and every kind reads back.
    #[test]
    fn a_compressed_tar_is_written_anew_without_a_plain_copy() {
        let d = crate::pictures::tests::folder("tar-no-plain");
        let src = d.join("src");
        std::fs::create_dir(&src).unwrap();
        // Text that packs small: the plain tar would be many times the archive.
        let big = src.join("big.txt");
        std::fs::write(&big, "the same line again\n".repeat(200_000)).unwrap();
        std::fs::write(src.join("small.txt"), "small").unwrap();
        for kind in ["tar", "tar.gz", "tar.bz2", "tar.xz", "tar.zst"] {
            let a = d.join(format!("a.{kind}"));
            create(&a, &[big.clone(), src.join("small.txt")]).unwrap();
            let size = std::fs::metadata(&a).unwrap().len();
            // The most bytes of passing files beside it at any look at Stop while it is written.
            let most = std::rc::Rc::new(std::cell::Cell::new(0u64));
            let (seen, dir) = (most.clone(), d.clone());
            crate::stop::LOOK.set(Some(Box::new(move || {
                let now: u64 = std::fs::read_dir(&dir)
                    .unwrap()
                    .flatten()
                    .filter(|e| e.file_name().to_string_lossy().contains("coxswain-tmp"))
                    .filter_map(|e| e.metadata().ok())
                    .map(|m| m.len())
                    .sum();
                seen.set(seen.get().max(now));
            })));
            remove(&a, &["small.txt".into()], None).unwrap();
            crate::stop::LOOK.set(None);
            // A plain tar's new copy is the size of the old; a compressed one's never near the
            // 4 MB its tar unpacks to.
            assert!(most.get() <= size, "{kind}: {} bytes beside a {size}-byte archive", most.get());
            let names: Vec<String> = items(&a).unwrap().iter().map(|it| it.name.to_string()).collect();
            assert_eq!(names, ["big.txt"], "{kind}");
            let mut got = vec![];
            stream(&a.join("big.txt"), |r| r.read_to_end(&mut got)).unwrap();
            assert_eq!(got.len(), "the same line again\n".len() * 200_000, "{kind}");
        }
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn an_entry_dated_past_any_clock_is_listed_looked_at_and_extracted() {
        let d = crate::pictures::tests::folder("far-future");
        let mut b = tar::Builder::new(vec![]);
        let mut h = tar::Header::new_gnu();
        h.set_mtime(u64::MAX);
        h.set_size(2);
        h.set_mode(0o644);
        b.append_data(&mut h, "later.txt", &b"hi"[..]).unwrap();
        let tar = d.join("later.tar");
        std::fs::write(&tar, b.into_inner().unwrap()).unwrap();
        let (list, _) = list(&tar, 10).unwrap();
        let _ = crate::i18n::date_time(list[0].modified);
        assert_eq!(std::fs::read(peek(&tar.join("later.txt")).unwrap()).unwrap(), b"hi");
        assert!(extract(&tar, &d).unwrap().join("later.txt").is_file());
        std::fs::remove_dir_all(d).unwrap();
    }

    /// A file read for its bytes writes nothing, where a crafted tar puts a folder below it.
    #[test]
    fn a_folder_below_a_streamed_file_is_not_made() {
        let d = crate::pictures::tests::folder("stream-no-folders");
        let mut b = tar::Builder::new(vec![]);
        // The folder first: the read stops at the file.
        let mut h = tar::Header::new_gnu();
        h.set_entry_type(tar::EntryType::Directory);
        h.set_size(0);
        h.set_mode(0o755);
        b.append_data(&mut h, "notes.txt/made-by-a-stream/", std::io::empty()).unwrap();
        let mut h = tar::Header::new_gnu();
        h.set_size(2);
        h.set_mode(0o644);
        b.append_data(&mut h, "notes.txt", &b"hi"[..]).unwrap();
        let tar = d.join("crafted.tar");
        std::fs::write(&tar, b.into_inner().unwrap()).unwrap();
        let mut got = vec![];
        stream(&tar.join("notes.txt"), |r| r.read_to_end(&mut got)).unwrap();
        assert_eq!(got, b"hi");
        assert!(!Path::new("made-by-a-stream").exists() && !Path::new("notes.txt").exists());
        std::fs::remove_dir_all(d).unwrap();
    }

    /// A program in a cpio read for its bytes: no permission is set on a file that was not made.
    #[cfg(unix)]
    #[test]
    fn a_program_in_a_cpio_streams() {
        let d = crate::pictures::tests::folder("stream-program");
        let cpio = d.join("a.cpio");
        std::fs::write(&cpio, crate::archive_ro::tests::newc(&[("run.sh", b"hi")])).unwrap();
        let mut got = vec![];
        stream(&cpio.join("run.sh"), |r| r.read_to_end(&mut got)).unwrap();
        assert_eq!(got, b"hi");
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn the_pack_format_is_remembered_once() {
        let mut st = crate::state::AppState::default();
        assert!(remember_format(&mut st, "/x/a.TAR.GZ"));
        assert_eq!(st.pack_ending, ".tar.gz");
        assert!(!remember_format(&mut st, "b.tar.gz"), "unchanged");
        assert!(!remember_format(&mut st, "c.txt"), "no format");
    }

    #[test]
    fn a_zstd_write_that_fails_comes_back_as_an_error() {
        struct Full(usize);
        impl Write for Full {
            fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
                if self.0 < buf.len() {
                    return Err(io::Error::from(io::ErrorKind::StorageFull));
                }
                self.0 -= buf.len();
                Ok(buf.len())
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let data: Vec<u8> = (0..1u32 << 20)
            .map(|i| (i.wrapping_mul(2_654_435_761) >> 24) as u8)
            .collect();
        let err = zstd_into(&mut Keep::new(&data[..]), &mut Keep::new(Full(1000))).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::StorageFull);
        let mut out = Vec::new();
        zstd_into(&mut Keep::new(&data[..]), &mut Keep::new(&mut out)).unwrap();
        assert!(!out.is_empty());
    }

    #[test]
    fn pack_endings_swap_and_cycle() {
        assert_eq!(with_ending("/a/b.tar.gz", ".7z"), "/a/b.7z");
        assert_eq!(with_ending("b.TGZ", ".zip"), "b.zip");
        assert_eq!(with_ending("my.notes", ".zip"), "my.notes.zip");
        assert_eq!(with_ending("b.zip", ".tar.zst"), "b.tar.zst");
        assert_eq!(pack_format("X.TAR.BZ2").map(|f| f.id), Some("tar_bz2"));
        assert_eq!(pack_format("x.jar"), None);
        assert_eq!(cycle_ending("b.zip", false), "b.7z");
        assert_eq!(cycle_ending("b.zip", true), "b.tar.zst");
        assert_eq!(cycle_ending("b.tzst", false), "b.zip");
        assert_eq!(cycle_ending("b", false), "b.zip");
        // Every ending is one the archive code writes, the password as it allows.
        for f in PACK_FORMATS {
            for e in f.endings {
                let p = Path::new("x").with_extension(&e[1..]);
                assert!(is_archive(&p), "{e}");
                assert_eq!(takes_password(&p), f.password, "{e}");
            }
        }
        // The page's lists say what opens and takes_password say.
        let (all, locked) = endings();
        for e in &all {
            let p = Path::new("x").with_extension(&e[1..]);
            assert!(opens(&p), "{e}");
            assert_eq!(takes_password(&p), locked.contains(e), "{e}");
        }
        assert!(locked.iter().all(|e| all.contains(e)));
    }

    /// A 7z locked here has its key made as 7-Zip makes it: 2^19 rounds, not the crate's 2^8.
    #[test]
    fn a_locked_zip_entry_that_cannot_be_written_says_why_and_asks_no_password() {
        let d = std::env::temp_dir().join(format!("coxswain-test-zipwrite-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("a.txt"), "secret").unwrap();
        let p = d.join("locked.zip");
        create_locked(&p, &[d.join("a.txt")], Some("hunter2"), false).unwrap();
        // The folder to write into is a file, so the write fails, not the password.
        std::fs::write(d.join("plain"), "").unwrap();
        let err = copy_out(
            &p,
            "a.txt",
            &d.join("plain").join("a.txt"),
            Some("hunter2"),
            false,
        )
        .unwrap_err();
        assert_ne!(err.to_string(), LOCKED);
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn archive_7z_key_is_made_as_7zip_makes_it() {
        let d = std::env::temp_dir().join(format!("coxswain-test-7zkey-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("a.txt"), "secret").unwrap();
        let p = d.join("locked.7z");
        create_locked(&p, &[d.join("a.txt")], Some("hunter2"), false).unwrap();
        let r = seven(&p, Some("hunter2")).unwrap();
        let aes = r
            .archive()
            .blocks
            .iter()
            .flat_map(|b| &b.coders)
            .find(|c| c.encoder_method_id() == sevenz_rust2::EncoderMethod::ID_AES256_SHA256)
            .expect("an AES coder");
        assert_eq!(aes.properties()[0] & 0x3F, 19);
        std::fs::remove_dir_all(d).unwrap();
    }

    /// Archives made to hurt: what they hold is never lost on a move, never written past a
    /// limit, never leads outside, and a huge long-name record is refused, not read into memory.
    /// A zip's time is local time without a zone, as every zip tool writes it: Coxswain reads
    /// and writes it in the system's zone, so a zip made elsewhere shows the time its maker
    /// saw, and one Coxswain makes shows the right time in other tools.
    #[test]
    fn archive_zip_times_are_local() {
        // A zip's time has two-second steps. The clock, not a file's time: a build from a
        // package (Nix) dates its sources at 1970, before the first time a zip can hold.
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs()
            & !1;
        let local = jiff::Timestamp::from_second(now as i64).unwrap().to_zoned_datetime(jiff::tz::TimeZone::system());
        let t = zip_time(now);
        assert_eq!(
            (
                t.year() as i32,
                t.month() as u32,
                t.day() as u32,
                t.hour() as u32
            ),
            (i32::from(local.year()), local.month() as u32, local.day() as u32, local.hour() as u32)
        );
        assert_eq!(unix(t), now, "and back");
    }

    #[test]
    fn tar_with_a_pax_size_is_read_as_extract_reads_it() {
        let d = std::env::temp_dir().join(format!("coxswain-test-pax-size-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let entry = |t: &mut tar::Builder<Vec<u8>>, ty: tar::EntryType, name: &str, size: u64, body: &[u8]| {
            let mut h = tar::Header::new_gnu();
            h.set_entry_type(ty);
            h.set_size(size);
            h.set_mode(0o644);
            h.set_path(name).unwrap();
            h.set_cksum();
            t.append(&h, body).unwrap();
        };
        let pax = |key: &str, value: &str| {
            let rest = format!(" {key}={value}\n");
            let mut n = rest.len() + 1;
            while (n.to_string() + &rest).len() != n {
                n += 1;
            }
            format!("{n}{rest}").into_bytes()
        };
        // A whole entry's header and data, as another tar would read them.
        let mut hidden = tar::Builder::new(Vec::new());
        entry(&mut hidden, tar::EntryType::Regular, "hidden.txt", 6, b"hidden");
        let hidden = hidden.get_ref().clone();
        let write = |name: &str, f: &dyn Fn(&mut tar::Builder<Vec<u8>>)| {
            let mut t = tar::Builder::new(Vec::new());
            f(&mut t);
            entry(&mut t, tar::EntryType::Regular, "last.txt", 4, b"last");
            let p = d.join(name);
            std::fs::write(&p, t.into_inner().unwrap()).unwrap();
            p
        };
        let refused = |p: &Path| {
            let before = std::fs::read(p).unwrap();
            let e = list(p, 10).unwrap_err();
            assert_eq!(e.to_string(), crate::t!("err.tar_unsafe"), "{}", p.display());
            assert!(copy_out(p, "last.txt", &d.join("out"), None, false).is_err());
            std::fs::create_dir_all(d.join("refused")).unwrap();
            assert!(extract(p, &d.join("refused")).is_err());
            assert_eq!(std::fs::read_dir(d.join("refused")).unwrap().count(), 0, "nothing extracted");
            // Never written anew short.
            assert!(remove(p, &["last.txt".into()], None).is_err());
            assert_eq!(std::fs::read(p).unwrap(), before, "untouched");
        };
        // Read as Extract reads it, plain (headers sought) and compressed (unpacked, its list
        // and places kept): listing, preview, F5, Extract and a rewrite agree.
        let agree = |name: &str, f: &dyn Fn(&mut tar::Builder<Vec<u8>>), names: &[&str], a: &[u8]| {
            let plain = write(name, f);
            let gz = d.join(format!("{name}.gz"));
            let mut w = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
            w.write_all(&std::fs::read(&plain).unwrap()).unwrap();
            std::fs::write(&gz, w.finish().unwrap()).unwrap();
            for p in [plain, gz] {
                let at = p.display().to_string();
                // What the crate's own reading, of the file as it is, gives: names, sizes, bytes.
                let crate_reads = |p: &Path| {
                    let mut v = std::fs::read(p).unwrap();
                    if at.ends_with(".gz") {
                        let mut plain = vec![];
                        flate2::read::GzDecoder::new(&v[..]).read_to_end(&mut plain).unwrap();
                        v = plain;
                    }
                    let mut tar = tar::Archive::new(&v[..]);
                    let mut all = vec![];
                    for e in tar.entries().unwrap() {
                        let mut e = e.unwrap();
                        let mut v = vec![];
                        e.read_to_end(&mut v).unwrap();
                        all.push((e.path().unwrap().to_string_lossy().into_owned(), v));
                    }
                    all
                };
                let theirs = crate_reads(&p);
                let listed: Vec<_> = list(&p, 10).unwrap().0.into_iter().map(|e| (e.name, e.size)).collect();
                assert_eq!(listed.iter().map(|l| l.0.as_str()).collect::<Vec<_>>(), names, "{at}");
                let sizes: Vec<_> = theirs.iter().map(|(n, v)| (n.clone(), v.len() as u64)).collect();
                assert_eq!(listed, sizes, "{at}: as the crate reads it");
                assert_eq!(theirs[0].1, a, "{at}");
                assert_eq!(head(&p.join("a"), 1 << 20).unwrap(), (a.to_vec(), false), "{at}");
                let text = |r: &mut dyn Read| {
                    let mut v = vec![];
                    r.read_to_end(&mut v).map(|_| v)
                };
                if !a.is_empty() {
                    assert_eq!(stream_at(&p.join("a"), 1, |r, _| text(r), false).unwrap(), a[1..], "{at}");
                }
                let out = d.join("out").join(p.file_name().unwrap());
                std::fs::create_dir_all(&out).unwrap();
                assert_eq!(std::fs::read(copy_out(&p, "a", &out, None, false).unwrap()).unwrap(), a, "{at}");
                let to = extract(&p, &d.join("x").join(p.file_name().unwrap())).unwrap();
                assert_eq!(std::fs::read(to.join("a")).unwrap(), a, "{at}: Extract agrees");
                assert_eq!(std::fs::read(to.join("last.txt")).unwrap(), b"last", "{at}");
                // Written anew: `a` whole, never shorter, and still read the same.
                remove(&p, &["last.txt".into()], None).unwrap();
                let left: Vec<_> = list(&p, 10).unwrap().0.into_iter().map(|e| e.name).collect();
                assert_eq!(left, names[..names.len() - 1], "{at}");
                let to = extract(&p, &d.join("y").join(p.file_name().unwrap())).unwrap();
                assert_eq!(std::fs::read(to.join("a")).unwrap(), a, "{at}: kept whole");
                assert_eq!(crate_reads(&p), theirs[..theirs.len() - 1], "{at}: as the crate reads it");
            }
        };
        // The header says 0 (as Python writes a file of 8 GiB or more), the PAX record the size:
        // the next header is the entry's data.
        agree("hides.tar", &|t| {
            let rec = pax("size", &hidden.len().to_string());
            entry(t, tar::EntryType::XHeader, "PaxHeaders/a", rec.len() as u64, &rec);
            entry(t, tar::EntryType::Regular, "a", 0, &[]);
            t.get_mut().extend_from_slice(&hidden);
        }, &["a", "last.txt"], &hidden);
        // The other way: the header's data holds an entry the PAX size says is not there.
        agree("shows.tar", &|t| {
            let rec = pax("size", "0");
            entry(t, tar::EntryType::XHeader, "PaxHeaders/a", rec.len() as u64, &rec);
            entry(t, tar::EntryType::Regular, "a", hidden.len() as u64, &hidden);
        }, &["a", "hidden.txt", "last.txt"], &[]);
        // A long name between the PAX record and its entry: the size still goes to the entry.
        agree("long.tar", &|t| {
            let rec = pax("size", &hidden.len().to_string());
            entry(t, tar::EntryType::XHeader, "PaxHeaders/a", rec.len() as u64, &rec);
            entry(t, tar::EntryType::GNULongName, "././@LongLink", 1, b"a");
            entry(t, tar::EntryType::Regular, "x", 0, &[]);
            t.get_mut().extend_from_slice(&hidden);
        }, &["a", "last.txt"], &hidden);
        // Two sizes, one of them the header's, either way round: the crate takes the first.
        for (name, first, second) in [("first.tar", "1024", "0"), ("second.tar", "0", "1024")] {
            refused(&write(name, &|t| {
                let mut rec = pax("size", first);
                rec.extend(pax("size", second));
                entry(t, tar::EntryType::XHeader, "PaxHeaders/a", rec.len() as u64, &rec);
                entry(t, tar::EntryType::Regular, "a", 0, &[]);
                t.get_mut().extend_from_slice(&hidden);
            }));
        }
        // A PAX size that agrees with the header opens as before, next to a record the crate
        // cannot read (GNU tar's ACL, its value over lines) and a long name that wins over the
        // PAX path, as in Extract.
        let p = write("agrees.tar", &|t| {
            let mut rec = b"80 SCHILY.acl.access=user::rw-\nuser:nobody:r--\ngroup::r--\nmask::r--\nother::r--\n\n".to_vec();
            rec.extend(pax("path", "pax-name"));
            rec.extend(pax("size", "2"));
            entry(t, tar::EntryType::XHeader, "PaxHeaders/a", rec.len() as u64, &rec);
            entry(t, tar::EntryType::GNULongName, "././@LongLink", 9, b"long-name");
            entry(t, tar::EntryType::Regular, "a", 2, b"ok");
        });
        let names: Vec<_> = list(&p, 10).unwrap().0.into_iter().map(|e| e.name).collect();
        assert_eq!(names, ["long-name", "last.txt"]);
        let to = extract(&p, &d.join("agrees")).unwrap();
        assert_eq!(std::fs::read(to.join("long-name")).unwrap(), b"ok", "Extract agrees");
        remove(&p, &["last.txt".into()], None).unwrap();
        assert_eq!(list(&p, 10).unwrap().0.len(), 1);
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// GNU tar, where it is installed (`gtar` on the BSDs and macOS), to make and unpack sparse
    /// files as the reference.
    fn gnu_tar() -> Option<&'static str> {
        ["gtar", "tar"].into_iter().find(|t| {
            std::process::Command::new(t)
                .arg("--version")
                .output()
                .is_ok_and(|o| String::from_utf8_lossy(&o.stdout).contains("GNU tar"))
        })
    }

    /// A file out of a sparse one of `size` bytes, its last 512 bytes data: its holes are holes.
    fn sparse_out(p: &Path, size: u64, at: &str) {
        let mut f = File::open(p).unwrap();
        assert_eq!(f.metadata().unwrap().len(), size, "{at}");
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            assert!(f.metadata().unwrap().blocks() * 512 < 1 << 20, "{at}: {} blocks", f.metadata().unwrap().blocks());
        }
        let mut v = vec![0u8; 4096];
        f.read_exact(&mut v).unwrap();
        assert!(v.iter().all(|b| *b == 0), "{at}");
        f.seek(io::SeekFrom::Start(size - 512)).unwrap();
        let mut v = vec![0u8; 512];
        f.read_exact(&mut v).unwrap();
        assert_eq!(v, [7; 512], "{at}");
    }

    #[test]
    fn tar_sparse_files_read_as_tar_extracts_them() {
        let d = std::env::temp_dir().join(format!("coxswain-test-sparse-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        // As GNU tar writes a number: octal, or past 8 GiB base-256.
        let octal = |v: u64, len: usize| match v < 1 << 33 {
            true => format!("{v:0w$o}\0", w = len - 1).into_bytes(),
            false => {
                let mut b = vec![0u8; len];
                b[len - 8..].copy_from_slice(&v.to_be_bytes());
                b[0] = 0x80;
                b
            }
        };
        // GNU's for its own sparse file, else POSIX's, as GNU tar writes them.
        let header = |ty: u8, name: &str, size: u64| {
            let mut h = if ty == b'S' { tar::Header::new_gnu() } else { tar::Header::new_ustar() };
            h.set_entry_type(tar::EntryType::new(ty));
            h.set_size(size);
            h.set_mode(0o644);
            h.set_mtime(1_700_000_000);
            h.set_uid(0);
            h.set_gid(0);
            h.set_path(name).unwrap();
            h
        };
        let pad = |v: &mut Vec<u8>| v.resize(v.len().next_multiple_of(512), 0);
        let pax = |key: &str, value: &str| pax_line(key.as_bytes(), value.as_bytes());
        // The file a map gives, each piece's bytes its own, and the pieces' data as stored.
        let file = |map: &[(u64, u64)], real: u64| {
            let (mut f, mut data) = (vec![0u8; real as usize], vec![]);
            for (i, &(at, len)) in map.iter().enumerate() {
                for j in 0..len {
                    f[(at + j) as usize] = (i as u64 * 31 + j % 251 + 1) as u8;
                }
                data.extend_from_slice(&f[at as usize..(at + len) as usize]);
            }
            (f, data)
        };
        let last = |t: &mut Vec<u8>| {
            let mut h = header(b'0', "last.txt", 4);
            h.set_cksum();
            t.extend_from_slice(h.as_bytes());
            t.extend_from_slice(b"last");
            pad(t);
        };
        let end = |mut t: Vec<u8>| {
            t.resize(t.len() + 1024, 0);
            t
        };
        // Old GNU: four pieces in the header, the rest in blocks of 21 after it.
        let old_gnu = |map: &[(u64, u64)], real: u64, data: &[u8]| {
            let mut h = header(b'S', "a", data.len() as u64);
            let b = h.as_mut_bytes();
            for (i, &(at, len)) in map.iter().take(4).enumerate() {
                b[386 + 24 * i..398 + 24 * i].copy_from_slice(&octal(at, 12));
                b[398 + 24 * i..410 + 24 * i].copy_from_slice(&octal(len, 12));
            }
            b[482] = u8::from(map.len() > 4);
            b[483..495].copy_from_slice(&octal(real, 12));
            h.set_cksum();
            let mut t = h.as_bytes().to_vec();
            let rest: Vec<_> = map.iter().skip(4).collect();
            let blocks: Vec<_> = rest.chunks(21).collect();
            for (k, block) in blocks.iter().enumerate() {
                let mut e = [0u8; 512];
                for (i, &&(at, len)) in block.iter().enumerate() {
                    e[24 * i..24 * i + 12].copy_from_slice(&octal(at, 12));
                    e[24 * i + 12..24 * i + 24].copy_from_slice(&octal(len, 12));
                }
                e[504] = u8::from(k + 1 < blocks.len());
                t.extend_from_slice(&e);
            }
            t.extend_from_slice(data);
            pad(&mut t);
            t
        };
        // PAX: the record, then the file's header and its data (1.0: the map at its head).
        let pax_sparse = |version: &str, map: &[(u64, u64)], real: u64, data: &[u8]| {
            let (mut rec, mut body, mut name) = (vec![], vec![], "a".to_string());
            let pairs: Vec<String> = map.iter().flat_map(|(a, l)| [a.to_string(), l.to_string()]).collect();
            match version {
                "0.0" => {
                    rec.extend(pax("GNU.sparse.size", &real.to_string()));
                    rec.extend(pax("GNU.sparse.numblocks", &map.len().to_string()));
                    for (a, l) in map {
                        rec.extend(pax("GNU.sparse.offset", &a.to_string()));
                        rec.extend(pax("GNU.sparse.numbytes", &l.to_string()));
                    }
                }
                "0.1" => {
                    rec.extend(pax("GNU.sparse.size", &real.to_string()));
                    rec.extend(pax("GNU.sparse.numblocks", &map.len().to_string()));
                    rec.extend(pax("GNU.sparse.name", "a"));
                    rec.extend(pax("GNU.sparse.map", &pairs.join(",")));
                    name = "GNUSparseFile.1/a".into();
                }
                _ => {
                    rec.extend(pax("GNU.sparse.major", "1"));
                    rec.extend(pax("GNU.sparse.minor", "0"));
                    rec.extend(pax("GNU.sparse.name", "a"));
                    rec.extend(pax("GNU.sparse.realsize", &real.to_string()));
                    body = format!("{}\n{}\n", map.len(), pairs.join("\n")).into_bytes();
                    pad(&mut body);
                    name = "GNUSparseFile.1/a".into();
                }
            }
            rec.extend(pax("mtime", "1700000000"));
            body.extend_from_slice(data);
            let mut h = header(b'x', "PaxHeaders/a", rec.len() as u64);
            h.set_cksum();
            let mut t = h.as_bytes().to_vec();
            t.extend_from_slice(&rec);
            pad(&mut t);
            let mut h = header(b'0', &name, body.len() as u64);
            h.set_cksum();
            t.extend_from_slice(h.as_bytes());
            t.extend_from_slice(&body);
            pad(&mut t);
            t
        };
        let gz = |p: &Path| {
            let to = p.with_extension("tar.gz");
            let mut w = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
            w.write_all(&std::fs::read(p).unwrap()).unwrap();
            std::fs::write(&to, w.finish().unwrap()).unwrap();
            to
        };
        let gnu = gnu_tar();
        // What GNU tar unpacks out of `p`: its file `a`.
        let tar_x = |p: &Path, n: &str| {
            let to = d.join("tar-x").join(n);
            std::fs::create_dir_all(&to).unwrap();
            let ok = std::process::Command::new(gnu.unwrap()).arg("-xf").arg(p).arg("-C").arg(&to).status().unwrap();
            assert!(ok.success(), "{}", p.display());
            std::fs::read(to.join("a")).unwrap()
        };
        // Every way in: the listing, the preview, a read from inside (in a hole and in data),
        // F5, search, Extract, and a rewrite, which writes it back as a plain file, whole.
        let agree = |name: &str, tar: &[u8], a: &[u8]| {
            let plain = d.join(name);
            std::fs::write(&plain, tar).unwrap();
            if gnu.is_some() {
                assert_eq!(tar_x(&plain, name), a, "{name}: as GNU tar unpacks it");
            }
            for p in [gz(&plain), plain.clone()] {
                let at = p.display().to_string();
                let listed: Vec<_> = list(&p, 10).unwrap().0.into_iter().map(|e| (e.name, e.size)).collect();
                assert_eq!(listed, [("a".to_string(), a.len() as u64), ("last.txt".to_string(), 4)], "{at}");
                assert_eq!(head(&p.join("a"), 1 << 20).unwrap(), (a.to_vec(), false), "{at}");
                // In a hole or data (both maps), and at the end.
                for from in [1, 700, 4200, a.len() as u64 - 1] {
                    let mut v = vec![];
                    stream_at(&p.join("a"), from, |r, _| r.read_to_end(&mut v), false).unwrap();
                    assert_eq!(v, a[from as usize..], "{at} from {from}");
                }
                let out = d.join("out").join(p.file_name().unwrap());
                std::fs::create_dir_all(&out).unwrap();
                assert_eq!(std::fs::read(copy_out(&p, "a", &out, None, false).unwrap()).unwrap(), a, "{at}");
                let mut found = vec![];
                search_read(&p, std::fs::metadata(&p).unwrap().len(), &|n, _| n == "a", &|_| false, &mut |n, r| {
                    let mut v = vec![];
                    r.read_to_end(&mut v).unwrap();
                    found.push((n[0].to_string(), v));
                    true
                })
                .unwrap();
                assert_eq!(found, [("a".to_string(), a.to_vec())], "{at}: search");
                let to = extract(&p, &d.join("x").join(p.file_name().unwrap())).unwrap();
                assert_eq!(std::fs::read(to.join("a")).unwrap(), a, "{at}: Extract agrees");
                assert_eq!(std::fs::read(to.join("last.txt")).unwrap(), b"last", "{at}");
                remove(&p, &["last.txt".into()], None).unwrap();
                let listed: Vec<_> = list(&p, 10).unwrap().0.into_iter().map(|e| (e.name, e.size)).collect();
                assert_eq!(listed, [("a".to_string(), a.len() as u64)], "{at}: kept whole");
                let to = extract(&p, &d.join("y").join(p.file_name().unwrap())).unwrap();
                assert_eq!(std::fs::read(to.join("a")).unwrap(), a, "{at}: kept whole");
            }
            // Written anew, the file is a plain one that GNU tar unpacks the same.
            if gnu.is_some() {
                assert_eq!(tar_x(&plain, &format!("{name}-rewritten")), a, "{name}: rewritten");
            }
        };
        // Six pieces (old GNU: an extended block), the last ending at the file's end; and a
        // hole at the end, a piece of none.
        let maps: [(&[(u64, u64)], u64); 2] = [
            (&[(0, 512), (4096, 1024), (10240, 512), (16384, 512), (20480, 512), (30000, 300)], 30300),
            (&[(1024, 512), (4096, 512), (8192, 512), (9216, 1024), (12288, 100), (50000, 0)], 50000),
        ];
        for (i, (map, real)) in maps.iter().enumerate() {
            let (a, data) = file(map, *real);
            let mut t = old_gnu(map, *real, &data);
            last(&mut t);
            agree(&format!("gnu-{i}.tar"), &end(t), &a);
            for v in ["0.0", "0.1", "1.0"] {
                let mut t = pax_sparse(v, map, *real, &data);
                last(&mut t);
                agree(&format!("pax-{v}-{i}.tar"), &end(t), &a);
            }
        }
        // As GNU tar writes them, from a file with holes.
        if let Some(gnu) = gnu {
            let src = d.join("src");
            std::fs::create_dir_all(&src).unwrap();
            let (a, _) = file(&[(0, 1000), (20000, 1000), (40000, 1000), (60000, 1000), (80000, 1000), (100000, 1000)], 150000);
            let mut f = File::create(src.join("a")).unwrap();
            for (at, len) in [(0u64, 1000usize), (20000, 1000), (40000, 1000), (60000, 1000), (80000, 1000), (100000, 1000)] {
                f.seek(io::SeekFrom::Start(at)).unwrap();
                f.write_all(&a[at as usize..at as usize + len]).unwrap();
            }
            f.set_len(150000).unwrap();
            drop(f);
            std::fs::write(src.join("last.txt"), b"last").unwrap();
            for (n, args) in [
                ("gnu", &["--format=gnu"][..]),
                ("pax-0.0", &["--format=pax", "--sparse-version=0.0"]),
                ("pax-0.1", &["--format=pax", "--sparse-version=0.1"]),
                ("pax-1.0", &["--format=pax", "--sparse-version=1.0"]),
            ] {
                let p = d.join(format!("tar-{n}.tar"));
                let ok = std::process::Command::new(gnu).args(args).arg("--sparse").arg("-cf").arg(&p).arg("-C").arg(&src).args(["a", "last.txt"]).status().unwrap();
                assert!(ok.success());
                agree(&format!("tar-{n}.tar"), &std::fs::read(&p).unwrap(), &a);
            }
        }
        // A tebibyte of holes around a little data: listed by counting, its zeros never read.
        // Only where the test folder's disk is seen to keep holes: a tmpfs that counts a file's
        // whole size (NetBSD's and illumos's /tmp) is refused the tebibyte, as it should be.
        let big = 1u64 << 40;
        let keeps = holes_kept(&File::create(d.join("probe")).unwrap(), big);
        // Where every disk the tests run on keeps them, so the part never goes unnoticed.
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        assert!(keeps, "{}: holes not kept", d.display());
        let bigs = [("gnu-big.tar", old_gnu(&[(big - 512, 512)], big, &[7; 512])), ("pax-big.tar", pax_sparse("1.0", &[(big - 512, 512)], big, &[7; 512]))];
        for (n, t) in bigs.into_iter().filter(|_| keeps) {
            let p = d.join(n);
            let mut t = t;
            last(&mut t);
            std::fs::write(&p, end(t)).unwrap();
            for p in [gz(&p), p] {
                ZEROS.with(|z| z.set(0));
                let listed: Vec<_> = list(&p, 10).unwrap().0.into_iter().map(|e| (e.name, e.size)).collect();
                assert_eq!(listed, [("a".to_string(), big), ("last.txt".to_string(), 4)], "{}", p.display());
                assert_eq!(ZEROS.with(|z| z.get()), 0, "{}", p.display());
                assert_eq!(head(&p.join("last.txt"), 10).unwrap().0, b"last");
                let at = p.display().to_string();
                let x = d.join("big-x").join(p.file_name().unwrap());
                // Out with Extract and F5, and written anew: its holes stay holes, none of them read.
                let to = extract(&p, &x).unwrap();
                sparse_out(&to.join("a"), big, &at);
                assert_eq!(std::fs::read(to.join("last.txt")).unwrap(), b"last");
                let out = d.join("big-out").join(p.file_name().unwrap());
                std::fs::create_dir_all(&out).unwrap();
                sparse_out(&copy_out(&p, "a", &out, None, false).unwrap(), big, &at);
                remove(&p, &["last.txt".into()], None).unwrap();
                assert!(std::fs::metadata(&p).unwrap().len() < 1 << 20, "{at}: written anew, still small");
                let listed: Vec<_> = list(&p, 10).unwrap().0.into_iter().map(|e| (e.name, e.size)).collect();
                assert_eq!(listed, [("a".to_string(), big)], "{at}");
                let to = extract(&p, &d.join("big-y").join(p.file_name().unwrap())).unwrap();
                sparse_out(&to.join("a"), big, &at);
                assert_eq!(ZEROS.with(|z| z.get()), 0, "{at}");
                // GNU tar unpacks the tar written anew the same, holes and all.
                if let Some(gnu) = gnu {
                    let to = d.join("big-tar-x").join(p.file_name().unwrap());
                    std::fs::create_dir_all(&to).unwrap();
                    assert!(std::process::Command::new(gnu).arg("-xf").arg(&p).arg("-C").arg(&to).status().unwrap().success());
                    sparse_out(&to.join("a"), big, &at);
                }
            }
        }
        // Too large for the disk: refused before anything is written, and nothing is left.
        let map = [(0u64, 2048u64), (4 << 20, 2048)];
        let (a, data) = file(&map, (4 << 20) + 2048);
        let mut t = pax_sparse("1.0", &map, (4 << 20) + 2048, &data);
        last(&mut t);
        let p = d.join("room.tar");
        std::fs::write(&p, end(t)).unwrap();
        {
            // Behind 12 MiB in a .tar.gz: its data read from a kept place, F5 by its name.
            let (a, data) = file(maps[0].0, maps[0].1);
            let mut t = vec![];
            let mut h = header(b'0', "first.bin", 12 << 20);
            h.set_cksum();
            t.extend_from_slice(h.as_bytes());
            t.extend((0..12u32 << 20).map(|i| (i % 253) as u8));
            t.extend(old_gnu(maps[0].0, maps[0].1, &data));
            last(&mut t);
            let p = d.join("behind.tar");
            std::fs::write(&p, end(t)).unwrap();
            let p = gz(&p);
            assert_eq!(list(&p, 10).unwrap().0.len(), 3);
            assert!(crate::tar_index::load(&p, &Work::default()).is_some_and(|l| l.iter().any(|l| l.name == "a" && l.at > 12 << 20)));
            let out = d.join("behind-out");
            std::fs::create_dir_all(&out).unwrap();
            assert_eq!(std::fs::read(copy_out(&p, "a", &out, None, false).unwrap()).unwrap(), a);
            assert_eq!(std::fs::read(extract(&p, &d.join("behind-x")).unwrap().join("a")).unwrap(), a);
        }
        // Holes kept or not (then written as zeros): too little room, and enough.
        for (room, fits) in [((1000, true), false), ((1 << 20, false), false), ((1 << 20, true), true), ((8 << 20, false), true)] {
            ROOM.with(|r| r.set(Some(room)));
            let x = d.join(format!("room-{}-{}", room.0, room.1));
            let out = d.join(format!("room-out-{}-{}", room.0, room.1));
            std::fs::create_dir_all(&out).unwrap();
            let (e, c) = (extract(&p, &x), copy_out(&p, "a", &out, None, false));
            ROOM.with(|r| r.set(None));
            if fits {
                assert_eq!(std::fs::read(e.unwrap().join("a")).unwrap(), a);
                assert_eq!(std::fs::read(c.unwrap()).unwrap(), a);
                continue;
            }
            let e = e.unwrap_err();
            assert_eq!(e.kind(), io::ErrorKind::StorageFull, "{room:?}");
            assert!(e.to_string().contains(&crate::settings::human(if room.1 { 4096 } else { (4 << 20) + 2048 })), "{e}");
            assert!(c.is_err(), "{room:?}");
            assert!(std::fs::read_dir(&x).map_or(true, |mut d| d.next().is_none()), "{room:?}: nothing extracted");
            assert_eq!(std::fs::read_dir(&out).unwrap().count(), 0, "{room:?}: nothing copied out");
        }
        // Maps that are not sound: refused as other unsound tars are, never read or rewritten.
        let refused = |name: &str, t: Vec<u8>| {
            let p = d.join(name);
            let mut t = t;
            last(&mut t);
            std::fs::write(&p, end(t)).unwrap();
            let before = std::fs::read(&p).unwrap();
            let e = list(&p, 10).unwrap_err();
            assert_eq!(e.to_string(), crate::t!("err.tar_unsafe"), "{name}");
            std::fs::create_dir_all(d.join("refused")).unwrap();
            assert!(extract(&p, &d.join("refused")).is_err(), "{name}");
            assert_eq!(std::fs::read_dir(d.join("refused")).unwrap().count(), 0, "nothing extracted");
            assert!(remove(&p, &["last.txt".into()], None).is_err(), "{name}");
            assert_eq!(std::fs::read(&p).unwrap(), before, "untouched");
        };
        let data = [1u8; 1024];
        let unsound: [(&str, &[(u64, u64)], u64, &[u8]); 6] = [
            ("overlap", &[(0, 512), (256, 512)], 768, &data),
            ("past-the-end", &[(0, 512), (1024, 512)], 1200, &data),
            ("short-of-the-end", &[(0, 512), (1024, 512)], 4096, &data),
            ("out-of-order", &[(1024, 512), (0, 512)], 1536, &data),
            ("unaligned", &[(0, 100), (1024, 924)], 1948, &data),
            ("more-data", &[(0, 512)], 512, &data),
        ];
        // Old GNU slots after an empty one, which GNU tar does not read (the crate passes over
        // it): in the header, a block after a header that ended, and in a block.
        let cksum = |t: &mut Vec<u8>| {
            let mut h = tar::Header::new_old();
            h.as_mut_bytes().copy_from_slice(&t[..512]);
            h.set_cksum();
            t[..512].copy_from_slice(h.as_bytes());
        };
        let mut t = old_gnu(&[(0, 512), (1024, 512), (2048, 512)], 1536, &[1u8; 1024]);
        t.copy_within(386 + 24..386 + 48, 386 + 48);
        t[386 + 24..386 + 48].fill(0);
        cksum(&mut t);
        refused("gnu-gap-in-header.tar", t);
        let mut t = old_gnu(&[(0, 512), (1024, 512), (2048, 512), (3072, 512), (8192, 512)], 8704, &[1u8; 2048]);
        t[386 + 72..386 + 96].fill(0);
        cksum(&mut t);
        refused("gnu-gap-then-block.tar", t);
        let mut t = old_gnu(&[(0, 512), (1024, 512), (2048, 512), (3072, 512), (8192, 512)], 8704, &[1u8; 2560]);
        t.copy_within(512..536, 536);
        t[512..536].fill(0);
        refused("gnu-gap-in-block.tar", t);
        for (n, map, real, data) in unsound {
            refused(&format!("gnu-{n}.tar"), old_gnu(map, real, data));
            for v in ["0.0", "0.1", "1.0"] {
                refused(&format!("pax-{v}-{n}.tar"), pax_sparse(v, map, real, data));
            }
        }
        // A count of pieces past what is kept in memory, or not what is there.
        let mut rec = pax("GNU.sparse.size", "1024");
        rec.extend(pax("GNU.sparse.numblocks", "1000000000"));
        rec.extend(pax("GNU.sparse.map", "0,1024"));
        let mut h = header(b'x', "PaxHeaders/a", rec.len() as u64);
        h.set_cksum();
        let mut t = h.as_bytes().to_vec();
        t.extend_from_slice(&rec);
        pad(&mut t);
        let mut h = header(b'0', "a", 1024);
        h.set_cksum();
        t.extend_from_slice(h.as_bytes());
        t.extend_from_slice(&data);
        refused("pax-count.tar", t);
        let mut t = pax_sparse("1.0", &[(0, 1024)], 1024, &data);
        // The 1.0 map's count, at the head of the file's data: a billion.
        assert_eq!(&t[1536..1538], b"1\n");
        t.splice(1536..1537, b"1000000000".iter().copied());
        t.truncate(t.len() - 9);
        refused("pax-1.0-count.tar", t);
        // Old GNU's blocks of the map without end: refused past the most kept.
        let mut h = header(b'S', "a", 0);
        h.as_mut_bytes()[482] = 1;
        h.as_mut_bytes()[483..495].copy_from_slice(&octal(0, 12));
        h.set_cksum();
        let mut t = h.as_bytes().to_vec();
        for _ in 0..SPARSE_MAX / 21 + 2 {
            let mut e = [0u8; 512];
            e[504] = 1;
            t.extend_from_slice(&e);
        }
        refused("gnu-endless.tar", t);
        // Sparse keys that make no sparse file, or a global record with them.
        let mut rec = pax("GNU.sparse.size", "1048576");
        let mut h = header(b'x', "PaxHeaders/a", rec.len() as u64);
        h.set_cksum();
        let mut t = h.as_bytes().to_vec();
        t.extend_from_slice(&rec);
        pad(&mut t);
        let mut h = header(b'0', "a", 0);
        h.set_cksum();
        t.extend_from_slice(h.as_bytes());
        refused("pax-no-map.tar", t);
        rec = pax("GNU.sparse.major", "1");
        rec.extend(pax("GNU.sparse.minor", "0"));
        let mut h = header(b'g', "PaxHeaders/g", rec.len() as u64);
        h.set_cksum();
        let mut t = h.as_bytes().to_vec();
        t.extend_from_slice(&rec);
        pad(&mut t);
        refused("pax-global.tar", t);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_pax_size_of_8_gib_or_more_goes_into_the_header_in_base_256() {
        // As Python's tarfile writes it: the header's size empty, the size in the PAX record.
        let rec = b"19 size=9663676416\n";
        let mut tar = vec![];
        for (ty, name, size) in [(tar::EntryType::XHeader, "PaxHeaders/big", rec.len() as u64), (tar::EntryType::Regular, "big", 0)] {
            let mut h = tar::Header::new_ustar();
            h.set_entry_type(ty);
            h.set_size(size);
            h.set_path(name).unwrap();
            h.set_cksum();
            tar.extend_from_slice(h.as_bytes());
            if ty == tar::EntryType::XHeader {
                tar.extend_from_slice(rec);
                tar.resize(1024, 0);
            }
        }
        let mut a = tar::Archive::new(PaxSized::new(&tar[..]));
        let mut raw = a.entries().unwrap().raw(true);
        raw.next().unwrap().unwrap();
        let big = raw.next().unwrap().unwrap();
        assert_eq!((big.size(), big.header().entry_size().unwrap()), (9 << 30, 9 << 30));
        assert_eq!(big.header().as_bytes()[124], 0x80, "base-256");
        // Written anew as `rewrite` writes it: the size stays in the header.
        let mut h = big.header().clone();
        h.set_path("big").unwrap();
        h.set_cksum();
        assert_eq!(h.entry_size().unwrap(), 9 << 30);
    }

    #[test]
    fn archive_crafted_entries_are_harmless() {
        use zip::write::SimpleFileOptions;
        let d = std::env::temp_dir().join(format!("coxswain-test-crafted-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("out")).unwrap();
        let tar_of = |path: &Path, f: &dyn Fn(&mut tar::Builder<File>)| {
            let mut t = tar::Builder::new(File::create(path).unwrap());
            f(&mut t);
            t.into_inner().unwrap();
        };
        let file = |t: &mut tar::Builder<File>, name: &str, text: &[u8]| {
            let mut h = tar::Header::new_gnu();
            h.set_size(text.len() as u64);
            h.set_mode(0o644);
            t.append_data(&mut h, name, text).unwrap();
        };

        // A name with `:` is a name on Linux and macOS: moved out with the rest.
        if !cfg!(windows) {
            let tp = d.join("logs.tar");
            tar_of(&tp, &|t| {
                file(t, "logs/10:30.log", b"at half past");
                file(t, "logs/a.log", b"a");
            });
            crate::fs::rename(&tp.join("logs"), &d.join("out")).unwrap();
            assert_eq!(
                std::fs::read_to_string(d.join("out/logs/10:30.log")).unwrap(),
                "at half past"
            );
        }
        // A link inside cannot come out: the move is refused, and the archive keeps it all.
        let tp = d.join("links.tar");
        tar_of(&tp, &|t| {
            file(t, "dir/a.txt", b"a");
            let mut h = tar::Header::new_gnu();
            h.set_entry_type(tar::EntryType::Symlink);
            h.set_size(0);
            t.append_link(&mut h, "dir/link", "a.txt").unwrap();
        });
        assert!(crate::fs::rename(&tp.join("dir"), &d.join("out")).is_err());
        assert!(!d.join("out/dir").exists(), "nothing half moved");
        assert_eq!(list(&tp, 10).unwrap().0.len(), 2, "the archive kept both");
        // Extracted, the link is left out (it could point anywhere) and the file comes.
        let got = extract(&tp, &d).unwrap();
        assert_eq!(std::fs::read(got.join("dir/a.txt")).unwrap(), b"a");
        assert!(std::fs::symlink_metadata(got.join("dir/link")).is_err());
        std::fs::remove_dir_all(got).unwrap();

        // A long name stays whole when the tar is written anew.
        let long = format!("deep/{}/file.txt", "x".repeat(150));
        let tp = d.join("long.tar");
        tar_of(&tp, &|t| {
            file(t, &long, b"long");
            file(t, "gone.txt", b"g");
        });
        remove(&tp, &["gone.txt".into()], None).unwrap();
        assert_eq!(
            list(&tp, 10)
                .unwrap()
                .0
                .iter()
                .map(|e| e.name.clone())
                .collect::<Vec<_>>(),
            std::slice::from_ref(&long)
        );

        // A long-name record far past any name is refused before it is read.
        let tp = d.join("bomb.tar");
        tar_of(&tp, &|t| {
            let mut h = tar::Header::new_gnu();
            h.set_entry_type(tar::EntryType::GNULongName);
            h.set_size(TAR_META + 1);
            t.append_data(
                &mut h,
                "././@LongLink",
                &vec![b'a'; TAR_META as usize + 1][..],
            )
            .unwrap();
            file(t, "x", b"x");
        });
        assert!(list(&tp, 10).is_err());
        assert!(
            extract(&tp, &d.join("out")).is_err() && !d.join("out/bomb").exists(),
            "extracted neither"
        );

        // Names that lead outside are not in the listing; a link in a zip comes out as a file.
        let zp = d.join("odd.zip");
        let mut w = zip::ZipWriter::new(File::create(&zp).unwrap());
        w.start_file("../evil.txt", SimpleFileOptions::default())
            .unwrap();
        w.start_file("ok.txt", SimpleFileOptions::default())
            .unwrap();
        io::Write::write_all(&mut w, b"fine").unwrap();
        w.start_file(
            "run.sh",
            SimpleFileOptions::default().unix_permissions(0o755),
        )
        .unwrap();
        w.add_symlink("link", "/etc/passwd", SimpleFileOptions::default())
            .unwrap();
        w.finish().unwrap();
        let names: Vec<String> = list_in(&zp, "")
            .unwrap()
            .into_iter()
            .map(|e| e.name)
            .collect();
        assert_eq!(names, ["..", "link", "ok.txt", "run.sh"]);
        let out = extract(&zp, &d.join("out")).unwrap();
        assert!(
            !std::fs::symlink_metadata(out.join("link"))
                .unwrap()
                .file_type()
                .is_symlink(),
            "no link made"
        );
        assert!(!d.join("evil.txt").exists() && !d.join("out/evil.txt").exists());
        #[cfg(unix)]
        assert_eq!(
            std::os::unix::fs::PermissionsExt::mode(
                &std::fs::metadata(out.join("run.sh")).unwrap().permissions()
            ) & 0o777,
            0o755
        );

        // What comes out is counted: past the limit it stops.
        let err = copy_out_with(
            &zp,
            "ok.txt",
            &d.join("out/ok.txt"),
            None,
            Copy {
                limit: 3,
                ..Copy::default()
            },
        )
        .unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::FileTooLarge);
        assert!(!d.join("out/ok.txt").exists());

        // Written anew, an archive stays as private as it was.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&zp, std::fs::Permissions::from_mode(0o600)).unwrap();
            remove(&zp, &["ok.txt".into()], None).unwrap();
            assert_eq!(
                std::fs::metadata(&zp).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn cpio_deb_rpm_and_cab_open_read_only() {
        use crate::archive_ro::tests::{ar_of, cab_of, gz, newc, rpm_of};
        let d = std::env::temp_dir().join(format!("coxswain-test-archive-ro-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let files: &[(&str, &[u8])] = &[("./usr/", b""), ("./usr/notes.txt", b"rocket fuel"), ("usr/go.sh", b"echo"), ("../evil", b"x")];
        let mut data = tar::Builder::new(vec![]);
        let mut h = tar::Header::new_gnu();
        h.set_size(11);
        h.set_cksum();
        data.append_data(&mut h, "usr/notes.txt", &b"rocket fuel"[..]).unwrap();
        let data = gz(&data.into_inner().unwrap());
        let made = [
            ("a.cpio", newc(files)),
            ("a.cpio.gz", gz(&newc(files))),
            ("a.rpm", rpm_of(&gz(&newc(files)))),
            ("a.cab", cab_of(&[("usr\\notes.txt", b"rocket fuel")])),
            ("a.deb", ar_of(&[("debian-binary", b"2.0\n"), ("data.tar.gz", &data)])),
        ];
        for (name, bytes) in made {
            let p = d.join(name);
            std::fs::write(&p, bytes).unwrap();
            assert!(opens(&p) && is_archive(&p) && read_only(&p), "{name}");
            let names: Vec<String> = list(&p, 10).unwrap().0.into_iter().map(|e| e.name).collect();
            // `..` is never listed, so nothing that acts on an entry is led outside.
            assert!(!names.iter().any(|n| n.contains("..")), "{name}: {names:?}");
            let inner = if name == "a.deb" { "data.tar.gz" } else { "usr/notes.txt" };
            assert!(names.iter().any(|n| n == inner), "{name}: {names:?}");
            let out = d.join(format!("{name}-out"));
            std::fs::create_dir_all(&out).unwrap();
            let one = copy_out(&p, inner, &out, None, false).unwrap();
            if name != "a.deb" {
                assert_eq!(std::fs::read(&one).unwrap(), b"rocket fuel", "{name}");
            }
            let all = extract(&p, &out).unwrap();
            assert!(all.join(inner).is_file(), "{name}");
            assert!(!out.join("evil").exists() && !d.join("evil").exists(), "{name}");
            #[cfg(unix)]
            if name == "a.cpio" || name == "a.cpio.gz" || name == "a.rpm" {
                use std::os::unix::fs::PermissionsExt;
                assert_eq!(std::fs::metadata(all.join("usr/go.sh")).unwrap().permissions().mode() & 0o777, 0o755, "{name}");
            }
            assert!(add(&p, &[("x".into(), one.clone())], None).is_err(), "{name} is never written");
            // Search reads its files, and those of the tar inside a Debian package.
            let size = std::fs::metadata(&p).unwrap().len();
            let found = search_entries(&p, size).unwrap();
            assert!(found.iter().any(|e| e.name == "usr/notes.txt" || e.name == "data.tar.gz/usr/notes.txt"), "{name}: {found:?}");
            let mut text = vec![];
            search_read(&p, size, &|n, _| n.ends_with("notes.txt"), &|n| n == "data.tar.gz", &mut |_, from| {
                from.read_to_end(&mut text).unwrap();
                false
            })
            .unwrap();
            assert_eq!(text, b"rocket fuel", "{name}");
        }
        // A cabinet set: opening the second part lists and copies out files of all of them,
        // finding the others by the names they hold (any case) in the same folder.
        use crate::archive_cab::tests::{cab_bytes, stored};
        let first = cab_bytes((5, 0), (None, Some("DISK2.cab")), &[(0, vec![stored(b"one")])], &[("a.txt", 3, 0, 0)]);
        let second = cab_bytes((5, 1), (Some("disk1.cab"), None), &[(0, vec![stored(b"two")])], &[("b.txt", 3, 0, 0)]);
        std::fs::write(d.join("disk1.cab"), first).unwrap();
        std::fs::write(d.join("disk2.cab"), second).unwrap();
        let p = d.join("disk2.cab");
        let names: Vec<String> = list(&p, 10).unwrap().0.into_iter().map(|e| e.name).collect();
        assert_eq!(names, ["a.txt", "b.txt"]);
        let out = d.join("set-out");
        std::fs::create_dir_all(&out).unwrap();
        assert_eq!(std::fs::read(copy_out(&p, "a.txt", &out, None, false).unwrap()).unwrap(), b"one");
        // A part that changes changes the list kept of the set, though the file opened has not.
        let first2 = cab_bytes((5, 0), (None, Some("DISK2.cab")), &[(0, vec![stored(b"onetwo")])], &[("a.txt", 3, 0, 0), ("a2.txt", 3, 3, 0)]);
        std::fs::write(d.join("disk1.cab"), first2).unwrap();
        let names: Vec<String> = list(&p, 10).unwrap().0.into_iter().map(|e| e.name).collect();
        assert_eq!(names, ["a.txt", "a2.txt", "b.txt"]);
        let lone = cab_bytes((6, 0), (None, Some("gone.cab")), &[(0, vec![stored(b"x")])], &[("c.txt", 1, 0, 0)]);
        std::fs::write(d.join("lone.cab"), lone).unwrap();
        assert_eq!(list(&d.join("lone.cab"), 10).unwrap().0.len(), 1, "its own files are listed");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A packed folder keeps its own time, not the time of packing, in a zip, a 7z and a tar.
    #[test]
    fn a_packed_folder_keeps_its_own_time() {
        let d = crate::fs::Scratch::named("pack-folder-time");
        std::fs::create_dir_all(d.join("src/sub")).unwrap();
        std::fs::write(d.join("src/sub/a.txt"), "a").unwrap();
        let then = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000);
        #[cfg(windows)]
        let h = {
            use std::os::windows::fs::OpenOptionsExt;
            // A folder is opened for writing only with backup semantics.
            std::fs::OpenOptions::new().write(true).custom_flags(0x0200_0000).open(d.join("src/sub")).unwrap()
        };
        #[cfg(not(windows))]
        let h = File::open(d.join("src/sub")).unwrap();
        h.set_modified(then).unwrap();
        drop(h);
        for name in ["pack.zip", "pack.7z", "pack.tar"] {
            let at = d.join(name);
            create(&at, &[d.join("src")]).unwrap();
            let dir = list(&at, 10).unwrap().0.into_iter().find(|e| e.is_dir && e.name.trim_end_matches('/') == "src/sub").unwrap();
            assert!(dir.modified.abs_diff(1_000_000_000) <= 86_400, "{name}: {}", dir.modified);
        }
    }

    #[test]
    fn archive_zip_and_tar_roundtrip() {
        let d = std::env::temp_dir().join(format!("coxswain-test-archive-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();

        let zp = d.join("pack.zip");
        let mut w = zip::ZipWriter::new(File::create(&zp).unwrap());
        w.add_directory("sub/", zip::write::SimpleFileOptions::default())
            .unwrap();
        w.start_file("sub/a.txt", zip::write::SimpleFileOptions::default())
            .unwrap();
        io::Write::write_all(&mut w, b"hello").unwrap();
        w.finish().unwrap();
        let (entries, more) = list(&zp, 10).unwrap();
        assert!(!more);
        assert_eq!(
            entries[1],
            ArchiveEntry {
                name: "sub/a.txt".into(),
                size: 5,
                is_dir: false,
                modified: entries[1].modified
            }
        );
        assert!(entries[0].is_dir);
        assert_eq!(list(&zp, 1).unwrap(), (vec![entries[0].clone()], true));
        let out = extract(&zp, &d).unwrap();
        assert_eq!(out, d.join("pack"));
        assert_eq!(
            std::fs::read_to_string(out.join("sub/a.txt")).unwrap(),
            "hello"
        );
        // Never over a folder that is there: beside it, under the first free name (#1269).
        let again = extract(&zp, &d).unwrap();
        assert_eq!(again, d.join("pack (2)"));
        assert_eq!(std::fs::read_to_string(again.join("sub/a.txt")).unwrap(), "hello");

        let tp = d.join("pack2.tar.gz");
        let gz =
            flate2::write::GzEncoder::new(File::create(&tp).unwrap(), flate2::Compression::fast());
        let mut t = tar::Builder::new(gz);
        t.append_path_with_name(d.join("pack/sub/a.txt"), "x/a.txt")
            .unwrap();
        t.into_inner().unwrap().finish().unwrap();
        let listed = list(&tp, 10).unwrap().0;
        assert_eq!(
            listed,
            [ArchiveEntry {
                name: "x/a.txt".into(),
                size: 5,
                is_dir: false,
                modified: listed[0].modified
            }]
        );
        assert!(listed[0].modified > 0, "a tar's time comes along");
        assert_eq!(
            std::fs::read_to_string(extract(&tp, &d).unwrap().join("x/a.txt")).unwrap(),
            "hello"
        );

        assert!(list(&d.join("pack/sub/a.txt"), 10).is_err());

        // A look at a file inside: a copy by its own name; the next look replaces it.
        let seen = peek(&zp.join("sub/a.txt")).unwrap();
        assert_eq!(
            (
                seen.file_name().unwrap().to_str(),
                std::fs::read_to_string(&seen).unwrap().as_str()
            ),
            (Some("a.txt"), "hello")
        );
        let next = peek(&tp.join("x/a.txt")).unwrap();
        assert!(
            next.exists() && (next == seen || !seen.exists()),
            "one copy at a time"
        );
        let date = |p: &Path| std::fs::metadata(p).unwrap().modified().unwrap();
        let first = date(&next);
        std::thread::sleep(std::time::Duration::from_millis(1100));
        assert_eq!(
            date(&peek(&tp.join("x/a.txt")).unwrap()),
            first,
            "a copy has the file's date, not the time it was made"
        );
        assert!(peek(&zp.join("sub")).is_err(), "a folder is not looked at");
        assert!(peek(&zp.join("nothing.txt")).is_err());
        std::fs::remove_dir_all(d).unwrap();
    }

    /// A database's files beside it come along with a look at it, only those under its name in
    /// its folder, and nothing lands outside the folder of the copy whatever an entry is named.
    #[test]
    fn a_database_comes_with_its_files_and_no_name_escapes() {
        use zip::write::SimpleFileOptions;
        let d = std::env::temp_dir().join(format!("coxswain-test-peek-db-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let zp = d.join("db.zip");
        let mut w = zip::ZipWriter::new(File::create(&zp).unwrap());
        for name in [
            "x/evil.cbh",
            "x/evil.cbg",
            "x/EVIL.cbp",
            "x/other.cbg",
            "evil.cbt",
            "x/..\\..\\evil.cbg",
            "x/C:evil.cbg",
            "x/../evil.cbg",
            "x/evil.cbg/..",
            "x/..\\..\\evil.cbh",
            "x/C:evil.cbh",
        ] {
            w.start_file(name, SimpleFileOptions::default()).unwrap();
            io::Write::write_all(&mut w, name.as_bytes()).unwrap();
        }
        w.finish().unwrap();
        let copy = peek(&zp.join("x/evil.cbh")).unwrap();
        let folder = copy.parent().unwrap();
        let mut got: Vec<String> = std::fs::read_dir(folder)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        got.sort();
        assert_eq!(got, ["EVIL.cbp", "evil.cbg", "evil.cbh"]);
        assert_eq!(std::fs::read(folder.join("evil.cbg")).unwrap(), b"x/evil.cbg");
        // Crafted names looked at themselves stay in a folder of their own beside it too (or
        // are not listed).
        for name in ["x/..\\..\\evil.cbh", "x/C:evil.cbh"] {
            if let Ok(c) = peek(&zp.join(name)) {
                assert_eq!(c.parent().and_then(Path::parent), folder.parent(), "{name}");
            }
        }
        for up in [folder.parent().unwrap(), folder.parent().unwrap().parent().unwrap()] {
            let names: Vec<String> = std::fs::read_dir(up).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
            assert!(!names.iter().any(|n| n.contains("evil")), "{names:?}");
        }
        assert!(one_name("a.cbg") && !one_name("../a.cbg") && !one_name("..") && !one_name("a/b"));
        assert_eq!(one_name("..\\a.cbg"), !cfg!(windows));
        assert_eq!(one_name("C:a.cbg"), !cfg!(windows));
        std::fs::remove_dir_all(d).unwrap();
    }

    /// A file's first bytes come out of a zip, a tar.gz and a 7z, and out of a zip inside a zip,
    /// nothing written to the peek folder; the rest is said to be there.
    #[test]
    fn a_files_head_comes_out_in_memory() {
        let _alone = nested_alone();
        let d = crate::pictures::tests::folder("head");
        let src = d.join("src");
        std::fs::create_dir_all(&src).unwrap();
        let text = "a line of the log\n".repeat(1000);
        std::fs::write(src.join("app.log"), &text).unwrap();
        let peeked = || peek_folder().ok().and_then(|f| std::fs::read_dir(f).ok()).map_or(0, |r| r.count());
        let before = peeked();
        for name in ["logs.zip", "logs.tar.gz", "logs.7z"] {
            let a = d.join(name);
            create(&a, &[src.join("app.log")]).unwrap();
            assert_eq!(head(&a.join("app.log"), 1 << 20).unwrap(), (text.clone().into_bytes(), false), "{name}");
            let (some, more) = head(&a.join("app.log"), 18).unwrap();
            assert_eq!((some.as_slice(), more), (&b"a line of the log\n"[..], true), "{name}");
            assert!(head(&a.join("nothing.txt"), 10).is_err());
        }
        let outer = d.join("outer.zip");
        create(&outer, &[d.join("logs.zip")]).unwrap();
        assert_eq!(head(&outer.join("logs.zip").join("app.log"), 9).unwrap(), (b"a line of".to_vec(), true));
        assert_eq!(peeked(), before, "no copy to look at was made");
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn archive_is_a_folder_you_can_copy_out_of_and_take_out_of() {
        use zip::write::SimpleFileOptions;
        let d = std::env::temp_dir().join(format!("coxswain-test-inside-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("out")).unwrap();
        let zp = d.join("tools.zip");
        let mut w = zip::ZipWriter::new(File::create(&zp).unwrap());
        let file =
            |w: &mut zip::ZipWriter<File>, name: &str, text: &[u8], opts: SimpleFileOptions| {
                w.start_file(name, opts).unwrap();
                io::Write::write_all(w, text).unwrap();
            };
        let plain = SimpleFileOptions::default();
        file(&mut w, "readme.txt", b"hello", plain);
        // Folders only named in the paths of their files.
        file(&mut w, "bin/run.sh", b"echo go", plain);
        file(&mut w, "bin/lib/core.so", b"\x7fELF", plain);
        file(
            &mut w,
            "keys/old.pem",
            b"secret one",
            plain.with_aes_encryption(zip::AesMode::Aes128, "hunter2"),
        );
        file(
            &mut w,
            "keys/new.pem",
            b"secret two",
            plain.with_aes_encryption(zip::AesMode::Aes256, "hunter2"),
        );
        w.finish().unwrap();

        // A path through the archive lists like a folder, `..` first.
        let names = |p: &Path| {
            crate::fs::list(p, false)
                .unwrap()
                .iter()
                .map(|e| (e.name.clone(), e.is_dir))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            names(&zp),
            [
                ("..".into(), true),
                ("bin".into(), true),
                ("keys".into(), true),
                ("readme.txt".into(), false)
            ]
        );
        assert_eq!(
            names(&zp.join("bin")),
            [
                ("..".into(), true),
                ("lib".into(), true),
                ("run.sh".into(), false)
            ]
        );
        assert_eq!(
            crate::fs::list(&zp.join("bin"), false).unwrap()[0].path,
            zp,
            "`..` leads back to the archive's top"
        );
        assert_eq!(
            split(&zp.join("bin/lib")),
            Some((zp.clone(), "bin/lib".into()))
        );
        assert_eq!(split(&d.join("out")), None);

        // Copy out: a file, a folder with all in it.
        assert_eq!(
            std::fs::read_to_string(
                crate::fs::copy(&zp.join("readme.txt"), &d.join("out")).unwrap()
            )
            .unwrap(),
            "hello"
        );
        let bin = crate::fs::copy(&zp.join("bin"), &d.join("out")).unwrap();
        assert_eq!(std::fs::read(bin.join("lib/core.so")).unwrap(), b"\x7fELF");
        assert!(
            crate::fs::copy(&zp.join("readme.txt"), &d.join("out")).is_err(),
            "never over a file that is there"
        );

        // Locked files want the password (AES here; the zip crate writes no ZipCrypto, which reads the same way).
        assert!(locked_at(&zp, "keys").unwrap() && !locked_at(&zp, "bin").unwrap());
        let err = crate::fs::copy(&zp.join("keys"), &d.join("out")).unwrap_err();
        assert_eq!(err.to_string(), LOCKED);
        assert_eq!(
            crate::fs::copy_locked(&zp.join("keys/new.pem"), &d.join("out"), Some("wrong"))
                .unwrap_err()
                .to_string(),
            LOCKED
        );
        let keys =
            crate::fs::copy_locked(&zp.join("keys"), &d.join("out"), Some("hunter2")).unwrap();
        assert_eq!(
            (
                std::fs::read(keys.join("old.pem")).unwrap(),
                std::fs::read(keys.join("new.pem")).unwrap()
            ),
            (b"secret one".to_vec(), b"secret two".to_vec())
        );

        // Taken out of the archive: the rest stays as it was, locked files still locked.
        crate::fs::delete(&zp.join("bin")).unwrap();
        assert_eq!(
            names(&zp),
            [
                ("..".into(), true),
                ("keys".into(), true),
                ("readme.txt".into(), false)
            ]
        );
        std::fs::remove_dir_all(d.join("out/keys")).unwrap();
        // The password that opened it was kept for the run; forgotten, it is locked again.
        assert!(crate::fs::copy(&zp.join("keys/old.pem"), &d.join("out")).is_ok());
        std::fs::remove_file(d.join("out/old.pem")).unwrap();
        forget(&zp);
        assert_eq!(
            crate::fs::copy(&zp.join("keys/old.pem"), &d.join("out"))
                .unwrap_err()
                .to_string(),
            LOCKED
        );
        // A new file goes into a locked zip locked too, with the archive's password: without
        // one, or with a wrong one, it is refused.
        std::fs::write(d.join("out/note.txt"), "new secret").unwrap();
        assert_eq!(
            crate::fs::copy(&d.join("out/note.txt"), &zp.join("keys"))
                .unwrap_err()
                .to_string(),
            LOCKED
        );
        assert_eq!(
            crate::fs::copy_locked(&d.join("out/note.txt"), &zp.join("keys"), Some("wrong"))
                .unwrap_err()
                .to_string(),
            LOCKED
        );
        crate::fs::copy_locked(&d.join("out/note.txt"), &zp.join("keys"), Some("hunter2")).unwrap();
        forget(&zp);
        assert!(
            locked_at(&zp, "keys/note.txt").unwrap(),
            "the new file is locked"
        );
        assert_eq!(
            crate::fs::copy(&zp.join("keys/note.txt"), &d)
                .unwrap_err()
                .to_string(),
            LOCKED
        );
        assert_eq!(
            std::fs::read_to_string(
                crate::fs::copy_locked(&zp.join("keys/note.txt"), &d, Some("hunter2")).unwrap()
            )
            .unwrap(),
            "new secret"
        );
        forget(&zp);
        // Moved out: copied, then gone from the archive.
        std::fs::remove_file(d.join("out/readme.txt")).unwrap();
        crate::fs::rename(&zp.join("readme.txt"), &d.join("out")).unwrap();
        assert!(d.join("out/readme.txt").is_file());
        assert_eq!(names(&zp).len(), 2);

        // A tar.gz: the same, written anew without what was taken out.
        let tp = d.join("pack.tar.gz");
        let mut t = tar::Builder::new(flate2::write::GzEncoder::new(
            File::create(&tp).unwrap(),
            flate2::Compression::fast(),
        ));
        t.append_path_with_name(d.join("out/readme.txt"), "a/one.txt")
            .unwrap();
        t.append_path_with_name(d.join("out/readme.txt"), "a/two.txt")
            .unwrap();
        t.into_inner().unwrap().finish().unwrap();
        crate::fs::delete(&tp.join("a/one.txt")).unwrap();
        assert_eq!(
            names(&tp.join("a")),
            [("..".into(), true), ("two.txt".into(), false)]
        );
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn an_archive_written_anew_never_keeps_its_size_and_time() {
        // Every list kept of an archive (this run's, the compressed tars' index between runs,
        // another app's) is told apart by its size and modified time: a rewrite that keeps both
        // (a tar renamed within the clock's tick) would show the old contents.
        let d = std::env::temp_dir().join(format!("coxswain-test-stamp-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("a1"), "one").unwrap();
        for pack in ["s.tar", "s.tar.gz"] {
            let zp = d.join(pack);
            create(&zp, &[d.join("a1")]).unwrap();
            let mut name = "a1";
            for _ in 0..30 {
                let before = stamp(&zp).unwrap();
                let to = if name == "a1" { "a2" } else { "a1" };
                rename_in(&zp, name, to, None).unwrap();
                name = to;
                // By size and time alone, as the tar's list kept on disk knows it on Windows.
                let after = stamp(&zp).unwrap();
                assert_ne!((after.0, after.1), (before.0, before.1), "{pack}");
                let listed: Vec<_> = items(&zp).unwrap().iter().map(|i| i.name.to_string()).collect();
                assert_eq!(listed, [name], "{pack}");
            }
        }
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// The names and link targets of a tar's entries, as bytes, long names read.
    fn tar_names(p: &Path) -> Vec<(Vec<u8>, Option<Vec<u8>>)> {
        let mut a = tar::Archive::new(File::open(p).unwrap());
        a.entries().unwrap().map(|e| {
            let e = e.unwrap();
            (e.path_bytes().into_owned(), e.link_name_bytes().map(|l| l.into_owned()))
        }).collect()
    }

    #[test]
    fn a_tar_changed_keeps_the_bytes_of_every_other_name() {
        let d = std::env::temp_dir().join(format!("coxswain-test-tar-names-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        // As `tar -cf x.tar .` makes it: a `./` root, names under `./`, here not all UTF-8
        // (Latin-1 on Unix; Windows reads no such name at all), one past 100 bytes.
        let latin = if cfg!(unix) { b"./caf\xe9.txt".to_vec() } else { b"./cafe.txt".to_vec() };
        let mut long = b"./".to_vec();
        long.extend(std::iter::repeat_n(b'x', 120));
        long.extend_from_slice(&latin[2..]);
        let mut raw: Vec<(Vec<u8>, Option<Vec<u8>>)> = vec![
            (b"./".to_vec(), None),
            (latin.clone(), None),
            (long.clone(), None),
            (b"./gone.txt".to_vec(), None),
            (b"./link".to_vec(), Some(latin[2..].to_vec())),
        ];
        let p = d.join("dot.tar");
        let mut b = tar::Builder::new(File::create(&p).unwrap());
        for (name, link) in &raw {
            let mut h = tar::Header::new_gnu();
            h.set_mode(0o644);
            let (kind, data): (_, &[u8]) = match (name.ends_with(b"/"), link) {
                (true, _) => (tar::EntryType::Directory, b""),
                (_, Some(_)) => (tar::EntryType::Symlink, b""),
                _ => (tar::EntryType::Regular, b"hi"),
            };
            h.set_entry_type(kind);
            h.set_size(data.len() as u64);
            append_as_was(&mut b, &mut h, name, link.as_deref(), data).unwrap();
        }
        b.into_inner().unwrap();
        assert_eq!(tar_names(&p), raw, "made as meant");
        remove(&p, &["gone.txt".into()], None).unwrap();
        raw.remove(3);
        assert_eq!(tar_names(&p), raw, "every other name as it was");
        // A folder made and a file renamed: the others as they were still.
        mkdir(&p, "new", None).unwrap();
        rename_in(&p, "link", "moved", None).unwrap();
        let got = tar_names(&p);
        assert_eq!(got[..3], raw[..3]);
        assert_eq!(got[3], (b"moved".to_vec(), raw[3].1.clone()));
        assert_eq!(got[4].0, b"new");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_links_data_in_a_tar_is_never_written_as_entries_of_the_new_one() {
        let d = std::env::temp_dir().join(format!("coxswain-test-tar-link-data-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let p = d.join("t.tar");
        let mut b = tar::Builder::new(File::create(&p).unwrap());
        let mut h = tar::Header::new_ustar();
        h.set_mode(0o644);
        h.set_size(2);
        b.append_data(&mut h, "a.txt", &b"hi"[..]).unwrap();
        // A link whose header claims data: a header of its own hidden in it, which a reader takes
        // for an entry if the data follows a link header of size 0.
        let mut hidden = tar::Header::new_ustar();
        hidden.as_old_mut().name[..7].copy_from_slice(b"../evil");
        hidden.set_mode(0o644);
        hidden.set_size(0);
        hidden.set_cksum();
        let mut data = hidden.as_bytes().to_vec();
        data.extend_from_slice(&[0; 512]);
        let mut l = tar::Header::new_ustar();
        l.set_entry_type(tar::EntryType::Symlink);
        l.set_path("lnk").unwrap();
        l.set_link_name("a.txt").unwrap();
        l.set_mode(0o777);
        l.set_size(data.len() as u64);
        // As bsdtar ends a number: a space, not a NUL.
        l.as_old_mut().size[11] = b' ';
        l.set_cksum();
        b.append(&l, &data[..]).unwrap();
        h.set_size(2);
        b.append_data(&mut h, "gone.txt", &b"hi"[..]).unwrap();
        b.into_inner().unwrap();
        remove(&p, &["gone.txt".into()], None).unwrap();
        let got: Vec<Vec<u8>> = tar_names(&p).into_iter().map(|(n, _)| n).collect();
        assert_eq!(got, [b"a.txt".to_vec(), b"lnk".to_vec()], "no entry smuggled in");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_renamed_in_a_tar_keeps_the_bytes_of_the_names_in_it() {
        let d = std::env::temp_dir().join(format!("coxswain-test-tar-folder-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        // Two names that differ only in bytes that are not UTF-8: one name to `to_string_lossy`.
        let names: [&[u8]; 3] = [b"./sub/", b"./sub/caf\xe9.txt", b"./sub/caf\xe8.txt"];
        let p = d.join("t.tar");
        let mut b = tar::Builder::new(File::create(&p).unwrap());
        for (i, name) in names.iter().enumerate() {
            let mut h = tar::Header::new_ustar();
            h.set_mode(0o644);
            let data: &[u8] = if i == 0 { b"" } else { b"hi" };
            h.set_entry_type(if i == 0 { tar::EntryType::Directory } else { tar::EntryType::Regular });
            h.set_size(data.len() as u64);
            append_as_was(&mut b, &mut h, name, None, data).unwrap();
        }
        b.into_inner().unwrap();
        rename_in(&p, "sub", "top", None).unwrap();
        let got: Vec<Vec<u8>> = tar_names(&p).into_iter().map(|(n, _)| n).collect();
        assert_eq!(got, [b"top".to_vec(), b"top/caf\xe9.txt".to_vec(), b"top/caf\xe8.txt".to_vec()]);
        // Moved up out of its folder: the bytes still.
        rename_in(&p, "top/caf\u{FFFD}.txt", "caf\u{FFFD}.txt", None).unwrap();
        let got: Vec<Vec<u8>> = tar_names(&p).into_iter().map(|(n, _)| n).collect();
        assert_eq!(got, [b"top".to_vec(), b"caf\xe9.txt".to_vec(), b"caf\xe8.txt".to_vec()]);
        let mut a = tar::Archive::new(File::open(&p).unwrap());
        for e in a.entries().unwrap().skip(1) {
            let mut text = String::new();
            e.unwrap().read_to_string(&mut text).unwrap();
            assert_eq!(text, "hi");
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    #[cfg(unix)]
    #[test]
    fn an_archive_reached_through_a_link_is_changed_where_it_is() {
        let d = std::env::temp_dir().join(format!("coxswain-test-tar-link-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("far")).unwrap();
        let real = d.join("far/docs.tar");
        let mut b = tar::Builder::new(File::create(&real).unwrap());
        for n in ["a.txt", "b.txt"] {
            let mut h = tar::Header::new_gnu();
            h.set_size(2);
            h.set_mode(0o644);
            b.append_data(&mut h, n, &b"hi"[..]).unwrap();
        }
        b.into_inner().unwrap();
        let link = d.join("docs.tar");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        remove(&link, &["a.txt".into()], None).unwrap();
        assert!(std::fs::symlink_metadata(&link).unwrap().file_type().is_symlink(), "still a link");
        assert_eq!(tar_names(&real), [(b"b.txt".to_vec(), None)], "the archive itself changed");
        let left: Vec<_> = std::fs::read_dir(d.join("far")).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(left, ["docs.tar"], "nothing left beside it");
        // The link turned to another file while the archive is written anew: refused, and
        // neither file written over.
        let other = d.join("far/other.tar");
        std::fs::copy(&real, &other).unwrap();
        let (before, other_before) = (std::fs::read(&real).unwrap(), std::fs::read(&other).unwrap());
        let (l, o) = (link.clone(), other.clone());
        BEFORE_PUTTING.set(Some(Box::new(move || {
            std::fs::remove_file(&l).unwrap();
            std::os::unix::fs::symlink(&o, &l).unwrap();
        })));
        assert!(remove(&link, &["b.txt".into()], None).is_err(), "refused");
        assert_eq!(std::fs::read(&real).unwrap(), before);
        assert_eq!(std::fs::read(&other).unwrap(), other_before);
        let mut left: Vec<_> = std::fs::read_dir(d.join("far")).unwrap().map(|e| e.unwrap().file_name()).collect();
        left.sort();
        assert_eq!(left, ["docs.tar", "other.tar"], "nothing left beside them");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn archive_takes_files_in_renames_and_packs() {
        let d = std::env::temp_dir().join(format!("coxswain-test-crud-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("src/deep")).unwrap();
        std::fs::write(d.join("src/a.txt"), "one").unwrap();
        std::fs::write(d.join("src/deep/b.txt"), "two").unwrap();
        let names = |p: &Path| {
            crate::fs::list(p, true)
                .unwrap()
                .into_iter()
                .skip(1)
                .map(|e| e.name)
                .collect::<Vec<_>>()
        };
        for pack in [
            "new.zip",
            "new.tar.gz",
            "new.tar",
            "new.tar.bz2",
            "new.tar.xz",
            "new.tar.zst",
            "new.7z",
        ] {
            let zp = d.join(pack);
            // Pack, then add, a folder inside, rename, move between archives.
            create(&zp, &[d.join("src/a.txt")]).unwrap();
            assert!(
                create(&zp, &[d.join("src/a.txt")]).is_err(),
                "never over an archive that is there"
            );
            crate::fs::copy(&d.join("src/deep"), &zp).unwrap();
            assert_eq!(names(&zp), ["a.txt", "deep"], "{pack}");
            assert_eq!(names(&zp.join("deep")), ["b.txt"]);
            assert!(
                crate::fs::copy(&d.join("src/a.txt"), &zp).is_err(),
                "never over a file inside either"
            );
            crate::fs::mkdir(&zp.join("docs")).unwrap();
            crate::fs::rename(&zp.join("a.txt"), &zp.join("docs")).unwrap();
            assert!(
                rename_in(&zp, "docs", "docs/inner", None).is_err(),
                "not into itself"
            );
            assert!(rename_in(&zp, "docs", "docs", None).is_err());
            assert_eq!(names(&zp.join("docs")), ["a.txt"], "{pack}");
            // Copied in under a new name: not one folder too deep (docs/b.txt/b.txt).
            assert_eq!(
                crate::fs::copy(&d.join("src/deep/b.txt"), &zp.join("docs/c.txt")).unwrap(),
                zp.join("docs/c.txt")
            );
            assert_eq!(names(&zp.join("docs")), ["a.txt", "c.txt"], "{pack}");
            assert_eq!(
                std::fs::read_to_string(crate::fs::copy(&zp.join("docs/c.txt"), &d).unwrap())
                    .unwrap(),
                "two"
            );
            std::fs::remove_file(d.join("c.txt")).unwrap();
            crate::fs::delete(&zp.join("docs/c.txt")).unwrap();
            // A folder's size is that of the files in it, and the dates of what was added stay.
            let docs = crate::fs::list(&zp, true)
                .unwrap()
                .into_iter()
                .find(|e| e.name == "docs")
                .unwrap();
            assert_eq!((docs.is_dir, docs.size), (true, 3), "{pack}");
            let a = crate::fs::list(&zp.join("docs"), true)
                .unwrap()
                .into_iter()
                .find(|e| e.name == "a.txt")
                .unwrap();
            assert_eq!(
                a.modified / 60,
                modified(&d.join("src/a.txt")) / 60,
                "{pack}: modified kept through the rewrites"
            );
            crate::fs::rename(&zp.join("deep"), &zp.join("renamed")).unwrap();
            assert_eq!(names(&zp), ["docs", "renamed"]);
            let other = d.join(format!("other-{pack}"));
            create(&other, &[d.join("src/a.txt")]).unwrap();
            crate::fs::copy(&zp.join("renamed"), &other).unwrap();
            assert_eq!(
                names(&other.join("renamed")),
                ["b.txt"],
                "from one archive into another"
            );
            let back =
                crate::fs::copy(&other.join("renamed/b.txt"), &d.join("src/deep")).unwrap_err();
            assert_eq!(back.kind(), io::ErrorKind::AlreadyExists);
            assert_eq!(
                std::fs::read_to_string(crate::fs::copy(&other.join("renamed/b.txt"), &d).unwrap())
                    .unwrap(),
                "two"
            );
            std::fs::remove_file(d.join("b.txt")).unwrap();
        }
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn archive_search_sees_only_names_that_are_paths_and_never_locked_text() {
        let d = std::env::temp_dir().join(format!(
            "coxswain-test-archive-search-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let zp = d.join("odd.zip");
        let mut w = zip::ZipWriter::new(File::create(&zp).unwrap());
        let deep = vec!["a"; 65].join("/");
        for name in [
            "../evil.txt",
            "/abs.txt",
            "ok/./x.txt",
            "fine/name.txt",
            deep.as_str(),
        ] {
            w.start_file(name, zip::write::SimpleFileOptions::default())
                .unwrap();
            io::Write::write_all(&mut w, b"words").unwrap();
        }
        w.start_file(
            "locked.txt",
            zip::write::SimpleFileOptions::default()
                .with_aes_encryption(zip::AesMode::Aes256, "pw"),
        )
        .unwrap();
        io::Write::write_all(&mut w, b"secret").unwrap();
        w.finish().unwrap();
        let size = std::fs::metadata(&zp).unwrap().len();
        let names: Vec<String> = search_entries(&zp, size)
            .unwrap()
            .into_iter()
            .map(|e| e.name)
            .collect();
        assert_eq!(names, ["fine/name.txt", "locked.txt"]);
        let mut read = vec![];
        search_read(&zp, size, &|_, _| true, &|_| false, &mut |name, from| {
            let mut text = String::new();
            from.read_to_string(&mut text).unwrap();
            read.push((name[0].to_string(), text));
            true
        })
        .unwrap();
        assert_eq!(read, [("fine/name.txt".to_string(), "words".to_string())]);
        // A compressed tar too large to unpack for a listing is not looked into.
        assert!(search_entries(&d.join("big.tar.xz"), SEARCH_UNPACK + 1).is_none());
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn search_reads_past_a_zip_entry_it_cannot_open() {
        let d = std::env::temp_dir().join(format!("coxswain-test-zipskip-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let zp = d.join("a.zip");
        let mut w = zip::ZipWriter::new(File::create(&zp).unwrap());
        for name in ["odd.txt", "fine.txt"] {
            let o = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Stored);
            w.start_file(name, o).unwrap();
            io::Write::write_all(&mut w, b"words").unwrap();
        }
        w.finish().unwrap();
        // The first entry says it is packed by method 7, which nothing reads.
        let mut bytes = std::fs::read(&zp).unwrap();
        bytes[8] = 7;
        let central = memchr::memmem::find(&bytes, b"PK\x01\x02").unwrap();
        bytes[central + 10] = 7;
        std::fs::write(&zp, &bytes).unwrap();
        let mut read = vec![];
        search_read(&zp, bytes.len() as u64, &|_, _| true, &|_| false, &mut |name, _| {
            read.push(name[0].to_string());
            true
        })
        .unwrap();
        assert_eq!(read, ["fine.txt"]);
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn archive_packed_with_a_password_opens_only_with_it() {
        let d = std::env::temp_dir().join(format!("coxswain-test-pack-pw-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("src/deep")).unwrap();
        std::fs::write(d.join("src/plan.txt"), "launch at noon").unwrap();
        std::fs::write(d.join("src/deep/crew.txt"), "four").unwrap();
        for (pack, hide) in [("pw.zip", false), ("pw.7z", true), ("open-names.7z", false)] {
            let zp = d.join(pack);
            create_locked(
                &zp,
                &[d.join("src/plan.txt"), d.join("src/deep")],
                Some("hunter2"),
                hide,
            )
            .unwrap();
            // Kept for this run: it opens without asking.
            let out = d.join(format!("out-{pack}"));
            std::fs::create_dir_all(&out).unwrap();
            assert_eq!(
                std::fs::read_to_string(crate::fs::copy(&zp.join("plan.txt"), &out).unwrap())
                    .unwrap(),
                "launch at noon",
                "{pack}"
            );
            forget(&zp);
            // Without it: locked, the names too only when hidden.
            assert_eq!(
                list_in(&zp, "").is_err_and(|e| e.to_string() == LOCKED),
                hide,
                "{pack}"
            );
            assert_eq!(
                extract(&zp, &out).unwrap_err().to_string(),
                LOCKED,
                "{pack}"
            );
            assert_eq!(
                extract_locked(&zp, &out, Some("wrong"))
                    .unwrap_err()
                    .to_string(),
                LOCKED,
                "{pack}"
            );
            let x = extract_locked(&zp, &out, Some("hunter2")).unwrap();
            assert_eq!(
                std::fs::read_to_string(x.join("deep/crew.txt")).unwrap(),
                "four",
                "{pack}"
            );
            if hide {
                let raw = std::fs::read(&zp).unwrap();
                assert!(
                    !raw.windows(8).any(|w| w == b"crew.txt")
                        && !raw.windows(16).any(|w| w
                            == "crew.txt"
                                .encode_utf16()
                                .flat_map(u16::to_le_bytes)
                                .collect::<Vec<_>>()),
                    "names hidden"
                );
            }
        }
        // A zip: every file AES-256.
        let mut z = zip::ZipArchive::new(File::open(d.join("pw.zip")).unwrap()).unwrap();
        for i in 0..z.len() {
            let e = z.by_index_raw(i).unwrap();
            assert!(e.is_dir() || e.encrypted(), "{:?}", e.name());
        }
        // Tar has no passwords; an empty one is none.
        assert!(
            create_locked(
                &d.join("pw.tar.gz"),
                &[d.join("src/plan.txt")],
                Some("x"),
                true
            )
            .is_err()
        );
        assert!(!d.join("pw.tar.gz").exists());
        create_locked(
            &d.join("open.zip"),
            &[d.join("src/plan.txt")],
            Some(""),
            true,
        )
        .unwrap();
        assert!(!locked_at(&d.join("open.zip"), "").unwrap());
        std::fs::remove_dir_all(d).unwrap();
    }

    /// A zip locked the old way (ZipCrypto, as 7-Zip's `-mem=ZipCrypto` makes it): its check
    /// byte lets about one wrong password in 256 through, so adding to it with such a password
    /// would lock the new file with the wrong one. The whole first file tells.
    #[test]
    fn archive_zipcrypto_add_refuses_a_wrong_password_the_check_byte_lets_through() {
        let d =
            std::env::temp_dir().join(format!("coxswain-test-zipcrypto-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        // `a.txt` holding "secret one", password "hunter2".
        let hex = "504b030414000100000032aa435d67dce7bc160000000a00000005000000612e747874a44b0bfe5b507702f57a5e41c4a571f7c3bbf68088e4504b01023f0314000100000032aa435d67dce7bc160000000a000000050024000000000000002080a48100000000612e7478740a00200000000000010018004e6675d86b53dd0100000000000000000000000000000000504b0506000000000100010057000000390000000000";
        let bytes: Vec<u8> = (0..hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
            .collect();
        let zp = d.join("old.zip");
        std::fs::write(&zp, bytes).unwrap();
        std::fs::write(d.join("b.txt"), "new").unwrap();
        let mut z = zip::ZipArchive::new(File::open(&zp).unwrap()).unwrap();
        let wrong = (0..100_000)
            .map(|i| format!("w{i}"))
            .find(|pw| z.by_index_decrypt(0, pw.as_bytes()).is_ok())
            .expect("a wrong password the check byte lets through");
        drop(z);
        std::fs::create_dir_all(d.join("out")).unwrap();
        assert_eq!(
            crate::fs::copy_locked(&zp.join("a.txt"), &d.join("out"), Some(&wrong))
                .unwrap_err()
                .to_string(),
            LOCKED,
            "a copy out notices by the checksum"
        );
        assert!(!d.join("out/a.txt").exists());
        // A 7z locked with AES (no check of the password at all) neither, its names open.
        let text = "secret two ".repeat(200);
        std::fs::write(d.join("c.txt"), &text).unwrap();
        let sz = d.join("locked.7z");
        create_locked(&sz, &[d.join("c.txt")], Some("hunter2"), false).unwrap();
        remember(&sz, "wrong");
        assert_eq!(head(&sz.join("c.txt"), 4).unwrap_err().to_string(), LOCKED);
        remember(&sz, "hunter2");
        assert_eq!(head(&sz.join("c.txt"), 6).unwrap(), (b"secret".to_vec(), true));
        forget(&sz);
        // Nor does a look at its head (`head`, the preview without a copy) show what comes out.
        remember(&zp, &wrong);
        assert_eq!(head(&zp.join("a.txt"), 4).unwrap_err().to_string(), LOCKED, "the head's look notices too");
        remember(&zp, "hunter2");
        assert_eq!(head(&zp.join("a.txt"), 4).unwrap(), (b"secr".to_vec(), true));
        // A stream would show bytes before the checksum could tell: a locked file is refused.
        assert_eq!(stream(&zp.join("a.txt"), |_| Ok(())).unwrap_err().kind(), io::ErrorKind::Unsupported);
        forget(&zp);
        assert_eq!(
            add(&zp, &[("b.txt".into(), d.join("b.txt"))], Some(&wrong))
                .unwrap_err()
                .to_string(),
            LOCKED
        );
        assert_eq!(list(&zp, 10).unwrap().0.len(), 1, "unchanged");
        // Any change to it needs the password: the crate's raw copy would leave the old lock's
        // bytes scrambled, so the file is locked anew with AES-256 and still reads.
        assert_eq!(
            crate::fs::mkdir(&zp.join("docs")).unwrap_err().to_string(),
            LOCKED
        );
        add(&zp, &[("b.txt".into(), d.join("b.txt"))], Some("hunter2")).unwrap();
        crate::fs::mkdir(&zp.join("docs")).unwrap();
        forget(&zp);
        let mut z = zip::ZipArchive::new(File::open(&zp).unwrap()).unwrap();
        let a = z.by_index_raw(0).unwrap();
        assert!(
            a.encrypted()
                && zip::read::HasZipMetadata::get_metadata(&a)
                    .aes_settings()
                    .is_some(),
            "locked anew with AES"
        );
        drop(a);
        drop(z);
        for (name, text) in [("a.txt", "secret one"), ("b.txt", "new")] {
            assert_eq!(
                crate::fs::copy_locked(&zp.join(name), &d.join("out"), Some("wrong"))
                    .unwrap_err()
                    .to_string(),
                LOCKED
            );
            assert_eq!(
                std::fs::read_to_string(
                    crate::fs::copy_locked(&zp.join(name), &d.join("out"), Some("hunter2"))
                        .unwrap()
                )
                .unwrap(),
                text
            );
            forget(&zp);
        }
        std::fs::remove_dir_all(d).unwrap();
    }

    /// Another program puts a new archive in this one's place (a change, renamed over it) while
    /// it is read: the archive opened is read whole, at its own size, never as "not a zip"
    /// (#1712). Two zips of different sizes take turns at one path while it is listed. Unix:
    /// Windows may refuse a rename over a file that is open (`fs::while_held` waits for that).
    #[cfg(unix)]
    #[test]
    fn an_archive_renamed_over_while_it_is_read_is_read_whole() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let d = crate::fs::Scratch::named("archive-swapped");
        std::fs::write(d.join("a.txt"), "a").unwrap();
        let files: Vec<PathBuf> = (0..40)
            .map(|i| {
                let f = d.join(format!("b-{i}.txt"));
                std::fs::write(&f, format!("{i}").repeat(i + 1)).unwrap();
                f
            })
            .collect();
        let (small, large, at) = (d.join("small.zip"), d.join("large.zip"), d.join("at.zip"));
        create(&small, &[d.join("a.txt")]).unwrap();
        create(&large, &files).unwrap();
        std::fs::copy(&small, &at).unwrap();
        let done = AtomicBool::new(false);
        std::thread::scope(|s| {
            s.spawn(|| {
                // Done however the writer ends, a panic (a full disk) included: the reader
                // never waits for ever.
                struct Done<'a>(&'a AtomicBool);
                impl Drop for Done<'_> {
                    fn drop(&mut self) {
                        self.0.store(true, Ordering::Relaxed);
                    }
                }
                let _done = Done(&done);
                for i in 0..2_000 {
                    let next = d.join("next.zip");
                    std::fs::copy(if i % 2 == 0 { &large } else { &small }, &next).unwrap();
                    std::fs::rename(&next, &at).unwrap();
                }
            });
            let mut reads = 0;
            while !done.load(Ordering::Relaxed) || reads == 0 {
                let n = read_items(&at, &Work::default())
                    .unwrap_or_else(|e| panic!("read {reads}: {e}"))
                    .len();
                assert!(n == 1 || n == 40, "{n}");
                reads += 1;
            }
        });
    }

    /// Another change comes in between a change's own check of the names and its lock (#1714):
    /// the name is checked again under the lock, so it is never written twice, and the zip
    /// crate's refusal is never what is said.
    #[test]
    fn a_name_taken_between_the_check_and_the_lock_is_refused() {
        let d = crate::fs::Scratch::named("archive-name-race");
        std::fs::write(d.join("x.txt"), "x").unwrap();
        std::fs::write(d.join("one.txt"), "one").unwrap();
        std::fs::write(d.join("two.txt"), "two").unwrap();
        let meanwhile = |f: Box<dyn FnOnce()>| BEFORE_WRITING.set(Some(f));
        for ending in ["zip", "tar", "tar.gz", "7z"] {
            let a = d.join(format!("race.{ending}"));
            create(&a, &[d.join("x.txt")]).unwrap();
            // add: the other add takes the name first.
            let (a2, two) = (a.clone(), d.join("two.txt"));
            meanwhile(Box::new(move || add(&a2, &[("same.txt".into(), two)], None).unwrap()));
            let err = add(&a, &[("same.txt".into(), d.join("one.txt"))], None).unwrap_err();
            assert_eq!(err.kind(), io::ErrorKind::AlreadyExists, "{ending}: {err}");
            assert_eq!(err.to_string(), format!("same.txt exists in {}", a.display()), "{ending}");
            // mkdir and rename_in, the same.
            let a2 = a.clone();
            meanwhile(Box::new(move || mkdir(&a2, "new", None).unwrap()));
            let err = mkdir(&a, "new", None).unwrap_err();
            assert_eq!((err.kind(), err.to_string()), (io::ErrorKind::AlreadyExists, "new exists".into()), "{ending}");
            let a2 = a.clone();
            meanwhile(Box::new(move || rename_in(&a2, "new", "moved", None).unwrap()));
            let err = rename_in(&a, "x.txt", "moved", None).unwrap_err();
            assert_eq!((err.kind(), err.to_string()), (io::ErrorKind::AlreadyExists, "moved exists".into()), "{ending}");
            // What was to be renamed went meanwhile: refused, nothing said as moved.
            let a2 = a.clone();
            meanwhile(Box::new(move || remove(&a2, &["moved".into()], None).unwrap()));
            let err = rename_in(&a, "moved", "again", None).unwrap_err();
            assert_eq!((err.kind(), err.to_string()), (io::ErrorKind::NotFound, format!("moved is not in {}", a.display())), "{ending}");
            mkdir(&a, "moved", None).unwrap();
            // A folder that came meanwhile is not written twice, and the add goes in.
            let a2 = a.clone();
            meanwhile(Box::new(move || mkdir(&a2, "docs", None).unwrap()));
            std::fs::create_dir_all(d.join("docs")).unwrap();
            std::fs::write(d.join("docs/a.txt"), "a").unwrap();
            add(&a, &[("docs".into(), d.join("docs"))], None).unwrap();
            let all = items(&a).unwrap();
            let mut names: Vec<&str> = all.iter().map(|it| it.name).collect();
            names.sort_unstable();
            assert_eq!(names, ["docs", "docs/a.txt", "moved", "same.txt", "x.txt"], "{ending}: each once");
            let mut out = String::new();
            let held = peek(&a.join("same.txt")).unwrap();
            File::open(&held).unwrap().read_to_string(&mut out).unwrap();
            assert_eq!(out, "two", "{ending}: the first add's file, not shadowed");
        }
    }

    /// The zip crate's own refusal of a name the new zip has already is said as `add` says it.
    #[test]
    fn the_zip_crates_duplicate_name_is_said_as_already_there() {
        let a = Path::new("a.zip");
        let mut w = zip::ZipWriter::new(io::Cursor::new(Vec::new()));
        w.start_file("n.txt", zip::write::SimpleFileOptions::default()).unwrap();
        let e = w.start_file("n.txt", zip::write::SimpleFileOptions::default()).unwrap_err();
        let err = zip_error(e, "n.txt", a);
        assert_eq!((err.kind(), err.to_string()), (io::ErrorKind::AlreadyExists, format!("n.txt exists in {}", a.display())));
    }

    /// Two processes move a file of the same name into one archive at once, round after
    /// round (#1714): each name goes in once, the other move is refused, and a refused move
    /// never deletes its file.
    #[test]
    fn two_moves_of_one_name_into_an_archive_at_once() {
        const ROUNDS: usize = 12;
        if let Ok(job) = std::env::var("COXSWAIN_TEST_SAME") {
            let [archive, src, tag, out] = job.split('|').collect::<Vec<_>>()[..] else {
                panic!("{job}")
            };
            let mut said = String::new();
            for i in 0..ROUNDS {
                let from = Path::new(src).join(format!("{tag}-{i}")).join(format!("n-{i}.txt"));
                match crate::fs::rename_locked(&from, &Path::new(archive).join(format!("n-{i}.txt")), None) {
                    Ok(_) => {
                        assert!(!from.exists(), "moved: gone from the disk");
                        said.push_str(&format!("{i} in\n"));
                    }
                    Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                        assert!(from.exists(), "refused: still on the disk");
                        said.push_str(&format!("{i} refused\n"));
                    }
                    Err(e) => panic!("round {i}: {e}"),
                }
            }
            std::fs::write(out, said).unwrap();
            return;
        }
        let d = crate::fs::Scratch::named("archive-same-name");
        std::fs::write(d.join("x.txt"), "x").unwrap();
        let program = crate::TestProgram::new();
        for ending in ["zip", "tar", "7z"] {
            let a = d.join(format!("shared.{ending}"));
            create(&a, &[d.join("x.txt")]).unwrap();
            let src = d.join(format!("src-{ending}"));
            for tag in ["a", "b"] {
                for i in 0..ROUNDS {
                    let dir = src.join(format!("{tag}-{i}"));
                    std::fs::create_dir_all(&dir).unwrap();
                    std::fs::write(dir.join(format!("n-{i}.txt")), format!("{tag} {i}")).unwrap();
                }
            }
            let kids: Vec<_> = ["a", "b"]
                .iter()
                .map(|tag| {
                    let out = d.join(format!("{ending}-{tag}.out"));
                    let kid = std::process::Command::new(program.path())
                        .args(["archive::tests::two_moves_of_one_name_into_an_archive_at_once", "--exact", "--test-threads=1"])
                        .env("COXSWAIN_TEST_SAME", format!("{}|{}|{tag}|{}", a.display(), src.display(), out.display()))
                        .stdout(std::process::Stdio::piped())
                        .stderr(std::process::Stdio::piped())
                        .spawn()
                        .unwrap();
                    (kid, out)
                })
                .collect();
            let mut said = vec![];
            for (k, out) in kids {
                let o = k.wait_with_output().unwrap();
                assert!(
                    o.status.success(),
                    "{ending}: {}\n--- stdout:\n{}\n--- stderr:\n{}",
                    o.status,
                    String::from_utf8_lossy(&o.stdout),
                    String::from_utf8_lossy(&o.stderr)
                );
                said.push(std::fs::read_to_string(out).unwrap());
            }
            for i in 0..ROUNDS {
                let wins = said.iter().filter(|s| s.lines().any(|l| l == format!("{i} in"))).count();
                let refused = said.iter().filter(|s| s.lines().any(|l| l == format!("{i} refused"))).count();
                assert_eq!((wins, refused), (1, 1), "{ending}: round {i}: {said:?}");
                let left = ["a", "b"].iter().filter(|t| src.join(format!("{t}-{i}/n-{i}.txt")).exists()).count();
                assert_eq!(left, 1, "{ending}: round {i}: the refused move's file stays");
            }
            let all = listed(&a, &Work::default()).unwrap();
            assert_eq!(all.len(), 1 + ROUNDS, "{ending}: {:?}", all.iter().map(|e| e.name).collect::<Vec<_>>());
            assert!(all.twice().is_empty(), "{ending}: no name twice: {:?}", all.twice());
        }
    }

    /// Copies held past `NESTED_ALL` go, once let go, with the next archive opened inside
    /// another, one read in place (no bytes of its own) too.
    #[test]
    fn an_archive_read_in_place_clears_copies_past_the_most_kept() {
        let _alone = nested_alone();
        clean_up();
        let d = crate::fs::Scratch::named("archive-in-place-evicts");
        let mut x = 9u64;
        let mut parts = vec![];
        for i in 0..4 {
            let noise: Vec<u8> = (0..NESTED_MAX as usize * 9 / 10).map(|_| { x ^= x << 13; x ^= x >> 7; x ^= x << 17; x as u8 }).collect();
            let f = d.join(format!("part{i}.bin"));
            std::fs::write(&f, noise).unwrap();
            let z = d.join(format!("part{i}.zip"));
            create(&z, &[f]).unwrap();
            parts.push(z);
        }
        let many = d.join("many.zip");
        create(&many, &parts).unwrap();
        let outer = d.join("outer.zip");
        let mut z = zip::ZipWriter::new(File::create(&outer).unwrap());
        z.start_file("inner.zip", zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored)).unwrap();
        z.write_all(&std::fs::read(&parts[0]).unwrap()).unwrap();
        z.finish().unwrap();
        let bytes = || NESTED.lock().unwrap().iter().map(|k| k.size).sum::<u64>();
        let held: Vec<Held> = (0..4).map(|i| spilled(&many, &format!("part{i}.zip")).unwrap()).collect();
        assert!(bytes() > NESTED_ALL, "all in use, so all kept");
        drop(held);
        let inner = spilled(&outer, "inner.zip").unwrap();
        assert!(window_of(&inner.0[0]).is_some(), "read in place");
        assert!(bytes() <= NESTED_ALL, "{} bytes kept", bytes());
        drop(inner);
        clean_up();
    }

    /// Two paths the disk has for one file count its `name (n)` together, so the names tried
    /// stay few: a link here, a name in another case or Unicode form on macOS and Windows.
    #[test]
    #[cfg(unix)]
    fn names_the_disk_takes_for_one_are_counted_together() {
        let d = crate::fs::Scratch::named("archive-written-names");
        std::fs::create_dir(d.join("real")).unwrap();
        std::os::unix::fs::symlink(d.join("real"), d.join("link")).unwrap();
        std::fs::write(d.join("real/a.txt"), "1").unwrap();
        let mut written = Written::default();
        for n in 2..20 {
            let free = written.free(&d.join("real/a.txt"));
            assert_eq!(free, d.join(format!("real/a ({n}).txt")));
            std::fs::write(&free, "x").unwrap();
        }
        crate::fs::PROBED.with(|n| n.set(0));
        assert_eq!(written.free(&d.join("link/a.txt")), d.join("link/a (20).txt"));
        assert_eq!(crate::fs::PROBED.with(|n| n.get()), 1, "names tried");
    }

    /// An archive read in place inside another, and another outer archive renamed over that
    /// one's path (#1715): the window into the old one is dropped, never read from the new
    /// one's bytes, and the inner archive opened again through the outer path is the new one.
    #[test]
    fn an_outer_archive_renamed_over_drops_its_windows() {
        let _alone = nested_alone();
        let d = crate::fs::Scratch::named("archive-window-renamed");
        let inner_with = |text: &str| {
            let mut z = zip::ZipWriter::new(io::Cursor::new(Vec::new()));
            z.start_file("note.txt", zip::write::SimpleFileOptions::default()).unwrap();
            z.write_all(text.as_bytes()).unwrap();
            z.finish().unwrap().into_inner()
        };
        let outer_with = |to: &Path, pad: usize, text: &str| {
            let mut z = zip::ZipWriter::new(File::create(to).unwrap());
            let stored = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
            z.start_file("pad.bin", stored).unwrap();
            z.write_all(&vec![7u8; pad]).unwrap();
            z.start_file("inner.zip", stored).unwrap();
            z.write_all(&inner_with(text)).unwrap();
            z.finish().unwrap();
        };
        let outer = d.join("outer.zip");
        outer_with(&outer, 10, "old");
        let held = spilled(&outer, "inner.zip").unwrap();
        let marker = held.0[0].clone();
        assert!(window_of(&marker).is_some(), "read in place");
        assert_eq!(items(&marker).unwrap().iter().map(|it| it.name).collect::<Vec<_>>(), ["note.txt"]);
        // Another program puts a changed outer archive at that path.
        let next = d.join("next.zip");
        outer_with(&next, 5000, "the new one");
        std::fs::rename(&next, &outer).unwrap();
        let err = open_raw(&marker).err().expect("the stale window is refused");
        assert_eq!((err.kind(), err.to_string()), (io::ErrorKind::NotFound, crate::t!("archive.outer_changed")));
        assert!(window_of(&marker).is_none(), "dropped");
        assert!(!marker.exists(), "its marker too");
        // Every later look through it says so too, not only the first.
        for _ in 0..2 {
            let err = items(&marker).err().expect("no list kept of it");
            assert_eq!(err.to_string(), crate::t!("archive.outer_changed"));
            assert_eq!(open_raw(&marker).err().expect("refused").to_string(), crate::t!("archive.outer_changed"));
        }
        drop(held);
        let note = outer.join("inner.zip").join("note.txt");
        assert_eq!(std::fs::read(peek(&note).unwrap()).unwrap(), b"the new one");
    }

    /// Three processes (the desktop app, the terminal app, another window) adding to one
    /// archive at once: each waits for the others, so every change is in it.
    #[test]
    fn archive_writes_wait_for_other_processes() {
        if let Ok(job) = std::env::var("COXSWAIN_TEST_ADD") {
            let [zip, file, tag] = job.split('|').collect::<Vec<_>>()[..] else {
                panic!("{job}")
            };
            for i in 0..6 {
                add(
                    Path::new(zip),
                    &[(format!("{tag}-{i}.txt"), PathBuf::from(file))],
                    None,
                )
                .unwrap();
            }
            return;
        }
        let d = std::env::temp_dir().join(format!("coxswain-test-xlock-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("x.txt"), "x".repeat(100_000)).unwrap();
        let zip = d.join("shared.zip");
        create(&zip, &[d.join("x.txt")]).unwrap();
        let program = crate::TestProgram::new();
        let kids: Vec<_> = ["a", "b", "c"]
            .iter()
            .map(|tag| {
                std::process::Command::new(program.path())
                    .args([
                        "archive::tests::archive_writes_wait_for_other_processes",
                        "--exact",
                        "--test-threads=1",
                    ])
                    .env(
                        "COXSWAIN_TEST_ADD",
                        format!("{}|{}|{tag}", zip.display(), d.join("x.txt").display()),
                    )
                    .stdout(std::process::Stdio::piped())
                    .stderr(std::process::Stdio::piped())
                    .spawn()
                    .unwrap()
            })
            .collect();
        // A child that failed says why: its exit status or signal, and its output (the test
        // harness writes a panic's message to stdout).
        for k in kids {
            let out = k.wait_with_output().unwrap();
            assert!(
                out.status.success(),
                "{}\n--- stdout:\n{}\n--- stderr:\n{}",
                out.status,
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
        }
        let (names, _) = list(&zip, 100).unwrap();
        assert_eq!(
            names.len(),
            1 + 3 * 6,
            "{:?}",
            names.iter().map(|e| &e.name).collect::<Vec<_>>()
        );
        std::fs::remove_dir_all(d).unwrap();
    }

    /// Another program holds the archive open without letting it be deleted (an app reading it,
    /// a virus scanner): a change waits until it lets go, rather than failing (#1007).
    #[cfg(windows)]
    #[test]
    fn an_archive_change_waits_for_a_reader_that_holds_it() {
        use std::os::windows::fs::OpenOptionsExt;
        let d = crate::fs::Scratch::named("archive-held");
        std::fs::write(d.join("x.txt"), "x").unwrap();
        let zip = d.join("held.zip");
        create(&zip, &[d.join("x.txt")]).unwrap();
        // Read alone shared (FILE_SHARE_READ): no write, no delete, no rename over it.
        let held = std::fs::OpenOptions::new().read(true).share_mode(1).open(&zip).unwrap();
        // Let go once the change has waited for it.
        crate::fs::ON_HELD.set(Some(Box::new(move || drop(held))));
        add(&zip, &[("y.txt".into(), d.join("x.txt"))], None).unwrap();
        assert!(crate::fs::ON_HELD.take().is_none(), "it waited");
        let (names, _) = list(&zip, 10).unwrap();
        assert_eq!(names.len(), 2);
    }

    #[test]
    fn archive_7z_header_that_unpacks_too_big_is_refused() {
        let d = std::env::temp_dir().join(format!("coxswain-test-7zbomb-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        // A packed header of 10 bytes that says it unpacks to 2 GB (LZMA, one block).
        let head = [
            0x17, 0x06, 0x00, 0x01, 0x09, 0x0A, 0x00, 0x07, 0x0B, 0x01, 0x00, 0x01, 0x03, 0x03,
            0x01, 0x01, 0x0C, 0xF0, 0, 0, 0, 0x80, 0x00, 0x00,
        ];
        let mut bomb = b"7z\xBC\xAF\x27\x1C\x00\x04".to_vec();
        bomb.extend([0; 4]);
        bomb.extend(10u64.to_le_bytes());
        bomb.extend((head.len() as u64).to_le_bytes());
        bomb.extend([0; 4]);
        bomb.extend([0x5D; 10]);
        bomb.extend(head);
        let p = d.join("bomb.7z");
        std::fs::write(&p, &bomb).unwrap();
        assert_eq!(
            seven_header_size(&mut File::open(&p).unwrap()).unwrap(),
            1 << 31
        );
        let err = list(&p, 10).unwrap_err().to_string();
        assert!(err.contains("2048") && err.contains("64 MB"), "{err}");
        // At the limit it is opened (and fails as the broken header it is); a byte past, refused.
        for (claim, refused) in [(SEVEN_HEADER_MAX, false), (SEVEN_HEADER_MAX + 1, true)] {
            let mut b = bomb.clone();
            let at = b.len() - 6;
            b[at..at + 4].copy_from_slice(&(claim as u32).to_le_bytes());
            let p = d.join("edge.7z");
            std::fs::write(&p, &b).unwrap();
            assert_eq!(seven_header_size(&mut File::open(&p).unwrap()).unwrap(), claim);
            let err = list(&p, 10).unwrap_err().to_string();
            assert_eq!(err.contains("64 MB"), refused, "{claim}: {err}");
        }
        assert!(peek(&p.join("a.txt")).is_err() && search_entries(&p, bomb.len() as u64).is_none());
        // Real ones, their headers packed, and locked with their names: read as before.
        for i in 0..200 {
            std::fs::write(d.join(format!("file-with-a-long-name-{i}.txt")), "x").unwrap();
        }
        let files: Vec<PathBuf> = (0..200)
            .map(|i| d.join(format!("file-with-a-long-name-{i}.txt")))
            .collect();
        for (name, pw) in [("plain.7z", None), ("hidden.7z", Some("hunter2"))] {
            let p = d.join(name);
            create_locked(&p, &files, pw, pw.is_some()).unwrap();
            let size = seven_header_size(&mut File::open(&p).unwrap()).unwrap();
            assert!(size > 0 && size < 1 << 20, "{name}: {size}");
            assert_eq!(seven(&p, pw).unwrap().archive().files.len(), 200, "{name}");
        }
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn archive_7z_with_every_entry_deleted_opens_empty() {
        let d = std::env::temp_dir().join(format!("coxswain-test-7zempty-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let src = d.join("only.txt");
        std::fs::write(&src, "x").unwrap();
        // 7-Zip's own, after `7z d` of its last entry: the start header alone, naming a list of
        // contents zero bytes long (its checksum that of the 20 zero bytes after it).
        let theirs = d.join("theirs.7z");
        let mut bytes = b"7z\xBC\xAF\x27\x1C\x00\x04".to_vec();
        bytes.extend(0x0FD5_9B8Du32.to_le_bytes());
        bytes.extend([0; 20]);
        std::fs::write(&theirs, &bytes).unwrap();
        assert_eq!(seven_header_size(&mut File::open(&theirs).unwrap()).unwrap(), 0);
        // A list of length 0 any other way is refused, and nothing is written to it: a start
        // header of zeros (which the crate would take to mean "look near the end", here a packed
        // header that says it unpacks to 2 GB), one with a wrong checksum, one at another offset.
        let bomb_head = [
            0x17, 0x06, 0x00, 0x01, 0x09, 0x0A, 0x00, 0x07, 0x0B, 0x01, 0x00, 0x01, 0x03, 0x03,
            0x01, 0x01, 0x0C, 0xF0, 0, 0, 0, 0x80, 0x00, 0x00,
        ];
        let start = |crc: Option<u32>, at: u64| {
            let mut rest = at.to_le_bytes().to_vec();
            rest.extend([0; 12]);
            let mut b = b"7z\xBC\xAF\x27\x1C\x00\x04".to_vec();
            b.extend(crc.unwrap_or_else(|| crc32fast::hash(&rest)).to_le_bytes());
            b.extend(rest);
            b
        };
        for (name, mut b) in [
            ("zeros.7z", start(Some(0), 0)),
            ("wrong-crc.7z", start(Some(0x1234_5678), 0)),
            ("offset.7z", start(None, 10)),
        ] {
            b.extend([0x5D; 10]);
            b.extend(bomb_head);
            let p = d.join(name);
            std::fs::write(&p, &b).unwrap();
            assert!(seven_header_size(&mut File::open(&p).unwrap()).is_err(), "{name}");
            assert!(list(&p, 10).is_err() && peek(&p.join("a.txt")).is_err(), "{name}");
            assert!(search_entries(&p, b.len() as u64).is_none(), "{name}");
            let back = d.join("refused.txt");
            std::fs::write(&back, "y").unwrap();
            assert!(add(&p, &[("refused.txt".into(), back)], None).is_err(), "{name}");
            assert_eq!(std::fs::read(&p).unwrap(), b, "{name}: untouched");
        }
        // Ours, the last entry deleted in the app.
        let ours = d.join("ours.7z");
        create(&ours, &[src]).unwrap();
        remove(&ours, &["only.txt".into()], None).unwrap();
        for (i, p) in [theirs, ours].iter().enumerate() {
            let (entries, more) = list(p, 10).unwrap();
            assert!(entries.is_empty() && !more, "{}", p.display());
            let shown: Vec<_> = listing(p, "").unwrap().0.into_iter().map(|e| e.name).collect();
            assert_eq!(shown, [".."], "{}: an empty folder", p.display());
            // Files go back in as into any archive.
            let back = d.join(format!("back{i}.txt"));
            std::fs::write(&back, "y").unwrap();
            add(p, &[("back.txt".into(), back)], None).unwrap();
            let names: Vec<_> = list(p, 10).unwrap().0.into_iter().map(|e| e.name).collect();
            assert_eq!(names, ["back.txt"], "{}", p.display());
        }
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn archive_solid_7z_reads_every_entry() {
        // A solid 7z (as 7-Zip makes them): every entry is a window on one stream, so one not
        // read to its end must be read past, or the next fails its check.
        let d = std::env::temp_dir().join(format!("coxswain-test-solid-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("out")).unwrap();
        let names = ["a.txt", "b.txt", "c.txt"];
        let zp = d.join("solid.7z");
        let mut w = sevenz_rust2::ArchiveWriter::create(&zp).unwrap();
        let entries = names.iter().map(|n| {
            let mut e = sevenz_rust2::ArchiveEntry::new_file(n);
            e.size = 4000;
            e
        });
        let readers = names
            .iter()
            .map(|n| sevenz_rust2::SourceReader::new(std::io::Cursor::new(n.repeat(1000))))
            .collect();
        w.push_archive_entries(entries.collect(), readers).unwrap();
        w.finish().unwrap();
        assert_eq!(
            std::fs::read_to_string(peek(&zp.join("c.txt")).unwrap()).unwrap(),
            "c.txt".repeat(1000),
            "the last, past two not wanted"
        );
        let mut seen = vec![];
        search_read(&zp, 1, &|n, _| n != "a.txt", &|_| false, &mut |n, from| {
            let mut head = [0u8; 5];
            from.read_exact(&mut head).unwrap();
            seen.push((n[0].to_string(), head));
            true
        })
        .unwrap();
        assert_eq!(
            seen,
            [
                ("b.txt".to_string(), *b"b.txt"),
                ("c.txt".to_string(), *b"c.txt")
            ],
            "read in part, then the next"
        );
        remove(&zp, &["a.txt".to_string()], None).unwrap();
        assert_eq!(
            list_in(&zp, "")
                .unwrap()
                .iter()
                .filter(|e| !e.is_parent())
                .map(|e| e.name.as_str())
                .collect::<Vec<_>>(),
            ["b.txt", "c.txt"]
        );
        std::fs::remove_dir_all(d).unwrap();
    }

    /// A zip as Info-ZIP's `zip -s` splits it: the spanning mark, then the bytes cut at `cuts`
    /// into `x.z01` … and the last part `x.zip`, each entry's place and the list's counted from
    /// the start of its own part.
    fn span(whole: &[u8], cuts: &[usize], dir: &Path, stem: &str) -> PathBuf {
        let mut bytes = b"PK\x07\x08".to_vec();
        bytes.extend(whole);
        let starts: Vec<usize> = std::iter::once(0).chain(cuts.iter().map(|c| c + 4)).collect();
        let disk_of = |at: usize| starts.iter().rposition(|&s| s <= at).unwrap();
        let u16_at = |b: &[u8], i: usize| u16::from_le_bytes([b[i], b[i + 1]]) as usize;
        let u32_at = |b: &[u8], i: usize| u32::from_le_bytes(b[i..i + 4].try_into().unwrap()) as usize;
        let e = bytes.windows(4).rposition(|w| w == b"PK\x05\x06").unwrap();
        let (count, cd) = (u16_at(&bytes, e + 10), u32_at(&bytes, e + 16) + 4);
        let mut i = cd;
        for _ in 0..count {
            let at = u32_at(&bytes, i + 42) + 4;
            let d = disk_of(at);
            bytes[i + 34..i + 36].copy_from_slice(&(d as u16).to_le_bytes());
            bytes[i + 42..i + 46].copy_from_slice(&((at - starts[d]) as u32).to_le_bytes());
            i += 46 + u16_at(&bytes, i + 28) + u16_at(&bytes, i + 30) + u16_at(&bytes, i + 32);
        }
        let last = starts.len() - 1;
        assert!(disk_of(cd) == last, "the list stays in the last part");
        bytes[e + 4..e + 6].copy_from_slice(&(last as u16).to_le_bytes());
        bytes[e + 6..e + 8].copy_from_slice(&(last as u16).to_le_bytes());
        bytes[e + 16..e + 20].copy_from_slice(&((cd - starts[last]) as u32).to_le_bytes());
        for (n, w) in starts.iter().enumerate() {
            let end = starts.get(n + 1).copied().unwrap_or(bytes.len());
            let name = if n == last { format!("{stem}.zip") } else { format!("{stem}.z{:02}", n + 1) };
            std::fs::write(dir.join(name), &bytes[*w..end]).unwrap();
        }
        dir.join(format!("{stem}.zip"))
    }

    #[test]
    fn a_zip_split_into_parts_opens_from_its_last_part_read_only() {
        let _alone = nested_alone();
        let d = crate::pictures::tests::folder("zip-parts");
        let text = |n: &str| format!("(;GM[1]SZ[19]C[{n}]{})", ";B[pd];W[dp]".repeat(300));
        let mut w = zip::ZipWriter::new(io::Cursor::new(vec![]));
        for n in ["a.sgf", "b.sgf", "c.sgf"] {
            w.start_file(n, zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored)).unwrap();
            io::Write::write_all(&mut w, text(n).as_bytes()).unwrap();
        }
        let whole = w.finish().unwrap().into_inner();
        // Cut inside the first file and inside the third: an entry across two parts.
        let one = text("a.sgf").len();
        let last = span(&whole, &[one / 2, one * 2 + one / 2], &d, "go");
        assert!(opens(&last) && read_only(&last));
        let listed: Vec<String> = crate::fs::list(&last, true).unwrap().into_iter().map(|e| e.name).collect();
        assert_eq!(listed, ["..", "a.sgf", "b.sgf", "c.sgf"]);
        for n in ["a.sgf", "c.sgf"] {
            assert_eq!(std::fs::read_to_string(peek(&last.join(n)).unwrap()).unwrap(), text(n));
        }
        assert!(add(&last, &[("x.sgf".into(), d.join("go.z01"))], None).is_err());
        // The earlier parts say what they are; the games are counted.
        assert_eq!(zip_part_of("go.z02"), Some((2, "go.zip".into())));
        assert_eq!((zip_part_of("go.zip"), zip_part_of("go.z1"), zip_part_of("go.z00")), (None, None, None));
        let facts = crate::facts::of(&d.join("go.z01")).unwrap();
        assert!(facts[0].1.contains("go.zip") && facts[0].1.starts_with('1'), "{facts:?}");
        let games = crate::facts::of(&last).unwrap();
        assert!(games[0].1.starts_with("3 ") && games[0].1.contains(" 3 "), "{games:?}");
        // Inside another archive: copied out with its parts, then opened.
        let outer = d.join("outer.zip");
        let mut w = zip::ZipWriter::new(File::create(&outer).unwrap());
        for n in ["go.z01", "go.z02", "go.zip"] {
            w.start_file(format!("set/{n}"), zip::write::SimpleFileOptions::default()).unwrap();
            io::Write::write_all(&mut w, &std::fs::read(d.join(n)).unwrap()).unwrap();
        }
        w.finish().unwrap();
        let inner = outer.join("set").join("go.zip");
        let listed: Vec<String> = crate::fs::list(&inner, true).unwrap().into_iter().map(|e| e.name).collect();
        assert_eq!(listed, ["..", "a.sgf", "b.sgf", "c.sgf"]);
        assert_eq!(std::fs::read_to_string(peek(&inner.join("b.sgf")).unwrap()).unwrap(), text("b.sgf"));
        // Search looks into it with its parts too, and reads its games.
        let found = search_entries(&outer, std::fs::metadata(&outer).unwrap().len()).unwrap();
        assert!(found.iter().any(|e| e.name == "set/go.zip/c.sgf"), "search lists it");
        let mut read = vec![];
        search_read(&outer, 0, &|n, _| n == "set/go.zip/c.sgf", &|n| n == "set/go.zip", &mut |n, from| {
            let mut t = String::new();
            from.read_to_string(&mut t).unwrap();
            read.push((n[0].to_string(), t));
            true
        })
        .unwrap();
        assert_eq!(read, [("set/go.zip/c.sgf".to_string(), text("c.sgf"))]);
        // A part missing: named.
        std::fs::remove_file(d.join("go.z02")).unwrap();
        let err = list(&last, 10).unwrap_err().to_string();
        assert!(err.contains("go.z02"), "{err}");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_7z_split_into_parts_opens_from_its_first_part_read_only() {
        let _alone = nested_alone();
        let d = crate::pictures::tests::folder("parts");
        let names = ["a.sgf", "b.sgf", "c.sgf"];
        let whole = d.join("whole.7z");
        let mut w = sevenz_rust2::ArchiveWriter::create(&whole).unwrap();
        let text = |n: &str| format!("(;GM[1]SZ[19]C[{n}]{})", ";B[pd];W[dp]".repeat(400));
        let entries = names.iter().map(|n| {
            let mut e = sevenz_rust2::ArchiveEntry::new_file(n);
            e.size = text(n).len() as u64;
            e
        });
        let readers = names
            .iter()
            .map(|n| sevenz_rust2::SourceReader::new(std::io::Cursor::new(text(n).into_bytes())))
            .collect();
        w.push_archive_entries(entries.collect(), readers).unwrap();
        w.finish().unwrap();
        // Cut as 7-Zip cuts it: bytes in turn, the header at the end of the last part.
        let bytes = std::fs::read(&whole).unwrap();
        let cut = bytes.len().div_ceil(3);
        let parts = d.join("parts");
        std::fs::create_dir_all(&parts).unwrap();
        for (i, c) in bytes.chunks(cut).enumerate() {
            std::fs::write(parts.join(format!("go.7z.{:03}", i + 1)), c).unwrap();
        }
        let first = parts.join("go.7z.001");
        assert!(opens(&first) && is_archive(&first) && read_only(&first) && !read_only(&whole));
        assert!(!opens(&parts.join("go.7z.002")));
        let facts = crate::facts::of(&parts.join("go.7z.002")).unwrap();
        assert!(facts[0].1.contains("go.7z.001") && facts[0].1.starts_with('2'), "{facts:?}");
        assert_eq!(part_of("go.7z.003"), Some((3, "go.7z.001".into())));
        assert_eq!((part_of("go.7z.001"), part_of("go.7z"), part_of("x.zip.002")), (None, None, None));
        let listed = |dir: &Path| -> Vec<String> {
            crate::fs::list(dir, true).unwrap().into_iter().map(|e| e.name).collect()
        };
        assert_eq!(listed(&first), ["..", "a.sgf", "b.sgf", "c.sgf"]);
        assert_eq!(std::fs::read_to_string(peek(&first.join("c.sgf")).unwrap()).unwrap(), text("c.sgf"));
        let out = extract(&first, &d).unwrap();
        assert_eq!((out.file_name().unwrap(), std::fs::read_to_string(out.join("a.sgf")).unwrap()), ("go".as_ref(), text("a.sgf")));
        // Nothing is written into it.
        assert!(search_entries(&first, cut as u64).is_none() && search_entries(&whole, 1).is_some());
        assert!(add(&first, &[("x.sgf".into(), whole.clone())], None).is_err());
        assert!(remove(&first, &["a.sgf".into()], None).is_err());
        assert!(crate::fs::copy(&whole, &first).is_err());
        assert_eq!(std::fs::read(&first).unwrap(), bytes[..cut]);
        // Inside another archive, with all its parts copied out next to each other.
        let outer = d.join("outer.zip");
        create(&outer, std::slice::from_ref(&parts)).unwrap();
        let inside = outer.join("parts").join("go.7z.001");
        assert!(opens_inside(&inside));
        // Search looks into it, its parts copied out together for the look.
        let found = search_entries(&outer, std::fs::metadata(&outer).unwrap().len()).unwrap();
        let names: Vec<&str> = found.iter().map(|e| e.name.as_str()).filter(|n| n.starts_with("parts/go.7z.001/")).collect();
        assert_eq!(names, ["parts/go.7z.001/a.sgf", "parts/go.7z.001/b.sgf", "parts/go.7z.001/c.sgf"]);
        let mut read = vec![];
        search_read(&outer, 0, &|n, _| n == "parts/go.7z.001/c.sgf", &|n| n == "parts/go.7z.001", &mut |n, from| {
            let mut t = String::new();
            from.read_to_string(&mut t).unwrap();
            read.push((n[0].to_string(), t));
            true
        })
        .unwrap();
        assert_eq!(read, [("parts/go.7z.001/c.sgf".to_string(), text("c.sgf"))]);
        assert_eq!(listed(&inside), ["..", "a.sgf", "b.sgf", "c.sgf"]);
        // Its preview lists it, all its parts there; the copy held until the next such preview.
        let copy = peek(&inside).unwrap();
        assert!(HELD.lock().unwrap().contains(&copy), "held after peek returns");
        assert_eq!(list(&copy, 10).unwrap().0.len(), 3);
        let other = d.join("other.zip");
        create(&other, std::slice::from_ref(&parts)).unwrap();
        let next = peek(&other.join("parts").join("go.7z.001")).unwrap();
        let held = HELD.lock().unwrap().clone();
        assert!(held.contains(&next) && !held.contains(&copy), "the next preview's instead");
        PEEKED.lock().unwrap().take();
        // Inside an archive inside an archive: the copy of the archive on its way is held too,
        // so its eviction cannot take the peeked parts with it (#1388).
        let outest = d.join("outest.zip");
        create(&outest, std::slice::from_ref(&outer)).unwrap();
        let deep = peek(&outest.join("outer.zip").join("parts").join("go.7z.001")).unwrap();
        let parent = resolve(&outest, "outer.zip/parts/go.7z.001", false).unwrap().0;
        let held = HELD.lock().unwrap().clone();
        assert!(held.contains(&deep) && held.contains(&parent) && parent != deep, "the leaf and its parent held: {held:?}");
        assert_eq!(list(&deep, 10).unwrap().0.len(), 3);
        PEEKED.lock().unwrap().take();
        assert!(!HELD.lock().unwrap().contains(&deep));
        assert_eq!(std::fs::read_to_string(peek(&inside.join("b.sgf")).unwrap()).unwrap(), text("b.sgf"));
        assert_eq!(missing_part(&first), None, "all its parts there");
        // A part missing: it fails, never reads past it, and names the part.
        std::fs::remove_file(parts.join("go.7z.002")).unwrap();
        uncache(&first);
        let err = crate::fs::list(&first, true).unwrap_err().to_string();
        assert!(err.contains("go.7z.002"), "{err}");
        assert!(missing_part(&first).is_some_and(|m| err.contains(&m)), "{err}");
        assert_eq!(missing_part(&parts.join("go.7z.003")), None, "only the first part says it");
        clean_up();
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn archive_locked_7z_wants_its_password() {
        let d = std::env::temp_dir().join(format!("coxswain-test-7z-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("out")).unwrap();
        std::fs::write(d.join("plan.txt"), "launch at noon").unwrap();
        let zp = d.join("secret.7z");
        let mut w = sevenz_rust2::ArchiveWriter::create(&zp).unwrap();
        w.set_content_methods(vec![
            sevenz_rust2::encoder_options::AesEncoderOptions::new(sevenz_rust2::Password::from(
                "hunter2",
            ))
            .into(),
            sevenz_rust2::EncoderMethod::LZMA2.into(),
        ]);
        w.push_archive_entry(
            sevenz_rust2::ArchiveEntry::from_path(d.join("plan.txt"), "plan.txt".into()),
            Some(File::open(d.join("plan.txt")).unwrap()),
        )
        .unwrap();
        w.finish().unwrap();
        // Even its names are locked: looking in needs the password, which is kept for the run.
        assert_eq!(list_in(&zp, "").unwrap_err().to_string(), LOCKED);
        assert_eq!(
            crate::fs::copy(&zp.join("plan.txt"), &d.join("out"))
                .unwrap_err()
                .to_string(),
            LOCKED
        );
        remember(&zp, "wrong");
        assert_eq!(list_in(&zp, "").unwrap_err().to_string(), LOCKED);
        remember(&zp, "hunter2");
        assert_eq!(list_in(&zp, "").unwrap().len(), 2);
        assert_eq!(
            std::fs::read_to_string(crate::fs::copy(&zp.join("plan.txt"), &d.join("out")).unwrap())
                .unwrap(),
            "launch at noon"
        );
        // Changed, it is written anew: still locked, with the same password.
        crate::fs::mkdir(&zp.join("docs")).unwrap();
        crate::fs::rename(&zp.join("plan.txt"), &zp.join("docs")).unwrap();
        forget(&zp);
        assert_eq!(
            list_in(&zp, "").unwrap_err().to_string(),
            LOCKED,
            "a changed archive is as locked as before"
        );
        remember(&zp, "hunter2");
        std::fs::create_dir_all(d.join("again")).unwrap();
        assert_eq!(
            std::fs::read_to_string(
                crate::fs::copy(&zp.join("docs/plan.txt"), &d.join("again")).unwrap()
            )
            .unwrap(),
            "launch at noon"
        );
        forget(&zp);
        assert!(list_in(&zp, "").is_err());
        std::fs::remove_dir_all(d).unwrap();
    }

    /// A locked 7z's key is made once for its password, not again for each file read out of it
    /// (2^19 rounds each), and forgotten with the password.
    #[test]
    fn a_locked_7z_makes_its_key_once() {
        let d = std::env::temp_dir().join(format!("coxswain-test-7z-keys-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("out")).unwrap();
        let pw = format!("seven-keys-{}", std::process::id());
        let zp = d.join("keys.7z");
        let mut w = sevenz_rust2::ArchiveWriter::create(&zp).unwrap();
        w.set_content_methods(seven_locking(&pw));
        for name in ["a.txt", "b.txt", "c.txt"] {
            std::fs::write(d.join(name), name).unwrap();
            w.push_archive_entry(
                sevenz_rust2::ArchiveEntry::from_path(d.join(name), name.into()),
                Some(File::open(d.join(name)).unwrap()),
            )
            .unwrap();
        }
        w.finish().unwrap();
        let made = || SEVEN_KEYS_MADE.lock().unwrap().iter().filter(|t| **t == pw).count();
        remember(&zp, &pw);
        list_in(&zp, "").unwrap();
        for name in ["a.txt", "b.txt", "c.txt"] {
            let out = crate::fs::copy(&zp.join(name), &d.join("out")).unwrap();
            assert_eq!(std::fs::read_to_string(out).unwrap(), name);
        }
        assert_eq!(made(), 1, "one key for the list and three reads");
        forget(&zp);
        assert!(!SEVEN_KEYS.lock().unwrap().iter().any(|(t, _)| *t == pw), "forgotten with the password");
        std::fs::remove_dir_all(d).unwrap();
    }

    /// A wrong 7z key can end an entry's stream at once, and sevenz checks the checksum only
    /// at the end: an entry shorter than its size is a failed read (once flaky on FreeBSD CI).
    #[test]
    fn archive_7z_entry_that_ends_early_fails() {
        let mut empty: &[u8] = b"";
        let mut r = Noting {
            from: &mut empty,
            left: 14,
            failed: false,
        };
        assert_eq!(
            io::copy(&mut r, &mut io::sink()).unwrap_err().kind(),
            io::ErrorKind::UnexpectedEof
        );
        assert!(r.failed);
        let mut full: &[u8] = b"launch at noon";
        let mut r = Noting {
            from: &mut full,
            left: 14,
            failed: false,
        };
        assert_eq!(io::copy(&mut r, &mut io::sink()).unwrap(), 14);
        assert!(!r.failed);
    }

    #[test]
    fn archive_7z_with_locked_contents_and_open_names_changes_with_its_password() {
        let d = std::env::temp_dir().join(format!("coxswain-test-7z-open-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("out")).unwrap();
        std::fs::write(d.join("plan.txt"), "launch at noon").unwrap();
        std::fs::write(d.join("crew.txt"), "four").unwrap();
        let zp = d.join("secret.7z");
        let mut w = sevenz_rust2::ArchiveWriter::create(&zp).unwrap();
        w.set_encrypt_header(false);
        w.set_content_methods(vec![
            sevenz_rust2::encoder_options::AesEncoderOptions::new(sevenz_rust2::Password::from(
                "hunter2",
            ))
            .into(),
            sevenz_rust2::EncoderMethod::LZMA2.into(),
        ]);
        w.push_archive_entry(
            sevenz_rust2::ArchiveEntry::from_path(d.join("plan.txt"), "plan.txt".into()),
            Some(File::open(d.join("plan.txt")).unwrap()),
        )
        .unwrap();
        w.finish().unwrap();
        // The names are open: it lists, and says it is locked. Changing it needs the password.
        let (entries, locked) = listing(&zp, "").unwrap();
        assert!(locked && entries.len() == 2);
        assert_eq!(
            crate::fs::mkdir(&zp.join("docs")).unwrap_err().to_string(),
            LOCKED
        );
        assert_eq!(
            crate::fs::copy(&d.join("crew.txt"), &zp)
                .unwrap_err()
                .to_string(),
            LOCKED
        );
        assert_eq!(
            crate::fs::delete(&zp.join("plan.txt"))
                .unwrap_err()
                .to_string(),
            LOCKED
        );
        assert_eq!(
            crate::fs::mkdir_locked(&zp.join("docs"), Some("wrong"))
                .unwrap_err()
                .to_string(),
            LOCKED
        );
        assert!(
            list_in(&zp, "").unwrap().iter().all(|e| e.name != "docs"),
            "a failed change leaves the archive as it was"
        );
        // With it, the change is made, and it is kept: the next change needs no password.
        crate::fs::mkdir_locked(&zp.join("docs"), Some("hunter2")).unwrap();
        crate::fs::copy(&d.join("crew.txt"), &zp.join("docs")).unwrap();
        crate::fs::rename(&zp.join("plan.txt"), &zp.join("docs")).unwrap();
        let names = |p: &Path| {
            crate::fs::list(p, true)
                .unwrap()
                .into_iter()
                .skip(1)
                .map(|e| e.name)
                .collect::<Vec<_>>()
        };
        assert_eq!(names(&zp), ["docs"]);
        assert_eq!(names(&zp.join("docs")), ["crew.txt", "plan.txt"]);
        // Extraction reads it once, with the password; without one, the changed archive is as
        // locked as it was.
        forget(&zp);
        assert_eq!(
            extract(&zp, &d.join("out")).unwrap_err().to_string(),
            LOCKED
        );
        assert_eq!(
            list_in(&zp, "").unwrap().len(),
            2,
            "the names stay open, as they were"
        );
        let out = extract_locked(&zp, &d.join("out"), Some("hunter2")).unwrap();
        assert_eq!(
            std::fs::read_to_string(out.join("docs/plan.txt")).unwrap(),
            "launch at noon"
        );
        assert_eq!(
            std::fs::read_to_string(out.join("docs/crew.txt")).unwrap(),
            "four"
        );
        crate::fs::delete(&zp.join("docs/crew.txt")).unwrap();
        assert_eq!(names(&zp.join("docs")), ["plan.txt"]);
        std::fs::remove_dir_all(d).unwrap();
    }

    /// A disk image is listed by 7-Zip once, whole, even for a preview of its first entries:
    /// Enter and F5 then use what was kept.
    #[test]
    #[cfg(feature = "disk_images")]
    fn a_disk_image_is_listed_once_and_kept() {
        if crate::disk_image::seven_zip().is_none() {
            return;
        }
        let d = crate::disk_image::tests::folder("kept");
        let image = d.join("demo.iso");
        std::fs::write(&image, crate::disk_image::tests::iso("DEMO", b"hi\n")).unwrap();
        crate::disk_image::FORCE.with(|f| f.set(true));
        let (first, more) = list(&image, 0).unwrap();
        assert!(first.is_empty() && more);
        assert!(cached(&image, stamp(&image).unwrap()).is_some(), "kept after a preview of none");
        crate::disk_image::FORCE.with(|f| f.set(false));
        let _ = std::fs::remove_dir_all(&d);
    }

    /// What comes out of an archive keeps the date it has in it (zip, 7z, tar), and a folder
    /// made inside one is dated now, not 1980.
    #[test]
    fn dates_survive_extracting_and_new_folders_are_dated_now() {
        let d = crate::pictures::tests::folder("archive-dates");
        let src = d.join("old.txt");
        std::fs::write(&src, b"old").unwrap();
        let then = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
        File::options().write(true).open(&src).unwrap().set_modified(then).unwrap();
        let now = now_secs();
        for ending in ["zip", "7z", "tar.gz"] {
            let a = d.join(format!("a.{ending}"));
            create(&a, std::slice::from_ref(&src)).unwrap();
            let out = extract(&a, &d.join(format!("out-{}", ending.replace('.', "-")))).unwrap();
            let got = std::fs::metadata(out.join("old.txt")).unwrap().modified().unwrap();
            let off = got.duration_since(then).unwrap_or_else(|e| e.duration());
            // A zip keeps local time to two seconds.
            assert!(off.as_secs() <= 2, "{ending}: {got:?}");
            let one = d.join(format!("one-{}.txt", ending.replace('.', "-")));
            copy_out(&a, "old.txt", &one, None, false).unwrap();
            let got = std::fs::metadata(&one).unwrap().modified().unwrap();
            assert!(got.duration_since(then).unwrap_or_else(|e| e.duration()).as_secs() <= 2, "{ending} F5");
            mkdir(&a, "new", None).unwrap();
            let (all, _) = list(&a, 100).unwrap();
            let new = all.iter().find(|e| e.name == "new").unwrap();
            assert!(new.is_dir && new.modified + 120 >= now, "{ending}: new folder dated {}", new.modified);
        }
        let _ = std::fs::remove_dir_all(&d);
    }
}

