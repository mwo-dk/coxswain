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
/// The precision an INTERVAL is given, told to the crate as a decimal, which it cannot read.
const INTERVAL: i32 = i32::MAX - 1;
/// The cell of a field that cannot be read, when others of its row can.
const UNREAD: &str = "\u{FFFD}";
/// How many fields of a row group are tried after the first that cannot be read: the rest are
/// not, so that a file of thousands of broken fields costs no more than a few.
const FAILED_MOST: usize = 16;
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
    use parquet::file::metadata::{ParquetMetaDataOptions, ParquetMetaDataReader};
    caught(|| {
        let meta = footer(file)?;
        let shape = shape(&meta, DEEPEST)?;
        if shape.deepest > DEEPEST {
            return Err(said_so(crate::t!("preview.parquet_too_deep", "levels" => DEEPEST.to_string())));
        }
        if shape.held > FOOTER_HOLDS as u64 {
            return Err(said_so(crate::t!("preview.parquet_footer_too_much", "mb" => (FOOTER_HOLDS >> 20).to_string())));
        }
        // The crate builds the schema, found within the bounds, and is given it to read the rest.
        let schema = ParquetMetaDataReader::decode_schema(&meta)?;
        // Encoding statistics as a mask, not a list: the count does not charge for them.
        let options = ParquetMetaDataOptions::new().with_schema(schema).with_encoding_stats_as_mask(true);
        ParquetMetaDataReader::decode_metadata_with_options(&meta, Some(&options))
    })
}

/// What reading `file`'s footer is counted to hold, for the tests that measure it.
#[doc(hidden)]
pub fn footer_held(file: &File) -> Option<u64> {
    footer(file).ok().and_then(|meta| shape(&meta, DEEPEST).ok()).map(|s| s.held)
}

/// How deeply a file's fields may nest. The crate builds a schema, and later its rows, by
/// recursion, so groups nested some thousands deep end the program by overflowing the stack
/// (#1550). Lists of maps of groups that writers make stay well below. The terminal app opens a
/// file on its main thread, 1 MB on Windows: at this depth a release build takes some 100 KB of
/// it and a debug build about 576 KB, and the tests open and read this depth on a thread of 1 MB.
pub const DEEPEST: usize = 100;

/// What the crate makes of a footer is bounded by what it will hold ([`FOOTER_HOLDS`]), counted
/// before it reads it ([`shape`]). The crate makes room for a list by the length its header says,
/// before it reads it, and holds each part of a footer several times over: a column chunk of some
/// 150 bytes in the file takes 424, a key and value of 3 bytes 48, a row group of 7 bytes some
/// 200, and every column a copy of the names of the groups above it, which the preview copies
/// twice more. So every list is read to its end first, and what each part will take is added up,
/// with some to spare; the tests check the count against what is held.
///
/// The footer itself is read whole first, at most this long: one that says it is near 4 GB would
/// ask for all of it at once, which ends the program. Writers' footers take some kilobytes; 2,000
/// columns in 300 row groups take some 50 to 100 MB, counted as about 400 MB.
pub const FOOTER: u64 = 256 << 20;
/// The most that reading a footer may hold at once, the footer itself included, each allocation
/// as the allocator takes it; the tests measure that the count is never below what it holds. With
/// pyarrow's statistics for every column, about 2,300 columns in 300 row groups is the edge.
pub const FOOTER_HOLDS: usize = 512 << 20;

/// `file`'s footer, the Thrift compact FileMetaData before its last 8 bytes.
fn footer(file: &File) -> Result<Vec<u8>> {
    use std::io::{Seek, SeekFrom};
    let mut f = file.try_clone()?;
    let size = f.seek(SeekFrom::End(0))?;
    let mut tail = [0; 8];
    if size < 8 {
        return Err(refused("no footer"));
    }
    f.seek(SeekFrom::End(-8))?;
    f.read_exact(&mut tail)?;
    let len = u64::from(u32::from_le_bytes([tail[0], tail[1], tail[2], tail[3]]));
    if tail[4..] != *b"PAR1" || len + 8 > size {
        return Err(refused("no Parquet footer"));
    }
    if len > FOOTER {
        return Err(said_so(crate::t!("preview.parquet_footer_too_large", "mb" => (FOOTER >> 20).to_string())));
    }
    let mut meta = vec![0; len as usize];
    f.seek(SeekFrom::Start(size - 8 - len))?;
    f.read_exact(&mut meta)?;
    Ok(meta)
}

/// What a footer holds, as far as the crate would make room for it.
struct Shape {
    /// How deeply its schema nests, the root 0; once past the most asked, no further.
    deepest: usize,
    /// What the crate and the preview will hold of it, in bytes, as counted by [`Thrift::held`].
    held: u64,
}

/// The [`Shape`] of the Thrift compact FileMetaData `meta`, read whole, without recursion over
/// what the file says, in steps bounded by `meta`'s length. The walk stops past `most` levels. The
/// schema's list of elements is flat: each group says how many follow as its children, so a stack
/// of the children left of each open group gives the depth, and the length of the names above.
///
/// The crate reads a field by the type its id declares, whatever type the field says it has, and
/// makes room for a list by the length its header says before it reads it. So this reads every
/// field as the crate does, and every element of every list, and refuses what the two might read
/// apart: a field whose type is not the declared one, a field the crate would pass over, fields
/// not in increasing order, and a list cut short.
fn shape(meta: &[u8], most: usize) -> Result<Shape> {
    let mut t = Thrift { bytes: meta, held: 0, columns: 0 };
    let mut shape = Shape { deepest: 0, held: meta.len() as u64 };
    let mut last = 0;
    while let Some((ty, id)) = t.field(last)? {
        if id <= last {
            return Err(refused("fields out of order"));
        }
        match (id, ty) {
            (1, I32) => _ = t.int()?,
            (2, LIST | SET) => {
                // Each group open: the children it has left, and its name's part of a path.
                let mut open = Vec::<(u64, u64)>::new();
                let mut path = 0;
                let count = t.list(STRUCT)?;
                for i in 0..count {
                    if let Some((left, _)) = open.last_mut() {
                        *left -= 1;
                    }
                    shape.deepest = shape.deepest.max(open.len());
                    if shape.deepest > most {
                        return Ok(shape);
                    }
                    let (mut children, mut typed, mut name) = (0, false, 0);
                    t.fields(ELEMENT, &mut |id, v| match id {
                        // The low 32 bits; the crate refuses a number that needs more.
                        5 => children = v as i32,
                        1 => typed = true,
                        4 => name = v as u64,
                        _ => {}
                    })?;
                    // The element as read, as a node of the tree with its name, and the name in
                    // the preview's list of fields.
                    t.held += ELEMENT_HOLDS + 2 * block(name);
                    // The root is in no path.
                    let part = if i == 0 { 0 } else { PART_HOLDS + block(name) };
                    if children > 0 {
                        // The crate makes room for the children it is told of before it reads
                        // them, at every level; there are never more than the elements left.
                        if children as u64 >= count - i {
                            return Err(refused("more children than elements"));
                        }
                        t.held += block(8 * children as u64);
                        open.push((children as u64, part));
                        path += part;
                    } else if typed && i > 0 {
                        // A column: its path in the crate, and in the preview's list of types twice
                        // (the path joined, then with its type), and once more to spare.
                        t.held += COLUMN_HOLDS + 4 * (path + part);
                        t.columns += 1;
                    }
                    while let Some(&(0, part)) = open.last() {
                        open.pop();
                        path -= part;
                    }
                }
                if !open.is_empty() {
                    return Err(refused("a group short of its children"));
                }
            }
            (3, I64) => _ = t.int()?,
            (4, LIST | SET) => t.value(Kind::List(&ROW_GROUP, ROW_GROUP_HOLDS))?,
            (5, LIST | SET) => t.value(Kind::List(&KEY_VALUE, 64))?,
            (6, BINARY) => t.value(Kind::Binary)?,
            (7, LIST | SET) => t.value(Kind::List(&COLUMN_ORDER, 8))?,
            _ => return Err(refused("a field the crate reads otherwise")),
        }
        last = id;
    }
    // Nothing may follow: the crate reads no further.
    if !t.bytes.is_empty() {
        return Err(refused("bytes after the footer's end"));
    }
    shape.held += t.held;
    Ok(shape)
}

// Thrift compact types.
const BOOL_TRUE: u8 = 1;
const BOOL_FALSE: u8 = 2;
const I32: u8 = 5;
const I64: u8 = 6;
const BINARY: u8 = 8;
const LIST: u8 = 9;
const SET: u8 = 10;
const STRUCT: u8 = 12;

/// A value as the crate declares it.
#[derive(Clone, Copy)]
enum Kind {
    Bool,
    Byte,
    I16,
    I32,
    I64,
    Double,
    Binary,
    /// A struct of no fields (one byte, its end).
    Empty,
    Struct(&'static [(i16, Kind)]),
    /// A struct of one of these fields.
    Union(&'static [(i16, Kind)]),
    /// A list, and what the crate holds for each element besides its texts.
    List(&'static Kind, u64),
    /// A value the crate holds this much for, besides its texts.
    Held(u64, &'static Kind),
    /// A value the crate reads past and does not keep.
    Skipped(&'static Kind),
    /// A column's statistics, whose min and max the crate keeps, once each.
    Statistics,
    /// A row group's column chunks, one for each column of the schema.
    Columns,
}

impl Kind {
    /// Its Thrift compact type.
    fn wire(self) -> u8 {
        match self {
            Kind::Bool => BOOL_TRUE,
            Kind::Byte => 3,
            Kind::I16 => 4,
            Kind::I32 => I32,
            Kind::I64 => I64,
            Kind::Double => 7,
            Kind::Binary => BINARY,
            Kind::Empty | Kind::Struct(_) | Kind::Union(_) | Kind::Statistics => STRUCT,
            Kind::List(..) | Kind::Columns => LIST,
            Kind::Held(_, of) | Kind::Skipped(of) => of.wire(),
        }
    }
}

use Kind::{Binary as B, Bool as Z, Double as D, Empty as E, I32 as N, I64 as L};

/// SchemaElement: type, type_length, repetition_type, name, num_children, converted_type, scale,
/// precision, field_id, logical_type.
const ELEMENT: &[(i16, Kind)] = &[(1, N), (2, N), (3, N), (4, B), (5, N), (6, N), (7, N), (8, N), (9, N), (10, Kind::Union(LOGICAL_TYPES))];
const TIME_UNIT: Kind = Kind::Union(&[(1, E), (2, E), (3, E)]);
/// The LogicalType union, as the crate knows it: decimal, time and timestamp, integer, variant,
/// geometry, geography; the rest are empty.
const LOGICAL_TYPES: &[(i16, Kind)] = &[
    (1, E),
    (2, E),
    (3, E),
    (4, E),
    (5, Kind::Struct(&[(1, N), (2, N)])),
    (6, E),
    (7, Kind::Struct(&[(1, Z), (2, TIME_UNIT)])),
    (8, Kind::Struct(&[(1, Z), (2, TIME_UNIT)])),
    (10, Kind::Struct(&[(1, Kind::Byte), (2, Z)])),
    (11, E),
    (12, E),
    (13, E),
    (14, E),
    (15, E),
    (16, Kind::Struct(&[(1, Kind::Byte)])),
    (17, Kind::Struct(&[(1, B)])),
    (18, Kind::Struct(&[(1, B), (2, N)])),
    (19, E),
];
const KEY_VALUE: Kind = Kind::Struct(&[(1, B), (2, B)]);
/// ColumnOrder: type-defined, IEEE 754 total order, INT96 timestamps.
const COLUMN_ORDER: Kind = Kind::Union(&[(1, E), (2, E), (3, E)]);
/// RowGroup: columns, total_byte_size, num_rows, sorting_columns, file_offset,
/// total_compressed_size, ordinal.
const ROW_GROUP: Kind = Kind::Struct(&[(1, Kind::Columns), (2, L), (3, L), (4, Kind::Held(48, &Kind::List(&Kind::Struct(&[(1, N), (2, Z), (3, Z)]), 8))), (5, L), (6, L), (7, Kind::I16)]);
/// ColumnChunk: file_path, file_offset, meta_data, offset_index_offset and _length,
/// column_index_offset and _length; no encryption, which this build of the crate does not read.
/// What the crate holds for a column chunk besides its texts and lists.
const COLUMN_CHUNK_HOLDS: u64 = 464;
const COLUMN_CHUNK: Kind = Kind::Struct(&[(1, B), (2, L), (3, COLUMN_META), (4, L), (5, N), (6, L), (7, N)]);
/// ColumnMetaData: type, encodings, path_in_schema, codec, num_values, the sizes unpacked and
/// packed, key_value_metadata, the data, index and dictionary pages' offsets, statistics,
/// encoding_stats, the bloom filter's offset and length, size_statistics, geospatial_statistics.
const COLUMN_META: Kind = Kind::Struct(&[
    (1, N),
    // Encodings, kept as a mask; the path, the schema's.
    (2, Kind::Skipped(&Kind::List(&N, 0))),
    (3, Kind::Skipped(&Kind::List(&B, 0))),
    (4, N),
    (5, L),
    (6, L),
    (7, L),
    (8, Kind::Skipped(&Kind::List(&KEY_VALUE, 0))),
    (9, L),
    (10, L),
    (11, L),
    (12, Kind::Statistics),
    // Page encoding statistics, kept as a mask.
    (13, Kind::Skipped(&Kind::List(&Kind::Struct(&[(1, N), (2, N), (3, N)]), 0))),
    (14, L),
    (15, N),
    // Histograms, each a block of its own.
    (16, Kind::Struct(&[(1, L), (2, Kind::Held(48, &Kind::List(&L, 8))), (3, Kind::Held(48, &Kind::List(&L, 8)))])),
    (17, Kind::Held(256, &Kind::Struct(&[(1, Kind::Struct(&[(1, D), (2, D), (3, D), (4, D), (5, D), (6, D), (7, D), (8, D)])), (2, Kind::Held(48, &Kind::List(&N, 4)))]))),
]);
/// Statistics: max, min, null and distinct counts, max_value, min_value, whether they are exact,
/// the count of NaNs.
const STATISTICS: &[(i16, Kind)] = &[(1, B), (2, B), (3, L), (4, L), (5, B), (6, B), (7, Z), (8, Z), (9, L)];

/// What the allocator takes for `n` bytes asked for at once, as glibc gives it (a block of at least
/// 32 bytes, its header, rounded to 16), and somewhat more; nothing for none.
fn block(n: u64) -> u64 {
    if n == 0 { 0 } else { n.max(32).next_multiple_of(16) + 16 }
}

/// What the crate holds for a schema element as read (192) and as a node of its tree (144); for a
/// column besides (its descriptor and lists); for each part of a column's path besides its name.
const ELEMENT_HOLDS: u64 = 336;
const COLUMN_HOLDS: u64 = 160;
const PART_HOLDS: u64 = 32;
/// A row group's metadata (96 bytes), which the crate holds twice as it reads them, and its list
/// of column chunks' block.
const ROW_GROUP_HOLDS: u64 = 256;

/// The Thrift compact protocol, read from a footer, and what the crate will hold of what is read.
struct Thrift<'m> {
    bytes: &'m [u8],
    held: u64,
    /// The schema's columns, as many as each row group must list.
    columns: u64,
}

impl Thrift<'_> {
    fn byte(&mut self) -> Result<u8> {
        let (&b, rest) = self.bytes.split_first().ok_or_else(|| refused("past the footer"))?;
        self.bytes = rest;
        Ok(b)
    }

    fn pass(&mut self, n: u64) -> Result<()> {
        self.bytes = usize::try_from(n).ok().and_then(|n| self.bytes.get(n..)).ok_or_else(|| refused("past the footer"))?;
        Ok(())
    }

    fn varint(&mut self) -> Result<u64> {
        let mut v = 0;
        for shift in (0..64).step_by(7) {
            let b = self.byte()?;
            v |= u64::from(b & 0x7f) << shift;
            if b & 0x80 == 0 {
                return Ok(v);
            }
        }
        Err(refused("varint too long"))
    }

    fn int(&mut self) -> Result<i64> {
        let v = self.varint()?;
        Ok((v >> 1) as i64 ^ -((v & 1) as i64))
    }

    /// The next field of a struct after field `last`, as the crate reads it: its type and id;
    /// `None` at its end.
    fn field(&mut self, last: i16) -> Result<Option<(u8, i16)>> {
        let b = self.byte()?;
        if b & 0x0f == 0 {
            return Ok(None);
        }
        let id = match b >> 4 {
            0 => self.int()? as i16,
            delta => last.checked_add(i16::from(delta)).ok_or_else(|| refused("field id overflows"))?,
        };
        Ok(Some((b & 0x0f, id)))
    }

    /// A text or binary, which the crate copies: its length.
    fn binary(&mut self) -> Result<u64> {
        let n = self.varint()?;
        if n > i32::MAX as u64 {
            return Err(refused("a binary too long"));
        }
        self.pass(n)?;
        Ok(n)
    }

    /// The length of a list (or set) of the Thrift type `of`, as the crate reads its header.
    fn list(&mut self, of: u8) -> Result<u64> {
        let b = self.byte()?;
        let n = if b >> 4 == 15 { self.varint()? } else { u64::from(b >> 4) };
        if n > i32::MAX as u64 || (n > 0 && b & 0x0f != of) {
            return Err(refused("a list of something else"));
        }
        Ok(n)
    }

    /// A struct of the fields `declared`, each with its declared type, in increasing order;
    /// `each` is told its integers.
    fn fields(&mut self, declared: &[(i16, Kind)], each: &mut dyn FnMut(i16, i64)) -> Result<()> {
        let mut last = 0;
        while let Some((ty, id)) = self.field(last)? {
            let kind = match declared.iter().find(|d| d.0 == id) {
                Some(&(_, kind)) if id > last && (ty == kind.wire() || matches!((kind, ty), (Kind::Bool, BOOL_FALSE) | (Kind::List(..), SET))) => kind,
                _ => return Err(refused("a field of another type, unknown, or out of order")),
            };
            match kind {
                // A struct's boolean is in its type.
                Kind::Bool => {}
                Kind::I16 | Kind::I32 | Kind::I64 => each(id, self.int()?),
                Kind::Binary => {
                    let n = self.binary()?;
                    self.held += block(n);
                    each(id, n as i64)
                }
                _ => self.value(kind)?,
            }
            last = id;
        }
        Ok(())
    }

    /// A value of `kind`, as an element of a list or a field's value; a struct's boolean is not.
    /// The declared kinds nest a few deep, whatever the file says.
    fn value(&mut self, kind: Kind) -> Result<()> {
        match kind {
            Kind::Bool | Kind::Byte => self.pass(1),
            Kind::I16 | Kind::I32 | Kind::I64 => self.varint().map(drop),
            Kind::Double => self.pass(8),
            Kind::Binary => {
                let n = self.binary()?;
                self.held += block(n);
                Ok(())
            }
            Kind::Empty => match self.byte()? {
                0 => Ok(()),
                _ => Err(refused("an empty struct with fields")),
            },
            Kind::Struct(declared) => self.fields(declared, &mut |_, _| {}),
            Kind::Union(members) => {
                let Some((ty, id)) = self.field(0)? else {
                    return Err(refused("an empty union"));
                };
                match members.iter().find(|m| m.0 == id) {
                    Some(&(_, kind)) if ty == kind.wire() => self.value(kind)?,
                    _ => return Err(refused("a union member the crate passes over")),
                }
                match self.field(id)? {
                    None => Ok(()),
                    Some(_) => Err(refused("a union of two")),
                }
            }
            // Every element is read, so a list longer than its bytes is refused here, before
            // the crate makes room for it.
            Kind::List(of, each) => {
                for _ in 0..self.list(of.wire())? {
                    self.held += each;
                    self.value(*of)?;
                }
                Ok(())
            }
            Kind::Held(n, of) => {
                self.held += n;
                self.value(*of)
            }
            Kind::Skipped(of) => {
                let held = self.held;
                self.value(*of)?;
                self.held = held;
                Ok(())
            }
            Kind::Statistics => {
                let held = self.held;
                let mut len = [0; 7];
                self.fields(STATISTICS, &mut |id, v| {
                    if let Some(l) = len.get_mut(id as usize) {
                        *l = v as u64;
                    }
                })?;
                // The crate copies min_value, or min when there is none; max likewise.
                self.held = held + block(len[1].max(len[5])) + block(len[2].max(len[6]));
                Ok(())
            }
            Kind::Columns => {
                // The crate makes room for the schema's columns in each row group before it reads
                // its list, then refuses a list of another length.
                if self.list(STRUCT)? != self.columns {
                    return Err(refused("a row group of other columns than the schema's"));
                }
                for _ in 0..self.columns {
                    self.held += COLUMN_CHUNK_HOLDS;
                    self.value(COLUMN_CHUNK)?;
                }
                Ok(())
            }
        }
    }
}

/// The cells of the `rows` of a row group of `file`, by their numbers in it, in order; each cut
/// to `chars`. Reading a field holds no more than about `most` bytes ([`MOST`]).
pub fn cells(file: &Arc<File>, group: &RowGroupMetaData, rows: &[u64], chars: usize, most: usize) -> std::result::Result<Vec<Vec<String>>, String> {
    let fields = group.schema_descr().root_schema().get_fields().len();
    let mut out: Vec<Vec<String>> = vec![vec![]; rows.len()];
    let (mut first, mut failed) = (None, 0);
    for i in 0..fields {
        let read = if failed < FAILED_MOST { caught(|| column(file, group, i, rows, chars, most, &mut out)) } else { Err(String::new()) };
        if let Err(e) = read {
            first.get_or_insert(e);
            failed += 1;
            for row in &mut out {
                row.truncate(i);
                row.push(UNREAD.into());
            }
        }
    }
    match first {
        Some(e) if failed == fields => Err(e),
        _ => Ok(out),
    }
}

fn column(file: &Arc<File>, group: &RowGroupMetaData, i: usize, rows: &[u64], chars: usize, most: usize, out: &mut [Vec<String>]) -> Result<()> {
    #[cfg(test)]
    tests::TRIED.set(tests::TRIED.get() + 1);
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
            Field::Decimal(d) if d.precision() == INTERVAL => self.interval(d.data()),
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

    /// An INTERVAL's months, days and milliseconds as an ISO 8601 duration.
    fn interval(&mut self, data: &[u8]) -> std::fmt::Result {
        if data.len() != 12 {
            return self.write_str(UNREAD);
        }
        let n = |at: usize| u32::from_le_bytes([data[at], data[at + 1], data[at + 2], data[at + 3]]);
        let (m, d, ms) = (n(0), n(4), u64::from(n(8)));
        let (years, months) = (m / 12, m % 12);
        let (h, min, s, frac) = (ms / 3_600_000, ms / 60_000 % 60, ms / 1000 % 60, ms % 1000);
        self.write_char('P')?;
        for (n, unit) in [(years, 'Y'), (months, 'M'), (d, 'D')] {
            if n > 0 {
                write!(self, "{n}{unit}")?;
            }
        }
        if ms == 0 && m == 0 && d == 0 {
            return self.write_str("T0S");
        }
        if ms > 0 {
            self.write_char('T')?;
            for (n, unit) in [(h, 'H'), (min, 'M')] {
                if n > 0 {
                    write!(self, "{n}{unit}")?;
                }
            }
            match frac {
                0 if s > 0 => write!(self, "{s}S")?,
                0 => {}
                _ => write!(self, "{s}.{}S", format!("{frac:03}").trim_end_matches('0'))?,
            }
        }
        Ok(())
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
        // A file's own decimal of a mark's digits shows as its bytes: the marks are this reader's.
        SchemaType::PrimitiveType { physical_type, type_length, precision, .. } if info.converted_type() == ConvertedType::DECIMAL && matches!(*precision, TEXT | INTERVAL) => {
            SchemaType::primitive_type_builder(info.name(), *physical_type).with_repetition(repetition).with_length(*type_length).build()?
        }
        SchemaType::PrimitiveType { physical_type: Type::FIXED_LEN_BYTE_ARRAY, type_length: 12, .. } if info.converted_type() == ConvertedType::INTERVAL => {
            // Built as a decimal of one digit, which the builder allows, then given the mark.
            let decimal = SchemaType::primitive_type_builder(info.name(), Type::FIXED_LEN_BYTE_ARRAY).with_repetition(repetition).with_converted_type(ConvertedType::DECIMAL).with_length(12).with_precision(1).with_scale(0).build()?;
            let SchemaType::PrimitiveType { basic_info, physical_type, type_length, scale, .. } = decimal else { unreachable!() };
            SchemaType::PrimitiveType { basic_info, physical_type, type_length, scale, precision: INTERVAL }
        }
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

#[cfg(test)]
mod tests {
    use super::*;
    use parquet::data_type::Int32Type;
    use parquet::file::writer::SerializedFileWriter;

    thread_local! {
        /// How many fields `cells` tried to read on this thread.
        pub(super) static TRIED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    fn temp(name: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!("coxswain-parquet-{}-{name}", std::process::id()))
    }

    /// A file of one row whose one int32 sits `levels` deep, the root's own level not counted.
    fn nested(levels: usize) -> Vec<u8> {
        let mut schema = "required int32 x;".to_string();
        for i in (1..levels).rev() {
            schema = format!("required group g{i} {{ {schema} }}");
        }
        let schema = Arc::new(parquet::schema::parser::parse_message_type(&format!("message m {{ {schema} }}")).unwrap());
        let mut out = vec![];
        let mut w = SerializedFileWriter::new(&mut out, schema, Default::default()).unwrap();
        let mut g = w.next_row_group().unwrap();
        let mut c = g.next_column().unwrap().unwrap();
        c.typed::<Int32Type>().write_batch(&[7], None, None).unwrap();
        c.close().unwrap();
        g.close().unwrap();
        w.close().unwrap();
        out
    }

    /// A list of schema elements: a chain of `levels` groups over an int32, written by hand (the
    /// crate's writer builds a schema by recursion too). A group's num_children has the Thrift
    /// type `children`.
    fn elements(levels: usize, children: u8) -> Vec<u8> {
        let mut meta = vec![0xfc];
        let mut n = levels as u64 + 1;
        while n >= 0x80 {
            meta.push(n as u8 | 0x80);
            n >>= 7;
        }
        meta.push(n as u8);
        // Each: repetition REQUIRED (3), name (4), and a group's one child (5) or an int32 (1).
        for i in 0..=levels {
            if i == levels {
                meta.extend([0x15, 2, 0x25, 0]);
            } else if i > 0 {
                meta.extend([0x35, 0]);
            }
            meta.extend([if i == 0 { 0x48 } else { 0x18 }, 1, b'g']);
            if i < levels {
                meta.extend([0x10 | children, 2]);
            }
            meta.push(0);
        }
        meta
    }

    /// A file of no rows whose footer has version 1, the `schemas` as field 2 each, no rows and
    /// no row groups.
    fn file_of(schemas: &[Vec<u8>]) -> Vec<u8> {
        let mut meta = vec![0x15, 2];
        for (i, schema) in schemas.iter().enumerate() {
            // A second field 2 after field 2 gives its id in full (zigzag 2 = 4).
            meta.extend(if i == 0 { &[0x19][..] } else { &[0x09, 4][..] });
            meta.extend(schema);
        }
        meta.extend([0x16, 0, 0x19, 0x0c, 0]);
        let mut file = b"PAR1".to_vec();
        file.extend(&meta);
        file.extend((meta.len() as u32).to_le_bytes());
        file.extend(b"PAR1");
        file
    }

    fn chain(levels: usize) -> Vec<u8> {
        file_of(&[elements(levels, I32)])
    }

    /// The footer `file` says it has, or as much of it as there is.
    fn footer(file: &[u8]) -> &[u8] {
        let len = u32::from_le_bytes(file[file.len() - 8..file.len() - 4].try_into().unwrap()) as usize;
        &file[(file.len() - 8).saturating_sub(len)..file.len() - 8]
    }

    fn opened(name: &str, bytes: &[u8]) -> std::result::Result<parquet::file::metadata::ParquetMetaData, String> {
        let p = temp(name);
        std::fs::write(&p, bytes).unwrap();
        let got = open(&File::open(&p).unwrap());
        std::fs::remove_file(&p).unwrap();
        got
    }

    /// How deeply `meta`'s schema nests, or `None` past `most`.
    fn depth(meta: &[u8], most: usize) -> Result<Option<usize>> {
        shape(meta, most).map(|s| (s.deepest <= most).then_some(s.deepest))
    }

    /// On a thread of 1 MB: the terminal app opens a file on its main thread, 1 MB on Windows.
    fn on_small_stack<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> T {
        std::thread::Builder::new().stack_size(1 << 20).spawn(work).unwrap().join().unwrap()
    }

    #[test]
    fn a_schema_nested_thousands_deep_is_refused_before_the_crate_reads_it() {
        let too_deep = crate::t!("preview.parquet_too_deep", "levels" => DEEPEST.to_string());
        for levels in [3_000, 100_000, DEEPEST + 1] {
            let file = chain(levels);
            assert_eq!(depth(footer(&file), DEEPEST).unwrap(), None, "{levels}");
            assert_eq!(on_small_stack(move || opened("deep.parquet", &file)).unwrap_err(), too_deep, "{levels}");
        }
        // The hand-written footer is one the crate reads, when shallow.
        let file = chain(5);
        assert_eq!(depth(footer(&file), DEEPEST).unwrap(), Some(5));
        assert_eq!(opened("chain.parquet", &file).unwrap().file_metadata().schema_descr().column(0).path().parts().len(), 5);
    }

    #[test]
    fn a_schema_as_deep_as_allowed_is_read_with_its_rows() {
        let file = nested(DEEPEST);
        assert_eq!(depth(footer(&file), DEEPEST).unwrap(), Some(DEEPEST));
        let cells = on_small_stack(move || {
            let p = temp("deepest.parquet");
            std::fs::write(&p, &file).unwrap();
            let f = Arc::new(File::open(&p).unwrap());
            let all = open(&f).unwrap();
            let got = cells(&f, all.row_group(0), &[0], 1000, MOST);
            std::fs::remove_file(&p).unwrap();
            got.unwrap()
        });
        assert!(cells[0][0].contains('7'), "{cells:?}");
        assert_eq!(opened("deeper.parquet", &nested(DEEPEST + 1)).unwrap_err(), crate::t!("preview.parquet_too_deep", "levels" => DEEPEST.to_string()));
    }

    #[test]
    fn ordinary_nested_schemas_are_measured_as_the_crate_reads_them() {
        let schema = "message m { required int64 id; optional group names (LIST) { repeated group list { optional binary element (UTF8); } } optional group ages (MAP) { repeated group key_value { required binary key (UTF8); optional int32 value; } } optional group l (LIST) { repeated group list { optional group element { optional binary s (UTF8); optional int32 n; } } } required int64 t (TIMESTAMP(MILLIS,true)); required int32 d (DECIMAL(5,2)); required int32 b (INTEGER(8,true)); required int32 day (DATE); required int64 tm (TIME(NANOS,false)); required binary j (JSON); required fixed_len_byte_array(16) u (UUID); }";
        let schema = Arc::new(parquet::schema::parser::parse_message_type(schema).unwrap());
        let mut out = vec![];
        SerializedFileWriter::new(&mut out, schema, Default::default()).unwrap().close().unwrap();
        assert_eq!(depth(footer(&out), DEEPEST).unwrap(), Some(4));
        assert!(opened("ordinary.parquet", &out).is_ok());
    }

    #[test]
    fn damaged_footers_give_an_answer_and_no_panic() {
        let mut files = vec![nested(3), chain(40)];
        let schema = Arc::new(parquet::schema::parser::parse_message_type("message m { optional group l (LIST) { repeated group list { optional binary element (UTF8); } } optional group k (MAP) { repeated group key_value { required binary key (UTF8); optional int32 value; } } }").unwrap());
        let mut out = vec![];
        SerializedFileWriter::new(&mut out, schema, Default::default()).unwrap().close().unwrap();
        files.push(out);
        let mut seed = 0x9e37_79b9_7f4a_7c15_u64;
        let mut random = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        for file in &files {
            let meta = footer(file);
            // Every cut of the footer, and bytes changed anywhere in it, the length too.
            for cut in 0..meta.len() {
                _ = depth(&meta[..cut], DEEPEST);
            }
            for _ in 0..2_000 {
                let mut bad = file.clone();
                for _ in 0..1 + random() % 4 {
                    let at = bad.len() - 1 - (random() as usize % (meta.len() + 8));
                    bad[at] = random() as u8;
                }
                _ = depth(footer(&bad), DEEPEST);
            }
            for _ in 0..50 {
                let mut bad = file.clone();
                let at = bad.len() - 1 - (random() as usize % (meta.len() + 8));
                bad[at] = random() as u8;
                _ = opened("bad.parquet", &bad);
            }
        }
        for tail in [&b""[..], b"PAR1", b"\xff\xff\xff\xffPAR1", b"\0\0\0\0PAR1", b"\x05\0\0\0PAR1"] {
            assert!(opened("tail.parquet", tail).is_err());
        }
    }

    /// The review's cases (#1550): where this and the crate could read a footer apart.
    #[test]
    fn a_footer_is_read_as_the_crate_reads_it_or_refused() {
        let damaged = crate::t!("preview.parquet_damaged");
        let too_deep = crate::t!("preview.parquet_too_deep", "levels" => DEEPEST.to_string());
        // num_children as an i64 (the crate would read it as an i32): refused, deep or not.
        for levels in [3, 3_000] {
            let file = file_of(&[elements(levels, 6)]);
            assert!(depth(footer(&file), DEEPEST).is_err());
            assert_eq!(on_small_stack(move || opened("i64.parquet", &file)).unwrap_err(), damaged);
        }
        // The schema as a SET: read as a list, as the crate does.
        let set = |levels| {
            let mut file = chain(levels);
            file[6] = 0x1a;
            file
        };
        let file = set(3_000);
        assert_eq!(on_small_stack(move || opened("set.parquet", &file)).unwrap_err(), too_deep);
        let file = set(5);
        assert_eq!(depth(footer(&file), DEEPEST).unwrap(), Some(5));
        assert!(opened("set5.parquet", &file).is_ok());
        // The schema as another type: refused.
        let mut file = chain(5);
        file[6] = 0x15;
        assert_eq!(opened("i32.parquet", &file).unwrap_err(), damaged);
        // A second schema, a hundred thousand deep: refused, as no writer gives two.
        let file = file_of(&[elements(5, I32), elements(100_000, I32)]);
        assert_eq!(on_small_stack(move || opened("twice.parquet", &file)).unwrap_err(), damaged);
        // A field the crate would pass over, or one given twice, in an element: refused.
        let group = |file: &[u8]| 6 + file[6..].iter().position(|&b| b == 0x35).unwrap();
        let mut file = chain(5);
        let i = group(&file);
        file[i] = 0xb5;
        assert_eq!(opened("eleven.parquet", &file).unwrap_err(), damaged, "field 11");
        let mut file = chain(5);
        let i = group(&file) + 2;
        file.splice(i..i, [0x05, 6, 0]);
        assert_eq!(opened("again.parquet", &file).unwrap_err(), damaged, "field 3 twice");
    }

    /// Every logical and converted type the crate writes, with field ids, passes the check: a
    /// crate that writes one this does not know fails here, not in a user's preview.
    #[test]
    fn every_type_the_crate_writes_is_read() {
        use parquet::basic::{ConvertedType, EdgeInterpolationAlgorithm, LogicalType, Repetition, TimeUnit, Type as Physical};
        let leaf = |name: &str, physical, logical: Option<LogicalType>, length| {
            Arc::new(SchemaType::primitive_type_builder(name, physical).with_repetition(Repetition::OPTIONAL).with_logical_type(logical).with_length(length).with_id(Some(name.len() as i32)).build().unwrap())
        };
        let fields = vec![
            leaf("enum", Physical::BYTE_ARRAY, Some(LogicalType::Enum), -1),
            leaf("bson", Physical::BYTE_ARRAY, Some(LogicalType::Bson), -1),
            leaf("json", Physical::BYTE_ARRAY, Some(LogicalType::Json), -1),
            leaf("text", Physical::BYTE_ARRAY, Some(LogicalType::String), -1),
            leaf("half", Physical::FIXED_LEN_BYTE_ARRAY, Some(LogicalType::Float16), 2),
            leaf("uuid", Physical::FIXED_LEN_BYTE_ARRAY, Some(LogicalType::Uuid), 16),
            leaf("unknown", Physical::INT32, Some(LogicalType::Unknown), -1),
            leaf("date", Physical::INT32, Some(LogicalType::Date), -1),
            leaf("ms", Physical::INT32, Some(LogicalType::time(true, TimeUnit::MILLIS)), -1),
            leaf("us", Physical::INT64, Some(LogicalType::time(false, TimeUnit::MICROS)), -1),
            leaf("ns", Physical::INT64, Some(LogicalType::timestamp(true, TimeUnit::NANOS)), -1),
            leaf("i8", Physical::INT32, Some(LogicalType::integer(8, true)), -1),
            leaf("u64", Physical::INT64, Some(LogicalType::integer(64, false)), -1),
            leaf("shape", Physical::BYTE_ARRAY, Some(LogicalType::geometry(Some("OGC:CRS84".into()))), -1),
            leaf("plain_shape", Physical::BYTE_ARRAY, Some(LogicalType::geometry(None)), -1),
            leaf("earth", Physical::BYTE_ARRAY, Some(LogicalType::geography(Some("OGC:CRS84".into()), Some(EdgeInterpolationAlgorithm::VINCENTY))), -1),
            leaf("plain_earth", Physical::BYTE_ARRAY, Some(LogicalType::geography(None, None)), -1),
            leaf("old", Physical::INT96, None, -1),
            leaf("yes", Physical::BOOLEAN, None, -1),
            leaf("real", Physical::DOUBLE, None, -1),
            Arc::new(SchemaType::primitive_type_builder("money", Physical::INT32).with_repetition(Repetition::REQUIRED).with_logical_type(Some(LogicalType::decimal(2, 9))).with_precision(9).with_scale(2).build().unwrap()),
            Arc::new(SchemaType::primitive_type_builder("span", Physical::FIXED_LEN_BYTE_ARRAY).with_repetition(Repetition::OPTIONAL).with_converted_type(ConvertedType::INTERVAL).with_length(12).build().unwrap()),
            Arc::new(SchemaType::primitive_type_builder("many", Physical::INT64).with_repetition(Repetition::REPEATED).build().unwrap()),
            Arc::new(
                SchemaType::group_type_builder("list")
                    .with_repetition(Repetition::OPTIONAL)
                    .with_logical_type(Some(LogicalType::List))
                    .with_fields(vec![Arc::new(SchemaType::group_type_builder("list").with_repetition(Repetition::REPEATED).with_fields(vec![leaf("element", Physical::INT32, None, -1)]).build().unwrap())])
                    .build()
                    .unwrap(),
            ),
            Arc::new(
                SchemaType::group_type_builder("map")
                    .with_repetition(Repetition::OPTIONAL)
                    .with_logical_type(Some(LogicalType::Map))
                    .with_fields(vec![Arc::new(
                        SchemaType::group_type_builder("key_value")
                            .with_repetition(Repetition::REPEATED)
                            .with_fields(vec![
                                Arc::new(SchemaType::primitive_type_builder("key", Physical::BYTE_ARRAY).with_repetition(Repetition::REQUIRED).with_logical_type(Some(LogicalType::String)).build().unwrap()),
                                leaf("value", Physical::INT32, None, -1),
                            ])
                            .build()
                            .unwrap(),
                    )])
                    .build()
                    .unwrap(),
            ),
            Arc::new(
                SchemaType::group_type_builder("variant")
                    .with_repetition(Repetition::OPTIONAL)
                    .with_logical_type(Some(LogicalType::variant(Some(1))))
                    .with_fields(vec![
                        Arc::new(SchemaType::primitive_type_builder("metadata", Physical::BYTE_ARRAY).with_repetition(Repetition::REQUIRED).build().unwrap()),
                        Arc::new(SchemaType::primitive_type_builder("value", Physical::BYTE_ARRAY).with_repetition(Repetition::REQUIRED).build().unwrap()),
                    ])
                    .build()
                    .unwrap(),
            ),
        ];
        let schema = Arc::new(SchemaType::group_type_builder("m").with_fields(fields).build().unwrap());
        let mut out = vec![];
        SerializedFileWriter::new(&mut out, schema, Default::default()).unwrap().close().unwrap();
        assert_eq!(depth(footer(&out), DEEPEST).unwrap(), Some(3));
        let meta = opened("types.parquet", &out).unwrap();
        assert_eq!(meta.file_metadata().schema_descr().num_columns(), 28);
    }

    /// The cells of row 0 of a file written by the crate, read with `most`.
    fn row_of(name: &str, file: &[u8], most: usize) -> std::result::Result<Vec<String>, String> {
        let p = temp(name);
        std::fs::write(&p, file).unwrap();
        let f = Arc::new(File::open(&p).unwrap());
        let got = cells(&f, open(&f).unwrap().row_group(0), &[0], 1000, most);
        std::fs::remove_file(&p).unwrap();
        got.map(|mut rows| rows.remove(0))
    }

    /// An INTERVAL (DuckDB writes them) shows its months, days and milliseconds, in a list too.
    #[test]
    fn an_interval_shows_as_a_duration() {
        use parquet::data_type::{FixedLenByteArray, FixedLenByteArrayType};
        let schema = "message m { required int32 id; optional fixed_len_byte_array(12) span (INTERVAL); optional group l (LIST) { repeated group list { optional fixed_len_byte_array(12) element (INTERVAL); } } }";
        let schema = Arc::new(parquet::schema::parser::parse_message_type(schema).unwrap());
        let span = |months: u32, days: u32, ms: u32| FixedLenByteArray::from([months, days, ms].iter().flat_map(|n| n.to_le_bytes()).collect::<Vec<u8>>());
        let mut out = vec![];
        let mut w = SerializedFileWriter::new(&mut out, schema, Default::default()).unwrap();
        let mut group = w.next_row_group().unwrap();
        let mut c = group.next_column().unwrap().unwrap();
        c.typed::<Int32Type>().write_batch(&[7], None, None).unwrap();
        c.close().unwrap();
        let mut c = group.next_column().unwrap().unwrap();
        c.typed::<FixedLenByteArrayType>().write_batch(&[span(14, 3, 3_723_004)], Some(&[1]), None).unwrap();
        c.close().unwrap();
        let mut c = group.next_column().unwrap().unwrap();
        c.typed::<FixedLenByteArrayType>().write_batch(&[span(0, 0, 0), span(0, 1, 500)], Some(&[3, 3]), Some(&[0, 1])).unwrap();
        c.close().unwrap();
        group.close().unwrap();
        w.close().unwrap();
        assert_eq!(row_of("interval.parquet", &out, MOST).unwrap(), ["7", "P1Y2M3DT1H2M3.004S", "[PT0S, P1DT0.5S]"]);
    }

    /// A field that cannot be read leaves the others: its cell says so; all of them failing is
    /// the error.
    #[test]
    fn a_field_that_cannot_be_read_leaves_the_others() {
        use parquet::data_type::Int64Type;
        let schema = Arc::new(parquet::schema::parser::parse_message_type("message m { required int32 a; required int64 b; }").unwrap());
        // `a` by a dictionary of one value, a few bytes; `b` as 1.6 MB of plain numbers.
        let props = parquet::file::properties::WriterProperties::builder().set_dictionary_enabled(false).set_column_dictionary_enabled("a".into(), true);
        let props = Arc::new(props.set_data_page_row_count_limit(usize::MAX).set_data_page_size_limit(4 << 20).build());
        let mut out = vec![];
        let mut w = SerializedFileWriter::new(&mut out, schema, props).unwrap();
        let mut group = w.next_row_group().unwrap();
        let mut c = group.next_column().unwrap().unwrap();
        c.typed::<Int32Type>().write_batch(&vec![1; 200_000], None, None).unwrap();
        c.close().unwrap();
        let mut c = group.next_column().unwrap().unwrap();
        c.typed::<Int64Type>().write_batch(&vec![2; 200_000], None, None).unwrap();
        c.close().unwrap();
        group.close().unwrap();
        w.close().unwrap();
        assert_eq!(row_of("half.parquet", &out, MOST).unwrap(), ["1", "2"]);
        assert_eq!(row_of("half.parquet", &out, 200_000).unwrap(), ["1", UNREAD]);
        assert_eq!(row_of("half.parquet", &out, 1).unwrap_err(), crate::t!("preview.parquet_too_much", "mb" => "0"));
    }

    /// A file's own decimals with the digits this reader marks texts and intervals with show as
    /// their bytes, never as a text or an interval.
    #[test]
    fn a_decimal_with_a_marks_digits_is_neither_a_text_nor_an_interval() {
        use parquet::basic::{ConvertedType, Repetition, Type as Physical};
        use parquet::data_type::ByteArrayType;
        let decimal = |name: &str, precision| Arc::new(SchemaType::primitive_type_builder(name, Physical::BYTE_ARRAY).with_repetition(Repetition::REQUIRED).with_converted_type(ConvertedType::DECIMAL).with_precision(precision).with_scale(0).build().unwrap());
        let schema = Arc::new(SchemaType::group_type_builder("m").with_fields(vec![decimal("t", TEXT), decimal("i", INTERVAL)]).build().unwrap());
        let mut out = vec![];
        let mut w = SerializedFileWriter::new(&mut out, schema, Default::default()).unwrap();
        let mut group = w.next_row_group().unwrap();
        // Twelve bytes: 1 month, 2 days, 3 ms as an interval, "ab…" as a text.
        let value: Vec<u8> = [0x6261_u32 | 1 << 16, 2, 3].iter().flat_map(|n| n.to_le_bytes()).collect();
        for _ in 0..2 {
            let mut c = group.next_column().unwrap().unwrap();
            c.typed::<ByteArrayType>().write_batch(&[value.clone().into()], None, None).unwrap();
            c.close().unwrap();
        }
        group.close().unwrap();
        w.close().unwrap();
        let row = row_of("marks.parquet", &out, MOST).unwrap();
        let bytes = format!("{}", Field::Bytes(value.into()));
        assert_eq!(row, [bytes.clone(), bytes]);
    }

    /// After a number of fields that cannot be read, the rest are not tried: a file of a thousand
    /// broken fields costs what a few do.
    #[test]
    fn a_thousand_broken_fields_are_not_all_tried() {
        use parquet::data_type::Int64Type;
        let fields: String = (0..1000).map(|i| format!("required int64 c{i}; ")).collect();
        let schema = Arc::new(parquet::schema::parser::parse_message_type(&format!("message m {{ {fields} }}")).unwrap());
        let props = Arc::new(parquet::file::properties::WriterProperties::builder().set_dictionary_enabled(false).build());
        let mut out = vec![];
        let mut w = SerializedFileWriter::new(&mut out, schema, props).unwrap();
        let mut group = w.next_row_group().unwrap();
        while let Some(mut c) = group.next_column().unwrap() {
            c.typed::<Int64Type>().write_batch(&[1, 2, 3, 4], None, None).unwrap();
            c.close().unwrap();
        }
        group.close().unwrap();
        w.close().unwrap();
        let tried = |most| {
            TRIED.set(0);
            let got = row_of("broken.parquet", &out, most);
            (got, TRIED.get())
        };
        let (got, n) = tried(MOST);
        assert_eq!((got.unwrap().len(), n), (1000, 1000));
        // Each page over the bound: the first fields fail, the rest are not tried.
        let (got, n) = tried(1);
        assert_eq!(n, FAILED_MOST);
        assert_eq!(got.unwrap_err(), crate::t!("preview.parquet_too_much", "mb" => "0"));
    }

    /// The footer read here once gives what the crate's own reader gives.
    #[test]
    fn the_footer_read_once_is_the_crate_readers() {
        use parquet::file::reader::{FileReader, SerializedFileReader};
        let schema = Arc::new(parquet::schema::parser::parse_message_type("message m { required int32 x; optional group l (LIST) { repeated group list { optional binary element (UTF8); } } }").unwrap());
        let mut out = vec![];
        let props = Arc::new(parquet::file::properties::WriterProperties::builder().set_key_value_metadata(Some(vec![parquet::file::metadata::KeyValue::new("k".into(), "v".to_string())])).build());
        let mut w = SerializedFileWriter::new(&mut out, schema, props).unwrap();
        for g in 0..3 {
            let mut group = w.next_row_group().unwrap();
            let mut c = group.next_column().unwrap().unwrap();
            c.typed::<Int32Type>().write_batch(&[g, g + 1], None, None).unwrap();
            c.close().unwrap();
            let mut c = group.next_column().unwrap().unwrap();
            c.typed::<parquet::data_type::ByteArrayType>().write_batch(&["a".into(), "b".into()], Some(&[3, 3]), Some(&[0, 0])).unwrap();
            c.close().unwrap();
            group.close().unwrap();
        }
        w.close().unwrap();
        let p = temp("same.parquet");
        std::fs::write(&p, &out).unwrap();
        let ours = open(&File::open(&p).unwrap()).unwrap();
        let theirs = SerializedFileReader::new(File::open(&p).unwrap()).unwrap().metadata().clone();
        std::fs::remove_file(&p).unwrap();
        assert_eq!(ours.num_row_groups(), 3);
        assert_eq!(format!("{:?}", ours.file_metadata()), format!("{:?}", theirs.file_metadata()));
        assert_eq!(format!("{:?}", ours.row_groups()), format!("{:?}", theirs.row_groups()));
    }
}
