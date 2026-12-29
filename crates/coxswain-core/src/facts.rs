//! What old files hold, said the same way in both apps: an old picture's format, size and
//! colours, a tracker module's channels and samples, how many messages a mailbox has, how
//! many pages a comic, a dBase table's records and fields, what a local model holds
//! (`local_models::facts`), which part of a 7z split into parts a file is; a photo's EXIF, a
//! song's tags, what a program is built for. The desktop app shows them under the preview, the
//! terminal app in Properties (**Alt+Enter**) and beside their preview blocks.
//! A neural network model's facts come from `neural`.

use std::io::Read;
use std::path::Path;

use crate::t;

/// Which part a file named `name` is of an archive split into parts, as a facts line: a later
/// part of a 7z (`x.7z.002`) or an earlier one of a zip (`x.z01`).
pub fn part(name: &str) -> Option<(String, String)> {
    if let Some((n, first)) = crate::archive::part_of(name) {
        return Some((t!("facts.part"), t!("facts.part_of", "n" => n, "first" => first)));
    }
    let (n, last) = crate::archive::zip_part_of(name)?;
    Some((t!("facts.part"), t!("facts.zip_part_of", "n" => n, "last" => last)))
}

/// An archive whose files are mostly games (chess, Go, draughts, shogi, xiangqi, bridge): how
/// many of the first 2000 it lists, as a facts line, so the preview says to open it.
fn games(path: &Path) -> Option<(String, String)> {
    let (list, more) = crate::archive::list(path, 2000).ok()?;
    let files: Vec<_> = list.iter().filter(|e| !e.is_dir).collect();
    let n = files.iter().filter(|e| crate::chess::format(Path::new(&e.name)).is_some()).count();
    (n > 0 && n * 2 > files.len()).then(|| {
        let total = if more { format!("{}+", files.len()) } else { files.len().to_string() };
        (t!("facts.games"), t!("facts.games_in", "n" => n, "total" => total))
    })
}

/// The facts of `path` as (label, value) lines; `None` for a file of none of these kinds, and
/// for one only in the cloud (reading it would download it).
pub fn of(path: &Path) -> Option<Vec<(String, String)>> {
    if crate::cloud::unasked(path) {
        return None;
    }
    let mut out = by_kind(path).unwrap_or_default();
    if path.is_file() {
        out.extend(photo_or_song(path, None));
        if out.is_empty() {
            out = program(path);
        }
    }
    Some(out).filter(|f| !f.is_empty())
}

/// A photo's or a song's facts for a file inside an archive, from its bytes, which are asked for
/// (and so unpacked) only for a file of those endings.
pub fn inside(path: &Path, bytes: impl FnOnce() -> Option<std::sync::Arc<Vec<u8>>>) -> Vec<(String, String)> {
    let ext = ending(path);
    if PHOTOS.contains(&ext.as_str()) || SONGS.contains(&ext.as_str()) {
        return bytes().map(|b| photo_or_song(path, Some(&b))).unwrap_or_default();
    }
    vec![]
}

const PHOTOS: &[&str] = &["jpg", "jpeg", "tif", "tiff", "heic", "heif", "png", "webp", "avif", "dng"];
const SONGS: &[&str] = &["mp3", "flac", "ogg", "opus", "m4a", "aac", "wav", "aiff", "wv", "ape"];

fn ending(path: &Path) -> String {
    path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default()
}

/// No facts of a file whose damage makes a reader panic: these run in the terminal app too, for
/// an open preview on the screen's thread.
fn photo_or_song(path: &Path, bytes: Option<&[u8]>) -> Vec<(String, String)> {
    crate::unpanicked(|| photo_or_song_in(path, bytes)).unwrap_or_default()
}

fn photo_or_song_in(path: &Path, bytes: Option<&[u8]>) -> Vec<(String, String)> {
    let ext = ending(path);
    match ext.as_str() {
        #[cfg(feature = "media")]
        e if PHOTOS.contains(&e) => exif_facts(path, bytes),
        #[cfg(feature = "media")]
        e if SONGS.contains(&e) => audio_facts(path, bytes),
        _ => {
            let _ = bytes;
            vec![]
        }
    }
}

/// The facts of the kinds named by their ending or content, photos, songs and programs aside.
fn by_kind(path: &Path) -> Option<Vec<(String, String)>> {
    // A model; a Core ML package is a folder.
    #[cfg(feature = "neural_networks")]
    if crate::neural::named(path) {
        return crate::neural::read(path).map(|m| crate::neural::facts(&m));
    }
    // A part of an archive split into parts: by its name, nothing read (inside an archive too).
    if let Some(line) = part(&path.file_name()?.to_string_lossy()) {
        return Some(vec![line]);
    }
    if !path.is_file() {
        return None;
    }
    if crate::pictures::named(path) {
        return crate::pictures::facts(path);
    }
    if crate::music::named(path) {
        return crate::music::read(path).map(|m| crate::music::facts(&m));
    }
    if crate::archive::is_image(path) {
        return crate::container_image::facts(path);
    }
    if crate::archive::is_archive(path) {
        return games(path).map(|g| vec![g]);
    }
    if let Some(f) = crate::local_models::facts(path) {
        return Some(f);
    }
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or_default().to_ascii_lowercase();
    match ext.as_str() {
        "mbox" => {
            // Counted, not listed: no message is read.
            let (n, more) = crate::extract::mail::count(path).ok()?;
            let n = if more { format!("{n}+") } else { n.to_string() };
            Some(vec![(t!("facts.messages"), n)])
        }
        "cbz" => Some(vec![(t!("facts.pages"), crate::archive::pages(path).ok()?.len().to_string())]),
        "dbf" => {
            let (_, tb) = crate::dbf::open(path)?;
            Some(vec![
                (t!("facts.format"), "dBase".into()),
                (t!("preview.db_rows"), tb.records.to_string()),
                (t!("facts.fields"), tb.fields.len().to_string()),
                (t!("facts.code_page"), tb.code_page.to_string()),
                (t!("facts.updated"), tb.updated.clone()),
            ])
        }
        _ => None,
    }
}

/// The most bytes of a photo read for its EXIF.
#[cfg(feature = "media")]
const EXIF_MOST: u64 = 64 * 1024 * 1024;

#[cfg(feature = "media")]
fn exif_facts(path: &Path, bytes: Option<&[u8]>) -> Vec<(String, String)> {
    use exif::{In, Tag};
    use std::io::Seek;
    let ex = match bytes {
        Some(bytes) => exif::Reader::new().read_from_container(&mut std::io::Cursor::new(bytes)),
        None => {
            // A plain file only: a FIFO named `x.jpg` would park this thread for ever (#1817).
            let Ok(mut f) = crate::fs::open_regular(path) else { return vec![] };
            // A TIFF or DNG is read whole by the reader: of a huge one, only its start. The other
            // kinds are read as far as their EXIF.
            let mut head = vec![];
            if f.by_ref().take(4).read_to_end(&mut head).is_err() || f.rewind().is_err() {
                return vec![];
            }
            if matches!(&head[..], b"II*\0" | b"MM\0*") && f.metadata().is_ok_and(|m| m.len() > EXIF_MOST) {
                head.clear();
                if f.take(EXIF_MOST).read_to_end(&mut head).is_err() {
                    return vec![];
                }
                exif::Reader::new().read_from_container(&mut std::io::Cursor::new(&head[..]))
            } else {
                exif::Reader::new().read_from_container(&mut std::io::BufReader::new(f))
            }
        }
    };
    let Ok(ex) = ex else { return vec![] };
    let get = |t: Tag| ex.get_field(t, In::PRIMARY).map(|f| f.display_value().with_unit(&ex).to_string().trim_matches('"').to_string());
    let mut out: Vec<(String, String)> = [
        (t!("facts.camera"), [get(Tag::Make), get(Tag::Model)].into_iter().flatten().collect::<Vec<_>>().join(" ")),
        (t!("facts.lens"), get(Tag::LensModel).unwrap_or_default()),
        (t!("facts.taken"), get(Tag::DateTimeOriginal).unwrap_or_default()),
        (t!("facts.exposure"), get(Tag::ExposureTime).unwrap_or_default()),
        (t!("facts.aperture"), get(Tag::FNumber).unwrap_or_default()),
        (t!("facts.iso"), get(Tag::PhotographicSensitivity).unwrap_or_default()),
        (t!("facts.focal_length"), get(Tag::FocalLength).unwrap_or_default()),
    ]
    .into_iter()
    .filter(|(_, v)| !v.is_empty())
        .collect();
    // GPS as decimal degrees, which maps and search boxes accept.
    let deg = |t: Tag, r: Tag| {
        let v = ex.get_field(t, In::PRIMARY)?;
        let exif::Value::Rational(ref p) = v.value else { return None };
        let d = p.first()?.to_f64() + p.get(1)?.to_f64() / 60.0 + p.get(2)?.to_f64() / 3600.0;
        let neg = ex.get_field(r, In::PRIMARY).is_some_and(|f| matches!(f.display_value().to_string().as_str(), "S" | "W"));
        Some(if neg { -d } else { d })
    };
    if let (Some(lat), Some(lon)) = (deg(Tag::GPSLatitude, Tag::GPSLatitudeRef), deg(Tag::GPSLongitude, Tag::GPSLongitudeRef)) {
        out.push((t!("facts.location"), format!("{lat:.5}, {lon:.5}")));
    }
    out
}

#[cfg(feature = "media")]
fn audio_facts(path: &Path, bytes: Option<&[u8]>) -> Vec<(String, String)> {
    use lofty::prelude::*;
    let file = match bytes {
        Some(bytes) => lofty::probe::Probe::new(std::io::Cursor::new(bytes)).guess_file_type().ok().and_then(|p| p.read().ok()),
        // A plain file only: a FIFO named `x.mp3` would park this thread for ever (#1817).
        // The type by its ending first, as `read_from_path` takes it, then by its bytes.
        None => crate::fs::open_regular(path).ok().and_then(|f| {
            let r = std::io::BufReader::new(f);
            let probe = match lofty::file::FileType::from_path(path) {
                Some(t) => lofty::probe::Probe::with_file_type(r, t),
                None => lofty::probe::Probe::new(r),
            };
            probe.guess_file_type().ok()?.read().ok()
        }),
    };
    let Some(file) = file else { return vec![] };
    let mut out = vec![];
    if let Some(tag) = file.primary_tag().or_else(|| file.first_tag()) {
        let mut add = |k: &str, v: Option<String>| {
            if let Some(v) = v.filter(|v| !v.trim().is_empty()) {
                out.push((t!(k), v));
            }
        };
        add("facts.title", tag.title().map(|s| s.to_string()));
        add("facts.artist", tag.artist().map(|s| s.to_string()));
        add("facts.album", tag.album().map(|s| s.to_string()));
        add("facts.year", tag.date().map(|d| d.year.to_string()));
        add("facts.track", tag.track().map(|n| n.to_string()));
        add("facts.genre", tag.genre().map(|s| s.to_string()));
    }
    let p = file.properties();
    let secs = p.duration().as_secs();
    out.push((t!("facts.length"), format!("{}:{:02}", secs / 60, secs % 60)));
    if let Some(b) = p.audio_bitrate() {
        out.push((t!("facts.bitrate"), format!("{b} kbps")));
    }
    if let (Some(r), Some(c)) = (p.sample_rate(), p.channels()) {
        let channels = match c {
            1 => t!("facts.mono"),
            2 => t!("facts.stereo"),
            _ => crate::tn!("facts.channels", c),
        };
        out.push((t!("facts.format"), t!("facts.sample_format", "rate" => format!("{:.1}", r as f64 / 1000.0), "channels" => channels)));
    }
    out
}

/// ELF, PE and Mach-O headers: which platform and CPU a binary is for, and what kind it is.
fn program(path: &Path) -> Vec<(String, String)> {
    let mut h = [0u8; 4096];
    // A plain file only: a FIFO would park this thread for ever (#1817).
    let n = crate::fs::open_regular(path).and_then(|mut f| f.read(&mut h)).unwrap_or(0);
    binary_kind(&h[..n]).map(|(fmt, cpu, kind)| vec![(t!("facts.executable"), format!("{fmt}, {cpu}")), (t!("facts.kind"), kind)]).unwrap_or_default()
}

fn binary_kind(h: &[u8]) -> Option<(String, String, String)> {
    let u16le = |o: usize| Some(u16::from_le_bytes(h.get(o..o + 2)?.try_into().ok()?));
    let u32le = |o: usize| Some(u32::from_le_bytes(h.get(o..o + 4)?.try_into().ok()?));
    if h.starts_with(b"\x7fELF") {
        let bits = if h.get(4) == Some(&2) { 64 } else { 32 };
        let (t, m) = if h.get(5) == Some(&1) {
            (u16le(16)?, u16le(18)?)
        } else {
            (u16::from_be_bytes(h.get(16..18)?.try_into().ok()?), u16::from_be_bytes(h.get(18..20)?.try_into().ok()?))
        };
        let cpu = match m {
            3 => "x86",
            62 => "x86-64",
            40 => "ARM",
            183 => "ARM64",
            243 => "RISC-V",
            8 => "MIPS",
            21 => "PowerPC 64",
            _ => "",
        };
        let kind = match t {
            1 => "object",
            2 => "program",
            3 => "program_or_shared",
            4 => "core_dump",
            _ => "other",
        };
        return Some((t!("facts.elf", "bits" => bits), cpu_name(cpu), kind_name(kind)));
    }
    if h.starts_with(b"MZ") {
        let pe = u32le(0x3c)? as usize;
        if h.get(pe..pe + 4)? != b"PE\0\0" {
            return Some((t!("facts.dos"), "x86".into(), kind_name("program")));
        }
        let cpu = match u16le(pe + 4)? {
            0x8664 => "x86-64",
            0x14c => "x86",
            0xaa64 => "ARM64",
            0x1c4 => "ARM",
            _ => "",
        };
        let dll = u16le(pe + 22)? & 0x2000 != 0;
        let gui = u16le(pe + 24 + 68)? == 2;
        let kind = if dll { "dll" } else if gui { "windowed" } else { "console" };
        return Some((t!("facts.windows_pe"), cpu_name(cpu), kind_name(kind)));
    }
    let magic = u32le(0)?;
    if magic == 0xfeedfacf || magic == 0xfeedface {
        let cpu = match u32le(4)? {
            0x0100_0007 => "x86-64",
            0x0100_000c => "ARM64",
            7 => "x86",
            _ => "",
        };
        let kind = match u32le(12)? {
            2 => "program",
            6 => "dylib",
            8 => "bundle",
            1 => "object",
            _ => "other",
        };
        return Some((t!("facts.macho"), cpu_name(cpu), kind_name(kind)));
    }
    // Universal ("fat") binaries are big-endian and list one slice per CPU.
    if h.starts_with(&[0xca, 0xfe, 0xba, 0xbe]) {
        let n = u32::from_be_bytes(h.get(4..8)?.try_into().ok()?);
        if n > 0 && n < 10 {
            let cpus: Vec<String> = (0..n as usize)
                .filter_map(|i| {
                    let o = 8 + i * 20;
                    Some(match u32::from_be_bytes(h.get(o..o + 4)?.try_into().ok()?) {
                        0x0100_0007 => "x86-64",
                        0x0100_000c => "ARM64",
                        _ => "",
                    })
                    .map(cpu_name)
                })
                .collect();
            return Some((t!("facts.macos_universal"), cpus.join(" + "), kind_name("program_or_library")));
        }
    }
    None
}

/// A CPU name as shown; empty means one Coxswain does not name.
fn cpu_name(cpu: &str) -> String {
    if cpu.is_empty() { t!("facts.other_cpu") } else { cpu.to_string() }
}

/// The text for a binary kind code: `facts.bin.<code>`.
fn kind_name(code: &str) -> String {
    t!(&format!("facts.bin.{code}"))
}

#[cfg(test)]
mod program_tests {
    use super::*;

    #[test]
    fn binary_kinds_from_headers() {
        let mut elf = vec![0u8; 64];
        elf[..4].copy_from_slice(b"\x7fELF");
        elf[4] = 2;
        elf[5] = 1;
        elf[16] = 3;
        elf[18] = 62;
        assert_eq!(binary_kind(&elf).unwrap(), (t!("facts.elf", "bits" => 64), "x86-64".into(), t!("facts.bin.program_or_shared")));

        let mut pe = vec![0u8; 512];
        pe[..2].copy_from_slice(b"MZ");
        pe[0x3c] = 0x80;
        pe[0x80..0x84].copy_from_slice(b"PE\0\0");
        pe[0x84..0x86].copy_from_slice(&0xaa64u16.to_le_bytes());
        pe[0x80 + 24 + 68] = 3;
        assert_eq!(binary_kind(&pe).unwrap().2, t!("facts.bin.console"));
        assert_eq!(binary_kind(&pe).unwrap().1, "ARM64");

        let mut macho = vec![0u8; 32];
        macho[..4].copy_from_slice(&0xfeedfacfu32.to_le_bytes());
        macho[4..8].copy_from_slice(&0x0100_000cu32.to_le_bytes());
        macho[12] = 2;
        assert_eq!(binary_kind(&macho).unwrap(), (t!("facts.macho"), "ARM64".into(), t!("facts.bin.program")));

        assert!(binary_kind(b"hello world").is_none());
        // This test binary itself is a real executable for the host.
        let me = std::env::current_exe().unwrap();
        assert!(of(&me).is_some());
    }
}

#[cfg(all(test, feature = "documents", feature = "old_formats"))]
mod tests {
    use super::*;

    #[test]
    fn facts_and_pages_of_old_files() {
        let d = crate::pictures::tests::folder("facts");
        let m = d.join("launch.mod");
        std::fs::write(&m, crate::music::tests::protracker_bytes()).unwrap();
        let f = of(&m).unwrap();
        assert!(f.iter().any(|(_, v)| v.starts_with("ProTracker")), "{f:?}");
        // Modula-2 source named .mod is no module: no facts, the viewer shows it.
        let src = d.join("Hello.mod");
        std::fs::write(&src, "MODULE Hello;\nEND Hello.\n").unwrap();
        assert!(of(&src).is_none());
        let dbf = d.join("fleet.dbf");
        std::fs::write(&dbf, crate::dbf::tests::table(&[(b"Ada", "1.00", "20261019", true)])).unwrap();
        assert_eq!(of(&dbf).unwrap()[1].1, "1");
        // A workbook: no text here, F3 shows its sheets as tables (`preview::tables`), its cells
        // in place where the sheet names none.
        let book = d.join("fuel.xlsx");
        crate::extract::tests::zip_file(&book, &[
            ("xl/workbook.xml", br#"<workbook><sheets><sheet name="Fuel" r:id="rId1"/></sheets></workbook>"#),
            ("xl/_rels/workbook.xml.rels", br#"<Relationships><Relationship Id="rId1" Type="x/worksheet" Target="worksheets/sheet1.xml"/></Relationships>"#),
            ("xl/worksheets/sheet1.xml", br#"<worksheet><sheetData><row><c t="inlineStr"><is><t>Tank</t></is></c><c><v>1840</v></c></row></sheetData></worksheet>"#),
        ]);
        let g = crate::extract::sheet::grid(&book).unwrap();
        assert_eq!((g.sheets[0].name.as_str(), &g.sheets[0].cells[..]), ("Fuel", &[(0, 0, "Tank".to_string()), (0, 1, "1840".to_string())][..]));
        assert!(of(&d.join("notes.txt")).is_none());
        std::fs::remove_dir_all(d).unwrap();
    }
}
