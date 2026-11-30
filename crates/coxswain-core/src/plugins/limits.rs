// The contract's limits, as `wit/plugin.wit` states them: one file for the host (`content`,
// `wasm`) and the Rust SDK (plugins/sdk includes it), so the two cannot drift apart. Plain
// constants only: the SDK builds it for wasm32 without the rest of this crate.

pub const KIB: usize = 1024;
pub const MIB: usize = 1024 * KIB;
/// A preview's title.
pub const MAX_TITLE: usize = 256;
/// A preview's text for Find and Ask, and text content.
pub const MAX_TEXT: usize = 16 * MIB;
pub const MAX_COLUMNS: usize = 256;
/// Rows in a table, and in one part of split work.
pub const MAX_ROWS: usize = 1000;
/// A cell or a column name.
pub const MAX_CELL: usize = 64 * KIB;
/// A table's columns and cells together.
pub const MAX_TABLE: usize = 16 * MIB;
pub const MAX_TREE_NODES: usize = 100_000;
pub const MAX_TREE_DEPTH: u32 = 256;
/// A tree node's label or detail, and a picture's alt text.
pub const MAX_LABEL: usize = 4 * KIB;
/// A picture's data.
pub const MAX_PICTURE: usize = 32 * MIB;
pub const MAX_PICTURE_SIDE: u32 = 16_384;
pub const MAX_PICTURE_PIXELS: u64 = 64_000_000;
/// A board's files and ranks, each.
pub const MAX_BOARD_SIDE: u8 = 32;
/// A piece's name.
pub const MAX_PIECE: usize = 16;
pub const MAX_PIECES: usize = 255;
pub const MAX_MOVES: usize = 10_000;
/// A move as written.
pub const MAX_MOVE: usize = 64;
pub const MAX_FIELDS: usize = 256;
pub const MAX_FIELD_NAME: usize = 256;
pub const MAX_FIELD_VALUE: usize = 64 * KIB;
/// All a result's strings and bytes together, counted by the engine while it lifts them.
pub const MAX_RESULT: usize = 64 * MIB;
pub const MAX_STRINGS: usize = 1_000_000;
/// A plugin's error message is cut to this.
pub const MAX_ERROR: usize = KIB;
/// One `read` hands out at most this much.
pub const MAX_READ: u32 = 1024 * 1024;
