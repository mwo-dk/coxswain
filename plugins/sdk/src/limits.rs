// The contract's limits, as `wit/preview.wit` states them: one file for the host (`check`,
// `wasm`) and the Rust SDK (plugins/sdk includes it), so the two cannot drift apart. Plain
// constants only: the SDK builds it for wasm32 without the rest of this crate.

pub const KIB: usize = 1024;
pub const MIB: usize = 1024 * KIB;
/// A view's title.
pub const MAX_TITLE: usize = 256;
/// A label, id, name, key, question, option, column name, language, media type, prompt, tip, a
/// status line, a proposal's summary, a pick-file prompt.
pub const MAX_NAME: usize = KIB;
/// The items of a list, unless its field says otherwise: blocks of a view, columns, fields,
/// buttons, options, tabs.
pub const MAX_LIST: usize = 256;
/// A span's text, a note's text in all, a field's value, a table cell.
pub const MAX_SPAN: usize = 64 * KIB;
/// Spans of one line.
pub const MAX_SPANS: usize = 4096;
/// One line of a text block, in all.
pub const MAX_LINE: usize = MIB;
/// A link's target.
pub const MAX_LINK: usize = 2 * KIB;
/// A picture's alt text, a media block's.
pub const MAX_ALT: usize = 4 * KIB;
/// A picture's regions.
pub const MAX_REGIONS: usize = 4096;
/// A tree's columns after the label.
pub const MAX_TREE_COLUMNS: usize = 16;
/// A picture's tile: its bytes, its sides, its pixels; the picture's own size too.
pub const MAX_TILE: usize = 32 * MIB;
pub const MAX_PICTURE_SIDE: u32 = 16_384;
pub const MAX_PICTURE_PIXELS: u64 = 64_000_000;
/// A grid's columns and rows, each.
pub const MAX_GRID_SIDE: u32 = 64;
/// A grid cell's symbol, `family:code`.
pub const MAX_SYMBOL: usize = 32;
/// A grid's arrows.
pub const MAX_ARROWS: usize = 64;
/// The deepest containers (tabs and splits) nest, as the apps draw them.
pub const MAX_DEPTH: u32 = 16;
/// A split's children.
pub const MAX_SPLIT: usize = 8;
/// File ranges a web view is served.
pub const MAX_SERVES: usize = 64;
/// A view's state, handed back when a stopped session is opened again.
pub const MAX_STATE: usize = 64 * KIB;
/// One fetch: lines of a text block (or labels of a timeline), rows of a table, children of a
/// tree node, hit numbers, marks.
pub const MAX_FETCH_LINES: usize = 10_000;
pub const MAX_FETCH_ROWS: usize = 1000;
pub const MAX_FETCH_NODES: usize = 1000;
pub const MAX_FETCH_HITS: usize = 10_000;
pub const MAX_MARKS: usize = 10_000;
/// A message to or from the sealed web view.
pub const MAX_MESSAGE: usize = MIB;
/// One `text` call for Find and Ask, and one `proposed` call.
pub const MAX_CHUNK: usize = MIB;
/// All of a file's text for Find and Ask, over every `text` call.
pub const MAX_TEXT: usize = 16 * MIB;
/// All a result's strings and bytes together, counted by the engine while it lifts them.
pub const MAX_RESULT: usize = 64 * MIB;
pub const MAX_STRINGS: usize = 1_000_000;
/// A plugin's error message is cut to this.
pub const MAX_ERROR: usize = KIB;
/// One `read` hands out at most this much.
pub const MAX_READ: u32 = 1024 * 1024;
