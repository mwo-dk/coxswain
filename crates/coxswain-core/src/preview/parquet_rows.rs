//! The cells of a Parquet file, within bounds (#1542). The file says itself how large its pages are
//! and how many values they hold, and the parquet crate believes it: a few bytes can ask for all
//! the memory. So what is read of a file is counted against one limit, in one place each:
//!
//! - one top-level field is read at a time, one row at a time, its texts as slices of their pages;
//! - a page is counted before room is made for it, as it is in the file and unpacked (here, not by
//!   the crate, whose codecs go past what a page says), for as long as anything points into it;
//! - texts packed by their differences are made plain ones here, and so are part of their page;
//! - a dictionary's values and the values of the longest row are counted by how many there are.
//!
//! The crate reads the pages' headers, decodes the values and builds the rows.

use std::fmt::Write;
use std::fs::File;
use std::io::Read;
use std::ops::Range;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Mutex};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::Relaxed};

use bytes::Bytes;
use parquet::basic::{Compression, ConvertedType, Encoding, Type};
use parquet::column::page::{Page, PageMetadata, PageReader};
use parquet::data_type::ByteArray;
use parquet::errors::{ParquetError, Result};
use parquet::file::metadata::{ColumnChunkMetaData, RowGroupMetaData};
use parquet::file::reader::{ChunkReader, Length, RowGroupReader};
use parquet::file::serialized_reader::SerializedPageReader;
use parquet::record::Field;
use parquet::record::reader::{RowIter, TreeBuilder};
use parquet::schema::types::{ColumnDescPtr, SchemaDescriptor, Type as SchemaType, TypePtr};

/// The most that reading a field may hold at once.
pub const MOST: usize = 1 << 30;
/// What a value takes in a row and in the crate's lists of values and levels, which double as
/// they grow; and more for every name on its path below the top level, its own too, which a
/// group in a list holds for each of its values.
const VALUE: usize = 128;
const NAME: usize = 32;
/// The precision a text is given, told to the crate as a decimal so that it is held as bytes and
/// not copied, and still known as a text (a plain binary column stays bytes).
const TEXT: i32 = i32::MAX;
/// What a size no reader knows is said to be.
const UNSAID: u64 = u64::MAX;

/// Why a file is not read, for the developer; the user is told it is damaged.
fn refused(what: impl Into<String>) -> ParquetError {
    ParquetError::General(what.into())
}

/// Why a file is not read, as the user is told.
#[derive(Debug)]
struct Said(String);

impl std::fmt::Display for Said {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Said {}

fn said_so(text: String) -> ParquetError {
    ParquetError::External(Box::new(Said(text)))
}

/// What the user is told of `e`.
fn told(e: ParquetError) -> String {
    match e {
        ParquetError::External(e) if e.is::<Said>() => e.to_string(),
        _ => crate::t!("preview.parquet_damaged"),
    }
}

thread_local! {
    static READING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// `work`, its panics caught and told as damage. The panic hook is not called for them: the
/// terminal app's would give the terminal back as the program ended.
fn caught<T>(work: impl FnOnce() -> Result<T>) -> std::result::Result<T, String> {
    static QUIET: std::sync::Once = std::sync::Once::new();
    QUIET.call_once(|| {
        let loud = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |panic| {
            if !READING.get() {
                loud(panic);
            }
        }));
    });
    READING.set(true);
    let got = catch_unwind(AssertUnwindSafe(work));
    READING.set(false);
    got.unwrap_or_else(|_| Err(refused("a panic"))).map_err(told)
}

/// What `file` says of itself at its end.
pub fn open(file: &File) -> std::result::Result<parquet::file::metadata::ParquetMetaData, String> {
    use parquet::file::reader::FileReader;
    caught(|| Ok(parquet::file::reader::SerializedFileReader::new(file.try_clone()?)?.metadata().clone()))
}

/// The cells of the `rows` of a row group of `file`, by their numbers in it, in order; each cut
/// to `chars`. Reading a field holds no more than about `most` bytes ([`MOST`]).
pub fn cells(file: &Arc<File>, group: &RowGroupMetaData, rows: &[u64], chars: usize, most: usize) -> std::result::Result<Vec<Vec<String>>, String> {
    let fields = group.schema_descr().root_schema().get_fields().len();
    let mut out: Vec<Vec<String>> = vec![vec![]; rows.len()];
    for i in 0..fields {
        caught(|| column(file, group, i, rows, chars, most, &mut out))?;
    }
    Ok(out)
}

fn column(file: &Arc<File>, group: &RowGroupMetaData, i: usize, rows: &[u64], chars: usize, most: usize, out: &mut [Vec<String>]) -> Result<()> {
    let group = Group::new(file, group, i, most)?;
    let mut all = TreeBuilder::new().with_batch_size(1).as_iter(group.meta.schema_descr_ptr(), &group)?;
    let (mut next, mut last) = (0, None);
    for (&n, out) in rows.iter().zip(out) {
        while next <= n {
            last = all.next().transpose()?;
            next += 1;
        }
        let mut short = Short { out: String::new(), left: chars };
        // Past the rows there are, an empty cell, so that the row's others stay in place.
        if let Some(row) = &last {
            // An error says that it is full.
            _ = match row.get_column_iter().next().map_or(&Field::Null, |(_, f)| f) {
                Field::Decimal(d) if d.precision() == TEXT => short.text(d.data(), false),
                f => short.field(f),
            };
        }
        out.push(short.out);
    }
    Ok(())
}

/// A cell as it is written: its first `left` characters.
struct Short {
    out: String,
    left: usize,
}

impl Write for Short {
    fn write_str(&mut self, s: &str) -> std::fmt::Result {
        for c in s.chars() {
            self.left = self.left.checked_sub(1).ok_or(std::fmt::Error)?;
            self.out.push(c);
        }
        Ok(())
    }
}

impl Short {
    /// `f` as the crate writes it; a text comes as a decimal here.
    fn field(&mut self, f: &Field) -> std::fmt::Result {
        let comma = |s: &mut Self, i| if i > 0 { s.write_str(", ") } else { Ok(()) };
        match f {
            Field::Decimal(d) if d.precision() == TEXT => self.text(d.data(), true),
            // Its digits are worked out in all before the first is written.
            Field::Decimal(d) if d.data().len() > 256 => self.write_char('…'),
            Field::Group(row) => {
                self.write_char('{')?;
                for (i, (name, f)) in row.get_column_iter().enumerate() {
                    comma(self, i)?;
                    write!(self, "{name}: ")?;
                    self.field(f)?;
                }
                self.write_char('}')
            }
            Field::ListInternal(list) => {
                self.write_char('[')?;
                for (i, f) in list.elements().iter().enumerate() {
                    comma(self, i)?;
                    self.field(f)?;
                }
                self.write_char(']')
            }
            Field::MapInternal(map) => {
                self.write_char('{')?;
                for (i, (key, f)) in map.entries().iter().enumerate() {
                    comma(self, i)?;
                    self.field(key)?;
                    self.write_str(" -> ")?;
                    self.field(f)?;
                }
                self.write_char('}')
            }
            f => write!(self, "{f}"),
        }
    }

    /// `data` as a text; what is not UTF-8 in it as the replacement character.
    fn text(&mut self, data: &[u8], quoted: bool) -> std::fmt::Result {
        // As much as can be shown: a character cut in two there is no error.
        let shown = &data[..data.len().min(self.left.saturating_mul(4).saturating_add(4))];
        let shown = match str::from_utf8(shown) {
            Err(e) if shown.len() < data.len() && e.error_len().is_none() => &shown[..e.valid_up_to()],
            _ => shown,
        };
        let text = String::from_utf8_lossy(shown);
        if quoted { write!(self, "\"{text}\"") } else { self.write_str(&text) }
    }
}

/// One top-level field of a row group, read within bounds.
struct Group {
    file: Arc<File>,
    meta: RowGroupMetaData,
    codecs: Vec<Compression>,
    count: Arc<Count>,
}

impl Group {
    fn new(file: &Arc<File>, group: &RowGroupMetaData, i: usize, most: usize) -> Result<Self> {
        let schema = group.schema_descr();
        let field = bytes(&schema.root_schema().get_fields()[i])?;
        let schema_of = Arc::new(SchemaDescriptor::new(Arc::new(SchemaType::group_type_builder("schema").with_fields(vec![field]).build()?)));
        let mine = || group.columns().iter().enumerate().filter(|(leaf, _)| schema.get_column_root_idx(*leaf) == i).map(|(_, c)| c);
        // Said to be unpacked already, so that the crate hands the pages out as they are.
        let columns = mine().zip(schema_of.columns()).map(|(c, descr)| {
            let (start, length) = c.byte_range();
            ColumnChunkMetaData::builder(descr.clone()).set_compression(Compression::UNCOMPRESSED).set_num_values(c.num_values()).set_data_page_offset(start as i64).set_total_compressed_size(length as i64).build()
        });
        let meta = RowGroupMetaData::builder(schema_of.clone()).set_num_rows(group.num_rows()).set_column_metadata(columns.collect::<Result<_>>()?).build()?;
        Ok(Self { file: file.clone(), meta, codecs: mine().map(|c| c.compression()).collect(), count: Arc::new(Count { now: AtomicUsize::new(0), most }) })
    }
}

/// `t` with every text in it as a decimal of [`TEXT`] digits.
fn bytes(t: &TypePtr) -> Result<TypePtr> {
    let info = t.get_basic_info();
    let repetition = info.repetition();
    Ok(Arc::new(match &**t {
        SchemaType::PrimitiveType { .. } => {
            if t.get_physical_type() != Type::BYTE_ARRAY || !matches!(info.converted_type(), ConvertedType::UTF8 | ConvertedType::ENUM | ConvertedType::JSON) {
                return Ok(t.clone());
            }
            let plain = || SchemaType::primitive_type_builder(info.name(), Type::BYTE_ARRAY).with_repetition(repetition);
            // Should a later crate refuse those digits, the text shows as its bytes, not as damage.
            plain().with_converted_type(ConvertedType::DECIMAL).with_precision(TEXT).with_scale(0).build().or_else(|_| plain().build())?
        }
        SchemaType::GroupType { fields, .. } => {
            let fields = fields.iter().map(bytes).collect::<Result<_>>()?;
            SchemaType::group_type_builder(info.name()).with_repetition(repetition).with_logical_type(info.logical_type_ref().cloned()).with_converted_type(info.converted_type()).with_fields(fields).build()?
        }
    }))
}

impl RowGroupReader for Group {
    fn metadata(&self) -> &RowGroupMetaData {
        &self.meta
    }
    fn num_columns(&self) -> usize {
        self.meta.num_columns()
    }
    fn get_column_page_reader(&self, i: usize) -> Result<Box<dyn PageReader>> {
        let column = self.meta.column(i);
        let chunk = Arc::new(Chunk { file: self.file.clone(), count: self.count.clone(), reads: Mutex::new([0; 2]), unpacked: AtomicU64::new(UNSAID) });
        let pages = SerializedPageReader::new(chunk.clone(), column, self.meta.num_rows().max(0) as usize, None)?;
        let descr = column.column_descr_ptr();
        let parts = descr.path().parts();
        // The crate copies a group's field names for each of its values: all below the top level.
        let value = VALUE + parts[1..].iter().map(|name| name.len() + NAME).sum::<usize>();
        Ok(Box::new(Pages { pages, chunk, codec: self.codecs[i], descr, value, dictionary: None, fixed: None, row: 0, longest: None }))
    }
    fn get_column_bloom_filter(&self, _: usize) -> Option<&parquet::bloom_filter::Sbbf> {
        None
    }
    fn get_row_iter(&self, projection: Option<SchemaType>) -> Result<RowIter<'_>> {
        RowIter::from_row_group(projection, self)
    }
}

/// How many bytes are held now, and how many may be.
struct Count {
    now: AtomicUsize,
    most: usize,
}

/// Memory counted until this is dropped.
struct Held(usize, Arc<Count>);

impl Held {
    /// Counts `n` times `size` bytes; refused when all that is held is then more than it may be.
    fn new(n: usize, size: usize, count: &Arc<Count>) -> Result<Self> {
        let bytes = n.saturating_mul(size);
        // One thread reads a field.
        let now = count.now.load(Relaxed).saturating_add(bytes);
        if now > count.most {
            return Err(said_so(crate::t!("preview.parquet_too_much", "mb" => (count.most >> 20).to_string())));
        }
        count.now.store(now, Relaxed);
        Ok(Self(bytes, count.clone()))
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        self.1.now.fetch_sub(self.0, Relaxed);
    }
}

/// A page, counted as long as anything points into it.
struct HeldPage<T>(T, #[allow(dead_code)] Held);

impl<T: AsRef<[u8]>> AsRef<[u8]> for HeldPage<T> {
    fn as_ref(&self) -> &[u8] {
        self.0.as_ref()
    }
}

/// The file as the crate reads a column's pages from it: a page's header, then its bytes. What
/// the header says the page unpacks to is noted on the way, as a page does not tell it.
struct Chunk {
    file: Arc<File>,
    count: Arc<Count>,
    /// Where the last two reads began: at a page's header, and maybe again where it ends.
    reads: Mutex<[u64; 2]>,
    unpacked: AtomicU64,
}

impl Length for Chunk {
    fn len(&self) -> u64 {
        self.file.len()
    }
}

impl ChunkReader for Chunk {
    type T = <File as ChunkReader>::T;
    fn get_read(&self, start: u64) -> Result<Self::T> {
        let mut reads = self.reads.lock().unwrap_or_else(|e| e.into_inner());
        *reads = [reads[1], start];
        self.file.get_read(start)
    }
    fn get_bytes(&self, start: u64, length: usize) -> Result<Bytes> {
        // The header's first fields in Thrift's compact protocol: the page's type, its size
        // unpacked, its size in the file, each a head byte and a varint.
        let reads = *self.reads.lock().unwrap_or_else(|e| e.into_inner());
        let header = reads.into_iter().rfind(|&at| at < start).unwrap_or(0);
        let mut head = [0; 24];
        let n = self.file.get_read(header)?.take(head.len() as u64).read(&mut head)?;
        self.unpacked.store(said(&head[..n]).unwrap_or(UNSAID), Relaxed);
        // Room is made for `length` bytes before they are read.
        if start.saturating_add(length as u64) > self.file.len() {
            return Err(refused("A page says it is larger than the file"));
        }
        let held = Held::new(length, 1, &self.count)?;
        Ok(Bytes::from_owner(HeldPage(self.file.get_bytes(start, length)?, held)))
    }
}

/// The size unpacked a page's header says.
fn said(header: &[u8]) -> Option<u64> {
    let mut at = 0;
    let mut field = || {
        (*header.get(at)? == 0x15).then_some(())?;
        at += 1;
        varint(header, &mut at).map(|n| n >> 1)
    };
    field()?;
    field()
}

fn varint(b: &[u8], at: &mut usize) -> Option<u64> {
    let mut n = 0;
    for shift in (0..64).step_by(7) {
        let byte = *b.get(*at)?;
        *at += 1;
        n |= u64::from(byte & 0x7f) << shift;
        if byte & 0x80 == 0 {
            return Some(n);
        }
    }
    None
}

/// Numbers packed by their differences: blocks in `parts` of `each`, every block its least
/// difference, the width of each part, and the parts. A few bytes may say there are billions, so
/// they are never all held.
#[derive(Clone)]
struct Numbers<'a> {
    data: &'a [u8],
    /// Where the next block or part starts.
    at: usize,
    each: usize,
    parts: usize,
    left: usize,
    value: i64,
    least: i64,
    widths: &'a [u8],
    /// The part under way: the bit its next number is at, how wide, and how many are left.
    bit: usize,
    width: usize,
    part: usize,
}

impl<'a> Numbers<'a> {
    fn new(data: &'a [u8]) -> Option<Self> {
        let mut at = 0;
        let mut field = || varint(data, &mut at);
        let (block, parts, left, first) = (field()?, field()?, field()?, field()?);
        let each = block.checked_div(parts).filter(|&n| n > 0)?;
        let (each, parts, left) = (each.try_into().ok()?, parts.try_into().ok()?, left.try_into().ok()?);
        // The first number stands alone: as the last of a part.
        Some(Self { data, at, each, parts, left, value: 0, least: signed(first), widths: &[], bit: 0, width: 0, part: 1 })
    }

    /// The next one, which is a length.
    fn next(&mut self) -> Option<usize> {
        self.left = self.left.checked_sub(1)?;
        if self.part == 0 {
            if self.widths.is_empty() {
                self.least = signed(varint(self.data, &mut self.at)?);
                self.widths = self.data.get(self.at..self.at.checked_add(self.parts)?)?;
                self.at += self.parts;
            }
            let (&width, rest) = self.widths.split_first()?;
            self.widths = rest;
            (self.bit, self.width, self.part) = (self.at * 8, width.into(), self.each);
            self.at = self.at.checked_add(self.each.checked_mul(self.width)? / 8).filter(|&n| n <= self.data.len())?;
        }
        self.part -= 1;
        let more = bits(self.data, self.bit, self.width)?;
        self.bit += self.width;
        self.value = self.value.wrapping_add(self.least).wrapping_add(more as i64);
        // Numbers of 32 bits, whose differences may wrap.
        usize::try_from(self.value as i32).ok()
    }
}

fn signed(n: u64) -> i64 {
    (n >> 1) as i64 ^ -((n & 1) as i64)
}

/// The number of `width` bits at `bit`.
fn bits(data: &[u8], bit: usize, width: usize) -> Option<u64> {
    if width > 32 {
        return None;
    }
    let bytes = data.get(bit / 8..(bit + width).div_ceil(8))?;
    let n = bytes.iter().rev().fold(0, |n, &b| n << 8 | u64::from(b));
    Some(n >> (bit % 8) & ((1 << width) - 1))
}

/// The levels `data` of `count` values, `width` bits each: runs of one level, and groups of eight.
/// `each` gets a level and how often it follows.
fn levels(data: &[u8], width: usize, mut count: usize, mut each: impl FnMut(u64, usize)) {
    let mut at = 0;
    while count > 0 {
        // Cut short: the crate says so itself.
        let Some(head) = varint(data, &mut at) else { return };
        let n = usize::try_from(head >> 1).unwrap_or(usize::MAX);
        if head & 1 == 0 {
            let Some(level) = bits(data, at * 8, width) else { return };
            at += width.div_ceil(8);
            each(level, n.min(count));
            count -= n.min(count);
        } else {
            let n = n.saturating_mul(8).min(count);
            for i in 0..n {
                let Some(level) = bits(data, at * 8 + i * width, width) else { return };
                each(level, 1);
            }
            count -= n;
            at += n.div_ceil(8) * width;
        }
    }
}

/// The texts of a page that packs their lengths by their differences, and what each shares with
/// the one before, as plain ones after the page's first `at` bytes.
fn plain(encoding: Encoding, page: &[u8], at: usize, fixed: Option<usize>, count: &Arc<Count>) -> Result<Bytes> {
    let broken = || refused("A page's lengths are broken");
    let end = |mut n: Numbers| {
        while n.left > 0 {
            n.next()?;
        }
        Some(n.at)
    };
    let (levels, data) = page.split_at(at);
    // Every text takes four bytes at least: refused before a few bytes of billions are walked.
    let numbers = |data| {
        let n = Numbers::new(data).ok_or_else(broken)?;
        Held::new(n.left, 4, count).map(|_| n)
    };
    let shared = match encoding {
        Encoding::DELTA_BYTE_ARRAY => Some(numbers(data)?),
        _ => None,
    };
    let data = &data[shared.clone().map_or(Some(0), end).ok_or_else(broken)?..];
    let own = numbers(data)?;
    let mut rest = &data[end(own.clone()).ok_or_else(broken)?..];
    if shared.as_ref().is_some_and(|s| s.left != own.left) {
        return Err(broken());
    }
    let lengths = || {
        let (mut shared, mut own) = (shared.clone(), own.clone());
        std::iter::from_fn(move || Some((shared.as_mut().map_or(Some(0), Numbers::next)?, own.next()?)))
    };
    let size = lengths().fold(at, |size, (shared, own)| size.saturating_add(4 + shared + own));
    let held = Held::new(size, 1, count)?;
    let (mut out, mut before) = (Vec::with_capacity(size), 0);
    out.extend_from_slice(levels);
    for (shared, own) in lengths() {
        let (text, more) = rest.split_at_checked(own).ok_or_else(broken)?;
        rest = more;
        if shared > before || fixed.is_some_and(|n| n != shared + own) {
            return Err(broken());
        }
        let last = out.len() - before;
        before = shared + own;
        if fixed.is_none() {
            out.extend((before as u32).to_le_bytes());
        }
        out.extend_from_within(last..last + shared);
        out.extend_from_slice(text);
    }
    Ok(Bytes::from_owner(HeldPage(out, held)))
}

/// Unpacks `data` into all of `out`; refused when it is less, or goes on.
fn unpack(codec: Compression, data: &[u8], out: &mut [u8]) -> Result<()> {
    let all = |n: usize, out: &[u8]| if n == out.len() { Ok(()) } else { Err(refused("A page unpacks to less than it says")) };
    match codec {
        Compression::UNCOMPRESSED => return Err(refused("A page is not packed")),
        Compression::GZIP(_) => exactly(&mut flate2::read::MultiGzDecoder::new(data), out)?,
        Compression::BROTLI(_) => {
            // An extension with a window of up to 1 GB, which Parquet does not use.
            if data.first().is_some_and(|b| b & 0x7f == 0x11) {
                return Err(said_so(crate::t!("preview.parquet_brotli_window")));
            }
            exactly(&mut brotli::Decompressor::new(data, 4096), out)?;
        }
        Compression::ZSTD(_) => {
            // A page may be several frames.
            let (mut data, mut out) = (data, out);
            while !out.is_empty() {
                let mut frame = ruzstd::decoding::StreamingDecoder::new(&mut data).map_err(|e| refused(e.to_string()))?;
                while !out.is_empty() {
                    match frame.read(out)? {
                        0 => break,
                        n => out = &mut out[n..],
                    }
                }
                if out.is_empty() && frame.read(&mut [0])? > 0 {
                    return Err(refused("A page unpacks to more than it says"));
                }
            }
            if !data.is_empty() {
                return Err(refused("A page unpacks to more than it says"));
            }
        }
        Compression::SNAPPY => {
            if snap::raw::decompress_len(data)? != out.len() {
                return Err(refused("A page unpacks to another size than it says"));
            }
            all(snap::raw::Decoder::new().decompress(data, out)?, out)?;
        }
        Compression::LZ4_RAW => all(lz4(data, out)?, out)?,
        // Hadoop's frames, as the format means by it; old writers wrote LZ4's own, or none.
        Compression::LZ4 => hadoop(data, out).or_else(|_| exactly(&mut lz4_flex::frame::FrameDecoder::new(data), out)).or_else(|_| all(lz4(data, out)?, out))?,
        Compression::LZO => return Err(said_so(crate::t!("preview.parquet_codec", "codec" => "LZO"))),
    }
    Ok(())
}

/// All of `from` in `out`.
fn exactly(from: &mut impl Read, out: &mut [u8]) -> Result<()> {
    from.read_exact(out)?;
    match from.read(&mut [0])? {
        0 => Ok(()),
        _ => Err(refused("A page unpacks to more than it says")),
    }
}

fn lz4(data: &[u8], out: &mut [u8]) -> Result<usize> {
    lz4_flex::block::decompress_into(data, out).map_err(|e| refused(e.to_string()))
}

/// Blocks of LZ4 as Hadoop frames them: each its size unpacked and packed, then itself.
fn hadoop(mut data: &[u8], mut out: &mut [u8]) -> Result<()> {
    let cut = || refused("An LZ4 block is cut short");
    while !data.is_empty() {
        let (head, rest) = data.split_at_checked(8).ok_or_else(cut)?;
        let size = |at: usize| u32::from_be_bytes([head[at], head[at + 1], head[at + 2], head[at + 3]]) as usize;
        let (block, rest) = rest.split_at_checked(size(4)).ok_or_else(cut)?;
        let (to, more) = out.split_at_mut_checked(size(0)).ok_or_else(cut)?;
        if lz4(block, to)? != to.len() {
            return Err(cut());
        }
        (data, out) = (rest, more);
    }
    if out.is_empty() { Ok(()) } else { Err(cut()) }
}

/// A column's pages, unpacked and counted.
struct Pages {
    pages: SerializedPageReader<Chunk>,
    chunk: Arc<Chunk>,
    codec: Compression,
    descr: ColumnDescPtr,
    /// What a value takes in a row.
    value: usize,
    dictionary: Option<Held>,
    /// The room the crate makes for a page's fixed-length values.
    fixed: Option<Held>,
    /// How many values the row under way has so far, and what the longest of this page takes.
    row: usize,
    longest: Option<Held>,
}

impl Pages {
    /// `packed` unpacked after its first `levels` bytes, which are not packed.
    fn unpacked(&self, packed: Bytes, levels: usize) -> Result<Bytes> {
        if self.codec == Compression::UNCOMPRESSED {
            return Ok(packed);
        }
        let broken = || refused("A page's sizes are broken");
        let size = usize::try_from(self.chunk.unpacked.load(Relaxed)).ok().filter(|&n| n >= levels).ok_or_else(broken)?;
        let (plain, data) = packed.split_at_checked(levels).ok_or_else(broken)?;
        let held = Held::new(size, 1, &self.chunk.count)?;
        let mut out = vec![0; size];
        out[..levels].copy_from_slice(plain);
        // A page of nulls alone may have nothing to unpack.
        if size > levels {
            unpack(self.codec, data, &mut out[levels..])?;
        }
        Ok(Bytes::from_owner(HeldPage(out, held)))
    }

    /// The `page`, whose values start at `at`, and how these are encoded; its longest row counted
    /// by its repetition levels.
    fn data(&mut self, page: Bytes, at: usize, count: usize, encoding: Encoding, repeated: Range<usize>) -> Result<(Bytes, Encoding)> {
        if page.len() < at {
            return Err(refused("A page ends in its levels"));
        }
        // The crate makes room for fixed-length values before it reads them: split into byte
        // streams, or plain ones with the lengths old writers put in front.
        self.fixed = None;
        let copied = encoding == Encoding::BYTE_STREAM_SPLIT || encoding == Encoding::PLAIN && page.len() - at != count.saturating_mul(self.width());
        self.fixed = Some(Held::new(if copied { count } else { 0 }, self.width(), &self.chunk.count)?);
        let most = self.descr.max_rep_level();
        if most > 0 {
            let (mut row, mut longest) = (self.row, self.row);
            levels(page.get(repeated).unwrap_or_default(), most.ilog2() as usize + 1, count, |level, n| {
                row = if level == 0 { 1 } else { row.saturating_add(n) };
                longest = longest.max(row);
            });
            self.longest = None;
            self.longest = Some(Held::new(longest, self.value, &self.chunk.count)?);
            self.row = row;
        }
        Ok(match encoding {
            Encoding::DELTA_LENGTH_BYTE_ARRAY | Encoding::DELTA_BYTE_ARRAY => {
                let fixed = (self.descr.physical_type() == Type::FIXED_LEN_BYTE_ARRAY).then(|| self.descr.type_length().max(0) as usize);
                (plain(encoding, &page, at, fixed, &self.chunk.count)?, Encoding::PLAIN)
            }
            _ => (page, encoding),
        })
    }

    /// The length of a fixed-length value of the column; none else.
    fn width(&self) -> usize {
        if self.descr.physical_type() == Type::FIXED_LEN_BYTE_ARRAY { self.descr.type_length().max(0) as usize } else { 0 }
    }

    /// The page as the crate decodes it.
    fn checked(&mut self, page: Page) -> Result<Page> {
        Ok(match page {
            Page::DictionaryPage { buf, num_values, encoding, is_sorted } => {
                let buf = self.unpacked(buf, 0)?;
                let copied = if buf.len() == (num_values as usize).saturating_mul(self.width()) { 0 } else { self.width() };
                self.dictionary = Some(Held::new(num_values as usize, size_of::<ByteArray>() + copied, &self.chunk.count)?);
                Page::DictionaryPage { buf, num_values, encoding, is_sorted }
            }
            Page::DataPage { buf, num_values, encoding, def_level_encoding, rep_level_encoding, .. } => {
                let buf = self.unpacked(buf, 0)?;
                let (mut at, mut repeated) = (0usize, 0..0);
                for (max, encoding, lists) in [(self.descr.max_rep_level(), rep_level_encoding, true), (self.descr.max_def_level(), def_level_encoding, false)] {
                    if max == 0 {
                        continue;
                    }
                    if encoding != Encoding::RLE {
                        return Err(said_so(crate::t!("preview.parquet_old_levels")));
                    }
                    let Some(&[a, b, c, d]) = buf.get(at..at.saturating_add(4)) else { return Err(refused("A page ends in its levels")) };
                    let start = at + 4;
                    at = start.saturating_add(u32::from_le_bytes([a, b, c, d]) as usize);
                    if lists {
                        repeated = start..at;
                    }
                }
                let (buf, encoding) = self.data(buf, at, num_values as usize, encoding, repeated)?;
                Page::DataPage { buf, num_values, encoding, def_level_encoding, rep_level_encoding, statistics: None }
            }
            Page::DataPageV2 { buf, num_values, encoding, num_nulls, num_rows, def_levels_byte_len, rep_levels_byte_len, is_compressed, .. } => {
                let repeated = rep_levels_byte_len as usize;
                let levels = repeated.saturating_add(def_levels_byte_len as usize);
                let buf = if is_compressed { self.unpacked(buf, levels)? } else { buf };
                let (buf, encoding) = self.data(buf, levels, num_values as usize, encoding, 0..repeated)?;
                Page::DataPageV2 { buf, num_values, encoding, num_nulls, num_rows, def_levels_byte_len, rep_levels_byte_len, is_compressed: false, statistics: None }
            }
        })
    }
}

impl Iterator for Pages {
    type Item = Result<Page>;
    fn next(&mut self) -> Option<Self::Item> {
        self.get_next_page().transpose()
    }
}

impl PageReader for Pages {
    fn get_next_page(&mut self) -> Result<Option<Page>> {
        let page = self.pages.get_next_page()?;
        page.map(|p| self.checked(p)).transpose()
    }
    fn peek_next_page(&mut self) -> Result<Option<PageMetadata>> {
        self.pages.peek_next_page()
    }
    fn skip_next_page(&mut self) -> Result<()> {
        self.pages.skip_next_page()
    }
}
