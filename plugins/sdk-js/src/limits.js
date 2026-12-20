// Made by `npm run bind` from Coxswain's crates/coxswain-core/src/plugins/limits.rs: do not edit.
// The contract's limits, as the host checks them (UTF-8 bytes for texts).
export const KIB = 1024;
export const MIB = 1048576;
/** A view's title. */
export const MAX_TITLE = 256;
/** A label, id, name, key, question, option, column name, language, media type, prompt, tip, a status line, a proposal's summary, a pick-file prompt. */
export const MAX_NAME = 1024;
/** The items of a list, unless its field says otherwise: blocks of a view, columns, fields, buttons, options, tabs. */
export const MAX_LIST = 256;
/** A span's text, a note's text in all, a field's value, a table cell. */
export const MAX_SPAN = 65536;
/** Spans of one line. */
export const MAX_SPANS = 4096;
/** One line of a text block, in all. */
export const MAX_LINE = 1048576;
/** A link's target. */
export const MAX_LINK = 2048;
/** A picture's alt text, a media block's. */
export const MAX_ALT = 4096;
/** A picture's regions. */
export const MAX_REGIONS = 4096;
/** A tree's columns after the label. */
export const MAX_TREE_COLUMNS = 16;
/** A picture's tile: its bytes, its sides, its pixels; the picture's own size too. */
export const MAX_TILE = 33554432;
export const MAX_PICTURE_SIDE = 16384;
export const MAX_PICTURE_PIXELS = 64000000;
/** A grid's columns and rows, each. */
export const MAX_GRID_SIDE = 64;
/** A grid cell's symbol, `family:code`. */
export const MAX_SYMBOL = 32;
/** A grid's arrows. */
export const MAX_ARROWS = 64;
/** The deepest containers (tabs and splits) nest, as the apps draw them. */
export const MAX_DEPTH = 16;
/** A split's children. */
export const MAX_SPLIT = 8;
/** File ranges a web view is served. */
export const MAX_SERVES = 64;
/** A view's state, handed back when a stopped session is opened again. */
export const MAX_STATE = 65536;
/** One fetch: lines of a text block (or labels of a timeline), rows of a table, children of a tree node, hit numbers, marks. */
export const MAX_FETCH_LINES = 10000;
export const MAX_FETCH_ROWS = 1000;
export const MAX_FETCH_NODES = 1000;
export const MAX_FETCH_HITS = 10000;
export const MAX_MARKS = 10000;
/** A message to or from the sealed web view. */
export const MAX_MESSAGE = 1048576;
/** One `text` call for Find and Ask, and one `proposed` call. */
export const MAX_CHUNK = 1048576;
/** All of a file's text for Find and Ask, over every `text` call. */
export const MAX_TEXT = 16777216;
/** All a result's strings and bytes together, counted by the engine while it lifts them. */
export const MAX_RESULT = 67108864;
export const MAX_STRINGS = 1000000;
/** A plugin's error message is cut to this. */
export const MAX_ERROR = 1024;
/** One `read` hands out at most this much. */
export const MAX_READ = 1048576;
