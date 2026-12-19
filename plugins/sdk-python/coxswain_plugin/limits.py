"""The contract's limits, as Coxswain checks them: made by genlimits.py from coxswain-core's
`src/plugins/limits.rs`; do not edit."""

KIB = 1024
MIB = 1024 * KIB
# A view's title.
MAX_TITLE = 256
# A label, id, name, key, question, option, column name, language, media type, prompt, tip, a
# status line, a proposal's summary, a pick-file prompt.
MAX_NAME = KIB
# The items of a list, unless its field says otherwise: blocks of a view, columns, fields,
# buttons, options, tabs.
MAX_LIST = 256
# A span's text, a note's text in all, a field's value, a table cell.
MAX_SPAN = 64 * KIB
# Spans of one line.
MAX_SPANS = 4096
# One line of a text block, in all.
MAX_LINE = MIB
# A link's target.
MAX_LINK = 2 * KIB
# A picture's alt text, a media block's.
MAX_ALT = 4 * KIB
# A picture's regions.
MAX_REGIONS = 4096
# A tree's columns after the label.
MAX_TREE_COLUMNS = 16
# A picture's tile: its bytes, its sides, its pixels; the picture's own size too.
MAX_TILE = 32 * MIB
MAX_PICTURE_SIDE = 16_384
MAX_PICTURE_PIXELS = 64_000_000
# A grid's columns and rows, each.
MAX_GRID_SIDE = 64
# A grid cell's symbol, `family:code`.
MAX_SYMBOL = 32
# A grid's arrows.
MAX_ARROWS = 64
# The deepest containers (tabs and splits) nest, as the apps draw them.
MAX_DEPTH = 16
# A split's children.
MAX_SPLIT = 8
# File ranges a web view is served.
MAX_SERVES = 64
# A view's state, handed back when a stopped session is opened again.
MAX_STATE = 64 * KIB
# One fetch: lines of a text block (or labels of a timeline), rows of a table, children of a
# tree node, hit numbers, marks.
MAX_FETCH_LINES = 10_000
MAX_FETCH_ROWS = 1000
MAX_FETCH_NODES = 1000
MAX_FETCH_HITS = 10_000
MAX_MARKS = 10_000
# A message to or from the sealed web view.
MAX_MESSAGE = MIB
# One `text` call for Find and Ask, and one `proposed` call.
MAX_CHUNK = MIB
# All of a file's text for Find and Ask, over every `text` call.
MAX_TEXT = 16 * MIB
# All a result's strings and bytes together, counted by the engine while it lifts them.
MAX_RESULT = 64 * MIB
MAX_STRINGS = 1_000_000
# A plugin's error message is cut to this.
MAX_ERROR = KIB
# One `read` hands out at most this much.
MAX_READ = 1024 * 1024
