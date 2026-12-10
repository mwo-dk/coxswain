[← README](../../README.md) · [Docs index](../README.md) · [Plugins](README.md)

# Interactive previews, one contract

> **A design, not built.** This page records how previews will work after
> [#1325](https://github.com/mwo-dk/coxswain/issues/1325), for the owner to read before any code is
> written. It follows the ten decisions taken in the design interview of 10 December 2026, which
> are binding. Where it differs from [The plugin design](design.md) or [The contract,
> plugin.wit](contract.md), this page is the newer word. The draft contract is
> [`crates/coxswain-core/wit/preview.wit`](../../crates/coxswain-core/wit/preview.wit); the build
> parses it, and nothing binds it yet.

A preview is interactive, for any file type. It opens a session on a file, shows a view, and
answers each thing the user does (a step, a pick, a click, a move) with the next view. One
contract serves three kinds of code:

| Who | How it speaks the contract | Sandbox and caps |
|---|---|---|
| Coxswain's own previews | The Rust trait `coxswain_core::preview::Preview`, in process | None: trusted |
| bragd's boards crate (`bragd-boards`) | Plain bragd types and functions, behind one thin adapter in Coxswain that implements the same trait, compiled in | None: trusted |
| Plugins | `preview.wit`, package `coxswain:preview@0.2.0`, as a sealed WebAssembly component | Sealed, with caps per answer and per session |

Games are one use of this contract, not its shape. A PDF, an archive, a log, a table and a chess
database all speak it the same way.

## Contents

- [The ten decisions](#the-ten-decisions)
- [What is built in today](#what-is-built-in-today)
  - [The previews](#the-previews)
  - [The size of the migration](#the-size-of-the-migration)
  - [What stays outside](#what-stays-outside)
- [The contract](#the-contract)
  - [Two kinds of view, negotiated](#two-kinds-of-view-negotiated)
  - [The building blocks](#the-building-blocks)
  - [Fetching on demand](#fetching-on-demand)
  - [Events and the next view](#events-and-the-next-view)
  - [Pick and ask](#pick-and-ask)
  - [Sessions and caps](#sessions-and-caps)
  - [Proposed edits](#proposed-edits)
  - [Find and Ask](#find-and-ask)
  - [Games](#games)
  - [Engines stay outside](#engines-stay-outside)
  - [The manifest](#the-manifest)
- [The Rust trait](#the-rust-trait)
  - [bragd's adapter](#bragds-adapter)
  - [What Coxswain asks of bragd](#what-coxswain-asks-of-bragd)
- [Each preview on the blocks](#each-preview-on-the-blocks)
  - [What the blocks cannot express yet](#what-the-blocks-cannot-express-yet)
- [The speed gate](#the-speed-gate)
  - [Counting the work](#counting-the-work)
  - [The three files, made in the test](#the-three-files-made-in-the-test)
  - [Open, scroll, jump to the end](#open-scroll-jump-to-the-end)
  - [Where it runs](#where-it-runs)
- [The migration, all in 2.41.0](#the-migration-all-in-2410)
  - [The issues](#the-issues)
  - [Order and what runs in parallel](#order-and-what-runs-in-parallel)
- [Open decisions for the owner](#open-decisions-for-the-owner)
- [Questions](#questions)

## The ten decisions

From the interview on [#1325](https://github.com/mwo-dk/coxswain/issues/1325). Each one is
binding; the section that carries it out is named beside it.

| # | Decision | Where on this page |
|---|---|---|
| 1 | Views take user events (step, pick, click, move) and return the next view; games include playing | [Events and the next view](#events-and-the-next-view), [Games](#games) |
| 2 | Game rules come natively from bragd's rules crates; play and review leave cozy-chess. Analysis is pluggable engines (UCI, GTP, gnubg…), installed or in a container, outside the contract | [Games](#games), [Engines stay outside](#engines-stay-outside) |
| 3 | Every plugin may be interactive, for any file type | [The contract](#the-contract) |
| 4 | Two kinds of view, negotiated per app: building blocks Coxswain draws, in both apps; a sealed web view (no network, no files, no Coxswain API) in the desktop app. The plugin answers with the richest it supports | [Two kinds of view, negotiated](#two-kinds-of-view-negotiated) |
| 5 | Desktop-only plugins are allowed; the kinds are declared in the manifest and in the negotiation, so installing and Settings → Plugins say "desktop app only" up front | [The manifest](#the-manifest) |
| 6 | A plugin stays alive while its preview is open: caps per answer and for the session, stopped on close or when idle | [Sessions and caps](#sessions-and-caps) |
| 7 | Plugins may propose changes: Coxswain shows the difference, asks, saves and adds it to Undo; the manifest declares it, Settings shows it | [Proposed edits](#proposed-edits) |
| 8 | bragd's crate implements the same contract as a Rust trait, compiled in, no sandbox or caps | [The Rust trait](#the-rust-trait), [bragd's adapter](#bragds-adapter) |
| 9 | Coxswain's built-in previews move to the contract step by step, games first, each as its own issue | [The migration](#the-migration-all-in-2410) |
| 10 | Speed: trusted code passes Rust values in process; large content is fetched on demand, never whole; a built-in moves only after a work-counting test shows it costs no more on a 4 GB zip, a 2,000-page PDF and a 10-million-game PGN (open, scroll, jump to the end) | [Fetching on demand](#fetching-on-demand), [The speed gate](#the-speed-gate) |

bragd added two points the design follows: its crates use plain types and functions only, with no
trait objects, wrappers or conversion layer, and the one adapter lives on Coxswain's side; and
picking a piece, then its target, with a question where there is a choice, is a general pattern
of the blocks, not a game feature ([Pick and ask](#pick-and-ask)).

## What is built in today

### The previews

Counted on `master` on 10 December 2026, lines without tests (`wc -l`, test modules left out).
"Core" is `crates/coxswain-core`, "terminal" is `crates/coxswain`, "desktop" is `gui/src` and
`gui/src-tauri`. Most readers in core also serve search, so their lines are the size of what a
preview calls, not of what it must change.

How a file becomes a preview today: core names a kind (`viewers::detect_any`, a `&'static str`),
and each app branches on it: the terminal app in an `if` chain behind F3
(`crates/coxswain/src/lib.rs`, about 130 lines), the desktop app in `gui/src/Preview.svelte`
(1,972 lines, about 60 Tauri commands). There is no preview type both apps share; the only typed
content is the plugins' `plugins::content::Content`.

| # | Preview | Core (lines) | Terminal today | Desktop today | Interactions | Large files today |
|---|---|---|---|---|---|---|
| 1 | Text and code | `view.rs` 159, `code::language` | Viewer (`viewer.rs` 1,255): highlighted, line numbers | Highlighted text (highlight.js on a worker) | Scroll, page, go to line, wrap, search, blame, diff | Terminal: line index on a thread (`logs::Lines`, 20M lines), only rows on screen read, plain over 16 MiB. Desktop: first 512 KiB, then the log view |
| 2 | Logs and JSON Lines | `logs.rs` 1,308 | Same viewer, log mode | `LogView.svelte` 485 + `logs.rs` 218 | Follow, level filter, text and field filter, columns, fold traces | Line index, rows by range (`log_rows`), never whole |
| 3 | Hex | `view::hex` | Same viewer | Under the facts | Scroll | First 64 KiB only (`HEX_LINES` 4096), in both apps |
| 4 | Data tree (JSON, YAML, TOML) | none | Text | Tree in Svelte (JS parsers) | Expand | 512 KiB, 500 children a level |
| 5 | Markdown, Mermaid, Graphviz, AsciiDoc | AsciiDoc as text | Text | `renderers.js` (416, shared) | Scroll, links | 512 KiB |
| 6 | HTML page | none | Text | The file in a sandboxed frame | Scroll | Whole file |
| 7 | Calendar, contacts | none | Text | Cards | Scroll | 512 KiB |
| 8 | Office documents and notebooks (docx, pptx, ipynb) and converted ones (LibreOffice, LaTeX, Typst, PostScript, XPS, diagram tools) | `preview_tools.rs`, `media.rs` | Text copies (sheets, EPUB, MSG) | `renderers.js`; `convert.rs` 1,780 | Scroll, slide or page tabs, engine picker, Render | 25 MB to the web view; converted results cached on disk |
| 9 | Spreadsheets | `extract/sheet.rs` | TSV text copy | `xlsx` in JS, 200 rows | Sheet tabs | 25 MB, 200 rows |
| 10 | SQLite, Parquet, dBase, DuckDB | `tables.rs` 542, `dbf.rs` | Text copy, 20 rows | `sqlite_info`, `hyparquet` | Expand schema | 20 rows, cells 60 characters, 2.5 s |
| 11 | PDF | `extract/pdf.rs` (search text only) | Hex | The platform's PDF viewer in a frame | The viewer's own page, zoom, search | Range requests to the file (1000 KiB answers) |
| 12 | Images | none | Hex | `<img>` | None | The web view loads it |
| 13 | Old pictures (TIFF, PSD, JXL, …) | `pictures/` 1,301 | Facts as text | PNG made by core | Pages (TIFF) | 256 MB, 64 megapixels, 2048 px a side, cached |
| 14 | Comics (cbz) | `archive::pages` | Hex | Page by page | Next, back | One page unpacked at a time |
| 15 | Video, audio, HEIC, RAW | `media.rs` 1,170 | Facts | Platform player; poster or waveform | Player's own | Range requests |
| 16 | Fonts | none | Hex | Sample text | None | 25 MB |
| 17 | Tracker music | `music.rs` 247 | Facts | Sample names | None | 64 MB |
| 18 | Archives (zip, tar.*, 7z, rar, cab, …) | `archive.rs`, `tar_index.rs`, `zip_dir.rs`, `seven_list.rs`, `entry_file.rs`: 9,508 | Entered as a folder (Enter); F3 shows hex | List of up to 2,000 entries | Browse in, preview entries | Listing streamed; tar and compressed seek indexes cached; entries read at any offset (`EntryFile`) |
| 19 | Container images | `container_image.rs` 1,033 | As an archive | As an archive | Browse | 500k files, 256 layers |
| 20 | Disk images | `disk_image.rs`, `disk_image/read.rs` 964 | Facts | Facts and next steps | Browse when on | 1 MiB head; 7-Zip listing up to 64 MB |
| 21 | Chess and its family (PGN, ChessBase, SCID, EPD/FEN, Polyglot, draughts, xiangqi, shogi, bridge) | `chess/` and `draughts.rs`, `xiangqi.rs`, `shogi.rs`, `bridge.rs`: about 12,000 (moving to `bragd-gamefiles` in [#862](https://github.com/mwo-dk/coxswain/issues/862)) | `chess.rs` 2,444 + `pieces.rs` 274 + `pictures.rs` 641 | `ChessView.svelte` 1,745 + `chess.rs` 405 | Game table with filters and sort; step, variations, play (pick, promotion), flip, engine, book, opening tree, position search, review, save a line | One pass on a thread writes an on-disk table (52 B a game); rows by range (500); a game parsed on open; position index by external sort |
| 22 | Go (SGF) | `go.rs` 784 | `go.rs` 502 | `GoView.svelte` 492 + `go.rs` 127 | Game list, step, variations, comments | List on a thread, 100k games; a game parsed on open; in an archive, unpacked whole |
| 23 | Neural models and GGUF | `neural.rs`, `local_models.rs`: 2,093 | Facts and text | Netron, sealed frame (vendored, 6.2 MB) | Netron's own: pan, zoom, select | Whole file plus up to 64 siblings, 512 MB each |
| 24 | Geodata and GPX | `geo.rs` 902 | Facts | SVG map | None | 50k features, 400k points |
| 25 | KiCad, OpenSCAD | `kicad.rs` 177, `scad.rs` 251 | Facts | Picture through a tool | Pages (KiCad) | Tool output 64-200 MB |
| 26 | E-books (calibre) | `ebook.rs` 614 | `ebook.rs` 215: text copy | Cover and first chapter | None | Cached per book |
| 27 | Mail, MSG, EPUB, certificates, plist | `extract/mail.rs`, `msg.rs`, `book.rs`: 3,449 (shared with search) | Text copies | Tables and text | Details | 4 MiB of text, 100k messages counted |
| 28 | draw.io | `export` | Text | Vendored viewer (4.2 MB) put into the main page, not sealed | Page tabs, zoom, layers | XML from Rust |
| 29 | BOM (CycloneDX) | `bom/` 3,688 | `bom.rs` 936 | `BomView.svelte` 940 + `bom.js` 178 + `bom.rs` 422 | Tree, sunburst (zoom in and out), status filters, search, details, compare | Whole file up to 64 MiB; children 500 at a time |
| 30 | Provenance (in-toto, SLSA, Sigstore) | `provenance/` 1,858 | `provenance.rs` 850 | `ProvenanceView.svelte` 845 + `provenance.rs` 260 | Columns, statements, checks against disk, compare, open the BOM | Whole file; checks on threads, 256 MiB automatically |
| 31 | Plugins (0.1) | `plugins/content.rs` 502 | `plugin_view.rs` 60: everything flattened to text | `PluginView.svelte` 106 + half of `plugins.rs` | Step a game's positions (desktop only) | One capped answer: 200 rows, 2,000 tree nodes, no paging |

### The size of the migration

| Part | Previews | Lines without tests |
|---|---|---|
| Drawing in the terminal app | 31 | about 8,400 (dedicated files 7,857 + dispatch about 540) |
| Drawing in the desktop app | 31 | about 12,700 (Svelte and JS 7,649 + Tauri commands 5,057), plus vendored viewers (Netron 6.2 MB, draw.io 4.2 MB) |
| Readers in core the previews call | 31 | about 57,000 (84,000 with tests), counting all of `extract/` and `archive.rs`, which mostly serve search, writing and browsing; about 12,000 of them move to bragd in [#862](https://github.com/mwo-dk/coxswain/issues/862) |

The migration rewrites the drawing (about 21,000 lines, which shrink: one block renderer per app
replaces 31 branches) and adds a session over each reader. The readers stay, and gain range
calls where they lack them (archive children by range, tables by range, PDF page text by page).

### What stays outside

These are not file previews and keep their own screens: Compare (Shift+F2), the editor
(Shift+F4), blame and line history (a mode of the text block's host, not of a file kind), Space
(Alt+U), a folder's summary, Coxswain's own stores, and the locked, online-only and inside-an-
archive states, which Coxswain shows before any preview opens.

## The contract

### Two kinds of view, negotiated

| Kind | Drawn by | Apps | For |
|---|---|---|---|
| Blocks | Coxswain, in its theme, with its keys | Both | Everything that is text, tables, trees, pictures, pages, steps and boards |
| Web | The plugin's own HTML, JavaScript and CSS, in a sealed frame: no network, no files, no Coxswain API, only messages to its own session | Desktop | What blocks cannot draw: a graph viewer such as Netron, a diagram viewer, a 3D scene |

When a preview opens, the app sends an `offer`: which app it is, the kinds it draws richest
first (the desktop app `[web, blocks]`, the terminal app `[blocks]`), the user's language, and the
preview's size. The plugin answers with one of the offered kinds its manifest declares, the
richest it supports, and the first view. A plugin that declares only `web` cannot answer the
terminal app; the terminal app never opens a session with it, and says "desktop app only" where
the file would have shown ([The manifest](#the-manifest)).

The built-in previews negotiate the same way. Netron, draw.io and the rendered documents give
`web` in the desktop app and blocks (facts, text, a tree) in the terminal app.

### The building blocks

A view is a flat list of blocks; block 0 is the root, and the two containers name their children
by later index, so a view is a tree with no cycles (WIT has no recursive types). Small blocks
come whole. Large ones come as a size and an id, and Coxswain fetches what is on screen.

| Block | What it is | Sent | Fetched by |
|---|---|---|---|
| `note` | Short styled text, up to 64 KiB | Whole | |
| `fields` | Name and value pairs: a game's header, a file's facts | Whole | |
| `text` | Lines of styled text, or code Coxswain highlights with its own grammars | Count | Line range |
| `bytes` | Bytes of a file (or a range of it) Coxswain draws as hex | File and range | Byte range (read by Coxswain itself) |
| `table` | Columns; rows by range; sorting and a query are events | Columns and row count | Row range |
| `tree` | A tree or a list; children by parent and range | Root count | Parent and range |
| `picture` | One picture, or tiles at zoom levels; regions with tooltips that can be picked | Size, alt text, regions | Tile (level, column, row) |
| `pager` | Numbered pages, one shown: PDF pages, slides, comic pages | Page count, current | Page, as a view of its own |
| `timeline` | Numbered steps with labels, one current: moves, events, versions | Step count, current | Label range |
| `grid` | A grid of cells, each a piece or a short text with marks; edge labels; arrows | Whole (at most 64 x 64) | |
| `buttons` | Actions with labels and suggested keys | Whole | |
| `choice` | One of several options | Whole | |
| `media` | Sound or video played by the app's own player, fed by range | File and range | Byte range (read by Coxswain) |
| `tabs`, `split` | Containers | Whole | |
| `web` | The sealed web view's entry page (kind `web` only) | Path in the package | |

Text is drawn in named roles (`heading`, `dim`, `keyword`, `added`, `removed`, `match`,
`warning`, …), which each app maps to the user's theme; the names are part of the contract.
Marks on things (`selected`, `target`, `last`, `alert`, `hit`, `pickable`) are drawn each app's
way: a tint, a frame, a dot.

Nothing a plugin offers is hidden. Every button is also in the action menu (Shift+F10) and in F9's
command list; a key a plugin suggests is used only when it is free in the preview, and is shown
beside the label and in F1.

### Fetching on demand

A view never carries large content. A `text` block says how many lines it has (`exact`, or
`at-least` while the plugin is still counting); a table how many rows; a pager how many pages.
Coxswain asks `fetch(block, revision, want)` for what is on screen and a margin around it:

| Want | At most per call |
|---|---|
| Lines of a text block, labels of a timeline | 10,000 lines |
| Rows of a table | 1,000 rows |
| Children of a tree node | 1,000 nodes |
| One tile of a picture | 32 MiB, 16,384 pixels a side |
| One page of a pager | One view |
| The block's sizes again | |

Each large block has an `id` and a `revision`. A block whose id and revision are the same in the
next view keeps everything Coxswain fetched for it, so stepping a move does not fetch the game
list again. Sorting a table or opening another game gives it a new revision, and Coxswain drops
the old rows. A `fetch` with a stale revision fails, and Coxswain asks again.

For trusted code the fetch is a Rust call that writes into a buffer Coxswain keeps; for a plugin
it is one call across the sandbox, checked against the limits while the result is lifted out.

### Events and the next view

| Event | When |
|---|---|
| `pick(block, target)` | A click on, or Enter on, a row, a tree node, a cell, a page, a step or a picture's region |
| `press(id)` | A button, by click, key, Shift+F10 or F9 |
| `choose(id, option)` | An option of a choice block |
| `answer(option)` | The answer to the view's question ([Pick and ask](#pick-and-ask)) |
| `step(block, by n / first / last)` | Arrows, Home, End, Page Up and Page Down in a timeline or pager |
| `sort(block, column, descending)` | A column header, or the sort key |
| `query(block, text)` | A filter typed into a table, or the preview's own search |
| `play(move)` | A move written in its family's notation: from an engine line, the book, the opening tree |
| `tick` | The view said it is `busy` (a list still filling, a page still being made); about four times a second |
| `message(text)` | The sealed web view sent its session a message |

The answer is `next`: a new view, `same` (nothing changed), a proposed edit, or a reply to the web
view. Scrolling is not an event: it only fetches.

### Pick and ask

Picking is how any thing in a view is acted on, and it works the same for every file type:

1. The user picks a thing (a piece, a row, a region). The plugin answers with a view that marks
   it `selected` and marks where it can go `target`.
2. The user picks a target. The plugin answers with the result, or with a view that asks a
   question first: which promotion piece, drop or promote a shogi piece, which of two draughts
   captures, which backgammon die; or, for a file that is no game, which of two records to keep.
3. Coxswain shows the question at the thing picked (a small menu at the square in the desktop
   app, a dialog in the terminal app); the answer goes back as `answer`, and Esc goes back to the
   view before the pick.

An option of a question may name a piece (`chess:wQ`); Coxswain draws it as the piece. A Go move
is one pick: the target is the point itself. In the terminal app a grid has a cell cursor; the
arrows move it while the grid has the focus, Tab moves the focus between blocks, and Enter picks.

The plugin decides what can be picked and what is legal, every time. Coxswain only draws.

### Sessions and caps

A session lives while its preview is open (decision 6). Coxswain opens it with `open`, sends
events and fetches, and drops it when the preview closes, when it has been idle for 5 minutes, or
when it passes a cap. A dropped session leaves the preview with a line saying why and an **Open
again** button; reopening starts a new session at the view the user had, by its first event.

| Cap | Per answer | Per session |
|---|---|---|
| Fuel | As 0.1 (`limits.fuel`), with reads costing fuel by their bytes | All calls together: 100 times one answer's fuel |
| Time | The 0.1 deadline (2 s in process, longer in the apps' child) | Idle for 5 minutes ends it |
| Memory | | The instance's memory, at most 256 MiB |
| Result | 64 MiB of strings and bytes, 1,000,000 strings, and each block's own limit | |

Trusted code (the built-in previews and bragd's boards) has no caps (decision 8); it is held to
the speed gate instead ([The speed gate](#the-speed-gate)). Work that must go on without the user
(reading a 10-million-game file once) runs on Coxswain's threads as it does today, and the view
says `busy` until it is done.

### Proposed edits

A plugin whose manifest says `edits = true` may answer an event with `propose`: a line saying
what changes and the length of the file's whole new content. Coxswain then:

1. reads the new content in ranges of at most 1 MiB (`proposed`), into a file beside the
   original, never over it;
2. shows the difference with Compare's own engine (text side by side, or hex), in both apps;
3. asks: **Save** or **Discard**;
4. on Save, replaces the file atomically and adds the change to Undo
   (`coxswain_core::undo`), so Ctrl+Z puts the old file back; on Discard, deletes the new file;
5. tells the session which (`decided`), and shows the view it answers with.

A plugin never writes anything itself. Settings → Plugins says "may propose changes to files" for
such a plugin, and installing shows it. Built-in previews use the same path: saving a played line
or a review into a PGN file becomes a proposed edit, with its difference shown first.

### Find and Ask

A session gives text for Find and Ask by range of its own numbering (pages, games, entries),
at most 1 MiB a call, until an empty answer: never the whole file at once. The indexing helper
opens its own session, apart from any preview, and asks only for text.

### Games

A game is one use of the blocks, not a block of its own:

| Part | Block |
|---|---|
| The board | `grid`: cells with pieces named `family:code` (`chess:wN`, `shogi:+R`, `xiangqi:rC`, `go:b`), marks for the picked piece, its legal targets, the last move and check; edge labels; arrows |
| The moves | `timeline`: one step a move, labels as written, the current one marked |
| Variations | `choice` at a move that branches (Up and Down pick it) |
| Comments | `note` |
| The header | `fields` |
| The games of a database | `table` by range, with sort and query, as the games table pages today |
| Hands, captured pieces, a bridge deal | `grid` cells with text, or `fields` |
| Flip, next game, save the line | `buttons` |

Each app draws pieces in its own art: the desktop app the SVG sets it has, the terminal app its
mosaics, letters, or kitty and sixel pictures where the terminal shows them.

Playing is pick and ask ([above](#pick-and-ask)). The rules come from bragd's rules crates
(`rules-chess`, `rules-go`, `rules-shogi`, `rules-xiangqi`, `rules-draughts`), natively and
trusted, through `bragd-boards` (decision 2). Coxswain's play and review stop using cozy-chess,
and it leaves the dependency tree. A plugin for another game brings its own rules inside its
sandbox; Coxswain knows no game's rules.

### Engines stay outside

Engines are not part of the contract (decision 2). A view says which position it shows in
`position`, in its family's notation (`chess:` and a FEN, `shogi:` and an SFEN, `go:` and SGF
setup). Coxswain's engine runner, outside any preview, takes that position to the engine the user
chose (UCI, GTP, gnubg…, installed or in a container), and draws its lines beside the view, as
it does today. Playing an engine's move sends `play`. The opening book and the opening tree work
the same way: Coxswain's own panels beside the view, keyed by `position`.

### The manifest

Two new fields in `[plugin]`, both shown when installing and in Settings → Plugins:

| Field | Values | Shown as |
|---|---|---|
| `kinds` | `["blocks"]`, `["web"]` or `["web", "blocks"]` | `["web"]` alone: "desktop app only", and the terminal app lists the plugin with that line |
| `edits` | `true` or `false` (default) | "May propose changes to files" |

The terminal app installs a desktop-only plugin too (both apps share the plugin folder), and says
so before installing.

## The Rust trait

The trait is what the built-in previews and bragd's adapter implement; the WebAssembly host
implements it over `preview.wit`. Built for speed (decision 10), with no layer that is not
needed:

- **Static dispatch.** The apps hold one `enum Session { Text(..), Archive(..), Games(..), …,
  Plugin(..) }`; no `Box<dyn>` anywhere on the trusted path.
- **No allocation per event.** A view is written into a `View` the host keeps and clears between
  calls, so its buffers are reused. Texts are `Cow<'s, str>`: borrowed from the session when they
  exist there, made only when they must be (a status line with a number).
- **No conversion.** Trusted code hands Rust values; only the plugin host converts, once, at the
  sandbox.

```rust
/// One open preview of a file (`docs/plugins/interactive.md`).
pub trait Preview: Sized {
    /// Opens file 0 of `files` (and its companions) for `offer`'s app; `kind` is the reader's
    /// id. Returns the session and the kind of view chosen.
    fn open(files: Files, kind: &str, offer: &Offer) -> Result<(Self, Kind), Error>;

    /// Writes the view now into `out`, which the host has cleared.
    fn view<'s>(&'s self, out: &mut View<'s>);

    /// Takes a user event. The host calls `view` again unless the answer is `Next::Same`.
    fn event(&mut self, event: Event<'_>) -> Result<Next, Error>;

    /// Writes part of a large block into `out`, which the host has cleared.
    fn fetch<'s>(&'s mut self, block: u32, revision: u32, want: Want, out: &mut Chunk<'s>)
        -> Result<(), Error>;

    /// Appends the text of `part` (the session's own numbering) to `out`; false when there is
    /// no more.
    fn text(&mut self, part: Range<u64>, out: &mut String) -> Result<bool, Error>;

    /// The bytes of a proposed edit. Only sessions that propose implement these.
    fn proposed(&mut self, _part: Range<u64>, _out: &mut Vec<u8>) -> Result<(), Error> {
        Err(Error::NothingProposed)
    }
    fn decided(&mut self, _saved: bool) {}
}

pub struct View<'s> {
    pub title: Cow<'s, str>,
    pub blocks: Vec<Placed<'s>>,        // reused: cleared, never dropped, between calls
    pub focus: Option<(u32, Target)>,
    pub busy: bool,
    pub ask: Option<Ask<'s>>,
    pub status: Cow<'s, str>,
    pub position: Cow<'s, str>,         // for engines, outside the contract
}

pub struct Placed<'s> { pub id: u32, pub revision: u32, pub block: Block<'s> }

pub enum Block<'s> {
    Note(&'s [Line<'s>]),
    Fields(&'s [(Cow<'s, str>, Cow<'s, str>)]),
    Text { lines: Count, language: &'s str, wrap: bool },
    Bytes { file: u32, range: Range<u64> },
    Table { columns: &'s [Cow<'s, str>], rows: Count, sorted: Option<(u32, bool)>, query: bool },
    Tree { roots: Count },
    Picture { width: u32, height: u32, tile: Option<u32>, alt: Cow<'s, str>, regions: &'s [Region<'s>] },
    Pager { pages: Count, current: u64 },
    Timeline { steps: Count, current: u64 },
    Grid(Grid<'s>),
    Buttons(&'s [Button<'s>]),
    Choice { id: &'s str, label: Cow<'s, str>, options: &'s [Cow<'s, str>], chosen: u32 },
    Media { file: u32, range: Range<u64>, mime: &'s str, alt: Cow<'s, str> },
    Tabs { labels: &'s [Cow<'s, str>], children: &'s [u32], shown: u32 },
    Split { across: bool, children: &'s [u32], shares: &'s [u8] },
    Web(&'s str),
}

pub struct Grid<'s> {
    pub columns: u32,
    pub rows: u32,
    pub cells: &'s [Cell],              // row by row from the top left
    pub column_labels: &'s [&'s str],
    pub row_labels: &'s [&'s str],
    pub arrows: &'s [((u32, u32), (u32, u32))],
}

#[derive(Clone, Copy)]
pub struct Cell { pub piece: &'static str, pub marks: Marks }   // Marks: a bit set, Copy

pub enum Event<'e> {
    Pick(u32, Target), Press(&'e str), Choose(&'e str, u32), Answer(u32),
    Step(u32, Step), Sort(u32, u32, bool), Query(Option<u32>, &'e str), Play(&'e str),
    Tick, Message(&'e str),
}

pub enum Next { View, Same, Propose { summary: String, length: u64 }, Reply(String) }
```

`Files`, `Offer`, `Kind`, `Count`, `Target`, `Step`, `Want`, `Chunk`, `Line`, `Region`,
`Button`, `Ask` and `Error` mirror the `.wit` types of the same names. `Files` hands out readers
by number, over a file, an archive member or a stream, as `host.read` does for a plugin.

Why `view` is apart from `event`: a step that changes nothing large (a move on a board) costs one
`event` and one `view` that borrows the session's state, and the host draws from the borrow. The
WebAssembly host's `Preview` keeps the last view it lifted and lends it the same way.

### bragd's adapter

bragd publishes plain types and functions in `bragd-boards` 0.1.0, on top of `bragd-gamefiles` and
the rules crates: a `View` (a grid of cells with pieces and marks, the move list, the current
move, the header), an `Event` (step, go to a move, pick a cell, make a move), `open(source,
range) -> Games`, and `game.apply(event) -> View`. bragd's crates never depend on a `coxswain-*`
crate and use no names from other projects.

Coxswain's side is one module, `coxswain_core::preview::games`, that implements `Preview` over
them:

| Coxswain asks | The adapter does |
|---|---|
| `open` | `bragd_boards::open(source, range)`; the first view is the games table (a database) or the board (one game) |
| `view` | Borrows bragd's `View`: the header as `fields`, the moves as a `timeline`, the board as a `grid` whose cells the adapter copies into its own reused buffer of `Cell` (at most 64 x 64, no allocation after the first), the question as `ask` |
| `event` | Maps one to one: `step` to step, `pick` on a step to go to a move, `pick` on a cell to pick a cell, `play` to make a move, `answer` to the answer |
| `fetch` rows | `Games` rows by range, as the games table pages today |
| `fetch` labels | The move list by range, borrowed |
| `text` | The games' text by range, as today's search reads them |

The only copy is the grid's cells, a few hundred `Copy` values a step.

### What Coxswain asks of bragd

All plain types and functions; each to settle with bragd before Friday 11 December:

1. **An answer event and a question in the view.** `Event` gets an answer to the view's
   question; `View` holds the question and its options (promotion piece, shogi drop or promote,
   draughts capture path, backgammon die).
2. **The view by reference.** `game.apply(&mut self, event)` and then `game.view(&self) -> &View`
   (or `apply` returning `&View`), so a step allocates nothing on either side.
3. **Piece names as `&'static str`**, named per family: `chess:wN`, `shogi:+R`, `xiangqi:rC`,
   `go:b`, `draughts:wK`.
4. **Marks per cell:** at least the picked piece, legal targets, the last move and check.
5. **Variations and comments in the view:** the variations that branch at the current move, and
   the comment at it, so stepping keeps today's Up and Down and the comments.
6. **The position in its notation** (FEN, SFEN, SGF setup) in the view, for the engines outside.
7. **Edge labels per family** (a to h and 1 to 8; shogi's 9 to 1 and its rank numerals).
8. **`Games` by range:** a count that is "at least" during a plain PGN's first pass, rows by
   range with sort and query as today's table, and a game by number; SCID and ChessBase seek
   directly, a PGN after its one streaming pass.
9. **A game written back as text** (PGN with the played line or the review's comments), for the
   proposed edit that saves it.
10. **Builds where Coxswain ships:** MIT only, pure Rust (static musl), each BSD's packaged Rust
    (`tools/msrv-check.py`), as for `bragd-gamefiles`.

bragd expects `bragd-boards` green by about Tuesday 15 December, once this contract is agreed on
Friday 11 December; the plan below is built around that date.

## Each preview on the blocks

| # | Preview | Blocks (both apps unless said) | Desktop richer kind | New in the terminal app |
|---|---|---|---|---|
| 1 | Text and code | `text` with a language; `buttons` for wrap, line numbers, source and rendered | | |
| 2 | Logs and JSON Lines | `text` (count `at-least` while following), `choice` for the level, `query` for text and field filters, `buttons` for follow, columns, fold | | |
| 3 | Hex | `bytes` | | The whole file by range, not the first 64 KiB |
| 4 | Data tree | `tree` by parent and range | | A tree, not text |
| 5 | Markdown, Mermaid, Graphviz, AsciiDoc | `text` in roles (headings, code, links) | `web`: today's rendered HTML, now sealed | |
| 6 | HTML page | `text` (the page's text) | `web` | |
| 7 | Calendar, contacts | `table` | | A table |
| 8 | Office documents, notebooks, converted ones | `pager` of pages as `text` (and `picture` where a tool made one); `choice` for the engine; `buttons` for Render and Try again; `busy` while a tool runs | `web` for the HTML renderers; the platform PDF viewer for a converted PDF | Pages of text |
| 9 | Spreadsheets | `tabs` of `table`s by range | | Tables, every row, not a TSV copy |
| 10 | SQLite, Parquet, dBase, DuckDB | `tabs`: one `table` a table, rows by range; `fields` for the schema | | Every row, sorted and filtered |
| 11 | PDF | `pager` of page text | `web`: the platform's PDF viewer, as today | Pages of text, not hex |
| 12 | Images | `picture`, tiled when large | | Pictures by kitty or sixel; half blocks elsewhere |
| 13 | Old pictures | `picture`; `pager` for TIFF pages | | The same |
| 14 | Comics | `pager` of `picture`s | | The same |
| 15 | Video, audio | `media` and `fields`; a poster `picture` | | Facts and the poster |
| 16 | Fonts | `picture` of sample text | | The sample as a picture |
| 17 | Tracker music | `fields` and a `table` of samples | | |
| 18 | Archives | `tree` by parent and range; picking an entry opens its own preview | | A tree in the preview, besides entering it as a folder |
| 19 | Container images | `tree` (the merged layers) and `fields` | | |
| 20 | Disk images | `fields`, and `tree` when listing is on | | |
| 21 | Chess and its family | [Games](#games): `table`, `grid`, `timeline`, `choice`, `note`, `fields`, `buttons`, pick and ask | | |
| 22 | Go | The same | | |
| 23 | Neural models, GGUF | `fields` and a `tree` of the layers | `web`: Netron, as today | |
| 24 | Geodata, GPX | `fields` and a `picture` (the map) | | The map as a picture |
| 25 | KiCad, OpenSCAD | `pager` of `picture`s | | The pictures |
| 26 | E-books | `pager` of chapter text and a cover `picture` | | |
| 27 | Mail, MSG, EPUB, certificates, plist | `fields`, `text`, a `table` of attachments | | |
| 28 | draw.io | `tree` of pages and shapes' labels | `web`: the draw.io viewer, now sealed (today it runs in the main page) | |
| 29 | BOM | `tabs`: a `tree` by range, a `picture` of the sunburst with picked regions, `fields` for details, `choice` for the mode, `buttons` for filters and compare | | |
| 30 | Provenance | `split` of three `table`s (inputs, build, outputs), `fields`, `buttons` for checks and compare, `busy` while checking | | |
| 31 | Plugins | Whatever the plugin returns | `web` if it has one | Every block, drawn, not flattened |

### What the blocks cannot express yet

Five gaps were found while mapping; the draft `.wit` already adds what closes each:

| Gap | Seen in | Added |
|---|---|---|
| A hex view of a file range | Hex, archive entries | `bytes`: Coxswain reads and draws the bytes itself |
| Sound and video | Video, audio | `media`: the app's own player, fed by range; the terminal app shows the `alt` |
| Work that changes a view with no user event | Games table filling, converters, provenance checks, follow mode | `busy` in the view and the `tick` event |
| Moves from outside the board | Engine lines, book, opening tree | `play(move)`, and `position` in the view |
| A sunburst and other charts in the terminal app, which draws pictures only with kitty or sixel today | BOM, maps, images | The terminal app draws any `picture` in half blocks where the terminal has no pictures (as its board mosaics do) |

Two things stay with each app, not the contract: a side-by-side view with linked scrolling (only
Compare needs it, and it stays outside), and editing text in place (the editor).

## The speed gate

A built-in preview moves to the contract only after a test shows it costs no more than today
(decision 10). If it costs more, it stays on its old code until the contract is fixed.

### Counting the work

The proof counts work, never a clock (the BSD and illumos machines are 5-10 times slower):

| Counter | What it counts | Exists today |
|---|---|---|
| `work::read()` | Bytes read from files and archive members, and read calls | New: relaxed atomic adds in the readers' read paths (`Files`, `EntryFile`, the game sources), a few nanoseconds against a system call |
| `work::made()` | Items made: rows, entries, games parsed, lines indexed, pages read | New, at the same places as the counters below |
| `archive::heads()`, `HEADERS`, `PASSES` | Archive heads, headers and passes | Yes |
| `EntryFile::unpacked()`, `unpackings()` | Bytes unpacked from archive members | Yes |
| `Library::unpacked()` | Game blocks unpacked | Yes (moves to the adapter with #862) |

Each scenario below is run on the old code first, in the first issue, and its counts are written
into the test as the **baseline**, a table of numbers beside the test. A migrated preview must
then count no more than its baseline on every counter, in every scenario. Beside the counts,
`coxswain_core::assert_costs_at_most(2, old, new)` compares the old and new code timed on the same
machine while both exist, in the migration's own pull request, to catch a cost the counters
miss; it is the same-machine comparison CLAUDE.md allows. The old code is deleted in that pull
request, and the counts stay as the gate.

For the PDF the old cost is the platform viewer's, which Coxswain's code does not run. There the
gate proves the new pager is flat: page 2,000 costs at most what page 1 costs plus the
cross-reference table, in counts, and `assert_costs_at_most(4, page 1, page 2,000)`.

### The three files, made in the test

None is stored in the repository. Each is made by the test into `CARGO_TARGET_TMPDIR`, under a
fake `HOME`, and deleted when it ends.

| File | Made how | On disk |
|---|---|---|
| A 4 GB zip | 200,000 small stored entries in nested folders (real bytes), and one stored 4 GiB entry of zeros written as a hole (`set_len`), so the file is sparse; zip64 headers and central directory at the end. The big entry's CRC-32 is made by combining the CRC of 1 MiB of zeros with itself (`crc32fast`'s `combine`), so nothing reads 4 GiB | About 30 MB |
| A 2,000-page PDF | A small writer in the test: a catalogue, a page tree of 2,000 pages, each with a content stream of a few text lines naming its number; a classic cross-reference table, and a second copy with a cross-reference stream and object streams, as most producers write today | About 1 MB each |
| A 10-million-game PGN | The generator of `tests/million_games.rs`, ten times longer: games numbered and varied (players, results, a comment holding a `[` in some) so no reader can take a shortcut | About 1.1 GB, which cannot be sparse |

### Open, scroll, jump to the end

Each scenario drives the preview the way the app does, through the trait, with a screen of 50
rows (one page for the PDF):

| Scenario | 4 GB zip | 2,000-page PDF | 10-million-game PGN |
|---|---|---|---|
| Open | `open`, the first view, the root's first 50 children | `open`, the first view, page 1's text | `open`, the first view, the table's first 50 rows (with the count still `at-least`) |
| Scroll | 20 screens down the largest folder | 20 pages forward | 20 screens down the table |
| Jump to the end | The last 50 children of the largest folder | Page 2,000 | The last 50 rows, once the count is exact; then the last game's board at its last move |

The baseline drives the old code through the same steps: for the zip the panel's browse path
(the preview lists only 2,000 entries today); for the PGN `chess::Library` (or `bragd-gamefiles`
after #862) and its table query.

### Where it runs

The counts do not depend on the system, so the gate runs on Linux only: a test binary of its own,
`crates/coxswain-core/tests/preview_speed.rs`, built in release, one scenario at a time. It runs
in CI's Linux job on every pull request and in the nightly and Release runs. The 1.1 GB PGN takes
about a minute to make and read in release; the zip and the PDF take seconds.

## The migration, all in 2.41.0

Release on Sunday 20 December 2026: the rehearsal runs on Saturday 19 December at 06:17 UTC, so
every pull request below is merged by Friday 18 December. Each issue is one pull request, in
milestone 2.41.0, with its own docs, F1 entries, pictures and changelog row; each deletes the code
it replaces in the same pull request (no legacy). Risky ones (archives, edits that overwrite
files) get a Fable review.

### The issues

| Id | Issue | Needs | Size |
|---|---|---|---|
| A | **Speed gate:** `work` counters, the three generators, `preview_speed.rs`, and the baselines of today's code | Nothing | M |
| B | **Contract in core:** `coxswain_core::preview` with the types, the trait, the `Session` enum, the fetch cache by id and revision, idle and close, the five gaps' additions | This design agreed | M |
| C | **Terminal app draws blocks:** one renderer for every block, focus and Tab, the grid's cell cursor, pick and ask, buttons in Shift+F10, F9 and F1, half-block pictures | B | L |
| D | **Desktop app draws blocks:** one Svelte renderer (reusing `Rows.svelte`'s virtual scroll), Tauri `preview_open`, `preview_event`, `preview_fetch`, `preview_close` | B | L |
| E | **Plugins on 0.2:** `preview.wit` replaces `plugin.wit`, the WebAssembly host implements `Preview` with session caps, the manifest's `kinds` and `edits`, Settings → Plugins lines, the Rust SDK `coxswain-plugin` and the samples, `contract.md`; deletes `content.rs`'s flattening, `plugin_view.rs` and `PluginView.svelte` | B, C, D | L |
| F | **Sealed web view** (desktop): the frame, its content security policy, the message channel; Netron and draw.io move into it | D | M |
| G | **Proposed edits:** the copy beside the file, Compare's difference, Save or Discard, atomic replace, Undo (Fable review) | B, C, D | M |
| H | **Games, the chess family:** the adapter over `bragd-boards`; chess, draughts, xiangqi, shogi, bridge, EPD/FEN and Polyglot on the blocks; play by pick and ask with bragd's rules; cozy-chess out; engines, book, opening tree, position search and review beside the view by `position`; saving a line as a proposed edit; the 10-million-game gate; deletes `ChessView.svelte`, the terminal app's `chess.rs` and the desktop `chess.rs` | #862 merged, `bragd-boards` 0.1.0, A, B, C, D, G | L |
| I | **Games, Go:** the same for SGF; deletes `GoView.svelte` and both `go.rs` views | H's adapter | S |
| J | **Text, code, logs, hex:** `text` and `bytes`; the terminal viewer and `LogView.svelte` become the `text` block's renderers | A, B, C, D | M |
| K | **Archives, container images, disk images, comics:** `tree` by range and `pager`; the 4 GB gate (Fable review) | A, B, C, D | M |
| L | **PDF:** `pager` of page text (page text by page from `extract/pdf.rs`), `web` with the platform viewer in the desktop app; the 2,000-page gate | A, B, C, D, F | M |
| M | **Tables:** spreadsheets, SQLite, Parquet, dBase, DuckDB on `table` by range, sort and query | B, C, D | M |
| N | **Pictures and media:** images, old pictures, fonts, video and audio, tracker music, geodata, KiCad, OpenSCAD, e-books | B, C, D | M |
| O | **Documents:** Markdown and the diagram kinds, HTML, docx, pptx, notebooks, converted documents, calendar, contacts, mail, MSG, EPUB, certificates, plist, data trees | B, C, D, F | L |
| P | **BOM and provenance** | B, C, D | M |
| Q | **Models:** neural models and GGUF (`fields`, `tree`; Netron as `web`) | B, C, D, F | S |
| R | **One door:** the F3 chain in the terminal app and the branches of `Preview.svelte` become one call to the session for every kind; `viewers::detect_any` names the session; the release's whole review pass | All above | S |

S is a day or less, M one to two days, L two to three days of one agent.

### Order and what runs in parallel

| When | Runs at once |
|---|---|
| Fri 11 Dec | This design agreed with the owner and with bragd. A and B start |
| Sat 12 to Mon 14 Dec | C and D (B's types are enough to start on Saturday); A's baselines |
| Mon 14 to Wed 16 Dec | E, F and G; J, K, M, N and P, each as soon as C and D are merged |
| Tue 15 to Thu 17 Dec | H once `bragd-boards` 0.1.0 is published and #862 is merged; L, O and Q once F is merged |
| Thu 17 Dec | I after H |
| Fri 18 Dec | R; the review pass over the release as a whole |
| Sat 19 Dec | The rehearsal |
| Sun 20 Dec | 2.41.0 |

The critical path is B, then C and D, then H (which waits for bragd on Tuesday), then R. With ten
issues free to run at once after Monday, the plan needs about eight agents working in parallel
from Monday to Thursday.

## Open decisions for the owner

1. **A preview that fails the gate on Friday.** Decision 10 keeps it on its old code; "done =
   milestone empty" then holds the release. Move its issue to 2.42.0, or hold 2.41.0?
2. **The gate's cost in CI.** About a minute and 1.1 GB of disk on every pull request's Linux job,
   or only on pull requests that touch previews and in the nightly and Release runs?
3. **The PDF in the terminal app** becomes pages of text. Drawing pages as pictures needs a PDF
   rasteriser in pure Rust (such as `hayro`), a new dependency: now, later, or never?
4. **The rendered documents** (Markdown, docx, pptx, AsciiDoc, …) move from the desktop app's main
   page into the sealed web view, where they lose nothing but gain a sandbox. Agreed?
5. **Plugins built for 0.1** stop working: no release carries plugins, so nothing is kept for
   them, and the samples move to 0.2. Agreed?
6. **The terminal app's grid drawn by a plugin** (the earlier design's "characters and colours
   drawn into a grid Coxswain hands it") is replaced by the blocks. Agreed?

## Questions

#### Why blocks, and not a web view everywhere?

The terminal app has no web view, and decision 4 asks for one contract in both apps. Blocks also
follow the user's theme and keys without the plugin knowing them, and Coxswain can fetch only
what is on screen because it knows what each block is.

#### Why is a game not a block of its own?

Because nothing about a board is special to games: a grid of cells with marks also draws a
calendar or a puzzle, and a timeline also steps through a log's events. Picking and asking is the
same for a chess piece and a record to keep. A game is the grid, the timeline, a table and pick
and ask together.

#### Does a plugin see the user's keys?

No. Coxswain turns keys and clicks into events (a step, a pick, a button pressed). A key a plugin
suggests for a button is used only when it is free in the preview.

#### What happens to a preview whose plugin is stopped?

The preview keeps what it shows, with a line saying why the session ended (idle, a cap passed) and
an **Open again** button. Reopening starts a new session.

#### Can a plugin change a file?

Only by proposing it, and only when its manifest says so: Coxswain shows the difference, asks, and
saves only on Save, with the old file in Undo.

#### Why do the built-in previews need a speed test and plugins do not?

A built-in preview replaces code people use today, so it must not be slower. A plugin is new, and
its caps hold it instead.

---
[← Previous: The contract, plugin.wit](contract.md) · [Next: The security model →](security.md)
