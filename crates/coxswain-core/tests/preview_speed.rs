//! The speed gate of the previews (`docs/plugins/interactive.md`, *The speed gate*;
//! `crates/coxswain-core/tests/README.md`): large files made here (three, then a CSV and a SQLite table of
//! 2 million rows each), each driven through open, scroll
//! and jump to the end, with the work counted, never timed. Today's previews set the baseline
//! below; a preview moved to the preview contract must count no more than it, on both counts, in
//! every scenario.
//!
//! Heavy (a 1.6 GB PGN and its 0.5 GB games table, a sparse 4 GiB zip; a minute or two), so it is ignored by `cargo test` and run in release
//! by its own CI step (`.github/workflows/preview-speed.yml`):
//!
//!     cargo test --release -p coxswain-core --test preview_speed -- --ignored --nocapture
//!
//! A test binary of one test: bytes read are this process's (`work::process_bytes_read`), so
//! nothing else may run in it.
#![cfg(all(feature = "games", feature = "documents", feature = "data"))]

use std::fmt::Write as _;
use std::io::{BufWriter, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use std::time::Instant;

use coxswain_core::preview::{Block, Event, Files, Host, Next, Offer, Session, Step, Want};
use coxswain_core::work::process_bytes_read;

/// Rows on one screen.
const SCREEN: usize = 50;
/// Screens (or pages) gone down in the scroll scenario.
const SCREENS: usize = 20;
/// What reading the process's count costs, and other reads that wobble by a few bytes (the
/// count's own digits): a measurement may pass its baseline by this much.
const SLACK: u64 = 4096;

/// The baseline: today's previews, counted by this test (`--nocapture` prints the table to paste
/// here when one is taken again). File, scenario, bytes read, items made, each counted from the
/// file's open to the scenario's end (so a preview may do its work later than the old one, not
/// more of it).
///
/// - zip: the panel's browse path (`archive::listing`), the desktop preview lists only 2,000
///   entries. Items: the central directory's entries decoded (all, the first time) and the rows
///   made.
/// - pdf: taken on today's only PDF code then, the search text reader (`extract::pdf::pages`), a
///   call for each scenario; the preview itself was the platform's viewer. The preview's pager
///   (#1354) is held to it, and to being flat: page 2,000 costs no more than page 1 plus the page
///   index made at open. Items: pages given (the baseline), pages read (the pager).
/// - solid-7z, tar-zst (#1353): a solid 7z and a `tar.zst` of `SMALL_FILES` files in nested
///   folders, the same browse path as the zip's, counted the same way.
/// - zip-preview, solid-7z-preview, tar-zst-preview: the archive preview (#1353,
///   `preview::archive`) over a copy of the same file (nothing kept from the old path's
///   reading), through the preview contract, counted on its own handle (`Files::work`): bytes
///   read, entries decoded (a tar's headers) and rows given. Held to the old path's counts.
/// - picture: the desktop app, against today's old-picture preview there: `pictures::png` at 2,048 pixels a
///   side (`old_picture`), which reads the whole file and decodes it once, and the facts under it
///   (`facts::of`). Items: pictures decoded (one). Nothing more is read to show another part, so
///   the end costs what the open does.
/// - pgn: the games table (`chess::Library`), which reads every game at open on its own thread.
///   Items: games read, rows made, games parsed. Taken before #862 (bragd-gamefiles), and taken
///   again after it. Taken again with #1350: the old lists also asked where the position index
///   stands once the table was read (with a build's estimate, a few thousand rows read), so the
///   scenario does too.
/// - pgn-preview: the games preview (#1350) over the same file, through the preview contract,
///   held to the games table's counts.
/// - csv: the terminal app's viewer (`logs::Lines`), which finds every line on its thread, then
///   reads a screen of lines at a time. Items: lines found and lines given. Its desktop preview
///   (SheetJS) read the whole file too, in the page.
/// - sqlite: today's table reader (`tables::sqlite`, gone with #1355), asked for as many rows as
///   each scenario shows: it counted every table, then read its first rows. Items: rows counted
///   and rows given.
/// - log: a 2,000,000-line log (about 120 MB), the terminal viewer's and the desktop log view's
///   old way (`logs::View`, read 50 rows at a time), taken before part J. Items: rows given.
/// - hex: a 1 GiB file of bytes, the old hex dump of both apps (its first 64 KB read and made
///   into 4,096 rows at open, nothing more to scroll to), taken before part J. Items: rows made.
#[rustfmt::skip]
const BASELINE: &[(&str, &str, u64, u64)] = &[
    ("zip", "open", 15489405, 201205),
    ("zip", "scroll", 15489521, 251206),
    ("zip", "end", 15489637, 251206),
    ("zip-preview", "open", 15489405, 201205),
    ("zip-preview", "scroll", 15489521, 251206),
    ("zip-preview", "end", 15489637, 251206),
    ("solid-7z", "open", 65480, 13022),
    ("solid-7z", "scroll", 65601, 18023),
    ("solid-7z", "end", 65722, 18023),
    ("solid-7z-preview", "open", 65480, 13022),
    ("solid-7z-preview", "scroll", 65601, 18023),
    ("solid-7z-preview", "end", 65722, 18023),
    ("tar-zst", "open", 231683, 13022),
    ("tar-zst", "scroll", 231804, 18023),
    ("tar-zst", "end", 231925, 18023),
    ("tar-zst-preview", "open", 231683, 13022),
    ("tar-zst-preview", "scroll", 231804, 18023),
    ("tar-zst-preview", "end", 231925, 18023),
    ("pdf-flat-xref-table", "open", 710046, 1),
    ("pdf-flat-xref-table", "scroll", 1420092, 22),
    ("pdf-flat-xref-table", "end", 2130138, 2022),
    ("pdf-balanced-xref-table", "open", 738486, 1),
    ("pdf-balanced-xref-table", "scroll", 1476972, 22),
    ("pdf-balanced-xref-table", "end", 2215458, 2022),
    ("pdf-flat-xref-stream", "open", 644135, 1),
    ("pdf-flat-xref-stream", "scroll", 1288270, 22),
    ("pdf-flat-xref-stream", "end", 1932405, 2022),
    ("pdf-balanced-xref-stream", "open", 668084, 1),
    ("pdf-balanced-xref-stream", "scroll", 1336168, 22),
    ("pdf-balanced-xref-stream", "end", 2004252, 2022),
    ("pgn", "open", 1564323010, 10000050),
    ("pgn", "scroll", 1564439142, 10001050),
    ("pgn", "end", 1564445263, 10001101),
    ("pgn-preview", "open", 1564323010, 10000050),
    ("pgn-preview", "scroll", 1564439142, 10001050),
    ("pgn-preview", "end", 1564445263, 10001101),
    ("csv", "open", 82499949, 2000051),
    ("csv", "scroll", 82535971, 2001051),
    ("csv", "end", 82538163, 2001101),
    ("sqlite", "open", 84390155, 2000050),
    ("sqlite", "scroll", 168821273, 4001100),
    ("sqlite", "end", 337576744, 8001100),
    ("log", "open", 122698240, 50),
    ("log", "scroll", 122887251, 1050),
    ("log", "end", 122897402, 1100),
    ("hex", "open", 73851, 4096),
    ("hex", "scroll", 73851, 4096),
    ("hex", "end", 73851, 4096),
    ("picture", "open", 108013012, 1),
    ("picture", "end", 108013012, 1),
];

#[test]
#[ignore = "heavy: run in release by the preview speed CI step"]
fn previews_cost_no_more_than_their_baseline() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("preview-speed-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    // A home of its own: archive listings and the games table are kept in the cache.
    // SAFETY: the only test of this binary, before it starts a thread.
    unsafe {
        std::env::set_var("HOME", &dir);
        for (var, sub) in [("XDG_CONFIG_HOME", ".config"), ("XDG_CACHE_HOME", ".cache"), ("XDG_DATA_HOME", ".local/share")] {
            std::env::set_var(var, dir.join(sub));
        }
    }
    struct Gone(PathBuf);
    impl Drop for Gone {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let _gone = Gone(dir.clone());
    let mut got = vec![];
    zip(&dir, &mut got);
    small_archives(&dir, &mut got);
    pdf(&dir, &mut got);
    pgn(&dir, &mut got);
    tables(&dir, &mut got);
    log(&dir, &mut got);
    hex(&dir, &mut got);
    picture(&dir, &mut got);

    let mut table = String::from("const BASELINE: &[(&str, &str, u64, u64)] = &[\n");
    for (file, scenario, bytes, items) in &got {
        writeln!(table, "    ({file:?}, {scenario:?}, {bytes}, {items}),").unwrap();
    }
    println!("{table}];");
    let mut over = vec![];
    for (file, scenario, bytes, items) in &got {
        match BASELINE.iter().find(|b| b.0 == *file && b.1 == *scenario) {
            Some(&(_, _, b, i)) if *bytes <= b + SLACK && *items <= i => {}
            Some(&(_, _, b, i)) => over.push(format!("{file} {scenario}: {bytes} bytes, {items} items against {b}, {i}")),
            None => over.push(format!("{file} {scenario}: no baseline")),
        }
    }
    assert!(over.is_empty(), "more work than the baseline:\n{}", over.join("\n"));
}

/// Counts from `start` to now: bytes read by this process, and `items`.
struct Meter {
    start: u64,
    items: u64,
}

impl Meter {
    fn new() -> Self {
        Self { start: process_bytes_read().expect("the process's bytes read (Linux)"), items: 0 }
    }

    fn take(&self, file: &str, scenario: &str, got: &mut Vec<(String, String, u64, u64)>) {
        got.push((file.into(), scenario.into(), process_bytes_read().unwrap() - self.start, self.items));
    }
}

// ---- A 4 GB zip ----------------------------------------------------------------------------

/// Folders `f00`..`f99`, each with `g0`..`g9` of `SMALL` files, and `largest/` of `LARGEST`.
const SMALL: usize = 150;
const LARGEST: usize = 50_000;
const HUGE: u64 = 4 << 30;

/// 200,000 small stored files in nested folders (real bytes), after one stored 4 GiB file of
/// zeros left as a hole, so the file is sparse and every entry after it lies past 4 GiB: zip64
/// extra fields, a zip64 end record. Returns the entries' count.
fn write_zip(path: &Path) -> usize {
    struct Entry {
        name: String,
        crc: u32,
        size: u64,
        at: u64,
    }
    let mut f = BufWriter::new(std::fs::File::create(path).unwrap());
    let mut at = 0u64;
    let mut entries = vec![];
    let local = |f: &mut BufWriter<std::fs::File>, name: &str, crc: u32, size: u64| -> u64 {
        let big = size >= u32::MAX as u64;
        let mut h = vec![];
        h.extend(0x04034b50u32.to_le_bytes());
        h.extend((if big { 45u16 } else { 10 }).to_le_bytes());
        h.extend([0u8; 4]); // flags, method: stored
        h.extend([0u8, 0x60, 0x21, 0x5a]); // 12:00, 2025-01-01
        h.extend(crc.to_le_bytes());
        let s32 = if big { u32::MAX } else { size as u32 };
        h.extend(s32.to_le_bytes());
        h.extend(s32.to_le_bytes());
        h.extend((name.len() as u16).to_le_bytes());
        h.extend((if big { 20u16 } else { 0 }).to_le_bytes());
        h.extend(name.as_bytes());
        if big {
            h.extend(1u16.to_le_bytes());
            h.extend(16u16.to_le_bytes());
            h.extend(size.to_le_bytes());
            h.extend(size.to_le_bytes());
        }
        f.write_all(&h).unwrap();
        h.len() as u64
    };
    // The CRC-32 of 4 GiB of zeros: that of 1 MiB, combined with itself twelve times.
    let mut crc = crc32fast::Hasher::new();
    crc.update(&vec![0u8; 1 << 20]);
    for _ in 0..12 {
        let same = crc.clone();
        crc.combine(&same);
    }
    let crc = crc.finalize();
    let name = "huge.bin".to_string();
    at += local(&mut f, &name, crc, HUGE);
    entries.push(Entry { name, crc, size: HUGE, at: 0 });
    f.seek(SeekFrom::Current(HUGE as i64)).unwrap();
    at += HUGE;
    let mut add = |f: &mut BufWriter<std::fs::File>, name: String, body: &[u8]| {
        let crc = crc32fast::hash(body);
        let start = at;
        at += local(f, &name, crc, body.len() as u64);
        f.write_all(body).unwrap();
        at += body.len() as u64;
        entries.push(Entry { name, crc, size: body.len() as u64, at: start });
    };
    for i in 0..100 {
        add(&mut f, format!("f{i:02}/"), b"");
        for j in 0..10 {
            add(&mut f, format!("f{i:02}/g{j}/"), b"");
            for k in 0..SMALL {
                add(&mut f, format!("f{i:02}/g{j}/file{k:03}.txt"), format!("file {i} {j} {k}\n").as_bytes());
            }
        }
    }
    add(&mut f, "largest/".into(), b"");
    for k in 0..LARGEST {
        add(&mut f, format!("largest/file{k:05}.txt"), format!("largest {k}\n").as_bytes());
    }
    let central = at;
    for e in &entries {
        let mut extra = vec![];
        let big = e.size >= u32::MAX as u64;
        if big {
            extra.extend(e.size.to_le_bytes());
            extra.extend(e.size.to_le_bytes());
        }
        let far = e.at >= u32::MAX as u64;
        if far {
            extra.extend(e.at.to_le_bytes());
        }
        let mut h = vec![];
        h.extend(0x02014b50u32.to_le_bytes());
        h.extend((3u16 << 8 | 45).to_le_bytes());
        h.extend((if big || far { 45u16 } else { 10 }).to_le_bytes());
        h.extend([0u8; 4]);
        h.extend([0u8, 0x60, 0x21, 0x5a]);
        h.extend(e.crc.to_le_bytes());
        let s32 = if big { u32::MAX } else { e.size as u32 };
        h.extend(s32.to_le_bytes());
        h.extend(s32.to_le_bytes());
        h.extend((e.name.len() as u16).to_le_bytes());
        h.extend((if extra.is_empty() { 0 } else { extra.len() as u16 + 4 }).to_le_bytes());
        h.extend([0u8; 6]); // comment, disk, internal
        let mode: u32 = if e.name.ends_with('/') { 0o040755 } else { 0o100644 };
        h.extend((mode << 16).to_le_bytes());
        h.extend((if far { u32::MAX } else { e.at as u32 }).to_le_bytes());
        h.extend(e.name.as_bytes());
        if !extra.is_empty() {
            h.extend(1u16.to_le_bytes());
            h.extend((extra.len() as u16).to_le_bytes());
            h.extend(extra);
        }
        f.write_all(&h).unwrap();
        at += h.len() as u64;
    }
    let (n, size) = (entries.len() as u64, at - central);
    let end64 = at;
    let mut t = vec![];
    t.extend(0x06064b50u32.to_le_bytes());
    t.extend(44u64.to_le_bytes());
    t.extend((3u16 << 8 | 45).to_le_bytes());
    t.extend(45u16.to_le_bytes());
    t.extend([0u8; 8]); // this disk, the directory's disk
    t.extend(n.to_le_bytes());
    t.extend(n.to_le_bytes());
    t.extend(size.to_le_bytes());
    t.extend(central.to_le_bytes());
    t.extend(0x07064b50u32.to_le_bytes());
    t.extend(0u32.to_le_bytes());
    t.extend(end64.to_le_bytes());
    t.extend(1u32.to_le_bytes());
    t.extend(0x06054b50u32.to_le_bytes());
    t.extend([0u8; 4]);
    t.extend([0xff; 4]); // entries: in the zip64 record
    t.extend((size as u32).to_le_bytes());
    t.extend(u32::MAX.to_le_bytes()); // the directory's place: in the zip64 record
    t.extend(0u16.to_le_bytes());
    f.write_all(&t).unwrap();
    f.into_inner().unwrap().sync_all().unwrap();
    entries.len()
}

fn zip(dir: &Path, got: &mut Vec<(String, String, u64, u64)>) {
    let path = dir.join("four-gb.zip");
    let entries = write_zip(&path);
    let meta = std::fs::metadata(&path).unwrap();
    assert!(meta.len() > HUGE);
    #[cfg(unix)]
    println!("zip: {} entries, {} MB on disk of {} MB", entries, std::os::unix::fs::MetadataExt::blocks(&meta) / 2048, meta.len() >> 20);
    let mut m = Meter::new();
    // Open: the root's listing, its first screen.
    let (root, _) = coxswain_core::archive::listing(&path, "").unwrap();
    let names: Vec<&str> = root.iter().take(SCREEN).map(|e| e.name.as_str()).collect();
    assert_eq!(names[..3], ["..", "f00", "f01"]);
    assert!(root.iter().any(|e| e.name == "huge.bin" && e.size == HUGE), "the zip64 entry's size");
    // The whole directory is read the first time (`zip_dir`), and kept.
    m.items += entries as u64 + root.len() as u64;
    m.take("zip", "open", got);
    // Scroll: into the largest folder, 20 screens down.
    let (largest, _) = coxswain_core::archive::listing(&path, "largest").unwrap();
    assert_eq!(largest.len(), LARGEST + 1);
    m.items += largest.len() as u64;
    let shown: Vec<&str> = largest[SCREEN * SCREENS..SCREEN * (SCREENS + 1)].iter().map(|e| e.name.as_str()).collect();
    assert_eq!(shown[1], format!("file{:05}.txt", SCREEN * SCREENS));
    m.take("zip", "scroll", got);
    // Jump to the end: the last screen, from the listing made.
    assert_eq!(largest[largest.len() - 1].name, format!("file{:05}.txt", LARGEST - 1));
    m.take("zip", "end", got);
    // The preview over the same zip, read anew.
    let again = dir.join("four-gb-preview.zip");
    std::fs::rename(&path, &again).unwrap();
    let largest = archive_preview(&again, "zip-preview", "largest", got);
    assert_eq!(largest, LARGEST as u64);
    // A tripwire beside the counts, for a cost they miss (a copy, the tree made at open): the
    // preview's three scenarios against the browse path's, both with the zip's list kept.
    coxswain_core::assert_costs_at_most(
        1.25,
        || {
            let (root, _) = coxswain_core::archive::listing(&again, "").unwrap();
            let (largest, _) = coxswain_core::archive::listing(&again, "largest").unwrap();
            assert!(root.len() > SCREEN && largest.len() > LARGEST);
        },
        || assert_eq!(archive_preview(&again, "zip-timed", "largest", &mut vec![]), LARGEST as u64),
    );
    std::fs::remove_file(&again).unwrap();
}

/// The archive preview (`preview::archive`) driven as an app drives it, through the preview
/// contract, with every count on its own handle: open (the first screen of the top), scroll
/// (the rest of the top to the folder `largest`, then 20 screens down it) and the last screen
/// of that folder. Its count of entries.
fn archive_preview(path: &Path, file: &str, largest: &str, got: &mut Vec<(String, String, u64, u64)>) -> u64 {
    use coxswain_core::preview::archive::Archive;
    use coxswain_core::preview::{Arena, Block, Files, Offer, Preview, Want};
    let files = Files::path(path);
    let take = |scenario: &str, got: &mut Vec<(String, String, u64, u64)>| got.push((file.into(), scenario.into(), files.work().bytes(), files.work().items()));
    let (mut a, _) = Archive::open(files.clone(), "archive", &Offer::terminal("en-GB", 80, 24), None).unwrap();
    let mut v = Arena::default();
    a.view(&mut v);
    let (tree, rev, roots) = v
        .blocks
        .iter()
        .find_map(|b| match &b.block {
            Block::Tree { roots, .. } => Some((b.id, b.revision, roots.get())),
            _ => None,
        })
        .expect("a tree");
    // Each node of a screen: its name, id and count of children.
    let screen = |a: &mut Archive, parent: Option<u64>, from: u64, n: u64| -> Vec<(String, u64, u64)> {
        a.fetch(tree, rev, Want::Children(parent, from..from + n)).unwrap();
        let mut c = Arena::default();
        a.chunk(&mut c);
        c.nodes.iter().map(|n| (c.str(&c.spans[n.label.start as usize].text).to_string(), n.id, n.children.get())).collect()
    };
    let first = screen(&mut a, None, 0, SCREEN as u64);
    assert!(first.len() == SCREEN.min(roots as usize), "{file}: a screen of the top");
    take("open", got);
    let rest = screen(&mut a, None, SCREEN as u64, roots.saturating_sub(SCREEN as u64));
    let &(_, id, count) = first.iter().chain(&rest).find(|n| n.0 == largest).expect("the largest folder");
    for s in 0..=SCREENS {
        let shown = screen(&mut a, Some(id), (s * SCREEN) as u64, SCREEN as u64);
        assert_eq!(shown[1].0, format!("file{:05}.txt", s * SCREEN + 1), "{file}");
    }
    take("scroll", got);
    let last = screen(&mut a, Some(id), count - SCREEN as u64, SCREEN as u64);
    assert_eq!(last[SCREEN - 1].0, format!("file{:05}.txt", count - 1), "{file}");
    take("end", got);
    count
}

// ---- A solid 7z and a tar.zst --------------------------------------------------------------

/// Folders `d00`..`d19` of `SMALL_EACH` files, and `largest/` of `SMALL_LARGEST`.
const SMALL_EACH: usize = 400;
const SMALL_LARGEST: usize = 5_000;
const SMALL_FILES: usize = 20 * SMALL_EACH + SMALL_LARGEST;

/// Every file of the small archives: its name and bytes.
fn small_files() -> impl Iterator<Item = (String, Vec<u8>)> {
    let nested = (0..20).flat_map(|d| (0..SMALL_EACH).map(move |k| (format!("d{d:02}/g{}/n{k:04}.txt", k % 4), format!("{d} {k}\n").into_bytes())));
    nested.chain((0..SMALL_LARGEST).map(|k| (format!("largest/file{k:05}.txt"), format!("largest {k}\n").into_bytes())))
}

/// A solid 7z (one stream for every file, as 7-Zip makes them) and a `tar.zst`, each listed by
/// the panel's browse path, then previewed on a copy.
fn small_archives(dir: &Path, got: &mut Vec<(String, String, u64, u64)>) {
    let seven = dir.join("solid.7z");
    let mut w = sevenz_rust2::ArchiveWriter::create(&seven).unwrap();
    let (entries, readers): (Vec<_>, Vec<_>) = small_files()
        .map(|(name, bytes)| {
            let mut e = sevenz_rust2::ArchiveEntry::new_file(&name);
            e.size = bytes.len() as u64;
            (e, sevenz_rust2::SourceReader::new(std::io::Cursor::new(bytes)))
        })
        .unzip();
    w.push_archive_entries(entries, readers).unwrap();
    w.finish().unwrap();
    let zst = dir.join("small.tar.zst");
    let mut plain = tar::Builder::new(vec![]);
    for (name, bytes) in small_files() {
        let mut h = tar::Header::new_gnu();
        h.set_size(bytes.len() as u64);
        h.set_mode(0o644);
        plain.append_data(&mut h, name, bytes.as_slice()).unwrap();
    }
    let plain = plain.into_inner().unwrap();
    let mut packed = vec![];
    ruzstd::encoding::compress(plain.as_slice(), &mut packed, ruzstd::encoding::CompressionLevel::Fastest);
    std::fs::write(&zst, packed).unwrap();
    for (path, file) in [(seven, "solid-7z"), (zst, "tar-zst")] {
        let mut m = Meter::new();
        let (root, _) = coxswain_core::archive::listing(&path, "").unwrap();
        assert_eq!(root.iter().map(|e| e.name.as_str()).take(3).collect::<Vec<_>>(), ["..", "d00", "d01"], "{file}");
        let entries = coxswain_core::archive::list(&path, usize::MAX).unwrap().0.len();
        assert_eq!(entries, SMALL_FILES, "{file}");
        m.items += entries as u64 + root.len() as u64;
        m.take(file, "open", got);
        let (largest, _) = coxswain_core::archive::listing(&path, "largest").unwrap();
        assert_eq!(largest.len(), SMALL_LARGEST + 1, "{file}");
        m.items += largest.len() as u64;
        m.take(file, "scroll", got);
        assert_eq!(largest[largest.len() - 1].name, format!("file{:05}.txt", SMALL_LARGEST - 1));
        m.take(file, "end", got);
        let again = dir.join(format!("preview-{}", path.file_name().unwrap().to_string_lossy()));
        std::fs::rename(&path, &again).unwrap();
        assert_eq!(archive_preview(&again, &format!("{file}-preview"), "largest", got), SMALL_LARGEST as u64);
        std::fs::remove_file(&again).unwrap();
    }
}

// ---- A 2,000-page PDF ----------------------------------------------------------------------

const PAGES: usize = 2000;

/// A PDF of `PAGES` pages, each a few lines naming its number: a flat page tree (one `/Kids` of
/// 2,000) or a balanced one (ten to a node), with a classic cross-reference table, or with a
/// cross-reference stream and the dictionaries in object streams.
fn write_pdf(path: &Path, balanced: bool, streams: bool) {
    // Objects by number from 1: (dictionary or stream text, may go in an object stream).
    let mut objs: Vec<(Vec<u8>, bool)> = vec![];
    let new = |objs: &mut Vec<(Vec<u8>, bool)>| {
        objs.push((vec![], false));
        objs.len()
    };
    let catalog = new(&mut objs);
    let font = new(&mut objs);
    let root = new(&mut objs);
    let mut pages = vec![];
    for n in 1..=PAGES {
        let page = new(&mut objs);
        let content = new(&mut objs);
        let text = format!(
            "BT /F1 12 Tf 72 720 Td (Page {n} of {PAGES}) Tj 0 -16 Td (The second line of page {n}.) Tj 0 -16 Td (Its third line.) Tj ET"
        );
        objs[content - 1] = (format!("<< /Length {} >>\nstream\n{text}\nendstream", text.len()).into_bytes(), false);
        pages.push(page);
    }
    objs[catalog - 1] = (format!("<< /Type /Catalog /Pages {root} 0 R >>").into_bytes(), true);
    objs[font - 1] = (b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_vec(), true);
    // The tree: each node's kids, then each kid's parent.
    let mut parent = vec![root; PAGES];
    let mut level: Vec<(usize, usize)> = pages.iter().map(|&p| (p, 1)).collect();
    if balanced {
        while level.len() > 10 {
            let mut up = vec![];
            for kids in level.chunks(10) {
                let node = new(&mut objs);
                let count: usize = kids.iter().map(|k| k.1).sum();
                let refs: Vec<String> = kids.iter().map(|k| format!("{} 0 R", k.0)).collect();
                objs[node - 1] = (format!("<< /Type /Pages /Parent {{P}} /Kids [{}] /Count {count} >>", refs.join(" ")).into_bytes(), true);
                for k in kids {
                    if let Some(i) = pages.iter().position(|&p| p == k.0) {
                        parent[i] = node;
                    } else {
                        let o = &mut objs[k.0 - 1].0;
                        *o = String::from_utf8(o.clone()).unwrap().replace("{P}", &format!("{node} 0 R")).into_bytes();
                    }
                }
                up.push((node, count));
            }
            level = up;
        }
    }
    for (node, _) in &level {
        if !pages.contains(node) {
            let o = &mut objs[node - 1].0;
            *o = String::from_utf8(o.clone()).unwrap().replace("{P}", &format!("{root} 0 R")).into_bytes();
        }
    }
    let refs: Vec<String> = level.iter().map(|k| format!("{} 0 R", k.0)).collect();
    objs[root - 1] = (format!("<< /Type /Pages /Kids [{}] /Count {PAGES} >>", refs.join(" ")).into_bytes(), true);
    for (i, &page) in pages.iter().enumerate() {
        objs[page - 1] = (
            format!("<< /Type /Page /Parent {} 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 {font} 0 R >> >> /Contents {} 0 R >>", parent[i], page + 1)
                .into_bytes(),
            true,
        );
    }

    let mut out = b"%PDF-1.7\n%\xe2\xe3\xcf\xd3\n".to_vec();
    // Where each object is: (0, offset) in the file, (1, stream, index) in an object stream.
    let mut at: Vec<(u8, u64, u16)> = vec![(0, 0, 0); objs.len() + 1];
    let plain = |out: &mut Vec<u8>, at: &mut Vec<(u8, u64, u16)>, n: usize, body: &[u8]| {
        at[n] = (1, out.len() as u64, 0);
        out.extend(format!("{n} 0 obj\n").as_bytes());
        out.extend(body);
        out.extend(b"\nendobj\n");
    };
    if streams {
        let packed: Vec<usize> = (1..=objs.len()).filter(|&n| objs[n - 1].1).collect();
        for (n, (body, _)) in objs.iter().enumerate() {
            if !body.is_empty() && !objs[n].1 {
                plain(&mut out, &mut at, n + 1, body);
            }
        }
        let mut count = objs.len();
        for chunk in packed.chunks(100) {
            count += 1;
            let (mut head, mut data) = (String::new(), vec![]);
            for (i, &n) in chunk.iter().enumerate() {
                write!(head, "{n} {} ", data.len()).unwrap();
                data.extend(&objs[n - 1].0);
                data.push(b'\n');
                at[n] = (2, count as u64, i as u16);
            }
            let mut body = format!("<< /Type /ObjStm /N {} /First {} /Length {} >>\nstream\n", chunk.len(), head.len(), head.len() + data.len()).into_bytes();
            body.extend(head.as_bytes());
            body.extend(&data);
            body.extend(b"\nendstream");
            at.push((0, 0, 0));
            plain(&mut out, &mut at, count, &body);
        }
        let xref = count + 1;
        at.push((0, 0, 0));
        let start = out.len() as u64;
        at[xref] = (1, start, 0);
        let mut rows = vec![];
        for (n, &(kind, a, b)) in at.iter().enumerate() {
            let (kind, b) = if n == 0 { (0u8, 0xffffu16) } else { (kind, b) };
            rows.push(kind);
            rows.extend((a as u32).to_be_bytes());
            rows.extend(b.to_be_bytes());
        }
        let mut body = format!("<< /Type /XRef /Size {} /W [1 4 2] /Root {catalog} 0 R /Length {} >>\nstream\n", at.len(), rows.len()).into_bytes();
        body.extend(rows);
        body.extend(b"\nendstream");
        plain(&mut out, &mut at, xref, &body);
        out.extend(format!("startxref\n{start}\n%%EOF\n").as_bytes());
    } else {
        for (n, (body, _)) in objs.iter().enumerate() {
            plain(&mut out, &mut at, n + 1, body);
        }
        let start = out.len();
        out.extend(format!("xref\n0 {}\n0000000000 65535 f \n", objs.len() + 1).as_bytes());
        for &(_, a, _) in &at[1..] {
            out.extend(format!("{a:010} 00000 n \n").as_bytes());
        }
        out.extend(format!("trailer\n<< /Size {} /Root {catalog} 0 R >>\nstartxref\n{start}\n%%EOF\n", objs.len() + 1).as_bytes());
    }
    std::fs::write(path, out).unwrap();
}

fn pdf(dir: &Path, got: &mut Vec<(String, String, u64, u64)>) {
    for (balanced, streams) in [(false, false), (true, false), (false, true), (true, true)] {
        let name = format!("pdf-{}-{}", if balanced { "balanced" } else { "flat" }, if streams { "xref-stream" } else { "xref-table" });
        let path = dir.join(format!("{name}.pdf"));
        write_pdf(&path, balanced, streams);
        println!("{name}: {} KB", std::fs::metadata(&path).unwrap().len() >> 10);
        let mut m = Meter::new();
        // The PDF preview's pager, as the terminal app turns it: the file read and its page
        // index made at open, then each page read when it is shown.
        let files = Files::path(&path);
        let offer = Offer::terminal("en-GB", 120, SCREEN as u32);
        let mut host = Host::<Session>::open(files.clone(), "pdf", offer, Instant::now()).unwrap();
        let pager = host.view(|a| a.blocks.iter().find_map(|p| matches!(p.block, Block::Pager { .. }).then_some(p.id))).flatten().unwrap_or_else(|| panic!("{name}: no pager"));
        let shown = |host: &mut Host<Session>, n: usize| {
            let page = host.fetch(pager, 0, Want::Page(n as u64 - 1), Instant::now(), |a| a.blocks.first().map(|p| (p.id, p.revision))).unwrap().unwrap();
            let text = host.fetch(page.0, page.1, Want::Lines(0..SCREEN as u64), Instant::now(), |a| {
                a.lines.iter().map(|l| a.spans[l.start as usize..l.end as usize].iter().map(|s| a.str(&s.text)).collect::<String>()).collect::<Vec<_>>().join("\n")
            }).unwrap();
            assert!(text.contains(&format!("Page {n} of {PAGES}")), "{name} page {n}: {text:?}");
        };
        let items = || files.work().items();
        shown(&mut host, 1);
        m.items = items();
        m.take(&name, "open", got);
        let (open_bytes, open_items) = (got.last().unwrap().2, m.items);
        for n in 2..=1 + SCREENS {
            assert!(matches!(host.event(Event::Step(pager, Step::By(1)), Instant::now()), Ok(Next::View)));
            shown(&mut host, n);
        }
        m.items = items();
        m.take(&name, "scroll", got);
        let (scroll_bytes, scroll_items) = (got.last().unwrap().2, m.items);
        assert!(matches!(host.event(Event::Step(pager, Step::Last), Instant::now()), Ok(Next::View)));
        shown(&mut host, PAGES);
        m.items = items();
        m.take(&name, "end", got);
        // Flat: page 2,000 costs what page 1 does, the page index made at open aside.
        let (end_bytes, end_items) = (got.last().unwrap().2, m.items);
        assert!(end_items - scroll_items <= open_items && end_bytes - scroll_bytes <= SLACK, "{name}: page {PAGES} cost {} bytes, {} items; open {open_bytes}, {open_items}", end_bytes - scroll_bytes, end_items - scroll_items);
        std::fs::remove_file(&path).unwrap();
    }
}

// ---- A 10-million-game PGN -----------------------------------------------------------------

const GAMES: usize = 10_000_000;
const RESULTS: [&str; 4] = ["1-0", "0-1", "1/2-1/2", "*"];
const MOVES: [&str; 8] = ["e4 e5", "Nf3 Nc6", "Bb5 a6", "Ba4 Nf6", "O-O Be7", "Re1 b5", "Bb3 d6", "c3 O-O"];

/// The games of `tests/million_games.rs`, ten times as many and varied: numbered players, four
/// results, two to eight moves, and a comment holding a `[` in every seventh, so no reader can
/// take a shortcut.
fn write_pgn(path: &Path) {
    let mut f = BufWriter::with_capacity(1 << 20, std::fs::File::create(path).unwrap());
    let mut game = String::new();
    for i in 0..GAMES {
        game.clear();
        let result = RESULTS[i % 4];
        write!(
            game,
            "[Event \"Gate {}\"]\n[Date \"2026.{:02}.{:02}\"]\n[White \"Player {}\"]\n[Black \"Player {}\"]\n[Result \"{result}\"]\n\n",
            i % 101,
            i % 12 + 1,
            i % 28 + 1,
            i % 997,
            i % 991
        )
        .unwrap();
        for (m, moves) in MOVES.iter().take(2 + i % 7).enumerate() {
            write!(game, "{}. {moves} ", m + 1).unwrap();
            if m == 1 && i % 7 == 0 {
                game.push_str("{a comment\n[not a tag]} ");
            }
        }
        writeln!(game, "{result}\n").unwrap();
        f.write_all(game.as_bytes()).unwrap();
    }
    f.into_inner().unwrap().sync_all().unwrap();
}

fn pgn(dir: &Path, got: &mut Vec<(String, String, u64, u64)>) {
    let path = dir.join("ten-million.pgn");
    write_pgn(&path);
    println!("pgn: {GAMES} games, {} MB", std::fs::metadata(&path).unwrap().len() >> 20);
    let mut m = Meter::new();
    let lib = coxswain_core::chess::Library::open(&path).unwrap();
    // Today's table reads every game on its thread unasked: its open is counted once it is done,
    // so the count does not depend on when the first rows came.
    let limit = std::time::Instant::now() + coxswain_core::test_limit(std::time::Duration::from_secs(600));
    while !lib.progress().done {
        assert!(std::time::Instant::now() < limit, "the games table is not done");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let p = lib.progress();
    assert_eq!((p.games, p.capped, p.error.as_deref()), (GAMES, false, None));
    // Where the position index stands, with the estimate of a build, as both apps' lists asked
    // once the table was read (the state line, the Build button). At the whole game's depth, so
    // the preview below (30 moves) works its own estimate out, not this one kept in memory.
    let _ = coxswain_core::chess::positions::status(&lib, 0);
    m.items += p.games as u64;
    let rows = |m: &mut Meter, from: usize| {
        for i in from..from + SCREEN {
            let row = lib.row(i as u32).unwrap();
            assert_eq!(row.white, format!("Player {}", i % 997));
        }
        m.items += SCREEN as u64;
    };
    rows(&mut m, 0);
    m.take("pgn", "open", got);
    for s in 1..=SCREENS {
        rows(&mut m, s * SCREEN);
    }
    m.take("pgn", "scroll", got);
    rows(&mut m, GAMES - SCREEN);
    // The last game's board at its last move.
    let last = lib.game(GAMES as u32 - 1).unwrap();
    assert_eq!(last.main_line().len(), 2 * (2 + (GAMES - 1) % 7));
    m.items += 1;
    m.take("pgn", "end", got);
    drop(lib);
    // The same file through the games preview (#1350), its table made anew as at a first open.
    std::fs::remove_dir_all(dir.join(".cache/coxswain/chess/tables")).unwrap();
    pgn_preview(&path, got);
    std::fs::remove_file(&path).unwrap();
}

/// The games preview (`preview::games`) driven as an app drives it, through the preview
/// contract: open and tick until the table is listed, screens of rows fetched, the last game
/// picked and stepped to its last move. Items as the baseline counts them: games listed, rows
/// made, games parsed.
fn pgn_preview(path: &Path, got: &mut Vec<(String, String, u64, u64)>) {
    use coxswain_core::preview::games::Games;
    use coxswain_core::preview::{Arena, Block, Event, Files, Offer, Preview, Step, Target, Want};
    let mut m = Meter::new();
    let (mut g, _) = Games::open(Files::path(path), "chess", &Offer::terminal("en-GB", 80, 24), None).unwrap();
    // A block of the view now: its id and revision, and its count of rows or steps.
    fn placed(g: &Games, table: bool) -> (u32, u32, u64) {
        let mut a = Arena::default();
        g.view(&mut a);
        a.blocks
            .iter()
            .find_map(|b| match &b.block {
                Block::Table { rows, .. } if table => Some((b.id, b.revision, rows.get())),
                Block::Timeline { steps, .. } if !table => Some((b.id, b.revision, steps.get())),
                _ => None,
            })
            .expect("the block")
    }
    let limit = std::time::Instant::now() + coxswain_core::test_limit(std::time::Duration::from_secs(600));
    loop {
        g.event(Event::Tick).unwrap();
        let mut a = Arena::default();
        g.view(&mut a);
        if !a.head.busy {
            break;
        }
        assert!(std::time::Instant::now() < limit, "the games table is not done");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let (table, rev, count) = placed(&g, true);
    assert_eq!(count, GAMES as u64);
    m.items += count;
    let rows = |g: &mut Games, m: &mut Meter, from: usize| {
        g.fetch(table, rev, Want::Rows(from as u64..(from + SCREEN) as u64)).unwrap();
        let mut a = Arena::default();
        g.chunk(&mut a);
        assert_eq!(a.rows.len(), SCREEN);
        for (k, r) in a.rows.iter().enumerate() {
            let white = &a.lines[r.start as usize + 1];
            assert_eq!(a.str(&a.spans[white.start as usize].text), format!("Player {}", (from + k) % 997));
        }
        m.items += SCREEN as u64;
    };
    rows(&mut g, &mut m, 0);
    m.take("pgn-preview", "open", got);
    for s in 1..=SCREENS {
        rows(&mut g, &mut m, s * SCREEN);
    }
    m.take("pgn-preview", "scroll", got);
    rows(&mut g, &mut m, GAMES - SCREEN);
    g.event(Event::Pick(table, Target::Row(GAMES as u64 - 1))).unwrap();
    // The game is read on a thread of its own; a tick shows it.
    while g.work().games_parsed == 0 {
        g.event(Event::Tick).unwrap();
        assert!(std::time::Instant::now() < limit, "the game was never read");
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    let (moves, _, steps) = placed(&g, false);
    g.event(Event::Step(moves, Step::Last)).unwrap();
    assert_eq!(steps as usize, 2 * (2 + (GAMES - 1) % 7) + 1);
    m.items += g.work().games_parsed;
    m.take("pgn-preview", "end", got);
}

// ---- A large CSV and a large SQLite table --------------------------------------------------

const ROWS: usize = 2_000_000;

/// `ROWS` rows of five columns, with a quoted field holding the separator in every ninth.
fn write_csv(path: &Path) {
    let mut f = BufWriter::with_capacity(1 << 20, std::fs::File::create(path).unwrap());
    writeln!(f, "id,name,city,amount,note").unwrap();
    for i in 0..ROWS {
        let note = if i % 9 == 0 { "\"a, b\"" } else { "plain" };
        writeln!(f, "{i},Person {},City {},{}.{:02},{note}", i % 997, i % 101, i % 100_000, i % 100).unwrap();
    }
}

/// The same rows in one table of a SQLite database, with an integer key.
fn write_sqlite(path: &Path) {
    let db = rusqlite::Connection::open(path).unwrap();
    db.execute_batch("PRAGMA journal_mode = OFF; CREATE TABLE people(id INTEGER PRIMARY KEY, name TEXT, city TEXT, amount REAL, note TEXT);").unwrap();
    let tx = db.unchecked_transaction().unwrap();
    {
        let mut q = tx.prepare("INSERT INTO people VALUES (?1, ?2, ?3, ?4, ?5)").unwrap();
        for i in 0..ROWS {
            q.execute(rusqlite::params![i as i64, format!("Person {}", i % 997), format!("City {}", i % 101), (i % 100_000) as f64 + 0.5, if i % 9 == 0 { "a, b" } else { "plain" }]).unwrap();
        }
    }
    tx.commit().unwrap();
}

/// The tables session (`preview::tables`) driven as the apps drive it: opened, ticked until its
/// count is exact, then a screen of rows fetched at a time. Items: rows counted and rows made.
fn tables(dir: &Path, got: &mut Vec<(String, String, u64, u64)>) {
    use coxswain_core::preview::{Block, Count, Event, Files, Host, Offer, Session, Want};
    let now = std::time::Instant::now;
    for (name, file, kind) in [("csv", "rows.csv", "sheet"), ("sqlite", "rows.db", "sqlite")] {
        let path = dir.join(file);
        if name == "csv" {
            write_csv(&path)
        } else {
            write_sqlite(&path)
        }
        println!("{name}: {ROWS} rows, {} MB", std::fs::metadata(&path).unwrap().len() >> 20);
        let mut m = Meter::new();
        let mut host = Host::<Session>::open(Files::path(&path), kind, Offer::terminal("en-GB", 120, 50), now()).unwrap();
        assert!(matches!(host.session(), Some(Session::Tables(_))), "{name}: the tables session");
        let table = |host: &mut Host<Session>| {
            host.view(|a| a.blocks.iter().find_map(|b| if let Block::Table { rows, .. } = b.block { Some((b.id, b.revision, rows)) } else { None }).unwrap()).unwrap()
        };
        let limit = now() + coxswain_core::test_limit(std::time::Duration::from_secs(600));
        let (id, rev) = loop {
            host.event(Event::Tick, now()).unwrap();
            match table(&mut host) {
                (id, rev, Count::Exact(n)) => {
                    assert_eq!(n, ROWS as u64, "{name}");
                    break (id, rev);
                }
                _ => assert!(now() < limit, "{name}: the count is not done"),
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        };
        let screen = |host: &mut Host<Session>, m: &mut Meter, a: usize| {
            let first = host.fetch(id, rev, Want::Rows(a as u64..(a + SCREEN) as u64), now(), |c| {
                assert_eq!(c.rows.len(), SCREEN, "{name}");
                c.str(&c.spans[c.lines[c.rows[0].start as usize].start as usize].text).to_string()
            });
            assert_eq!(first.unwrap(), a.to_string(), "{name}: row {a}");
            m.items = host.files().work().items();
        };
        screen(&mut host, &mut m, 0);
        m.take(name, "open", got);
        for s in 1..=SCREENS {
            screen(&mut host, &mut m, s * SCREEN);
        }
        m.take(name, "scroll", got);
        screen(&mut host, &mut m, ROWS - SCREEN);
        m.take(name, "end", got);
        drop(host);
        std::fs::remove_file(&path).unwrap();
    }
}

// ---- A large log and a large binary file (part J, `preview::text`) -------------------------

/// Lines of the log: about 150 MB, past `logs::FOLD_AT_OPEN`, so it opens unfolded.
const LOG_LINES: usize = 2_000_000;
/// The binary file: 1 GiB, a hole after its first bytes.
const BINARY: u64 = 1 << 30;

fn write_log(path: &Path) {
    let mut f = BufWriter::new(std::fs::File::create(path).unwrap());
    for i in 0..LOG_LINES {
        let level = match i % 97 {
            0 => "ERROR",
            1..=4 => "WARN",
            _ => "INFO",
        };
        writeln!(f, "2026-12-13 10:{:02}:{:02}.{:03} {level} request {i} served in {} ms", i / 60_000 % 60, i / 1000 % 60, i % 1000, i % 977).unwrap();
    }
    f.into_inner().unwrap().sync_all().unwrap();
}

/// Ticks the session until its text block's count is exact: the lines all found.
fn counted(h: &mut coxswain_core::preview::Host<coxswain_core::preview::Session>) -> u64 {
    use coxswain_core::preview::{Block, Count, Event};
    let limit = std::time::Instant::now() + coxswain_core::test_limit(std::time::Duration::from_secs(120));
    loop {
        let _ = h.event(Event::Tick, std::time::Instant::now());
        let n = h.view(|a| a.blocks.iter().find_map(|b| match b.block {
            Block::Text { lines: Count::Exact(n), .. } => Some(n),
            _ => None,
        }));
        if let Some(Some(n)) = n {
            return n;
        }
        assert!(std::time::Instant::now() < limit, "the lines were never all found");
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

/// The text preview of a 150 MB log, through the contract as both apps drive it: the first
/// screen (then every line found, so the count is the same whenever it is taken), 20 screens
/// down, the last screen. Items: rows given. The baseline is the terminal viewer's and the
/// desktop log view's old way, `logs::View` read by rows (taken on the code before part J).
fn log(dir: &Path, got: &mut Vec<(String, String, u64, u64)>) {
    use coxswain_core::preview::{Files, Host, Offer, Session, Want, text::TEXT};
    let path = dir.join("big.log");
    write_log(&path);
    let m = Meter::new();
    let files = Files::path(&path);
    let mut h = Host::<Session>::open(files.clone(), "log", Offer::terminal("en-GB", 120, SCREEN as u32), std::time::Instant::now()).unwrap();
    assert!(matches!(h.session(), Some(Session::Text(_))));
    let screen = |h: &mut Host<Session>, a: u64| {
        let rev = h.view(|v| v.blocks.iter().find(|b| b.id == TEXT).unwrap().revision).unwrap();
        let n = h.fetch(TEXT, rev, Want::Lines(a..a + SCREEN as u64), std::time::Instant::now(), |v| v.lines.len()).unwrap();
        assert_eq!(n, SCREEN);
    };
    screen(&mut h, 0);
    let n = counted(&mut h);
    assert_eq!(n, LOG_LINES as u64);
    let take = |name: &str, got: &mut Vec<(String, String, u64, u64)>| got.push(("log".into(), name.into(), process_bytes_read().unwrap() - m.start, files.work().items()));
    take("open", got);
    for k in 1..=SCREENS {
        screen(&mut h, (k * SCREEN) as u64);
    }
    take("scroll", got);
    screen(&mut h, n - SCREEN as u64);
    take("end", got);
    drop(h);
    std::fs::remove_file(&path).unwrap();
}

/// A 1 GiB file of bytes: the text preview gives a `bytes` block of the whole file, and each
/// app reads the rows on screen by range (16 bytes a row), as this does. The baseline is the old
/// hex dump of both apps: its first 64 KB, read and made into 4,096 rows at open, no further.
fn hex(dir: &Path, got: &mut Vec<(String, String, u64, u64)>) {
    use coxswain_core::preview::{Block, Files, Host, Offer, Session};
    use std::io::Read;
    let path = dir.join("big.bin");
    {
        let mut f = std::fs::File::create(&path).unwrap();
        f.write_all(b"\x7fELF\0\x02\x01").unwrap();
        f.set_len(BINARY).unwrap();
    }
    let mut m = Meter::new();
    let files = Files::path(&path);
    let mut h = Host::<Session>::open(files.clone(), "text", Offer::terminal("en-GB", 120, SCREEN as u32), std::time::Instant::now()).unwrap();
    let range = h.view(|a| match &a.blocks[0].block {
        Block::Bytes { range, .. } => range.clone(),
        b => panic!("{b:?}"),
    }).unwrap();
    assert_eq!(range, 0..BINARY, "the whole file");
    let rows = |m: &mut Meter, row: u64| {
        let mut r = files.open(0).unwrap();
        r.seek(SeekFrom::Start(row * 16)).unwrap();
        let mut buf = Vec::new();
        r.take(SCREEN as u64 * 16).read_to_end(&mut buf).unwrap();
        m.items += coxswain_core::view::hex(&buf, SCREEN).len() as u64;
    };
    rows(&mut m, 0);
    m.take("hex", "open", got);
    for k in 1..=SCREENS {
        rows(&mut m, (k * SCREEN) as u64);
    }
    m.take("hex", "scroll", got);
    rows(&mut m, BINARY / 16 - SCREEN as u64);
    m.take("hex", "end", got);
    drop(h);
    std::fs::remove_file(&path).unwrap();
}

// ---- A very large picture -------------------------------------------------------------------

/// A Netpbm picture of 6,000 × 6,000 pixels (36 megapixels, 108 MB): an old picture, which the
/// preview decodes once and gives as tiles.
const SIDE: u32 = 6000;
const HEADER: &[u8] = b"P6\n6000 6000\n255\n";
/// The file's size: what today's preview reads.
const PICTURE_BYTES: u64 = HEADER.len() as u64 + 3 * SIDE as u64 * SIDE as u64;

fn picture(dir: &Path, got: &mut Vec<(String, String, u64, u64)>) {
    use coxswain_core::preview::{Block, Files, Host, Offer, Session, Want};
    use std::time::Instant;
    let path = dir.join("huge.ppm");
    {
        let mut w = BufWriter::new(std::fs::File::create(&path).unwrap());
        w.write_all(HEADER).unwrap();
        let row: Vec<u8> = (0..SIDE).flat_map(|x| [(x % 251) as u8, (x / 31 % 256) as u8, 128]).collect();
        for _ in 0..SIDE {
            w.write_all(&row).unwrap();
        }
    }
    assert_eq!(std::fs::metadata(&path).unwrap().len(), PICTURE_BYTES);
    let m = Meter::new();
    let files = Files::path(&path);
    let mut host = Host::<Session>::open(files.clone(), "picture", Offer::desktop("en-GB", 1200, 800), Instant::now()).unwrap();
    assert!(matches!(host.session(), Some(Session::Media(_))));
    let (id, w, h) = host
        .view(|a| a.blocks.iter().find_map(|p| match p.block {
            Block::Picture { width, height, .. } => Some((p.id, width, height)),
            _ => None,
        }))
        .flatten()
        .expect("a picture block");
    assert_eq!((w, h), (2048, 2048), "made no larger than the old preview");
    // Every tile of the full level. The terminal app reads the same (its facts too, a header read,
    // within the slack); its old F3 read only the header, as it drew no picture.
    let tile = 512;
    for row in 0..h.div_ceil(tile) {
        for col in 0..w.div_ceil(tile) {
            host.fetch(id, 0, Want::Tile(0, col, row), Instant::now(), |_| ()).unwrap();
        }
    }
    let items = |m: &Meter| Meter { start: m.start, items: files.work().items() };
    items(&m).take("picture", "open", got);
    // The smallest levels, down to one tile, then the last tile of the full level again.
    for level in 1..=2 {
        host.fetch(id, 0, Want::Tile(level, 0, 0), Instant::now(), |_| ()).unwrap();
    }
    host.fetch(id, 0, Want::Tile(0, 3, 3), Instant::now(), |_| ()).unwrap();
    items(&m).take("picture", "end", got);
    drop(host);
    std::fs::remove_file(&path).unwrap();
}
