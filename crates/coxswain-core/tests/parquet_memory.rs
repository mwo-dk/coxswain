//! A Parquet file says itself how large its pages are and how much they hold (#1542). What a
//! crafted file says must not take the memory: each read here is measured by the bytes it
//! allocated at most at once, with this program's own allocator.
#![cfg(feature = "data")]

use std::alloc::{GlobalAlloc, Layout, System};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

use parquet::basic::{Compression, Encoding};
use parquet::column::writer::ColumnCloseResult;
use parquet::data_type::{ByteArray, ByteArrayType, Int64Type};
use parquet::file::metadata::ColumnChunkMetaData;
use parquet::file::properties::WriterProperties;
use parquet::file::reader::{FileReader, SerializedFileReader};
use parquet::file::writer::SerializedFileWriter;

struct Counted;
static NOW: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

fn grown(n: usize) {
    PEAK.fetch_max(NOW.fetch_add(n, Relaxed) + n, Relaxed);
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
        NOW.fetch_sub(l.size(), Relaxed);
        unsafe { System.dealloc(p, l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        grown(n);
        NOW.fetch_sub(l.size(), Relaxed);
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

/// A file of one required column for each of `chunks`: its bytes as they are.
fn crafted(name: &str, kind: &str, codec: Compression, chunks: &[(&[u8], bool)], rows: i64) -> PathBuf {
    let p = std::env::temp_dir().join(format!("coxswain-parquet-memory-{}-{name}.parquet", std::process::id()));
    let fields: String = (0..chunks.len()).map(|i| format!("{} {kind} c{i}; ", if name == "list" { "repeated" } else { "required" })).collect();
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

/// `n` zeros of eight bytes packed by `codec`: the page's body alone.
fn zeros(codec: Compression, n: usize) -> Vec<u8> {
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

/// Every row of the file, or the first error; and the most memory that took.
fn read(p: &Path) -> (Result<usize, String>, usize) {
    let before = NOW.load(Relaxed);
    PEAK.store(before, Relaxed);
    let rows = (|| {
        let r = SerializedFileReader::new(std::fs::File::open(p)?)?;
        let mut n = 0;
        for row in r.get_row_iter(None)? {
            row?;
            n += 1;
        }
        Ok(n)
    })();
    let peak = PEAK.load(Relaxed) - before;
    std::fs::remove_file(p).unwrap();
    (rows.map_err(|e: parquet::errors::ParquetError| e.to_string()), peak)
}

/// One test: the allocator counts for the whole program.
#[test]
fn a_crafted_parquet_file_does_not_take_the_memory() {
    let mut wrong = vec![];
    let mut check = |ok: bool, what: String| if !ok { wrong.push(what) };
    const N: usize = 2 * MB; // 16 MB of zeros
    for codec in codecs() {
        let body = zeros(codec, N);
        assert!(body.len() < MB, "{codec}: {}", body.len());
        let (rows, peak) = read(&crafted("whole", "int64", codec, &[(&page(false, 16 * MB as i32, &body, 8, 0), false)], 8));
        assert_eq!(rows, Ok(8), "{codec}: a large page that says its size is read");
        check(peak < 50 * MB, format!("{codec}: {peak}"));

        // It says 100 bytes.
        let (rows, peak) = read(&crafted("past", "int64", codec, &[(&page(false, 100, &body, 8, 0), false)], 8));
        check(rows.is_err(), format!("{codec}: more than it says"));
        check(peak < 6 * MB + 3 * body.len(), format!("{codec}: stopped at its size: {peak}"));

        // The same over several frames, none of them past its size alone.
        let some = zeros(codec, 100);
        let (rows, peak) = read(&crafted("frames", "int64", codec, &[(&page(false, 1000, &some.repeat(20_000), 8, 0), false)], 8));
        check(rows.is_err(), format!("{codec}: frames past the size"));
        check(peak < 8 * MB + 3 * 20_000 * some.len(), format!("{codec}: {peak}"));

        // A few bytes that say they unpack to 2 GB or to 400 MB; a dictionary's page too.
        for (size, dictionary) in [(i32::MAX, false), (400 * MB as i32, false), (i32::MAX, true), (400 * MB as i32, true)] {
            let (rows, peak) = read(&crafted("says", "int64", codec, &[(&page(dictionary, size, &some, 100, 0), dictionary)], 8));
            check(rows.is_err(), format!("{codec} {size} {dictionary}"));
            check(peak < 8 * MB, format!("{codec} {size} {dictionary}: {peak}"));
        }
    }

    // A dictionary that says it has two billion values, and lengths of as many, in a few bytes.
    let none = Compression::UNCOMPRESSED;
    let (rows, peak) = read(&crafted("dictionary", "binary", none, &[(&page(true, 8, &[0; 8], i32::MAX, 0), true)], 8));
    check(rows.is_err(), "a count past the data is taken".to_string());
    check(peak < 8 * MB, format!("a dictionary's count: {peak}"));
    for encoding in [6, 7] {
        // A block of 128 values in 4 parts, 2^31 - 1 values in all, the first 0.
        let mut lengths = vec![];
        for n in [128, 4, i32::MAX as u64, 0] {
            varint(n, &mut lengths);
        }
        lengths.extend([0; 5]);
        let (rows, peak) = read(&crafted("lengths", "binary", none, &[(&page(false, lengths.len() as i32, &lengths, 8, encoding), false)], 8));
        check(rows.is_err(), "a count past the data is taken".to_string());
        check(peak < 8 * MB, format!("the count of lengths, encoding {encoding}: {peak}"));
    }
    // One row: a list of 20 million texts of a kilobyte, each the dictionary's only one.
    let mut pages = page(true, 1028, &[&1024u32.to_le_bytes()[..], &[b'x'; 1024]].concat(), 1, 0);
    let many = 20_000_000;
    let run = |n: u64, level: u8| [&varint_of(n << 1)[..], &[level]].concat();
    let repeated = [run(1, 0), run(many - 1, 1)].concat();
    let defined = run(many, 1);
    let mut body = vec![];
    for levels in [repeated, defined] {
        body.extend((levels.len() as u32).to_le_bytes());
        body.extend(levels);
    }
    // The indices: no bits each, one run of them all.
    body.push(0);
    varint(many << 1, &mut body);
    pages.extend(page(false, body.len() as i32, &body, many as i32, 8));
    let p = crafted("list", "binary", none, &[(&pages, true)], 1);
    let (rows, peak) = read(&p);
    check(rows.is_err(), format!("a row of 20 GB: {rows:?}"));
    check(peak < 900 * MB, format!("a row of 20 GB: {peak}"));
    assert!(wrong.is_empty(), "{wrong:#?}");

    // An ordinary file with large pages and a large dictionary still shows.
    let p = std::env::temp_dir().join(format!("coxswain-parquet-memory-{}-ordinary.parquet", std::process::id()));
    let schema = Arc::new(parquet::schema::parser::parse_message_type("message m { required binary c0 (UTF8); }").unwrap());
    for encoding in [None, Some(Encoding::DELTA_BYTE_ARRAY), Some(Encoding::DELTA_LENGTH_BYTE_ARRAY)] {
        let props = WriterProperties::builder().set_compression(Compression::ZSTD(Default::default())).set_dictionary_page_size_limit(64 * MB).set_data_page_size_limit(64 * MB);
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
        assert_eq!(read(&p).0, Ok(200_000), "{encoding:?}");
    }
}

/// Pages of their honest size, one column beside the other: each is held while a row is read.
#[test]
#[ignore = "takes 2.5 GB of memory: run it alone, with --ignored"]
fn many_columns_of_large_pages_stop_at_what_all_pages_may_take() {
    let zstd = Compression::ZSTD(Default::default());
    let body = zeros(zstd, 8 * MB).repeat(8);
    let honest = page(false, 512 * MB as i32, &body, 8, 0);
    let (rows, peak) = read(&crafted("columns", "int64", zstd, &vec![(&honest[..], false); 12], 8));
    assert!(rows.is_err(), "6 GB from {} KB", honest.len() * 12 / 1024);
    assert!(peak < 3500 * MB, "{peak}");
}
