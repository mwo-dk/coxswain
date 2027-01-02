//! A Parquet file says itself how large its pages are and how much they hold (#1542). What a
//! crafted file says must not take the memory: each read here is measured by the bytes it
//! allocated at most at once, with this program's own allocator, each allocation counted as
//! glibc's allocator takes it: at least 32 bytes, with its header, rounded to 16.
#![cfg(feature = "data")]

use std::alloc::{GlobalAlloc, Layout, System};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

use bytes::Bytes;
use coxswain_core::preview::parquet_rows::{FOOTER, FOOTER_HOLDS, MOST, cells, footer_held, open};
use coxswain_core::t;
use parquet::basic::{Compression, Encoding};
use parquet::column::page::Page;
use parquet::column::writer::ColumnCloseResult;
use parquet::data_type::{ByteArray, ByteArrayType, Int32Type, Int64Type};
use parquet::file::metadata::ColumnChunkMetaData;
use parquet::file::properties::WriterProperties;
use parquet::file::reader::{FileReader, SerializedFileReader};
use parquet::file::writer::SerializedFileWriter;

struct Counted;
static NOW: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

/// What the allocator takes for `n` bytes.
fn taken(n: usize) -> usize {
    (n + 8).next_multiple_of(16).max(32)
}

fn grown(n: usize) {
    let n = taken(n);
    PEAK.fetch_max(NOW.fetch_add(n, Relaxed) + n, Relaxed);
}

fn shrunk(n: usize) {
    NOW.fetch_sub(taken(n), Relaxed);
}

// SAFETY: every call goes to the system's allocator as it came; only the sizes are counted.
unsafe impl GlobalAlloc for Counted {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        grown(l.size());
        unsafe { System.alloc(l) }
    }
    unsafe fn alloc_zeroed(&self, l: Layout) -> *mut u8 {
        grown(l.size());
        unsafe { System.alloc_zeroed(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        shrunk(l.size());
        unsafe { System.dealloc(p, l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        grown(n);
        shrunk(l.size());
        unsafe { System.realloc(p, l, n) }
    }
}

#[global_allocator]
static COUNTED: Counted = Counted;

const MB: usize = 1 << 20;

fn codecs() -> [Compression; 6] {
    [Compression::ZSTD(Default::default()), Compression::GZIP(Default::default()), Compression::BROTLI(Default::default()), Compression::SNAPPY, Compression::LZ4, Compression::LZ4_RAW]
}

fn varint(mut n: u64, out: &mut Vec<u8>) {
    while n >= 0x80 {
        out.push(n as u8 | 0x80);
        n >>= 7;
    }
    out.push(n as u8);
}

fn varint_of(n: u64) -> Vec<u8> {
    let mut out = vec![];
    varint(n, &mut out);
    out
}

/// A page with its header (Thrift's compact protocol): what it says it unpacks to and holds is
/// up to the caller.
fn page(dictionary: bool, unpacked: i32, body: &[u8], values: i32, encoding: u8) -> Vec<u8> {
    let mut p = vec![];
    for (head, n) in [(0x15, if dictionary { 2 } else { 0 }), (0x15, unpacked as u64), (0x15, body.len() as u64), (if dictionary { 0x4c } else { 0x2c }, values as u64)] {
        p.push(head);
        if head & 0x0f == 0x0c {
            p.push(0x15);
        }
        varint(n * 2, &mut p);
    }
    // The encoding of the values, then RLE for the levels, which a required column has not.
    p.extend([0x15, encoding * 2]);
    if !dictionary {
        p.extend([0x15, 6, 0x15, 6]);
    }
    p.extend([0, 0]);
    p.extend(body);
    p
}

/// A page of the second version: `says` is its values, nulls, rows, encoding and the lengths of its
/// definition and repetition levels, which `body` starts with, not packed.
fn page_v2(says: [usize; 6], unpacked: usize, body: &[u8]) -> Vec<u8> {
    let mut p = vec![];
    for (head, n) in [(0x15, 3), (0x15, unpacked), (0x15, body.len())] {
        p.push(head);
        varint(n as u64 * 2, &mut p);
    }
    p.push(0x5c);
    for n in says {
        p.push(0x15);
        varint(n as u64 * 2, &mut p);
    }
    p.extend([0x11, 0, 0]);
    p.extend(body);
    p
}

/// `plain`, a file whose pages are not packed, with each packed as Zstandard: the crate itself does
/// that only with the C library, which no build of Coxswain has.
fn zstandard(plain: Vec<u8>) -> Vec<u8> {
    let zstd = Compression::ZSTD(Default::default());
    let file = SerializedFileReader::new(Bytes::from(plain)).unwrap();
    let schema = file.metadata().file_metadata().schema_descr().root_schema_ptr();
    let mut out = vec![];
    let mut w = SerializedFileWriter::new(&mut out, schema, Arc::new(WriterProperties::builder().set_compression(zstd).build())).unwrap();
    for g in 0..file.num_row_groups() {
        let from = file.get_row_group(g).unwrap();
        let mut group = w.next_row_group().unwrap();
        for (i, column) in from.metadata().columns().iter().enumerate() {
            let mut chunk = vec![];
            for p in from.get_column_page_reader(i).unwrap() {
                chunk.extend(match p.unwrap() {
                    Page::DataPage { buf, num_values, encoding, .. } => page(false, buf.len() as i32, &pack(zstd, &buf), num_values as i32, encoding as u8),
                    Page::DictionaryPage { buf, num_values, encoding, .. } => page(true, buf.len() as i32, &pack(zstd, &buf), num_values as i32, encoding as u8),
                    Page::DataPageV2 { buf, num_values, encoding, num_nulls, num_rows, def_levels_byte_len: defined, rep_levels_byte_len: repeated, .. } => {
                        let (levels, values) = buf.split_at((defined + repeated) as usize);
                        page_v2([num_values, num_nulls, num_rows, encoding as u32, defined, repeated].map(|n| n as usize), buf.len(), &[levels, &pack(zstd, values)].concat())
                    }
                });
            }
            let bytes_written = chunk.len() as u64;
            // The chunk starts with its first page, at 0 of its own bytes.
            let metadata = column.clone().into_builder().set_compression(zstd).set_total_compressed_size(chunk.len() as i64).set_data_page_offset(0).set_dictionary_page_offset(column.dictionary_page_offset().map(|_| 0)).build().unwrap();
            group.append_column(&Bytes::from(chunk), ColumnCloseResult { bytes_written, rows_written: from.metadata().num_rows() as u64, metadata, bloom_filter: None, column_index: None, offset_index: None }).unwrap();
        }
        group.close().unwrap();
    }
    w.close().unwrap();
    out
}

/// The codec to have the crate write a file with that is to be in `codec`, and what then makes it so.
fn written(codec: Compression) -> (Compression, fn(Vec<u8>) -> Vec<u8>) {
    match codec {
        Compression::ZSTD(_) => (Compression::UNCOMPRESSED, zstandard),
        _ => (codec, |file| file),
    }
}

/// A file of one required column for each of `chunks`: its bytes as they are.
fn crafted(name: &str, kind: &str, codec: Compression, chunks: &[(&[u8], bool)], rows: i64) -> PathBuf {
    let p = std::env::temp_dir().join(format!("coxswain-parquet-memory-{}-{name}.parquet", std::process::id()));
    let (kind, text) = kind.split_once(' ').unwrap_or((kind, ""));
    let fields: String = (0..chunks.len())
        .map(|i| match name.split('-').next() {
            // A list of groups: the same levels, and a group with no fields beside the column.
            Some("groups") => format!("repeated group g{i} {{ required {kind} c{i} {text}; optional group none {{ }} }} "),
            Some("list") => format!("repeated {kind} c{i} {text}; "),
            Some("optional") => format!("optional {kind} c{i} {text}; "),
            _ => format!("required {kind} c{i} {text}; "),
        })
        .collect();
    let schema = Arc::new(parquet::schema::parser::parse_message_type(&format!("message m {{ {fields} }}")).unwrap());
    let props = Arc::new(WriterProperties::builder().set_compression(codec).build());
    let mut w = SerializedFileWriter::new(std::fs::File::create(&p).unwrap(), schema, props).unwrap();
    let descr = w.schema_descr().clone();
    let mut group = w.next_row_group().unwrap();
    for (i, (bytes, dictionary)) in chunks.iter().enumerate() {
        let metadata = ColumnChunkMetaData::builder(descr.column(i))
            .set_compression(codec)
            .set_num_values(rows)
            .set_total_compressed_size(bytes.len() as i64)
            .set_total_uncompressed_size(bytes.len() as i64)
            .set_data_page_offset(0)
            .set_dictionary_page_offset(dictionary.then_some(0))
            .build()
            .unwrap();
        let close = ColumnCloseResult { bytes_written: bytes.len() as u64, rows_written: rows as u64, metadata, bloom_filter: None, column_index: None, offset_index: None };
        let chunk = p.with_extension("chunk");
        std::fs::write(&chunk, bytes).unwrap();
        group.append_column(&std::fs::File::open(&chunk).unwrap(), close).unwrap();
        std::fs::remove_file(chunk).unwrap();
    }
    group.close().unwrap();
    w.close().unwrap();
    p
}

/// Numbers packed by their differences, in blocks of 128 in 4 parts.
fn differences(of: &[i64]) -> Vec<u8> {
    let zigzag = |n: i64| (n << 1 ^ n >> 63) as u64;
    let mut out = [varint_of(128), varint_of(4), varint_of(of.len() as u64), varint_of(zigzag(of[0]))].concat();
    for block in of.windows(2).map(|w| w[1] - w[0]).collect::<Vec<_>>().chunks(128) {
        let least = *block.iter().min().unwrap();
        varint(zigzag(least), &mut out);
        let parts: Vec<Vec<u64>> = block.chunks(32).map(|p| p.iter().map(|d| (d - least) as u64).collect()).collect();
        let width = |p: &Vec<u64>| 64 - p.iter().max().unwrap().leading_zeros() as usize;
        out.extend((0..4).map(|i| parts.get(i).map_or(0, width) as u8));
        for p in &parts {
            let start = out.len();
            out.resize(start + 4 * width(p), 0);
            for (i, n) in p.iter().enumerate() {
                for b in (0..width(p)).filter(|b| n >> b & 1 == 1) {
                    let at = i * width(p) + b;
                    out[start + at / 8] |= 1 << (at % 8);
                }
            }
        }
    }
    out
}

/// A run of `n` of the one number `level` (or of a dictionary's index, under eight bits wide).
fn run(n: usize, level: u8) -> Vec<u8> {
    [varint_of((n as u64) << 1), vec![level]].concat()
}

/// A page's body in a column of lists of `each` values, for every row one: its levels, then
/// `values`.
fn lists(rows: usize, each: usize, values: &[u8]) -> Vec<u8> {
    let repeated = [run(1, 0), run(each - 1, 1)].concat().repeat(rows);
    let mut body = vec![];
    for levels in [repeated, run(rows * each, 1)] {
        body.extend((levels.len() as u32).to_le_bytes());
        body.extend(levels);
    }
    body.extend(values);
    body
}

/// `n` zeros of eight bytes packed by `codec`: the page's body alone.
fn zeros(codec: Compression, n: usize) -> Vec<u8> {
    if let Compression::ZSTD(_) = codec {
        return pack(codec, &vec![0; 8 * n]);
    }
    let schema = Arc::new(parquet::schema::parser::parse_message_type("message m { required int64 c0; }").unwrap());
    let props = WriterProperties::builder().set_compression(codec).set_dictionary_enabled(false).set_data_page_size_limit(usize::MAX).set_data_page_row_count_limit(usize::MAX).set_write_batch_size(usize::MAX);
    let mut file = vec![];
    let mut w = SerializedFileWriter::new(&mut file, schema, Arc::new(props.build())).unwrap();
    let mut group = w.next_row_group().unwrap();
    let mut c = group.next_column().unwrap().unwrap();
    c.typed::<Int64Type>().write_batch(&vec![0; n], None, None).unwrap();
    c.close().unwrap();
    group.close().unwrap();
    let meta = w.close().unwrap();
    let (start, len) = meta.row_group(0).column(0).byte_range();
    let chunk = &file[start as usize..(start + len) as usize];
    // The header: 0x15 and the type, 0x15 and the size unpacked, 0x15 and the size packed.
    let mut at = 3;
    while chunk[at] & 0x80 != 0 {
        at += 1;
    }
    let packed = chunk[at + 2..].iter().scan(true, |more, b| std::mem::replace(more, b & 0x80 != 0).then_some(*b & 0x7f));
    let packed = packed.enumerate().fold(0, |n, (i, b)| n | (b as usize) << (7 * i)) / 2;
    chunk[chunk.len() - packed..].to_vec()
}

/// How many rows the file has when all its cells are read with at most `most` held for a column,
/// or the first error; and the most memory that took.
fn read(p: &Path, most: usize) -> (Result<usize, String>, usize) {
    let before = NOW.load(Relaxed);
    PEAK.store(before, Relaxed);
    let rows = (|| {
        let file = Arc::new(std::fs::File::open(p).map_err(|e| e.to_string())?);
        let all = open(&file)?;
        let mut n = 0;
        for g in all.row_groups() {
            n += cells(&file, g, &(0..g.num_rows().clamp(0, 300_000) as u64).collect::<Vec<_>>(), 200, most)?.len();
        }
        Ok(n)
    })();
    let peak = PEAK.load(Relaxed) - before;
    std::fs::remove_file(p).unwrap();
    (rows, peak)
}

/// What reading may take at most when a column may hold `most`: the codecs' own windows and the
/// cells beside it.
fn bound(most: usize) -> usize {
    most + most / 4 + 24 * MB
}

/// One test: the allocator counts for the whole program.
#[test]
fn a_crafted_parquet_file_does_not_take_the_memory() {
    // The panics of the crate on a damaged file are caught, and never reach the hook set before
    // (the terminal app's gives the terminal back as if the program ended).
    std::panic::set_hook(Box::new(|panic| {
        HOOKED.fetch_add(1, Relaxed);
        eprintln!("{panic}");
    }));
    const MOST: usize = 64 * MB;
    let mut wrong = vec![];
    let mut check = |p: PathBuf, what: String, shown: bool| {
        let (rows, peak) = read(&p, MOST);
        if rows.is_ok() != shown {
            wrong.push(format!("{what}: {rows:?}"));
        }
        if peak > bound(MOST) {
            wrong.push(format!("{what}: {} MB", peak / MB));
        }
    };
    for codec in codecs() {
        let body = zeros(codec, 2 * MB);
        let some = zeros(codec, 100);
        check(crafted("whole", "int64", codec, &[(&page(false, 16 * MB as i32, &body, 8, 0), false)], 8), format!("{codec}: a large page that says its size"), true);
        check(crafted("past", "int64", codec, &[(&page(false, 100, &body, 8, 0), false)], 8), format!("{codec}: more than it says"), false);
        check(crafted("frames", "int64", codec, &[(&page(false, 1000, &some.repeat(20_000), 8, 0), false)], 8), format!("{codec}: frames past the size"), false);
        for (size, dictionary) in [(i32::MAX, false), (40 * MB as i32, false), (i32::MAX, true), (40 * MB as i32, true)] {
            check(crafted("says", "int64", codec, &[(&page(dictionary, size, &some, 100, 0), dictionary)], 8), format!("{codec}: {size} from a few bytes, {dictionary}"), false);
        }
    }
    let none = Compression::UNCOMPRESSED;
    check(crafted("dictionary", "binary", none, &[(&page(true, 8, &[0; 8], i32::MAX, 0), true)], 8), "a dictionary of two billion values".into(), false);
    for (encoding, shared) in [(6, None), (7, None), (7, Some(300))] {
        // Blocks of 128 values in 4 parts, 2^31 - 1 values in all, each 0; after 300 of the
        // lengths shared with the text before, or alone.
        let mut lengths = vec![];
        for count in shared.into_iter().chain([i32::MAX as u64]) {
            for n in [128, 4, count, 0] {
                varint(n, &mut lengths);
            }
            lengths.extend([0; 15]);
        }
        check(crafted("lengths", "binary", none, &[(&page(false, lengths.len() as i32, &lengths, 8, encoding), false)], 8), format!("two billion lengths, encoding {encoding}"), false);
    }
    for dictionary in [false, true] {
        let mut says = page(dictionary, 100, &[0; 100], 8, 0);
        // The size in the file, after the type and the size unpacked (200 by then: two bytes).
        assert_eq!(says[5..8], [0x15, 0xc8, 1]);
        says.splice(6..8, varint_of(i32::MAX as u64 * 2));
        check(crafted("takes", "int64", none, &[(&says, dictionary)], 8), "a page larger than the file".into(), false);
    }
    // Values of 2 GB each, split into byte streams, the crate makes room for before it reads.
    check(crafted("split", "fixed_len_byte_array(2147483647)", none, &[(&page(false, 0, &[], 100_000, 9), false)], 100_000), "values of 2 GB".into(), false);
    // INTERVALs (DuckDB writes them): eight plain ones show; a page that says it unpacks to 2 GB
    // from a few bytes, in every codec, does not take it.
    check(crafted("interval", "fixed_len_byte_array(12) (INTERVAL)", none, &[(&page(false, 96, &[1; 96], 8, 0), false)], 8), "eight intervals".into(), true);
    for codec in codecs() {
        check(crafted("interval", "fixed_len_byte_array(12) (INTERVAL)", codec, &[(&page(false, i32::MAX, &zeros(codec, 100), 100, 0), false)], 8), format!("{codec}: intervals of 2 GB from a few bytes"), false);
    }
    // Brotli's extension: its marker, then a window of 2^30.
    check(crafted("window", "int64", Compression::BROTLI(Default::default()), &[(&page(false, 800, &[0x11, 30, 0xff, 0xff, 0xff, 0xff, 0, 0, 0], 100, 0), false)], 100), "Brotli's large window".into(), false);

    // Texts of 256 KB, each all of the one before.
    let text = vec![b'x'; MB / 4];
    let alike = |n: usize| {
        let (mut of, mut own) = (vec![text.len() as i64; n], vec![0; n]);
        (of[0], own[0]) = (0, text.len() as i64);
        [differences(&of), differences(&own), text.clone()].concat()
    };
    for (kind, listed) in [("binary", false), ("binary (UTF8)", false), ("fixed_len_byte_array(262144)", false), ("binary", true), ("binary (UTF8)", true)] {
        // `n` in a page: 50 MB, 500 MB.
        for n in [200, 2000] {
            let body = if listed { lists(1, n, &alike(n)) } else { alike(n) };
            let name = if listed { "list-alike" } else { "alike" };
            check(crafted(name, kind, none, &[(&page(false, body.len() as i32, &body, n as i32, 7), false)], if listed { 1 } else { n as i64 }), format!("{n} {kind} {listed}"), n == 200);
        }
        // No page is large, all that a thousand rows need at once are; nor any of one row's.
        let (body, rows) = if listed { (lists(1, 100, &alike(100)), 1) } else { (alike(100), 2000) };
        let first = page(false, body.len() as i32, &body, 100, 7);
        let more = [&[4, 0, 0, 0][..], &run(100, 1), &[0, 0], &body[4 + 2 * run(1, 0).len()..]].concat();
        let more = if listed { page(false, more.len() as i32, &more, 100, 7) } else { first.clone() };
        check(crafted(if listed { "list-pages" } else { "pages" }, kind, none, &[(&[first, more.repeat(19)].concat(), false)], rows), format!("{kind} {listed}, over its pages"), !listed);
    }

    // Lists by a dictionary of one value: every index is a run of no bits.
    let dictionary = |name: &str, rows: usize, each: usize, text: usize, pages: usize| {
        let one = if text == 0 { vec![0; 8] } else { [&(text as u32).to_le_bytes()[..], &vec![b'x'; text]].concat() };
        let indices = [vec![0], varint_of((rows * each) as u64 * 2)].concat();
        let body = lists(rows, each, &indices);
        let data = page(false, body.len() as i32, &body, (rows * each) as i32, 8);
        let mut all = page(true, one.len() as i32, &one, 1, 0);
        // Of one list over all pages, only the first starts a row.
        let (next, rows) = if rows == 1 {
            let level = run(each, 1);
            let level = [&(level.len() as u32).to_le_bytes()[..], &level].concat();
            let body = [&level[..], &level, &indices].concat();
            (page(false, body.len() as i32, &body, each as i32, 8), 1)
        } else {
            (data.clone(), rows * pages)
        };
        all.extend(data);
        all.extend(next.repeat(pages - 1));
        crafted(name, if text == 0 { "int64" } else { "binary" }, none, &[(&all, true)], rows as i64)
    };
    for (each, pages) in [(20_000_000, 1), (50_000, 400)] {
        check(dictionary("list", 1, each, 1024, pages), format!("a row of 20 GB over {pages} pages"), false);
    }
    for (rows, pages) in [(1000, 1), (10, 100)] {
        check(dictionary("list-window", rows, 10_000, 0, pages), format!("a thousand lists over {pages} pages"), true);
    }
    // The crate copies the names of a group's fields for each of its values: a long one, in a
    // list of 20,000 in one row.
    check(long_names(), "a name of 100,000 characters in a list of 20,000 groups".into(), false);
    assert!(wrong.is_empty(), "{wrong:#?}");
    lists_are_read_as_ever();
    texts_and_rows();
    ordinary_files_show();
    files_of_random_lies();
    damaged_files();
    large_footers();
    footers_within_bounds();
    assert_eq!(HOOKED.load(Relaxed), 0, "panics that reached the hook");
}

/// One row: a list of 20,000 groups of a text and a number whose name is 100,000 characters.
fn long_names() -> PathBuf {
    let p = std::env::temp_dir().join(format!("coxswain-parquet-memory-{}-names.parquet", std::process::id()));
    let name = "n".repeat(100_000);
    let schema = Arc::new(parquet::schema::parser::parse_message_type(&format!("message m {{ optional group values (LIST) {{ repeated group list {{ optional group element {{ optional binary s (UTF8); optional int32 {name}; }} }} }} }}")).unwrap());
    let mut w = SerializedFileWriter::new(std::fs::File::create(&p).unwrap(), schema, Arc::new(WriterProperties::builder().build())).unwrap();
    let mut group = w.next_row_group().unwrap();
    let n = 20_000;
    let repeated: Vec<i16> = (0..n).map(|i| (i > 0) as i16).collect();
    let mut c = group.next_column().unwrap().unwrap();
    c.typed::<ByteArrayType>().write_batch(&[], Some(&vec![3; n]), Some(&repeated)).unwrap();
    c.close().unwrap();
    let mut c = group.next_column().unwrap().unwrap();
    c.typed::<Int32Type>().write_batch(&vec![7; n], Some(&vec![4; n]), Some(&repeated)).unwrap();
    c.close().unwrap();
    group.close().unwrap();
    w.close().unwrap();
    p
}

/// How often the panic hook was called.
static HOOKED: AtomicUsize = AtomicUsize::new(0);

/// A small generator of numbers, the same on every run.
struct Dice(u64);

impl Dice {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as usize % n
    }
    fn of<T: Clone>(&mut self, from: &[T]) -> T {
        from[self.below(from.len())].clone()
    }
    /// A count or a size: small, around a limit, or the largest there is.
    fn number(&mut self) -> usize {
        let n = self.of(&[0, 1, 8, 100, 1000, 70_000, MB, 8 * MB, 17 * MB, i32::MAX as usize]);
        n.saturating_sub(self.below(3))
    }
}

/// Files whose pages are hostile at random, over every codec, encoding, kind of column and page
/// version: whatever they say, they take no more than they may.
fn files_of_random_lies() {
    const MOST: usize = 16 * MB;
    let mut dice = Dice(0x2545_f491_4f6c_dd1d);
    let (mut shown, mut refused) = (0, std::collections::BTreeMap::<String, usize>::new());
    // What the user may be told, in their language.
    let told = [t!("preview.parquet_damaged"), t!("preview.parquet_too_much", "mb" => MOST >> 20), t!("preview.parquet_brotli_window"), t!("preview.parquet_old_levels"), t!("preview.parquet_codec", "codec" => "LZO")];
    for turn in 0..(if cfg!(debug_assertions) { 200 } else { 6000 }) {
        let codec = dice.of(&[&codecs()[..], &[Compression::UNCOMPRESSED]].concat());
        let kind = dice.of(&["boolean", "int32", "int64", "int96", "double", "binary", "binary (UTF8)", "fixed_len_byte_array(1000)", "fixed_len_byte_array(70000)", "fixed_len_byte_array(2147483647)"]);
        let listed = dice.below(3) == 0;
        let optional = !listed && dice.below(2) == 0;
        let fixed = kind.starts_with("fixed");
        let mut chunk = vec![];
        let mut said = vec![];
        for nth in 0..1 + dice.below(6) {
            let dictionary = nth == 0 && dice.below(2) == 0;
            let v2 = !dictionary && dice.below(2) == 0;
            let count = dice.number();
            let encoding = if dictionary { 0 } else { dice.of(&[0, 2, 3, 5, 6, 7, 8, 9]) };
            let (mut repeated, mut defined) = (vec![], vec![]);
            if optional && !dictionary {
                defined = run(dice.number().max(count), dice.below(2) as u8);
            }
            if listed && !dictionary {
                for _ in 0..1 + dice.below(3) {
                    repeated.extend(run(dice.number(), dice.below(2) as u8));
                }
                defined = run(dice.number().max(count), 1);
            }
            let text = vec![b'x'; dice.of(&[0, 3, 1000, 300_000])];
            let some = dice.of(&[1, 10, 300]);
            let mut values = match encoding {
                2 | 8 => [vec![dice.below(3) as u8], run(dice.number(), 0)].concat(),
                6 | 7 => {
                    let own = [vec![text.len() as i64], vec![0; some - 1]].concat();
                    let of = own.iter().map(|n| text.len() as i64 - n).collect::<Vec<_>>();
                    let mut lengths = if encoding == 7 { [differences(&of), differences(&own)].concat() } else { differences(&own) };
                    if dice.below(4) == 0 {
                        // As many as it likes.
                        lengths = [varint_of(128), varint_of(4), varint_of(dice.number() as u64), vec![0; 400]].concat();
                    }
                    [lengths, text].concat()
                }
                5 => differences(&vec![dice.number() as i64; some]),
                _ if kind.starts_with("binary") => [&(text.len() as u32).to_le_bytes()[..], &text].concat().repeat(1 + dice.below(40)),
                _ => vec![0; if fixed { 1000 * some } else { dice.number().min(8 * MB) }],
            };
            if dice.below(8) == 0 && !values.is_empty() {
                let at = dice.below(values.len());
                values[at] = dice.below(256) as u8;
            }
            let levels = if v2 { [&repeated[..], &defined].concat() } else { vec![] };
            let mut body = vec![];
            if !v2 && (listed || optional) && !dictionary {
                for l in [&repeated, &defined].into_iter().filter(|l| !l.is_empty()) {
                    body.extend((l.len() as u32).to_le_bytes());
                    body.extend(l);
                }
            }
            body.extend(values);
            let unpacked = if dice.below(4) == 0 { dice.number() } else { levels.len() + body.len() };
            let body = [levels, pack(codec, &body)].concat();
            said.push(format!("{count} values, encoding {encoding}, v2 {v2}, dictionary {dictionary}, {unpacked} from {}", body.len()));
            if v2 {
                chunk.extend(page_v2([count, 0, count.min(100), encoding, defined.len(), repeated.len()], unpacked, &body));
            } else {
                chunk.extend(page(dictionary, unpacked as i32, &body, count as i32, encoding as u8));
            }
        }
        let dictionary = said[0].contains("dictionary true");
        let (rows, peak) = read(&crafted(if listed && dice.below(2) == 0 { "groups-random" } else if listed { "list-random" } else if optional { "optional-random" } else { "random" }, kind, codec, &[(&chunk, dictionary)], 300), MOST);
        assert!(peak <= bound(MOST), "{turn}: {} MB for {kind} {listed} {codec}: {said:#?} {rows:?}", peak / MB);
        match rows {
            Ok(_) => shown += 1,
            Err(e) => {
                assert!(told.contains(&e), "{turn}: {e}");
                *refused.entry(e).or_default() += 1;
            }
        }
    }
    println!("{shown} shown, {refused:#?}");
    // It is the limits that are tried, not only how files are broken.
    assert!(shown > 4 && refused.iter().any(|(e, n)| *e == told[1] && *n > 30) && refused.get(&told[0]).is_some_and(|&n| n > 30), "{shown} shown, {refused:#?}");
}

fn pack(codec: Compression, data: &[u8]) -> Vec<u8> {
    use std::io::{Read, Write};
    match codec {
        Compression::ZSTD(_) => ruzstd::encoding::compress_to_vec(data, ruzstd::encoding::CompressionLevel::Fastest),
        Compression::GZIP(_) => {
            let mut w = flate2::write::GzEncoder::new(vec![], flate2::Compression::fast());
            w.write_all(data).unwrap();
            w.finish().unwrap()
        }
        Compression::BROTLI(_) => {
            let mut out = vec![];
            brotli::CompressorReader::new(data, 4096, 1, 20).read_to_end(&mut out).unwrap();
            out
        }
        Compression::SNAPPY => snap::raw::Encoder::new().compress_vec(data).unwrap(),
        Compression::LZ4 | Compression::LZ4_RAW => lz4_flex::block::compress(data),
        _ => data.to_vec(),
    }
}

/// Ordinary files with large pages, a large dictionary or large values still show.
fn ordinary_files_show() {
    let p = std::env::temp_dir().join(format!("coxswain-parquet-memory-{}-ordinary.parquet", std::process::id()));
    let schema = Arc::new(parquet::schema::parser::parse_message_type("message m { required binary c0 (UTF8); }").unwrap());
    for encoding in [None, Some(Encoding::DELTA_BYTE_ARRAY), Some(Encoding::DELTA_LENGTH_BYTE_ARRAY)] {
        let props = WriterProperties::builder().set_dictionary_page_size_limit(64 * MB).set_data_page_size_limit(64 * MB);
        let props = match encoding {
            None => props,
            Some(e) => props.set_dictionary_enabled(false).set_encoding(e),
        };
        let mut w = SerializedFileWriter::new(std::fs::File::create(&p).unwrap(), schema.clone(), Arc::new(props.build())).unwrap();
        let mut group = w.next_row_group().unwrap();
        let mut c = group.next_column().unwrap().unwrap();
        let values: Vec<ByteArray> = (0..200_000).map(|i| ByteArray::from(format!("{i:0100}").into_bytes())).collect();
        c.typed::<ByteArrayType>().write_batch(&values, None, None).unwrap();
        c.close().unwrap();
        group.close().unwrap();
        w.close().unwrap();
        std::fs::write(&p, zstandard(std::fs::read(&p).unwrap())).unwrap();
        assert_eq!(read(&p, MOST).0, Ok(200_000), "{encoding:?}");
    }
    // A list of a million and a half numbers in one row.
    let numbers = Arc::new(parquet::schema::parser::parse_message_type("message m { optional group values (LIST) { repeated group list { optional double element; } } }").unwrap());
    let mut w = SerializedFileWriter::new(std::fs::File::create(&p).unwrap(), numbers, Arc::new(WriterProperties::builder().build())).unwrap();
    let mut group = w.next_row_group().unwrap();
    let mut c = group.next_column().unwrap().unwrap();
    let n = 1_500_000;
    let repeated: Vec<i16> = (0..n).map(|i| (i > 0) as i16).collect();
    c.typed::<parquet::data_type::DoubleType>().write_batch(&(0..n).map(|i| i as f64).collect::<Vec<_>>(), Some(&vec![3; n]), Some(&repeated)).unwrap();
    c.close().unwrap();
    group.close().unwrap();
    w.close().unwrap();
    let (rows, peak) = read(&p, MOST);
    assert_eq!(rows, Ok(1), "a list of {n} numbers");
    println!("a list of {n} numbers: {} MB", peak / MB);
    let schema = Arc::new(parquet::schema::parser::parse_message_type("message m { required binary c0 (UTF8); }").unwrap());
    // Pictures, say: rows of 3 MB, more than is held at once in a thousand of them.
    let mut w = SerializedFileWriter::new(std::fs::File::create(&p).unwrap(), schema, Arc::new(WriterProperties::builder().set_compression(Compression::SNAPPY).set_dictionary_enabled(false).build())).unwrap();
    let mut group = w.next_row_group().unwrap();
    let mut c = group.next_column().unwrap().unwrap();
    let one = ByteArray::from(vec![b'x'; 3 * MB]);
    for _ in 0..800 {
        c.typed::<ByteArrayType>().write_batch(std::slice::from_ref(&one), None, None).unwrap();
    }
    c.close().unwrap();
    group.close().unwrap();
    w.close().unwrap();
    let (rows, peak) = read(&p, MOST);
    assert_eq!(rows, Ok(800));
    assert!(peak < 40 * MB, "large rows: {peak}");
}

/// Lists, empty ones and texts of every codec and page version, as the crate itself reads them.
fn lists_are_read_as_ever() {
    use parquet::file::properties::WriterVersion::{PARQUET_1_0, PARQUET_2_0};
    let schema = Arc::new(parquet::schema::parser::parse_message_type("message m { required int64 id; optional group names (LIST) { repeated group list { optional binary element (UTF8); } } optional group ages (MAP) { repeated group key_value { required binary key (UTF8); optional int32 value; } } required group both { required binary text (UTF8); required binary raw; } }").unwrap());
    let codecs = codecs().into_iter().chain([Compression::UNCOMPRESSED]);
    for (codec, version, dictionary) in codecs.flat_map(|c| [(c, PARQUET_1_0, true), (c, PARQUET_2_0, true), (c, PARQUET_1_0, false), (c, PARQUET_2_0, false)]) {
        let p = std::env::temp_dir().join(format!("coxswain-parquet-memory-{}-lists.parquet", std::process::id()));
        let (by, then) = written(codec);
        let props = WriterProperties::builder().set_compression(by).set_writer_version(version).set_dictionary_enabled(dictionary).set_data_page_row_count_limit(700);
        let mut w = SerializedFileWriter::new(std::fs::File::create(&p).unwrap(), schema.clone(), Arc::new(props.build())).unwrap();
        let mut group = w.next_row_group().unwrap();
        let mut c = group.next_column().unwrap().unwrap();
        c.typed::<Int64Type>().write_batch(&(0..3000).collect::<Vec<_>>(), None, None).unwrap();
        c.close().unwrap();
        // Row i: no list, an empty one, or i % 11 texts, every fifth of them none.
        let (mut texts, mut defined, mut repeated) = (vec![], vec![], vec![]);
        for i in 0..3000 {
            match i % 11 {
                n @ (0 | 1) => (defined.push(n as i16), repeated.push(0)).0,
                n => (0..n).for_each(|k| {
                    defined.push(if k % 5 == 4 { 2 } else { 3 });
                    repeated.push((k > 0) as i16);
                    if k % 5 != 4 {
                        texts.push(ByteArray::from(format!("text {}", (i * k) % 90).into_bytes()));
                    }
                }),
            }
        }
        let mut c = group.next_column().unwrap().unwrap();
        c.typed::<ByteArrayType>().write_batch(&texts, Some(&defined), Some(&repeated)).unwrap();
        c.close().unwrap();
        // The same as a map: a key for each, and a number for those that were a text.
        let keyed: Vec<i16> = defined.iter().map(|&d| d.min(2)).collect();
        let keys: Vec<ByteArray> = (0..keyed.iter().filter(|&&d| d == 2).count()).map(|i| ByteArray::from(format!("key {i}").into_bytes())).collect();
        let mut c = group.next_column().unwrap().unwrap();
        c.typed::<ByteArrayType>().write_batch(&keys, Some(&keyed), Some(&repeated)).unwrap();
        c.close().unwrap();
        let mut c = group.next_column().unwrap().unwrap();
        c.typed::<Int32Type>().write_batch(&(0..texts.len() as i32).collect::<Vec<_>>(), Some(&defined), Some(&repeated)).unwrap();
        c.close().unwrap();
        // A text with a line's end, and bytes that are no text.
        for bytes in [&b"a \xc3\xa6\nb"[..], b"xyz"] {
            let mut c = group.next_column().unwrap().unwrap();
            c.typed::<ByteArrayType>().write_batch(&vec![ByteArray::from(bytes.to_vec()); 3000], None, None).unwrap();
            c.close().unwrap();
        }
        group.close().unwrap();
        w.close().unwrap();
        let file = Arc::new(std::fs::File::open(&p).unwrap());
        let reader = SerializedFileReader::new(file.try_clone().unwrap()).unwrap();
        let theirs: Vec<Vec<String>> = reader.get_row_iter(None).unwrap().map(|r| r.unwrap().get_column_iter().map(|(_, v)| v.to_string()).collect()).collect();
        std::fs::write(&p, then(std::fs::read(&p).unwrap())).unwrap();
        let ours = cells(&file, open(&file).unwrap().row_group(0), &(0..3000).collect::<Vec<_>>(), usize::MAX, MOST).unwrap_or_else(|e| panic!("{codec} {version:?} {dictionary}: {e}"));
        assert_eq!(theirs.len(), 3000);
        assert!(ours == theirs, "{codec} {version:?} {dictionary}");
        std::fs::remove_file(&p).unwrap();
    }
}

/// A text that is not UTF-8 shows with the replacement character, whole; bytes stay bytes; and a
/// row past the end is empty cells, the others in place.
fn texts_and_rows() {
    let p = std::env::temp_dir().join(format!("coxswain-parquet-memory-{}-texts.parquet", std::process::id()));
    let schema = Arc::new(parquet::schema::parser::parse_message_type("message m { required binary t (UTF8); required binary b; }").unwrap());
    let mut w = SerializedFileWriter::new(std::fs::File::create(&p).unwrap(), schema, Arc::new(WriterProperties::builder().build())).unwrap();
    let mut group = w.next_row_group().unwrap();
    for values in [[&b"caf\xe9"[..], b"a\xffb", b"ok"], [b"xyz", b"xyz", b"xyz"]] {
        let mut c = group.next_column().unwrap().unwrap();
        c.typed::<ByteArrayType>().write_batch(&values.map(|v| ByteArray::from(v.to_vec())), None, None).unwrap();
        c.close().unwrap();
    }
    group.close().unwrap();
    w.close().unwrap();
    let file = Arc::new(std::fs::File::open(&p).unwrap());
    let all = open(&file).unwrap();
    let got = cells(&file, all.row_group(0), &[0, 1, 2, 5], 200, MOST).unwrap();
    let bytes = "[120, 121, 122]".to_string();
    assert_eq!(got, [vec!["caf\u{fffd}".to_string(), bytes.clone()], vec!["a\u{fffd}b".into(), bytes.clone()], vec!["ok".into(), bytes], vec![String::new(), String::new()]]);
    // Cut by the room there is, a character cut in two is left out.
    assert_eq!(cells(&file, all.row_group(0), &[0], 3, MOST).unwrap()[0][0], "caf");
    std::fs::remove_file(&p).unwrap();
}

/// Ordinary files with a byte changed anywhere, their end and its schema too, or cut short.
fn damaged_files() {
    let mut dice = Dice(0x9e37_79b9_7f4a_7c15);
    let schema = Arc::new(parquet::schema::parser::parse_message_type("message m { optional int64 id; optional group names (LIST) { repeated group list { optional binary element (UTF8); } } optional group ages (MAP) { repeated group key_value { required binary key (UTF8); optional int32 value; } } required group both { required binary text (UTF8); required fixed_len_byte_array(3) raw; } }").unwrap());
    let mut whole = vec![];
    for codec in codecs().into_iter().chain([Compression::UNCOMPRESSED]) {
        let mut file = vec![];
        let (by, then) = written(codec);
        let props = WriterProperties::builder().set_compression(by).set_data_page_row_count_limit(50);
        let mut w = SerializedFileWriter::new(&mut file, schema.clone(), Arc::new(props.build())).unwrap();
        let mut group = w.next_row_group().unwrap();
        let ids: Vec<i64> = (0..300).collect();
        let mut c = group.next_column().unwrap().unwrap();
        c.typed::<Int64Type>().write_batch(&ids, Some(&[1; 300]), None).unwrap();
        c.close().unwrap();
        // The names, defined to the element; the keys of the map, to the key.
        for defined in [3, 2] {
            let mut c = group.next_column().unwrap().unwrap();
            let texts: Vec<ByteArray> = (0..600).map(|i| ByteArray::from(format!("v{}", i % 7).into_bytes())).collect();
            let repeated: Vec<i16> = (0..600).map(|i| (i % 2) as i16).collect();
            c.typed::<ByteArrayType>().write_batch(&texts, Some(&[defined; 600]), Some(&repeated)).unwrap();
            c.close().unwrap();
        }
        let mut c = group.next_column().unwrap().unwrap();
        c.typed::<Int32Type>().write_batch(&(0..600).collect::<Vec<_>>(), Some(&[3; 600]), Some(&(0..600).map(|i| (i % 2) as i16).collect::<Vec<_>>())).unwrap();
        c.close().unwrap();
        let mut c = group.next_column().unwrap().unwrap();
        c.typed::<ByteArrayType>().write_batch(&vec![ByteArray::from(&b"txt"[..]); 300], None, None).unwrap();
        c.close().unwrap();
        let mut c = group.next_column().unwrap().unwrap();
        c.typed::<parquet::data_type::FixedLenByteArrayType>().write_batch(&vec![ByteArray::from(&b"raw"[..]).into(); 300], None, None).unwrap();
        c.close().unwrap();
        group.close().unwrap();
        w.close().unwrap();
        whole.push(then(file));
    }
    const MOST: usize = 16 * MB;
    for turn in 0..(if cfg!(debug_assertions) { 300 } else { 6000 }) {
        let mut file = dice.of(&whole);
        for _ in 0..1 + dice.below(4) {
            // The end, where the schema and the sizes are, as often as the rest.
            let at = if dice.below(2) == 0 { file.len() - 1 - dice.below(file.len().min(400)) } else { dice.below(file.len()) };
            match dice.below(4) {
                0 => file.truncate(at.max(8)),
                1 => file[at] ^= 1 << dice.below(8),
                _ => file[at] = dice.of(&[0, 0x7f, 0x80, 0xff, 0x15, 0x19, 0x1c, 0x2c, 0x3c]),
            }
        }
        let p = std::env::temp_dir().join(format!("coxswain-parquet-memory-{}-damaged.parquet", std::process::id()));
        std::fs::write(&p, &file).unwrap();
        let (_, peak) = read(&p, MOST);
        assert!(peak <= bound(MOST), "{turn}: {} MB", peak / MB);
    }
}

/// A footer that says it is near 4 GB, in a sparse file that long, would take it all at once, and
/// a failed allocation ends the program; one just past the limit is refused too.
fn large_footers() {
    let too_large = t!("preview.parquet_footer_too_large", "mb" => (FOOTER >> 20).to_string());
    let mut sizes = vec![FOOTER + 1];
    // Windows fills a file's gap with zeros on disk: there the limit's own case stands for it.
    if cfg!(unix) {
        sizes.push(0xbfff_fff8);
    }
    for len in sizes {
        // On disk, not in /tmp: a small tmpfs (the NetBSD VM's) refuses a 3 GB length even when sparse.
        let p = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("coxswain-parquet-memory-{}-footer.parquet", std::process::id()));
        let f = std::fs::File::create(&p).unwrap();
        f.set_len(len + 12).unwrap();
        use std::io::{Seek, SeekFrom, Write};
        let mut f = f;
        f.write_all(b"PAR1").unwrap();
        f.seek(SeekFrom::End(-8)).unwrap();
        f.write_all(&(len as u32).to_le_bytes()).unwrap();
        f.write_all(b"PAR1").unwrap();
        drop(f);
        let (rows, peak) = read(&p, MOST);
        assert_eq!(rows.unwrap_err(), too_large, "{len}");
        assert!(peak < MB, "{len}: {peak} bytes");
        let _ = std::fs::remove_file(&p);
    }
}

/// A file of no data whose footer is `meta`.
fn of_footer(name: &str, meta: &[u8]) -> PathBuf {
    let p = std::env::temp_dir().join(format!("coxswain-parquet-memory-{}-{name}.parquet", std::process::id()));
    let mut file = b"PAR1".to_vec();
    file.extend(meta);
    file.extend((meta.len() as u32).to_le_bytes());
    file.extend(b"PAR1");
    std::fs::write(&p, file).unwrap();
    p
}

/// A list's header: `n` of the Thrift type `of`.
fn list(n: usize, of: u8) -> Vec<u8> {
    if n < 15 {
        return vec![(n as u8) << 4 | of];
    }
    let mut out = vec![0xf0 | of];
    varint(n as u64, &mut out);
    out
}

/// A schema element: an int32 column or a group of `children`, named `name`.
fn element(name: &[u8], children: Option<usize>) -> Vec<u8> {
    let mut out = match children {
        None => vec![0x15, 2, 0x25, 0, 0x18],
        Some(_) => vec![0x35, 0, 0x18],
    };
    varint(name.len() as u64, &mut out);
    out.extend(name);
    if let Some(n) = children {
        out.push(0x15);
        varint(n as u64 * 2, &mut out);
    }
    out.push(0);
    out
}

/// A footer: version 1, the schema `elements` under a root of `top` fields, no rows, `groups` as
/// its row groups' list (header and all), then `rest` and its end.
fn footer_with(top: usize, elements: &[u8], count: usize, groups: &[u8], rest: &[u8]) -> Vec<u8> {
    let mut meta = vec![0x15, 2, 0x19];
    meta.extend(list(count + 1, 12));
    meta.extend([0x48, 1, b'm', 0x15]);
    varint(top as u64 * 2, &mut meta);
    meta.push(0);
    meta.extend(elements);
    meta.extend([0x16, 0]);
    meta.extend(groups);
    meta.extend(rest);
    meta.push(0);
    meta
}

/// A footer of `leaves` int32 columns named g under the root.
fn footer_of(leaves: usize, groups: &[u8], rest: &[u8]) -> Vec<u8> {
    footer_with(leaves, &element(b"g", None).repeat(leaves), leaves, groups, rest)
}

/// How many rows `p` has once opened as the preview opens it (its fields' names, its columns'
/// paths and types), and the most memory that took.
fn opened_as_tables(p: &Path) -> (Result<usize, String>, usize) {
    let before = NOW.load(Relaxed);
    PEAK.store(before, Relaxed);
    let got = (|| {
        let all = open(&std::fs::File::open(p).map_err(|e| e.to_string())?)?;
        let meta = all.file_metadata();
        let names: Vec<String> = meta.schema_descr().root_schema().get_fields().iter().map(|f| f.name().to_string()).collect();
        let types: Vec<String> = meta.schema_descr().columns().iter().map(|c| format!("{} {}", c.path().string(), c.physical_type())).collect();
        Ok(names.len() + types.len() + all.num_row_groups())
    })();
    let peak = PEAK.load(Relaxed) - before;
    std::fs::remove_file(p).unwrap();
    (got, peak)
}

/// What the crate makes of a footer, and the preview of it, is counted before the crate reads it
/// and never above that count; past [`FOOTER_HOLDS`] it is refused, and a list that says it is
/// longer than it is is refused before the crate makes room for it (#1550).
fn footers_within_bounds() {
    let too_much = t!("preview.parquet_footer_too_much", "mb" => (FOOTER_HOLDS >> 20).to_string());
    let damaged = t!("preview.parquet_damaged");
    // shown: whether the file shows (None: as counted).
    let check = |name: &str, meta: Vec<u8>, shown: Option<&str>| {
        assert!(meta.len() as u64 <= FOOTER, "{name}: {} bytes", meta.len());
        let p = of_footer(name, &meta);
        let held = footer_held(&std::fs::File::open(&p).unwrap());
        let (rows, peak) = opened_as_tables(&p);
        eprintln!("{name}: {} MB counted, {} MB held, {} MB footer", held.unwrap_or(0) >> 20, peak / MB, meta.len() / MB);
        match (shown, held) {
            (Some(said), _) => assert_eq!(rows.unwrap_err(), said, "{name}"),
            (None, Some(held)) if held > FOOTER_HOLDS as u64 => assert_eq!(rows.unwrap_err(), too_much, "{name}"),
            (None, Some(held)) => {
                assert!(rows.is_ok(), "{name}: {rows:?}");
                assert!(held as usize >= peak, "{name}: counted {held}, held {peak}");
            }
            (None, None) => panic!("{name}: not counted"),
        }
        assert!(peak <= FOOTER_HOLDS, "{name}: {} MB", peak / MB);
    };
    let budget = FOOTER_HOLDS as u64;
    let under = |each: u64, base: u64| ((budget - base) / each * 9 / 10) as usize;
    // Fields, each an int32 column: as many as the count allows.
    check("fields", footer_of(under(1000, 0), &[0x19, 0x0c], &[]), None);
    // Row groups of no columns.
    let rows = under(240, 0);
    let mut groups = vec![0x19];
    groups.extend(list(rows, 12));
    groups.extend([0x19, 0x0c, 0x16, 0, 0x16, 0, 0].repeat(rows));
    check("row groups", footer_of(0, &groups, &[]), None);
    // Column chunks as short as the crate takes them, 100 columns in each row group.
    let chunk = [0x26, 0, 0x1c, 0x15, 2, 0x19, 0x15, 0, 0x19, 0x18, 1, b'g', 0x15, 0, 0x16, 0, 0x16, 0, 0x16, 0, 0x26, 0, 0, 0];
    let columns = 100;
    let rows = under(500 * columns as u64, 0);
    let mut group = vec![0x19];
    group.extend(list(columns, 12));
    group.extend(chunk.repeat(columns));
    group.extend([0x16, 0, 0x16, 0, 0]);
    let mut groups = vec![0x19];
    groups.extend(list(rows, 12));
    groups.extend(group.repeat(rows));
    check("columns", footer_of(columns, &groups, &[]), None);
    // Row groups of one column, each sorted by it.
    let rows = under(900, 0);
    let mut group = vec![0x19, 0x1c];
    group.extend(&chunk);
    group.extend([0x16, 0, 0x16, 0, 0x19, 0x1c, 0x15, 0, 0x11, 0x11, 0, 0]);
    let mut groups = vec![0x19];
    groups.extend(list(rows, 12));
    groups.extend(group.repeat(rows));
    check("sorted row groups", footer_of(1, &groups, &[]), None);
    // Keys and values, each as short as the crate takes (an empty key).
    let n = under(70, 0);
    let mut kv = vec![0x19];
    kv.extend(list(n, 12));
    kv.extend([0x18, 0, 0].repeat(n));
    check("keys", footer_of(0, &[0x19, 0x0c], &kv), None);
    // Keys and values of one byte each: each a block of the allocator's, larger than what it holds.
    for n in [7_000_000, under(160, 0)] {
        let mut kv = vec![0x19];
        kv.extend(list(n, 12));
        kv.extend([0x18, 1, b'k', 0x18, 1, b'v', 0].repeat(n));
        check(&format!("{n} keys of one byte"), footer_of(0, &[0x19, 0x0c], &kv), None);
    }
    // Many row groups of 16 text columns, each chunk with its path, min and max of one byte, an
    // encoding's statistics and two histograms of one level.
    let mut chunk = vec![0x26, 0, 0x1c, 0x15, 12, 0x19, 0x15, 0, 0x19, 0x18, 1, b'g', 0x15, 0, 0x16, 0, 0x16, 0, 0x16, 0, 0x26, 0];
    chunk.extend([0x3c, 0x58, 1, b'z', 0x18, 1, b'a', 0]);
    chunk.extend([0x19, 0x1c, 0x15, 0, 0x15, 0, 0x15, 2, 0]);
    chunk.extend([0x3c, 0x29, 0x16, 2, 0x19, 0x16, 2, 0, 0, 0]);
    let columns = 16;
    let mut group = vec![0x19];
    group.extend(list(columns, 12));
    group.extend(chunk.repeat(columns));
    group.extend([0x16, 0, 0x16, 0, 0]);
    let texts = [0x15, 12, 0x25, 0, 0x18, 1, b'g', 0].repeat(columns);
    for rows in [56_000, 30_000] {
        let mut groups = vec![0x19];
        groups.extend(list(rows, 12));
        groups.extend(group.repeat(rows));
        check(&format!("{rows} row groups of text columns"), footer_with(columns, &texts, columns, &groups, &[]), None);
    }
    // A group with a long name over many columns: every column holds the name, twice.
    let long = vec![b'n'; 1 << 20];
    let mut elements = element(&long, Some(4000));
    elements.extend(element(b"g", None).repeat(4000));
    check("a long name", footer_with(1, &elements, 4001, &[0x19, 0x0c], &[]), None);
    for leaves in [20_000, 12_000] {
        let mut elements = element(&long[..10_000], Some(leaves));
        elements.extend(element(b"g", None).repeat(leaves));
        check(&format!("a name of 10 KB over {leaves}"), footer_with(1, &elements, leaves + 1, &[0x19, 0x0c], &[]), None);
    }
    // Groups of long names nested 99 deep over many columns.
    for leaves in [2000, 100] {
        let mut elements = vec![];
        for i in 0..99 {
            elements.extend(element(&long[..10_000], Some(if i == 98 { leaves } else { 1 })));
        }
        elements.extend(element(b"g", None).repeat(leaves));
        check(&format!("names nested over {leaves}"), footer_with(1, &elements, 99 + leaves, &[0x19, 0x0c], &[]), None);
    }
    // As a writer of today writes 2,000 columns in 300 row groups: statistics, their encodings, the
    // dictionary page. Real files from pyarrow, with longer names and more statistics, count some
    // 10 to 15% more than this one.
    let (columns, rows) = (2000, 300);
    let mut chunk = vec![0x26, 4, 0x1c, 0x15, 2, 0x19, 0x35, 0, 6, 0x10, 0x19, 0x18, 5];
    chunk.extend(b"c1234");
    chunk.extend([0x15, 2, 0x16, 0xd0, 0x0f, 0x16, 0xa0, 0x1f, 0x16, 0x90, 0x1c, 0x26, 0x80, 0x40, 0x26, 0x04, 0x1c]);
    for _ in 0..2 {
        chunk.extend([0x18, 8]);
        chunk.extend(0x0102_0304_0506_0708_u64.to_le_bytes());
    }
    chunk.extend([0x16, 0, 0x28, 8]);
    chunk.extend(1_u64.to_le_bytes());
    chunk.extend([0x18, 8]);
    chunk.extend(9_u64.to_le_bytes());
    chunk.extend([0x11, 0x11, 0x16, 0, 0]);
    chunk.extend([0x19, 0x3c, 0x15, 4, 0x15, 0, 0x15, 2, 0, 0x15, 0, 0x15, 0, 0x15, 2, 0, 0x15, 0, 0x15, 0x10, 0x15, 2, 0]);
    chunk.extend([0x3c, 0x16, 0, 0]);
    chunk.extend([0, 0x16, 0xa0, 0x1f, 0x15, 0x80, 0x01, 0x16, 0xc0, 0x1f, 0x15, 0x40, 0]);
    let mut group = vec![0x19];
    group.extend(list(columns, 12));
    group.extend(chunk.repeat(columns));
    group.extend([0x16, 0x80, 0x40, 0x16, 0xd0, 0x0f, 0]);
    let mut groups = vec![0x19];
    groups.extend(list(rows, 12));
    groups.extend(group.repeat(rows));
    let mut elements = vec![];
    for i in 0..columns {
        elements.extend(element(format!("c{i:04}").as_bytes(), None));
    }
    check("2,000 columns in 300 row groups", footer_with(columns, &elements, columns, &groups, &[]), None);
    // Lists that say they are longer than they are: refused before room is made for them.
    let mut kv = vec![0x19];
    kv.extend(list(FOOTER as usize - 64, 12));
    check("keys claimed", footer_of(0, &[0x19, 0x0c], &kv), Some(&damaged));
    let mut meta = vec![0x15, 2, 0x19];
    meta.extend(list(FOOTER as usize - 64, 12));
    check("fields claimed", meta, Some(&damaged));
    // The row groups twice, the second as many as the footer holds: no writer gives a field twice.
    let mut groups = vec![0x19, 0x0c, 0x09, 8];
    groups.extend(list(FOOTER as usize - 64, 12));
    check("row groups twice", footer_of(0, &groups, &[]), Some(&damaged));
    // Groups that say they have more children than they have: the crate makes room for them all,
    // at each level, before it reads one.
    let children = 1_400_000;
    let mut elements = element(b"n", Some(children)).repeat(99);
    elements.extend(element(b"g", None).repeat(children));
    check("children claimed", footer_with(1, &elements, 99 + children, &[0x19, 0x0c], &[]), Some(&damaged));
    // A row group of fewer columns than the schema: the crate makes room for the schema's first.
    let mut groups = vec![0x19];
    groups.extend(list(1, 12));
    groups.extend([0x19, 0x0c, 0x16, 0, 0x16, 0, 0]);
    check("a row group short of columns", footer_of(100_000, &groups, &[]), Some(&damaged));
}
