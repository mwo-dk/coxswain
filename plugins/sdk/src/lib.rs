//! Write a [Coxswain](https://github.com/mwo-dk/coxswain) plugin in Rust.
//!
//! A plugin reads a file format Coxswain does not read itself and hands back a typed preview
//! (text, a table, a tree, a picture or a board game), which Coxswain draws in both apps. It runs
//! as a sealed WebAssembly component: it gets the file it is asked about, read-only and by number,
//! and nothing else (no files, network, clock or WASI).
//!
//! This crate holds:
//!
//! - the contract's bindings, generated from `plugin.wit` (Coxswain's `wit/plugin.wit`): the
//!   types ([`Preview`], [`Content`], [`Table`] …), the [`Reader`] trait a plugin implements and
//!   the [`export!`] macro that makes it the component's export;
//! - [`File`], the file handed in, with [`std::io::Read`] and [`std::io::Seek`];
//! - builders that keep within the host's [`limits`]: [`TableBuilder`], [`TreeBuilder`],
//!   [`GameBuilder`], [`picture`], [`text`] and [`preview`]. Coxswain refuses a result past a
//!   limit as a whole, so a plugin built on these shows the first part of a large file rather
//!   than an error.
//!
//! Plugins are a preview: no release of Coxswain carries them yet. Build Coxswain with
//! `--features plugins` to run one.
//!
//! # A plugin
//!
//! `Cargo.toml`:
//!
//! ```toml
//! [package]
//! name = "csv-reader"
//! version = "0.1.0"
//! edition = "2024"
//!
//! [lib]
//! crate-type = ["cdylib"]
//!
//! [dependencies]
//! # The contract's minor changes before 1.0: pin a commit (`rev = "…"`), or, from the first
//! # release that holds this crate, that release's tag (`tag = "vX.Y.Z"`).
//! coxswain-plugin = { git = "https://github.com/mwo-dk/coxswain", branch = "master" }
//! ```
//!
//! `src/lib.rs`:
//!
//! ```no_run
//! use coxswain_plugin::{File, Preview, Reader, TableBuilder, preview};
//! use std::io::{BufRead, BufReader};
//!
//! struct Csv;
//!
//! impl Reader for Csv {
//!     fn read_file(_kind: String) -> Result<Preview, String> {
//!         let mut lines = BufReader::new(File::input()).lines();
//!         let header = lines.next().ok_or("an empty file")?.map_err(|e| e.to_string())?;
//!         let mut table = TableBuilder::new(header.split(',').map(String::from).collect());
//!         for line in lines {
//!             let line = line.map_err(|e| e.to_string())?;
//!             // Past 1,000 rows a row is only counted, so the total is right.
//!             table.push(line.split(',').map(String::from).collect());
//!         }
//!         Ok(preview("CSV", "", table.finish()))
//!     }
//! }
//!
//! coxswain_plugin::export!(Csv);
//! ```
//!
//! # Building the component
//!
//! ```sh
//! rustup target add wasm32-unknown-unknown
//! cargo build --release --target wasm32-unknown-unknown
//! cargo install wasm-tools
//! wasm-tools component new target/wasm32-unknown-unknown/release/csv_reader.wasm -o csv-reader.wasm
//! ```
//!
//! Build for `wasm32-unknown-unknown`, not `wasm32-wasip2`: a WASI build imports WASI (for the
//! standard library's panic messages, for one), and Coxswain refuses any import but the contract.
//! The package is a folder holding `csv-reader.wasm` and its `plugin.toml`; `coxswain --plugin test`
//! runs it on files and checks what it returns.

// The contract and the limits are read from coxswain-core, outside this package: a git
// dependency checks out the whole repository, so both are there. Before this crate is published
// (#1194: the owner's decision), both are copied in, with a test that they are the same.

// The generated code names this crate by its name, from inside it too.
extern crate self as coxswain_plugin;

wit_bindgen::generate!({
    world: "plugin",
    path: "../../crates/coxswain-core/wit",
    pub_export_macro: true,
    default_bindings_module: "coxswain_plugin",
    runtime_path: "coxswain_plugin::__rt",
});

#[doc(hidden)]
pub use wit_bindgen::rt as __rt;

pub use coxswain::plugin::types::{
    Board, Content, Field, Game, Picture, PictureFormat, Preview, Table, TreeNode,
};
/// What a plugin implements: `read_file(kind)` reads file 0 into its preview. `kind` is the id of
/// the manifest's `[[reads]]` entry the file matched. An error is a short message for the user
/// (at most 1 KiB is shown).
pub use exports::coxswain::plugin::reader::Guest as Reader;

/// The contract's limits, as Coxswain checks them (the same file as Coxswain's own).
pub mod limits {
    include!("../../../crates/coxswain-core/src/plugins/limits.rs");
}

use coxswain::plugin::host;
use limits::*;
use std::io;

/// A file Coxswain handed in: read-only, by number. [`File::input`] is the file asked about;
/// [`File::companion`] its companions, in the order the manifest's `companions` names them.
///
/// Reads go to the host at most 1 MiB at a time; wrap it in a [`std::io::BufReader`] for many
/// small reads.
#[derive(Debug, Clone)]
pub struct File {
    number: u32,
    size: u64,
    at: u64,
}

impl File {
    /// The file the plugin is asked to read.
    pub fn input() -> File {
        File::open(0).unwrap_or(File {
            number: 0,
            size: 0,
            at: 0,
        })
    }

    /// Companion `n` (1 for the first the manifest names); none when it is not there.
    pub fn companion(n: u32) -> Option<File> {
        File::open(n).filter(|_| n > 0)
    }

    fn open(number: u32) -> Option<File> {
        host::size(number).map(|size| File {
            number,
            size,
            at: 0,
        })
    }

    /// Its size in bytes.
    pub fn size(&self) -> u64 {
        self.size
    }

    /// Up to `length` bytes from `offset` (at most [`limits::MAX_READ`] are asked for at once),
    /// without moving the position: fewer at the end, none past it (or when the file is not
    /// there, which Coxswain never does to file 0).
    pub fn read_at(&self, offset: u64, length: u32) -> Vec<u8> {
        host::read(self.number, offset, length.min(MAX_READ)).unwrap_or_default()
    }
}

impl io::Read for File {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let left = self.size.saturating_sub(self.at);
        let want = (buf.len() as u64).min(left).min(u64::from(MAX_READ)) as u32;
        if want == 0 {
            return Ok(0);
        }
        let got = host::read(self.number, self.at, want)
            .ok_or_else(|| io::Error::other("the file is not there"))?;
        let n = got.len().min(buf.len());
        buf[..n].copy_from_slice(&got[..n]);
        self.at += n as u64;
        Ok(n)
    }
}

impl io::Seek for File {
    fn seek(&mut self, to: io::SeekFrom) -> io::Result<u64> {
        let at = match to {
            io::SeekFrom::Start(n) => Some(n),
            io::SeekFrom::End(d) => self.size.checked_add_signed(d),
            io::SeekFrom::Current(d) => self.at.checked_add_signed(d),
        };
        let at =
            at.ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "seek out of range"))?;
        self.at = at;
        Ok(at)
    }
}

/// `s` cut to at most `max` bytes, at a character's edge.
pub fn clip(mut s: String, max: usize) -> String {
    if s.len() > max {
        let mut end = max;
        while !s.is_char_boundary(end) {
            end -= 1;
        }
        s.truncate(end);
    }
    s
}

/// A preview, its title and text cut to their limits.
pub fn preview(title: impl Into<String>, text: impl Into<String>, content: Content) -> Preview {
    Preview {
        title: clip(title.into(), MAX_TITLE),
        text: clip(text.into(), MAX_TEXT),
        content,
    }
}

/// Text content, cut to its limit.
pub fn text(s: impl Into<String>) -> Content {
    Content::Text(clip(s.into(), MAX_TEXT))
}

/// A table that keeps within the limits: at most 256 columns, 1,000 rows and 16 MiB, a cell cut
/// to 64 KiB, every row given exactly one cell per column (cut, or filled with empty cells).
/// Rows past the limits are counted, not kept, so the total stays right.
#[derive(Debug, Clone)]
pub struct TableBuilder {
    columns: Vec<String>,
    rows: Vec<Vec<String>>,
    bytes: usize,
    full: bool,
    seen: u64,
}

impl TableBuilder {
    pub fn new(columns: Vec<String>) -> TableBuilder {
        let columns: Vec<String> = columns
            .into_iter()
            .take(MAX_COLUMNS)
            .map(|c| clip(c, MAX_CELL))
            .collect();
        // 256 names of 64 KiB are 16 MiB at most: the names alone always fit (checked below).
        let bytes: usize = columns.iter().map(String::len).sum();
        TableBuilder {
            columns,
            rows: Vec::new(),
            bytes,
            full: false,
            seen: 0,
        }
    }

    /// Adds a row; false once the table is full (the row is counted, not kept). The first row
    /// that does not fit in the 16 MiB fills the table, even when later rows would be smaller,
    /// so the rows kept are always the file's first ones.
    pub fn push(&mut self, row: Vec<String>) -> bool {
        self.seen += 1;
        if self.full {
            return false;
        }
        let mut row: Vec<String> = row
            .into_iter()
            .take(self.columns.len())
            .map(|c| clip(c, MAX_CELL))
            .collect();
        row.resize(self.columns.len(), String::new());
        let bytes: usize = row.iter().map(String::len).sum();
        if self.rows.len() == MAX_ROWS || self.bytes + bytes > MAX_TABLE {
            self.full = true;
            return false;
        }
        self.bytes += bytes;
        self.rows.push(row);
        true
    }

    /// Whether more rows would only be counted.
    pub fn is_full(&self) -> bool {
        self.full || self.rows.len() == MAX_ROWS
    }

    /// The table, its total the rows pushed. Push every row, or use [`Self::finish_with_total`].
    pub fn finish(self) -> Content {
        let total = self.seen;
        self.finish_with_total(Some(total))
    }

    /// The table with the total the plugin knows (at least the rows kept), or none.
    pub fn finish_with_total(self, total: Option<u64>) -> Content {
        let kept = self.rows.len() as u64;
        Content::Table(Table {
            columns: self.columns,
            rows: self.rows,
            total: total.map(|t| t.max(kept)),
        })
    }
}

/// A tree within the limits, given in pre-order: at most 100,000 nodes and 32 MiB of labels and
/// details (so the whole result stays under its 64 MiB), each cut to 4 KiB, a node's depth at
/// most one deeper than the node before it and at most 256.
#[derive(Debug, Clone, Default)]
pub struct TreeBuilder {
    nodes: Vec<TreeNode>,
    bytes: usize,
    full: bool,
}

/// What a tree's labels and details may hold together.
pub const MAX_TREE_BYTES: usize = 32 * MIB;

// What each builder can make stays within the whole result's budget, as the host counts it while
// lifting (string bytes, and each list element at the host's size of it, at most 64 bytes here),
// beside a full title and text: a change to the limits that breaks this fails the build.
const HEAD_BYTES: usize = MAX_TITLE + MAX_TEXT;
const _: () = assert!(HEAD_BYTES + MAX_TREE_BYTES + MAX_TREE_NODES * 64 <= MAX_RESULT);
const _: () = assert!(HEAD_BYTES + MAX_TABLE + (MAX_ROWS + 1) * MAX_COLUMNS * 64 <= MAX_RESULT);
const _: () = assert!(HEAD_BYTES + MAX_PICTURE + MAX_LABEL <= MAX_RESULT);
const _: () = assert!(MAX_COLUMNS * MAX_CELL <= MAX_TABLE);

impl TreeBuilder {
    pub fn new() -> TreeBuilder {
        TreeBuilder::default()
    }

    /// Adds a node, its depth lowered to what may follow the node before; false once full.
    pub fn push(
        &mut self,
        depth: u32,
        label: impl Into<String>,
        detail: impl Into<String>,
    ) -> bool {
        let (label, detail) = (
            clip(label.into(), MAX_LABEL),
            clip(detail.into(), MAX_LABEL),
        );
        let bytes = label.len() + detail.len();
        if self.full || self.nodes.len() == MAX_TREE_NODES || self.bytes + bytes > MAX_TREE_BYTES {
            self.full = true;
            return false;
        }
        let most = self
            .nodes
            .last()
            .map_or(0, |n| n.depth + 1)
            .min(MAX_TREE_DEPTH);
        self.bytes += bytes;
        self.nodes.push(TreeNode {
            depth: depth.min(most),
            label,
            detail,
        });
        true
    }

    pub fn is_full(&self) -> bool {
        self.full || self.nodes.len() == MAX_TREE_NODES
    }

    pub fn finish(self) -> Content {
        Content::Tree(self.nodes)
    }
}

/// A board game within the limits: its pieces and starting position, then each move with the
/// position after it, up to 10,000 moves.
#[derive(Debug, Clone)]
pub struct GameBuilder {
    game: Game,
}

impl GameBuilder {
    /// `pieces` are the names a square's number stands for (1 for the first), at most 255 of
    /// 1 to 16 bytes each; `start` the position before the first move.
    pub fn new(pieces: Vec<String>, start: Board) -> Result<GameBuilder, String> {
        if pieces.len() > MAX_PIECES {
            return Err(format!("more than {MAX_PIECES} pieces"));
        }
        if let Some(p) = pieces.iter().find(|p| p.is_empty() || p.len() > MAX_PIECE) {
            return Err(format!(
                "a piece's name must be 1 to {MAX_PIECE} bytes: {p:?}"
            ));
        }
        let b = GameBuilder {
            game: Game {
                fields: Vec::new(),
                pieces,
                moves: Vec::new(),
                positions: Vec::new(),
            },
        };
        b.fits(&start)?;
        let mut b = b;
        b.game.positions.push(start);
        Ok(b)
    }

    fn fits(&self, b: &Board) -> Result<(), String> {
        let sides = 1..=MAX_BOARD_SIDE;
        if !sides.contains(&b.files) || !sides.contains(&b.ranks) {
            return Err(format!(
                "a board is {} by {}, each side 1 to {MAX_BOARD_SIDE}",
                b.files, b.ranks
            ));
        }
        if b.squares.len() != usize::from(b.files) * usize::from(b.ranks) {
            return Err(format!(
                "a board has {} squares for {} by {}",
                b.squares.len(),
                b.files,
                b.ranks
            ));
        }
        match b
            .squares
            .iter()
            .find(|&&s| usize::from(s) > self.game.pieces.len())
        {
            Some(s) => Err(format!(
                "a square names piece {s} of {}",
                self.game.pieces.len()
            )),
            None => Ok(()),
        }
    }

    /// A header field, both parts cut to their limits; false past 256 fields.
    pub fn field(&mut self, name: impl Into<String>, value: impl Into<String>) -> bool {
        if self.game.fields.len() == MAX_FIELDS {
            return false;
        }
        self.game.fields.push(Field {
            name: clip(name.into(), MAX_FIELD_NAME),
            value: clip(value.into(), MAX_FIELD_VALUE),
        });
        true
    }

    /// A move (cut to 64 bytes) and the position after it: false once 10,000 moves are kept, an
    /// error when the board does not fit the game.
    pub fn push(&mut self, mv: impl Into<String>, after: Board) -> Result<bool, String> {
        if self.game.moves.len() == MAX_MOVES {
            return Ok(false);
        }
        self.fits(&after)?;
        self.game.moves.push(clip(mv.into(), MAX_MOVE));
        self.game.positions.push(after);
        Ok(true)
    }

    pub fn finish(self) -> Content {
        Content::Game(self.game)
    }
}

const PNG: &[u8] = b"\x89PNG\r\n\x1a\n";

/// A picture, checked as Coxswain checks it: at most 32 MiB; a PNG with its signature and a
/// header of at most 16,384 pixels a side and 64 megapixels; an SVG in UTF-8. The alt text is cut
/// to 4 KiB.
pub fn picture(
    format: PictureFormat,
    data: Vec<u8>,
    alt: impl Into<String>,
) -> Result<Content, String> {
    if data.len() > MAX_PICTURE {
        return Err(format!(
            "the picture is larger than {} MiB",
            MAX_PICTURE / MIB
        ));
    }
    match format {
        PictureFormat::Png => {
            if data.len() < 24 || !data.starts_with(PNG) || &data[12..16] != b"IHDR" {
                return Err("no PNG signature and header".into());
            }
            let side = |at: usize| {
                u32::from_be_bytes([data[at], data[at + 1], data[at + 2], data[at + 3]])
            };
            let (w, h) = (side(16), side(20));
            if w == 0
                || h == 0
                || w > MAX_PICTURE_SIDE
                || h > MAX_PICTURE_SIDE
                || u64::from(w) * u64::from(h) > MAX_PICTURE_PIXELS
            {
                return Err(format!(
                    "the PNG is {w} by {h} pixels, at most {MAX_PICTURE_SIDE} a side and 64 megapixels"
                ));
            }
        }
        PictureFormat::Svg => {
            if std::str::from_utf8(&data).is_err() {
                return Err("the SVG is not UTF-8".into());
            }
        }
    }
    Ok(Content::Picture(Picture {
        format,
        data,
        alt: clip(alt.into(), MAX_LABEL),
    }))
}

#[cfg(test)]
mod tests;
