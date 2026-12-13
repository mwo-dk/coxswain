[← README](../../README.md) · [Docs index](../README.md) · [Plugins](README.md)

# The contract, plugin.wit

> **A preview for plugin authors.** No release of Coxswain carries plugins yet: see
> [Installing and testing a plugin](install-and-test.md#building-coxswain-with-plugins).

The contract between Coxswain and a plugin is one WebAssembly interface file,
`crates/coxswain-core/wit/plugin.wit`, package `coxswain:plugin@0.1.0`. A plugin is handed a file
and returns typed content (text, a table, a tree, a picture or a board game) that Coxswain draws
in both apps, with plain text for Find and Ask. The whole file is [at the end of this
page](#the-whole-file), word for word: a test fails when this page and the file differ.

> **Being replaced.** The interactive contract, `coxswain:preview@0.2.0`, is designed in
> [Interactive previews, one contract](interactive.md) (#1325); this page is the one the apps run
> until it is built.

## Contents

- [The shape](#the-shape)
- [What the plugin imports: files by number](#what-the-plugin-imports-files-by-number)
- [What the plugin exports: a preview](#what-the-plugin-exports-a-preview)
- [Limits](#limits)
- [Versions](#versions)
- [Split, work and merge](#split-work-and-merge)
- [The whole file](#the-whole-file)
- [Questions](#questions)

## The shape

| Part | Direction | What it holds |
|---|---|---|
| `types` | both | The records: `preview`, `content` and its kinds, `field`, `span`, `part`; types only |
| `host` | Coxswain to the plugin | `size` and `read`: the files handed in, read-only, by number |
| `reader` | the plugin to Coxswain | `read-file`: the preview of file 0 |
| `parallel` | the plugin to Coxswain | `split`, `work`, `merge`: a draft, not called yet ([#1202](https://github.com/mwo-dk/coxswain/issues/1202)) |
| world `plugin` | | Imports `host`, exports `reader`: what every plugin is |
| world `parallel-plugin` | | `plugin` and `parallel` |

A component may also import WASI 0.2, which Coxswain gives [sealed](security.md#the-sealed-wasi)
(no folders, sockets, environment or real time): other languages' toolchains import it for their
runtimes. A component that imports a function or type from anywhere else (`wasi:http`, another
interface) is refused when it is loaded, naming the import.

## What the plugin imports: files by number

File 0 is the file asked about; 1, 2, … are its companions, in the order the manifest's
`companions` names them, up to the first one that is missing. The plugin never sees a path.

| Function | Returns |
|---|---|
| `size(file)` | Its size in bytes; none when there is no such file |
| `read(file, offset, length)` | Up to `length` bytes from `offset`: fewer at the end, none past it or for no such file. `length` over 1 MiB stops the plugin |

Each call costs fuel: about a thousand instructions' worth, and a `read` one more for every 8
bytes asked for (asked, not read: a large read at the end of a file costs as much as one in the
middle).

## What the plugin exports: a preview

`read-file(kind)` returns a `preview` or an error message. `kind` is the id of the manifest's
`[[reads]]` entry the file matched.

The apps preview through plugins ([Plugins in the apps](using.md)); each kind is drawn so:

| Content | Coxswain draws |
|---|---|
| `text` | The text, as the viewer shows plain text |
| `table` | Columns and the first page of rows; `total` says how many rows the file has, when known |
| `tree` | Nodes in pre-order with their depth, label and detail (a size, a type) |
| `picture` | A PNG, its header read before it is decoded (16,384 pixels a side and 64 megapixels at most). The desktop app's preview draws one of up to 16 megapixels (16 bits a sample counting twice) and 8 MiB, not animated; a larger one is named with its size and its alt text. An SVG is refused for now with *SVG pictures from plugins are not supported yet; send a PNG*: it will be drawn in a process of its own with limits on memory and time ([#1289](https://github.com/mwo-dk/coxswain/issues/1289)) |
| `game` | A board: header fields, piece names, moves as written, and the position before the first move and after each |

Every preview has a title and plain `text` as well, so Find and Ask work on the file without
drawing anything ([Find and Ask](using.md#find-and-ask)).
The texts may hold anything a file holds; Coxswain replaces control characters and direction
overrides when it shows them, and keeps joiners and direction marks.

## Limits

Each result is checked before anyone sees it, and its size is counted while it is lifted out of
the plugin's memory, so a result past a limit fails the call without costing Coxswain the memory.

| What | At most |
|---|---|
| Title | 256 bytes |
| Text (for Find and Ask, and text content) | 16 MiB each |
| Table | 256 columns, 1,000 rows, a cell 64 KiB, 16 MiB in all; every row one cell per column; `total` at least the rows given |
| Tree | 100,000 nodes, depth 256, each node at most one deeper than the one before; label and detail 4 KiB each |
| Picture | 32 MiB; 16,384 pixels a side and 64 megapixels; a PNG must start with its signature and header; an SVG is refused for now; alt text 4 KiB |
| Game | 256 fields (name 256 bytes, value 64 KiB), 255 pieces of 1 to 16 bytes, 10,000 moves of 64 bytes, one more position than moves; a board 1 to 32 squares a side with exactly files × ranks squares, each 0 or a piece's number |
| Error message | 1 KiB is shown |
| The whole result | 64 MiB, counting strings and bytes and each list element at the host's size of it; 1,000,000 strings |
| One call | 5,000,000,000 fuel (about one per instruction), 256 MiB of memory for all the plugin's memories together, 10 seconds |
| The `.wasm` file | 64 MiB; one function at most 512 KiB of code, 4,096 variables, 32,000 blocks and branches, 2,000,000 variables times blocks and 4,000 blocks taking values; compiled within 60 seconds on four cores or more ([why](security.md#compiled-once-and-kept)) |

The Rust SDK's builders keep within these: [What the SDK gives you](first-plugin-rust.md#what-the-sdk-gives-you).

## Versions

The manifest's `contract` names the `major.minor` a plugin was built against. Before 1.0 the
minor must be Coxswain's own (`0.1` now): any minor may change the contract. From 1.0 a plugin
of the same major and a minor not newer than Coxswain's runs.

## Split, work and merge

`parallel` lets a plugin that does heavy work run on several threads: `split` cuts file 0 into
chunks, `work` runs once per chunk in an instance of its own, `merge` joins the parts in order.
It is a draft in 0.1: the host does not call it yet ([#1202](https://github.com/mwo-dk/coxswain/issues/1202)),
and the Rust SDK builds the `plugin` world only.

## The whole file

```wit
/// The contract between Coxswain and a plugin (#863): a reader of a file format Coxswain does
/// not read itself. A plugin is handed a file and returns typed content, which Coxswain draws.
///
/// A plugin imports `host` (and `types`, which holds types only), and WASI 0.2 if its toolchain
/// needs it, which Coxswain gives sealed: no folders, no sockets, no environment, no real time.
/// Coxswain refuses a component that imports anything more.
///
/// Every value a plugin returns is checked against the limits written here, and its sizes are
/// counted while it is lifted out of the plugin's memory, before it is copied: a result past a
/// limit fails the call without costing Coxswain its memory. On top of each field's own limit,
/// one result holds at most 64 MiB of strings and bytes in all, and at most 1,000,000 strings.
/// Strings are UTF-8; a component built with another string encoding is refused.
///
/// The texts a plugin returns (titles, labels, cells, messages) come from files and may hold
/// anything; Coxswain replaces control and direction characters when it shows them.
///
/// The manifest's `contract` names this package's `major.minor`; before 1.0 the minor must match.
package coxswain:plugin@0.1.0;

interface types {
  /// A file Coxswain opened for the plugin, read-only: 0 is the file handed in, 1 and up its
  /// companion files in the order the manifest names them. The plugin never sees a path.
  type file = u32;

  /// A name and its value, as a header field of a game or a property of a file.
  /// Name at most 256 bytes, value at most 64 KiB.
  record field {
    name: string,
    value: string,
  }

  /// A table: its column names and the first page of rows. In 0.1 a preview shows this first
  /// page only; later pages come with a call of their own in a later minor.
  /// At most 256 columns and 1,000 rows; every row has one cell per column; a cell at most
  /// 64 KiB; the whole table at most 16 MiB.
  record table {
    columns: list<string>,
    rows: list<list<string>>,
    /// How many rows the whole file has, when the plugin knows; at least as many as `rows`.
    total: option<u64>,
  }

  /// A node of a tree, the tree given in pre-order: the roots have depth 0, and each node's depth
  /// is at most one more than the node before it. At most 100,000 nodes and depth 256; label and
  /// detail at most 4 KiB each.
  record tree-node {
    depth: u32,
    label: string,
    /// Shown beside the label (a size, a type); may be empty.
    detail: string,
  }

  enum picture-format {
    /// Must start with the PNG signature.
    png,
    /// UTF-8. Refused by the host for now (a picture must be a PNG): an SVG is drawn only once
    /// it can be in a process of its own with limits on memory and time.
    svg,
  }

  /// A picture the plugin drew itself. At most 32 MiB; alt text at most 4 KiB. At most 16,384
  /// pixels a side and 64 megapixels in all: a PNG's header is read before it is decoded. An SVG
  /// is refused for now.
  record picture {
    format: picture-format,
    data: list<u8>,
    alt: string,
  }

  /// One position of a board game: exactly `files` x `ranks` squares (each side 1 to 32), row by
  /// row from the top left. A square is 0 when empty, or n for the game's piece n (1-based), so
  /// Coxswain draws it and knows no game's rules; a number past the pieces fails the call.
  record board {
    files: u8,
    ranks: u8,
    squares: list<u8>,
  }

  /// A board game: its header fields, the names of its pieces (at most 255, each 1 to 16 bytes,
  /// such as "wK" or "b-pawn"), its moves as written, and the position before the first move and
  /// after every move, so `positions` has one more entry than `moves`. At most 10,000 moves; a
  /// move at most 64 bytes; at most 256 fields.
  record game {
    fields: list<field>,
    pieces: list<string>,
    moves: list<string>,
    positions: list<board>,
  }

  /// What a preview shows.
  variant content {
    /// At most 16 MiB.
    text(string),
    table(table),
    tree(list<tree-node>),
    picture(picture),
    game(game),
  }

  /// The preview of a file: always a title and plain text, so Find and Ask work without
  /// drawing anything, and one kind of content to draw.
  record preview {
    /// At most 256 bytes.
    title: string,
    /// For Find and Ask; at most 16 MiB. May be empty.
    text: string,
    content: content,
  }

  /// A chunk of the work: a byte range of file 0, or a range of items the plugin numbers itself.
  /// `start` <= `end`.
  record span {
    start: u64,
    end: u64,
  }

  /// One chunk's result: rows of the table the plugin's preview has (its columns, at most 1,000
  /// rows) and text for Find and Ask (at most 1 MiB), as the table limits above. A draft in 0.1:
  /// the host side (#1202) settles how parts become a preview before it is relied on.
  record part {
    rows: list<list<string>>,
    text: string,
  }
}

/// What Coxswain gives a plugin: its files, read-only, by number.
interface host {
  use types.{file};

  /// The size of a file in bytes; none when the plugin was handed no such file.
  size: func(file: file) -> option<u64>;

  /// Up to `length` bytes of a file from `offset`: fewer at its end, none past it; none when the
  /// plugin was handed no such file. `length` is at most 1 MiB; a larger one fails the call.
  /// Reading costs fuel by the bytes read.
  read: func(file: file, offset: u64, length: u32) -> option<list<u8>>;
}

/// What every plugin exports.
interface reader {
  use types.{preview};

  /// Read file 0 into its preview. `kind` is the id of the manifest's `[[reads]]` entry it
  /// matched. An error is a short message for the user, at most 1 KiB.
  read-file: func(kind: string) -> result<preview, string>;
}

/// What a plugin that does heavy work on threads also exports (#863 decision 9). Coxswain runs
/// one sealed instance per thread: `split` in one, `work` in each on its chunks, then `merge`
/// on the parts, always. A draft in 0.1, like `part`.
interface parallel {
  use types.{span, part};

  /// File 0 cut into at most `parts` chunks, in order and not overlapping; more chunks, an
  /// overlap or a wrong order fails the call.
  split: func(kind: string, parts: u32) -> result<list<span>, string>;
  /// One chunk's result.
  work: func(kind: string, chunk: span) -> result<part, string>;
  /// The parts, in the chunks' order, made one.
  merge: func(kind: string, parts: list<part>) -> result<part, string>;
}

/// A plugin.
world plugin {
  import host;
  export reader;
}

/// A plugin that can also work on threads.
world parallel-plugin {
  include plugin;
  export parallel;
}
```

## Questions

#### Why does a plugin get file numbers and not paths?

So it can read only what it was handed. A path would tell it where it is and invite it to ask
for more; numbers give it the file, its companions and nothing else.

#### Why does a large result fail instead of being cut?

Coxswain cannot know which part of a result matters to the plugin. A plugin that builds its result
with the SDK's builders stays within the limits by itself and shows the first part of a large
file.

#### Can a plugin keep state between files?

No. Each call gets a fresh instance with its own memory; nothing survives from one file to the
next. A cache of its own comes with the `cache` permission, later.

#### Which languages can implement it?

Any that can make a WebAssembly component importing the contract and WASI 0.2 at most. Rust with
[the Rust SDK](first-plugin-rust.md), and Go with TinyGo: `plugins/samples/tinygo/` is a TSV
reader built with `tinygo build -target=wasip2` and bindings from `wit-bindgen-go` (its
`build.sh` shows the steps). JavaScript (jco with componentize-js) and Python (componentize-py)
make components of 12 and 18 MB whose largest functions take 168 and 417 KiB: within the caps,
and compiled once, at install, in a few seconds
([Compiled once, and kept](security.md#compiled-once-and-kept)). A JavaScript component is built
with `jco componentize … --disable http fetch-event`, since the sealed WASI gives no `wasi:http`.

---
[← Previous: The manifest](manifest.md) · [Next: Interactive previews, one contract →](interactive.md)
