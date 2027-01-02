[← README](../../README.md) · [Docs index](../README.md) · [Plugins](README.md)

# Interactive previews, one contract

> **A design, being built.** This page records how previews work after
> [#1325](https://github.com/mwo-dk/coxswain/issues/1325). It follows the ten decisions taken in
> the design interview of 10 December 2026, which are binding. Where it differs from [The plugin
> design](design.md), this page is the newer word. The contract,
> [`crates/coxswain-core/wit/preview.wit`](../../crates/coxswain-core/wit/preview.wit), is built
> for plugins: both apps built with `--features plugins` run plugins on it
> ([The contract, preview.wit](contract.md) says how it is today). The parts of #1325 for
> Coxswain's own previews are built one by one.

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
- [The owner's answers](#the-owners-answers)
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
| 10 | SQLite, Parquet, dBase, DuckDB | `tables.rs` 542, `dbf.rs` | Text copy, 20 rows | Tables on the preview blocks; Parquet is read in core (`preview/parquet_rows.rs`) | Expand schema | 20 rows, cells 60 characters, 2.5 s |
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
| 32 | File facts (EXIF, audio tags, executables: PE, ELF, Mach-O) under every preview | `facts.rs` | In text copies | `file_facts` (`preview.rs` 446-660) | None | Header reads only |
| 33 | Command output (kind `output`) | | The viewer | Text | Scroll | As the text viewer |

Besides its own branch, a preview in the desktop app has the header's toggles: Source and Rendered
(Markdown, SVG, geodata), Diff (git) and Blame.

### The size of the migration

| Part | Previews | Lines without tests |
|---|---|---|
| Drawing in the terminal app | 33 | about 8,400 (dedicated files 7,857 + dispatch about 540) |
| Drawing in the desktop app | 33 | about 12,700 (Svelte and JS 7,649 + Tauri commands 5,057), plus vendored viewers (Netron 6.2 MB, draw.io 4.2 MB) |
| Readers in core the previews call | 33 | about 57,000 (84,000 with tests), counting all of `extract/` and `archive.rs`, which mostly serve search, writing and browsing; about 12,000 of them move to bragd in [#862](https://github.com/mwo-dk/coxswain/issues/862) |

The migration rewrites the drawing (about 21,000 lines, which shrink: one block renderer per app
replaces 33 branches) and adds a session over each reader. The readers stay, and gain range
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
| Blocks | Coxswain, in its theme, with its keys | Both | Text, tables, trees, pictures, pages, steps, grids, buttons and choices |
| Web | The plugin's own HTML, JavaScript and CSS, in a sealed frame | Desktop | What blocks cannot draw: a graph viewer such as Netron, a diagram viewer, a 3D scene |

When a preview opens, the app sends an `offer`: which app it is, the kinds it draws richest first
(the desktop app `[web, blocks]`, the terminal app `[blocks]`), the user's language, and the
preview's size. The plugin answers with one of the offered kinds its manifest declares, the
richest it supports, and the first view. A plugin that declares only `web` cannot answer the
terminal app; the terminal app never opens a session with it, and says "desktop app only" where
the file would have shown ([The manifest](#the-manifest)). A built-in preview's offer also names
the other pane's folder (`beside`), where provenance looks for the files it names; a plugin's
never does.

**The sealed frame** has no network, no Coxswain API and no files but those Coxswain serves it.
Its `web` block names an entry page inside the package's `web/` folder (a relative path, no `..`,
no link out of the folder) and the ranges of the files handed in that the frame may read. Coxswain
serves them read-only, with range requests, at addresses of this session only, one for each range
by its index in the list. A plugin's page runs in a web view of its own, laid over the preview
pane, so in a web process of its own, which Coxswain ends when it stops answering for ten seconds
([What a web view can reach](security.md#what-a-web-view-can-reach)); Coxswain's own viewers run in
a frame of the app's page. Either is sandboxed to scripts and nothing more (no same
origin, no pop-ups; a viewer's frame cannot move the app's page, and a plugin's page goes only to
its own session's `web/` pages), under a content security policy of `default-src 'none'`
with the session's own addresses allowed for scripts, styles, pictures, fonts and fetches, and
`form-action 'none'`. The app's own policy and its navigation handler let a frame go only to the
app's files and to sealed views that are open, never to the web, to the app's page or to a
`data:` or `blob:` document, so the frame cannot send what it read anywhere by loading a page; it
can still show one of the app's files in its place, which it cannot read back. Its only other channel is
`message` and `reply` with its own session. A plugin's page posts its messages to `parent` as a
frame would; with no page above it, `parent` is the page itself, so it also hears its own posts:
it takes only those with a `reply`. This is how Netron gets a 512 MB model, by
ranges, without a channel of 1 MiB messages.

**Not on macOS or Windows, for plugins** (the owner, 14 and 16 December 2026). On macOS,
WKWebView lets a page's `preconnect` and WebRTC out, which no policy stops, and a proxy for its
traffic needs macOS 14. On Windows, WebView2 sends WebRTC's STUN requests over UDP past the
proxy that holds the rest of its traffic; neither the policy's `webrtc 'block'` nor Chromium's
`disable_non_proxied_udp` switch stopped them in the self-check. So on macOS and Windows the
desktop app offers a plugin `[blocks]` only: a plugin that also gives blocks shows them, and one
that gives only `web` says once that it needs a web view, which the desktop app there does not
give plugins. Coxswain's own viewers (Netron, draw.io), which open no such connection, keep their
sealed views on every system. Closing the gap is
[#1404](https://github.com/mwo-dk/coxswain/issues/1404).

The built-in previews negotiate the same way. Netron, draw.io and the rendered documents give
`web` in the desktop app and blocks (facts, text, a tree) in the terminal app. The platform's PDF
viewer and media player are not the sealed kind: they are the app's own viewers, reached through
the `media` block.

### The building blocks

A view is a flat list of blocks; block 0 is the root, and the two containers name their children
by later index, so a view is a tree with no cycles (WIT has no recursive types). Small blocks come
whole. Large ones come as a size and an id, and Coxswain fetches what is on screen.

| Block | What it is | Sent | Fetched by |
|---|---|---|---|
| `note` | Short styled text, up to 64 KiB | Whole | |
| `fields` | Name and value pairs: a header, a file's facts | Whole | |
| `text` | Lines of styled text, or code Coxswain highlights with its own grammars | Count | Line range |
| `bytes` | Bytes of a file handed in (or a range of it), which Coxswain reads and draws as hex | File and range | Byte range |
| `table` | Columns; rows by range; sorting and a query are events, and the query now (shown in its box, so a filter set before stays in view) | Columns and row count | Row range |
| `tree` | A tree or a list, with columns; children by parent and range; sortable | Columns and root count | Parent and range |
| `picture` | Tiles the plugin makes (each a PNG), or a range of a file Coxswain decodes (JPEG, PNG, WebP, GIF with its animation, AVIF; SVG, a plugin's drawn in a process of its own); regions with tooltips that can be picked | Size, alt text, regions | Tile (level, column, row) |
| `pager` | Numbered pages, one shown: PDF pages, slides, comic pages | Page count, current | Page, as a view of its own (no pager inside it) |
| `timeline` | Numbered steps with labels, one current: moves, events, versions | Step count, current | Label range |
| `grid` | Things in cells or on points, each a symbol with marks; edge labels; arrows | Whole (at most 64 x 64) | |
| `buttons` | Actions with labels, suggested keys, an optional prompt for a typed line with the line it starts with (the value now), and an optional tip that says what it does (a tooltip in the desktop app, the status line and F1's list in the terminal app) | Whole | |
| `choice` | One of several options | Whole | |
| `media` | A range of a file the app's own viewer or player shows: sound, video, PDF, a font's sample | File, range, media type | Byte range, read by Coxswain |
| `tabs`, `split` | Containers | Whole | |
| `web` | The sealed web view (kind `web` only, alone at the root) | Entry page, files served | |

Text is drawn in named roles (`heading`, `dim`, `keyword`, `link`, `added`, `removed`, `match`,
`warning`, …), which each app maps to the user's theme; the names are part of the contract. A
`link` span carries its target (at most 2 KiB): a web address opens in the user's browser once the
user has seen the whole address, with the plugin's name, and agreed; anything else comes back as
`follow`. Marks (`selected`, `target`, `last`, `alert`, `hit`,
`pickable`) are a set of flags on a thing; each app draws them its own way.

A grid cell holds a symbol named `family:code`. A family an app knows is drawn in its own art:
`chess:wN`, `shogi:+R`, `xiangqi:rC`, `go:b`, `draughts:wK`. `text:` draws its code as text
(`text:17`, a day in a calendar), and so does any family an app does not know. A grid says whether
its things sit in cells (chess, a calendar) or on the points where lines cross (Go, xiangqi).

**Nothing a plugin offers is hidden.** Every button is also in the action menu (Shift+F10) and in
F9's command list while its preview has the focus, with the plugin's name before its label, so it
cannot pass for one of Coxswain's own commands. A key a plugin suggests is used only when the
preview does not keep it wherever the focus is (Tab, Enter, Backspace, the arrows, Home, End,
Esc, the function keys and the menu key, `preview_keys::reserved`); Ctrl+S, which saves a proposed
change, no button may have (`preview_keys::saves`), and a plugin's view that suggests it is refused. Keys a block has only where
it uses them (s, /, n, g, l, w, p, Page Up and Down, `preview_keys::taken_by`) may be a
button's too: a press goes to the focused block when it uses the key, else to the button (a grid leaves
Page Up and Down to a button that has them). The
key is shown beside the label and in a "This preview" part of F1, which lists the session's
buttons and keys (F1's own texts stay fixed locale keys). Esc closes the view; only a built-in
session's button may have Esc (going back, as a game's *Games* does), so a plugin can never keep
the user in its view.

What stays with the app and needs no block: selecting and copying text, scrolling, zoom, and
moving the focus between blocks (Tab).

### Fetching on demand

A view never carries large content. A `text` block says how many lines it has (`exact`, or
`at-least` while the plugin is still counting); a table how many rows; a pager how many pages.
Coxswain asks `fetch(block, revision, want)` for what is on screen and a margin around it:

| Want | At most per call |
|---|---|
| Lines of a text block, labels of a timeline | 10,000 lines |
| Rows of a table | 1,000 rows |
| Children of a tree node | 1,000 nodes |
| One tile of a picture | 32 MiB, 16,384 pixels a side, 64 megapixels |
| One page of a pager | One view |
| The rows or lines that match the query, by range of hits | 10,000 numbers |

Each large block has an `id`, unique in the session (pages included), and a `revision`. A block
whose id and revision are the same in the next view keeps everything each app fetched for it, so
stepping a move does not fetch the game list again. A count that only grows (a log followed, a
file on its first pass) keeps its revision. Sorting, filtering or opening another game gives a new
revision, and the app drops the old rows. A `fetch` with a stale revision fails, and the app asks
again.

The fetched rows are kept by each app, not by core: the terminal app draws from the answer and
keeps the lines it drew, as its viewer does today; the desktop app turns the answer into JSON and
keeps it in the page. Core holds no copy, so a fetch allocates nothing in core on the trusted path.
The desktop app keeps a picture's tiles as blobs, only those of the level shown, and a pager's
pages only two either side of the one shown; a page stepped back to is fetched again.

### Events and the next view

| Event | When |
|---|---|
| `pick(block, target)` | A click on, or Enter on, a row, a tree node, a cell, a page, a step or a picture's region. On a tree node the answer `same` opens or closes the node |
| `point(block, target)` | A tree's, table's or text's cursor rests on a row or node for 150 ms after the user moved it, when the view asks (`follow`): details that follow the cursor, a log's place kept over a filter |
| `press(id, text)` | A button, by click, key, Shift+F10 or F9; with the line the user typed when the button has a prompt (go to page, a new value) |
| `choose(id, option)` | An option of a choice block |
| `answer(option or none)` | The answer to the view's question, or Esc ([Pick and ask](#pick-and-ask)) |
| `step(block, by n / first / last)` | Arrows, Home, End, Page Up and Page Down in a timeline or pager |
| `sort(block, column, descending)` | A column header of a table or tree, or the sort key |
| `query(block, text)` | A filter typed into a table or text block, or the preview's own search |
| `follow(link)` | A link that is no web address |
| `picked(file or none)` | The file the user picked when the view asked for one |
| `tick` | The view said it is `busy` (a list filling, a page being made); about four times a second |
| `message(text)` | The sealed web view sent its session a message |

The answer is `next`: a new view; `same` (nothing changed); a proposed change
([Proposed edits](#proposed-edits)); `pick-file` (ask the user for a second file, such as an
older BOM to compare with, which comes as `picked` with a new file number: the terminal app asks for its
path on a line, the desktop app does not give a plugin one yet); `show` (a file or folder the panel
shows: a file gets the cursor, a folder is entered); or a reply to the web view. Scrolling is not
an event: it only fetches.

A view may also open tree nodes and move a tree's cursor: it names the nodes (each with its
parent, its index there and its children's count) and the cursor's place, with a number
(`reveal`); each app applies them only when that number changes, so what the user opened and
closed stays. An open with no children closes the node. At most 5,000 a view.

### Pick and ask

Picking is how any thing in a view is acted on, and it works the same for every file type:

1. The user picks a thing: a piece, a row, a record, a tree node. The plugin answers with a view
   that marks it `selected` and marks where it can go `target`.
2. The user picks a target. The plugin answers with the result, or with a view that asks a
   question first: which promotion piece, which shogi drop; for files that are no game, which of
   two records to keep, overwrite or rename.
3. Coxswain shows the question at the thing picked (a small menu at it in the desktop app, a
   dialog in the terminal app) and sends `answer` with the option, or with none when the user
   pressed Esc; the plugin then answers with the view before the pick.

An option of a question may name a symbol (`chess:wQ`); Coxswain draws it as in the grid. A Go
move is one pick: the target is the point itself. A grid says what its arrow keys do
(`grid-keys`). With `cursor` a grid has a cursor: while the grid has the focus the arrows move it, Home and End
take it to the ends of its row, Page Up and Page Down to the top and the bottom of its column (unless a
button has that key), and Enter picks. With `step` the arrows walk the session's line, as a game's board has
them: ← → step back and on, Home and End go to the ends, ↑ ↓ ask for another variation
(`step.aside`), and Enter picks the position shown (`pick` with the target `item` 0; a game
plays the engine line stepped through). No cursor is drawn, and a click still picks a cell. A session with a play or
place mode switches its grid to `cursor` with a button of its own, and back. Tab moves the focus
between blocks in both.

The plugin decides what can be picked and what is allowed, every time. Coxswain only draws.

### Sessions and caps

A session lives while its preview is open (decision 6). Coxswain opens it with `open`, sends
events and fetches, and drops it when the preview closes, after 5 minutes with no user input (a
key, a click, a scroll), or when it passes a cap. Ticks do not count as use. Every view carries a
`state` (at most 64 KiB: the page, the game, the step), and the next input after a stop, a
scroll's fetch included, reopens the session with it, so the user comes back where they were
without noticing; every block then counts as a new revision. A session stopped by a cap does not
reopen by itself: the preview says why, with an **Open again** button.

Plugins run in the app's process, one sealed instance a session, each call on a thread of its
own; they are compiled once, in a child process with its deadline and memory limit
(`plugins/cache.rs`).

| Cap | Per call | Per session |
|---|---|---|
| Fuel | `limits.fuel`, reads costing fuel by their bytes | A store of 100 calls' worth, filled up again by each user event and each open, not by ticks or fetches: normal use never empties it; a plugin busy for ever on ticks does |
| Time | `limits.deadline`, 10 seconds | 5 minutes with no user event |
| Memory | | The instance's memory, at most 256 MiB; at most 4 preview sessions of one plugin at once, and text sessions for Find and Ask counted apart, one a search thread |
| Answer | 64 MiB of strings and bytes, 1,000,000 strings, and each field's limit in the `.wit` | |

Coxswain also checks every answer's shape: indexes in range, each child with one parent at a later
index, shares adding up to 100, a grid with `columns` x `rows` cells, files that were handed in,
ranges clamped to the file, media types from the allowed list, the kind in both the offer and the
manifest, and a `web` block only alone at the root of a `web` view. A wrong answer fails the call.

Trusted code (the built-in previews and bragd's boards) has no caps (decision 8); the speed gate
holds it instead ([The speed gate](#the-speed-gate)). Work that must go on without the user
(reading a 10-million-game file once) runs on Coxswain's threads as it does today, and the view
says `busy` until it is done.

No call to a session holds the keys. The terminal app runs each session on a thread of its own:
a call that answers within about a frame draws at once, as before; a slower one leaves the view
as it is, with *Working on …* on the status line, while the keys still move the cursor and the
focus, and the answer is drawn when it comes. Events wait their turn on that thread; ticks and
new fetches are not sent while a call is out. The desktop app's page never waited: its calls run
off the main thread. In both apps the check for sessions left alone passes over a session in a
call, so a slow session never holds the others. Only a scroll to other rows counts as the user's
fetch; the first draw of a block, a picture's tiles and a pager's page do not keep a session
alive.

### Proposed edits

A plugin whose manifest says `edits = true` may answer an event with `propose`: a line saying what
changes, and the change, one of four kinds, so a small change stays small:

| Change | For | What Coxswain fetches |
|---|---|---|
| `new-file(name, length)` | A new file beside file 0: a saved line, an export. A name with a separator, `..` or nothing in it is refused; a taken name gets a free one, so nothing is overwritten | The new file's bytes |
| `append(length)` | Bytes added at the end | The added bytes |
| `splice(range, length)` | A range replaced | The replacing bytes |
| `whole(length)` | The whole new content | All of it |

The new bytes are at most 64 MiB or four times the file's size, whichever is more, and the disk
must have room. Coxswain then:

1. reads the new bytes in calls of at most 1 MiB (`proposed`), into a copy of the file as it
   would be in `proposed/` in Coxswain's cache folder, never over the original and never beside
   it: on disk, because the temporary folder is often a small RAM disk that would refuse a large
   change and loses it in a crash; for this user alone, locked while the app runs, and a crashed
   run's copies swept at the next start or proposal. Save then writes the file anew beside
   itself under a passing name and renames it over (the same step Find and replace uses);
2. shows the difference with Compare's own engine (text side by side, or hex), in both apps; a new
   file is shown as itself;
3. asks **Save** or **Discard**, with the plugin's name and its line;
4. on Save, checks that file 0's size and modification time are what they were when the session
   read it, replaces the file atomically (or writes the new file) and adds the change to Undo
   (`coxswain_core::undo`, a replace or a new file), so Ctrl+Z undoes it; on Discard, deletes the
   new bytes;
5. tells the session which (`decided`), and shows what it answers.

A change to a file inside an archive or one the user cannot write is refused before anything is
fetched. A plugin never writes anything itself. Settings → Plugins says "may propose changes to
files" for such a plugin, and installing shows it.

Built-in previews use the same path. Saving a played line keeps today's behaviour: a new file
beside the database (`new-file`), never the database itself. Saving a review into a one-game file
is a `splice` of that game.

### Find and Ask

Search keeps its own readers in 2.41.0: the built-in previews do not change what Find and Ask
index, so no store reads or embeds anything again. The contract's `text` is the way in for
plugins: the indexing helper opens a session with `open-text` (no view, no offer) and asks for
text from a cursor of the plugin's own, at most 1 MiB a call, until the plugin says there is no
more. Moving a built-in's search text to `text` is later work, and a decision of its own, since it
would change passages and embed again.

### Games

A game is one use of the blocks, not a block of its own:

| Part | Block |
|---|---|
| The board | `grid`: symbols such as `chess:wN`, in cells or on points; marks for the picked piece, its legal targets, the last move and check; edge labels; arrows |
| The moves | `timeline`: one step a move, labels as written, the current one marked |
| Variations | `choice` at a move that branches (Up and Down pick it) |
| Comments | `note` |
| The header | `fields` |
| The games of a database | `table` by range, with sort and query, as the games table pages today |
| The opening tree and position search | `table`s of the same session, from the position index |
| Hands, captured pieces, a bridge deal | `grid` cells with symbols or text, or `fields` |
| Flip, next game, save the line | `buttons` |

Each app draws the symbols in its own art: the desktop app its SVG sets, the terminal app its
mosaics, letters, or kitty and sixel pictures where the terminal shows them.

Playing is pick and ask ([above](#pick-and-ask)). The rules come from bragd's rules crates
(`rules-chess`, `rules-go`, `rules-shogi`, `rules-xiangqi`, `rules-draughts`), natively and
trusted, through `bragd-boards` (decision 2). Coxswain's play and review stop using cozy-chess, and
it leaves the dependency tree. A plugin for another game brings its own rules inside its sandbox;
Coxswain knows no game's rules.

### Engines stay outside

Engines are not part of the contract (decision 2), and nothing about them is in the `.wit`. The
games session in Coxswain (`Session::Games`, the adapter over bragd) has two methods of its own,
outside the trait: `position()` (the shown position in its family's notation: FEN, SFEN, SGF
setup) and `play(mv)` (a move from an engine line). Coxswain's engine runner takes the position to
the engine the user chose (UCI, GTP, gnubg…, installed or in a container) and draws its lines
beside the view, as it does today; playing one calls `play`. A review's evaluations come back the
same way and become the review's `table` and the moves' `note`s in the next view. A plugin's game
gets no engine in 2.41.0.

### The manifest

Two new fields in `[plugin]`, both shown when installing and in Settings → Plugins:

| Field | Values | Shown as |
|---|---|---|
| `kinds` | `["blocks"]`, `["web"]` or `["web", "blocks"]` | `["web"]` alone: "desktop app only", and the terminal app lists the plugin with that line |
| `edits` | `true` or `false` (default) | "May propose changes to files" |

A plugin with `web` ships a `web/` folder in its package. The terminal app installs a
desktop-only plugin too (both apps share the plugin folder), and says so before installing.

## The Rust trait

The trait is what the built-in previews and bragd's adapter implement; the WebAssembly host
implements it over `preview.wit`. It is built for speed (decision 10), with no layer that is not
needed:

- **Static dispatch.** The apps hold one `enum Session { Text(..), Archive(..), Games(..), …,
  Plugin(..) }`. No `Box<dyn>` anywhere on the trusted path.
- **Changing and reading are apart.** `event` and `fetch` change the session and return nothing
  borrowed; `view` and `chunk` borrow the session and write into an `Arena` the host keeps. So the
  borrow checker accepts a host that keeps the arena between calls.
- **No allocation per event.** The arena's vectors are emptied and reused (`Arena::recycle`, which
  clears each vector and gives it the new lifetime without unsafe code: `Vec::into_iter().map(..)
  .collect()` reuses the buffer when only the lifetime differs). That reuse is an optimisation of
  the standard library, not a promise, so a test in issue B asserts the capacity is kept. After the first views a step on a
  board allocates nothing. Texts borrow from the session; a text made for one view (a status line
  with a number) goes into the arena's one `String`.
- **No conversion.** Trusted code hands Rust values; only the plugin host converts, once, at the
  sandbox.

```rust
/// One open preview of a file (`docs/plugins/interactive.md`).
pub trait Preview: Sized {
    /// Opens file 0 of `files` (and its companions) for `offer`'s app, at `state` when the
    /// session is reopened. Returns the session and the kind of view chosen.
    fn open(files: Files, kind: &str, offer: &Offer, state: Option<&[u8]>) -> Result<(Self, Kind), Error>;
    /// Opens file 0 for its text only: the indexing helper's way in.
    fn open_text(files: Files, kind: &str) -> Result<Self, Error>;

    /// Takes a user event. The host then calls `view`, unless the answer is `Next::Same`.
    fn event(&mut self, event: Event<'_>) -> Result<Next, Error>;
    /// Writes the view now into `out`, which the host has emptied.
    fn view<'s>(&'s self, out: &mut Arena<'s>);

    /// Gets part of a large block ready; a stale revision is an error.
    fn fetch(&mut self, block: u32, revision: u32, want: Want) -> Result<(), Error>;
    /// Writes what `fetch` got ready into `out`, which the host has emptied.
    fn chunk<'s>(&'s self, out: &mut Arena<'s>);

    /// Appends text from `cursor` (at most 1 MiB) to `out`; the next cursor, or none at the end.
    fn text(&mut self, cursor: u64, out: &mut String) -> Result<Option<u64>, Error>;

    /// The new bytes of the last proposal. Only sessions that propose implement these.
    fn proposed(&mut self, _offset: u64, _out: &mut Vec<u8>) -> Result<(), Error> {
        Err(Error::NothingProposed)
    }
    fn decided(&mut self, _saved: bool) -> Result<Next, Error> {
        Ok(Next::Same)
    }
}

/// Where a view or a chunk is written. Blocks hold index ranges into its vectors, so nothing in
/// it points into itself and the session lends it its strings.
#[derive(Default)]
pub struct Arena<'s> {
    pub blocks: Vec<Placed>,
    pub texts: Vec<Text<'s>>,                // labels, column names, options
    pub pairs: Vec<(Text<'s>, Text<'s>)>,    // fields
    pub spans: Vec<Span<'s>>,                // styled text; a line is a range of spans
    pub lines: Vec<Range<u32>>,
    pub cells: Vec<Cell<'s>>,                // a grid's cells, row by row
    pub made: String,                        // texts made for this view, by byte range
    pub head: Head<'s>,                      // title, focus, busy, ask, status, state
}

pub enum Text<'s> { Borrowed(&'s str), Made(Range<u32>) }

pub struct Cell<'s> { pub symbol: Text<'s>, pub marks: Marks }   // Marks: bit flags

pub struct Placed { pub id: u32, pub revision: u32, pub block: Block }

pub enum Block {                              // ranges index the arena's vectors
    Note { lines: Range<u32> },
    Fields { pairs: Range<u32> },
    Text { lines: Count, language: u32, wrap: bool },     // one text: an index into `texts`
    Bytes { file: u32, range: Range<u64> },
    Table { columns: Range<u32>, rows: Count, sorted: Option<(u32, bool)>, query: Option<u32> },  // the query now
    Tree { columns: Range<u32>, roots: Count, sorted: Option<(u32, bool)> },
    Picture { width: u32, height: u32, source: PictureSource, alt: u32, regions: Range<u32> },
    Pager { pages: Count, current: u64 },
    Timeline { steps: Count, current: u64 },
    Grid { on: GridOn, keys: GridKeys, columns: u32, rows: u32, cells: Range<u32>, labels: Range<u32>, arrows: Range<u32> },
    Buttons { buttons: Range<u32> },
    Choice { id: u32, label: u32, options: Range<u32>, chosen: u32 },
    Media { file: u32, range: Range<u64>, mime: u32, alt: u32 },
    Tabs { labels: Range<u32>, children: Range<u32>, shown: u32 },
    Split { across: bool, children: Range<u32>, shares: Range<u32> },
    Web { entry: u32, serves: Range<u32> },
}

pub enum Event<'e> {
    Pick(u32, Target), Press(&'e str, Option<&'e str>), Choose(&'e str, u32), Answer(Option<u32>),
    Step(u32, Step), Sort(u32, u32, bool), Query(Option<u32>, &'e str), Follow(&'e str),
    Picked(Option<u32>), Tick, Message(&'e str),
}

pub enum Next { View, Same, Propose(Proposal), PickFile(String), Reply(String) }
```

`Files`, `Offer`, `Kind`, `Count`, `Target`, `Step`, `Want`, `Span`, `Marks`, `GridOn`, `GridKeys`,
`PictureSource`, `Head`, `Proposal` and `Error` mirror the `.wit` types of the same names; the
smaller vectors (regions, buttons, arrows, children, shares, files served) sit in the arena
beside the ones shown. `Files` hands out readers by number, over a file, an archive member or a
stream, as `host.read` does for a plugin.

The host's loop, with the arena it keeps for the session:

```rust
session.event(event)?;
let mut out = arena.recycle();     // Arena<'static> emptied and lent to this view
session.view(&mut out);
draw(&out);
arena = out.recycle();             // the borrow of the session ends here
```

A scratch build of this shape, with a games session drawing an 8 x 8 grid, compiles on stable
Rust 2024 and keeps the arena's capacity from one step to the next.

### bragd's adapter

bragd publishes plain types and functions in `bragd-boards` 0.1.0, on top of `bragd-gamefiles` and
the rules crates: a `View` (a grid of cells with pieces and marks, the move list, the current move,
header data), an `Event` (step, go to a move, pick a cell, make a move), `open(source, range) ->
Games`, and `game.apply(event) -> View`. bragd's crates never depend on a `coxswain-*` crate and
use no names from other projects.

Coxswain's side is one module, `coxswain_core::preview::games`, that implements `Preview` over
them:

| Coxswain calls | The adapter does |
|---|---|
| `open` | `bragd_boards::open(source, range)`; the first view is the games table (a database) or the board (one game); `state` names the game and the move |
| `event` | Maps one to one: `step` to step, `pick` on a step to go to a move, `pick` on a cell to pick a cell, `answer` to bragd's answer; keeps bragd's `View` |
| `view` | Borrows bragd's `View`: the header as `fields` (pairs of borrowed strings), the moves as a `timeline`, the cells into the arena's `cells` (a few hundred small values, the symbols borrowed), the question as `ask` |
| `fetch` and `chunk` rows | `Games` rows by range, as the games table pages today |
| `fetch` and `chunk` labels | The move list by range, borrowed |
| `text` | Not used in 2.41.0: search keeps its own game readers ([Find and Ask](#find-and-ask)) |
| `position`, `play` | Outside the trait, for the engines ([Engines stay outside](#engines-stay-outside)) |

Nothing is converted and nothing is boxed; the only copy is the grid's cells into the arena.

### What Coxswain asks of bragd

All plain types and functions, to settle with bragd before Friday 11 December:

1. **An answer event and a question in the view.** `Event` gets an answer to the view's question
   (an option, or none for Esc); `View` holds the question and its options: promotion piece, shogi
   drop or promote, draughts capture path, backgammon die.
2. **The view by reference.** `game.apply(&mut self, event)` and then `game.view(&self) -> &View`
   (or `apply` returning `&View`), so a step allocates nothing on either side.
3. **Piece names as `&'static str`**, per family: `chess:wN`, `shogi:+R`, `xiangqi:rC`, `go:b`,
   `draughts:wK`; and whether a board is played in cells or on points.
4. **Marks per cell:** at least the picked piece, legal targets, the last move and check.
5. **Variations and comments in the view:** the variations that branch at the current move, and the
   comment at it, so stepping keeps today's Up and Down and the comments.
6. **The position in its notation** (FEN, SFEN, SGF setup) as a function on the game, and **a move
   made from its notation**, for the engines outside the contract.
7. **Edge labels per family** (a to h and 1 to 8; shogi's 9 to 1 and its rank numerals).
8. **`Games` by range:** a count that is "at least" during a plain PGN's first pass, rows by range
   with sort and query as today's table, a game by number; SCID and ChessBase seek directly, a PGN
   after its one streaming pass.
9. **The opening tree and position search** from the position index, as rows by range.
10. **A game written as text** (the played line as PGN; one game's text with a review's comments),
    for the proposed edits that save them.
11. **Counting:** `bragd-gamefiles` reads only through the `Read + Seek` source Coxswain hands it
    (so Coxswain counts the bytes), and gives its own counts of games parsed and blocks unpacked,
    for the speed gate.
12. **Builds where Coxswain ships:** MIT only, pure Rust (static musl), each BSD's packaged Rust
    (`tools/msrv-check.py`: OpenBSD 1.94, NetBSD 1.96), as for `bragd-gamefiles`.

bragd expects `bragd-boards` green by about Tuesday 15 December, once this contract is agreed on
Friday 11 December; the plan below is built around that date.

## Each preview on the blocks

| # | Preview | Blocks (both apps unless said) | Desktop richer kind | New in the terminal app |
|---|---|---|---|---|
| 1 | Text and code | `text` with a language; `buttons` for wrap, line numbers, go to line (a prompt), blame and diff (a `text` in roles `added` and `removed`) | | |
| 2 | Logs and JSON Lines | `text` (count `at-least` while following), `choice` for the level, `query` for text and field filters, `buttons` for follow, columns and fold, the file's own line numbers under a filter (`numbers` in the chunk), the column names as the text block's `header`, a column's value and a fold's marker as pickable spans (`span` targets), `busy` while following | | |
| 3 | Hex | `bytes` | | The whole file by range, not the first 64 KiB |
| 4 | Data tree | `tree` by parent and range | | A tree, not text |
| 5 | Markdown, Mermaid, Graphviz, AsciiDoc | `text` in roles, with `link`s | `web`: today's rendered HTML, now sealed, the file served to it | |
| 6 | HTML page | `text` (the page's text) | `web` | |
| 7 | Calendar, contacts | `table`, or a `grid` of a month | | A table |
| 8 | Office documents, notebooks, converted ones | `pager` of pages as `text`, or `picture`s a tool made; `choice` for the engine; `buttons` for Render and Try again; `busy` while a tool runs | `web` for the HTML renderers; `media` for a converted PDF | Pages of text |
| 9 | Spreadsheets | `tabs` of `table`s by range | | Tables, every row, not a TSV copy |
| 10 | SQLite, Parquet, dBase, DuckDB | `tabs`: one `table` a table, rows by range; `fields` for the schema | | Every row, sorted and filtered |
| 11 | PDF | `pager` of page text | `media`: the platform's PDF viewer, as today | Pages of text, not hex |
| 12 | Images | `picture` from the file, decoded by the app as today | | Pictures by kitty or sixel; half blocks elsewhere |
| 13 | Old pictures | `picture` from tiles core makes (PNG); `pager` for TIFF pages | | The same |
| 14 | Comics | `pager` of `picture`s | | The same |
| 15 | Video, audio | `media`, `fields`, a poster `picture` | | Facts and the poster |
| 16 | Fonts | `media` (`font/*`): the desktop app shows its sample as today | | Facts |
| 17 | Tracker music | `fields` and a `table` of samples | | |
| 18 | Archives | `tree` by parent and range, with size and date columns, sortable; picking an entry shows its first 64 KiB beside the tree, as text or hex (2.41.0; its own preview stays with **Enter** in the panel) | | A tree in the preview, besides entering it as a folder |
| 19 | Container images | `tree` (the merged layers) and `fields` | | |
| 20 | Disk images | `fields`, and `tree` when listing is on | | |
| 21 | Chess and its family | [Games](#games): `table`, `grid`, `timeline`, `choice`, `note`, `fields`, `buttons`, pick and ask; engines beside it | | |
| 22 | Go | The same, on points | | |
| 23 | Neural models, GGUF | `fields` and a `tree` of the layers | `web`: Netron, served the model and its siblings by range | |
| 24 | Geodata, GPX | `fields` and a `picture` (the map, SVG from trusted code); `buttons` for source and rendered | | The map as a picture |
| 25 | KiCad, OpenSCAD | `pager` of `picture`s | | The pictures |
| 26 | E-books | `pager` of chapter text and a cover `picture` | | |
| 27 | Mail, MSG, EPUB, certificates, plist | `fields`, `text`, a `table` of attachments | | |
| 28 | draw.io | `tree` of pages and shapes' labels | `web`: the draw.io viewer, now sealed (today it runs in the main page) | |
| 29 | BOM | `tabs`: a `tree` by range, a `picture` of the sunburst (SVG from trusted code) with picked regions, `fields` for details, `choice` for the mode, `buttons` for filters; compare by `pick-file` | | |
| 30 | Provenance | `split` of three `table`s (inputs, build, outputs), `fields`, `buttons` for checks, `busy` while checking; the embedded BOM opens as its own preview | | |
| 31 | Plugins | Whatever the plugin returns | `web` if it has one | Every block, drawn, not flattened |
| 32 | File facts | `fields`, which the host adds under every view, as today | | |
| 33 | Command output | `text` with `at-least` and `busy` while the command runs | | |

### What the blocks cannot express yet

Mapping the previews found these gaps; the draft `.wit` closes each one it can:

| Gap | Seen in | Closed by |
|---|---|---|
| A hex view of a file range | Hex | `bytes` |
| Sound, video, PDF and font samples by the app's own viewers | Media, PDF, fonts | `media`, with an allowed list of media types |
| Pictures that are files (JPEG, animated GIF), decoded without a round trip | Images | `picture` from a file range; an app that cannot decode a type (the terminal app and AVIF) shows the alt text |
| Work that changes a view with no user event | Games table filling, converters, checks, follow mode | `busy` and `tick` |
| Links | Markdown, AsciiDoc | `link` spans and `follow` |
| A video's frame before it plays, and a player that cannot play the file | Video and audio | `media`'s `poster` (a picture file handed in) and the event `unplayable`, after which the session shows ffmpeg's frame or waveform (#1382) |
| Settings, the app's own actions on the file, a line copied | Converted previews (*Settings* when a tool is off, *Convert e-book*, the install line's *Copy*) | A button whose id is one of `AppAction`'s (`app:settings:…`, `app:copy:…`, `app:convert_ebook`), given only by built-in previews; the plugin host refuses ids that start with `app:` (#1382) |
| Typed input other than a query (go to a page, a value) | Text, PDF | A button's `prompt` |
| Next and previous hit beyond what is fetched | Every query | `want::hits` |
| A line's own number when rows leave lines out | Logs under a filter or folded | `numbers` in a chunk of lines |
| Column names above lines that scroll sideways | Logs in columns | A text block's `header` |
| Acting on a part of a line (a value, a marker) | Logs: filter by a value, unfold a trace | `span` targets, marked `pickable` in the chunk |
| A sortable tree with columns | Archives | `tree` columns and `sort` |
| A second file (compare with an older BOM) | BOM, provenance | `pick-file` and `picked` |
| Things on points | Go, xiangqi | `grid-on::points` |
| Coming back after an idle stop | Every session | `state` |
| The sealed web view's data | Netron, rendered documents | `web` with files served by range |
| A sunburst and charts in the terminal app, which draws pictures only with kitty or sixel today | BOM, maps, images | The terminal app draws any `picture` in half blocks where the terminal has no pictures, as its board mosaics do |

Not closed, on purpose:

- **A plugin cannot hand unpacked content to another preview.** A built-in archive opens its entries
  itself; an archive plugin in 0.2 can show an entry's bytes (`bytes`), not open it in another
  preview. A later minor may add it.
- **Side by side with linked scrolling** (Compare only) and **editing text in place** (the editor)
  stay with those screens.
- **Engines** stay outside ([Engines stay outside](#engines-stay-outside)).

## The speed gate

A built-in preview moves to the contract only after a test shows it costs no more than today
(decision 10). If it costs more, it stays on its old code until the contract is fixed.

### Counting the work

The proof counts work, never a clock (CLAUDE.md: the BSD and illumos machines are 5-10 times
slower). `coxswain_core::assert_costs_at_most` is a timer: it compares the best of five timed runs
of two closures on one machine. The gate therefore rests on counts; the timer is only a tripwire
beside them.

| Counter | What it counts | How |
|---|---|---|
| Bytes read | Bytes read from files and archive members | One counter owned by each `Files` handle and shared with its reader threads (an `Arc<AtomicU64>`), so parallel tests and the search helper never touch it |
| Items made | Rows, entries, games parsed, lines indexed, pages read, blocks unpacked | The same handle; bragd's counts through its own functions ([ask 11](#what-coxswain-asks-of-bragd)) |

Read calls are not counted: their number follows buffer sizes, so a baseline of them breaks on any
tuning. The thread-local counters archives had (`archive::heads`, `HEADERS`, `PASSES`) missed work
on threads; the gate never used them, and issue K moved them onto a `Work` (#1366).

Each scenario below is run on the old code first, and its counts are written into the test as the
**baseline**, a table beside it. A migrated preview must then count no more than its baseline, on
both counters, in every scenario. In the migration's own pull request, while old and new code both
exist, `assert_costs_at_most(2, old, new)` runs too, as a tripwire for a cost the counters miss
(a conversion, a copy); its factor of 2 is for the owner to confirm
([The owner's answers](#the-owners-answers)). The old code goes in that pull request, and the
counts stay as the gate.

For the PDF the old cost is the platform viewer's, which Coxswain's code does not run. There the
gate proves the new pager is flat, in counts only: page 2,000 costs no more than page 1 plus the
page index made at open. Today's PDF text reader loads the whole document, so issue L adds a page
index at open.

### The three files, made in the test

None is stored in the repository. Each is made by the test into `CARGO_TARGET_TMPDIR`, under a
fake `HOME`, and deleted when it ends.

| File | Made how | On disk |
|---|---|---|
| A 4 GB zip | Written by hand in the test: 200,000 small stored entries in nested folders (real bytes), and one stored 4 GiB entry of zeros left as a hole (`set_len`), so the file is sparse; zip64 extra fields, a zip64 end record and offsets past 4 GiB. The big entry's CRC-32 comes from combining the CRC of 1 MiB of zeros with itself twelve times (`crc32fast`'s `combine`), so nothing reads 4 GiB | About 30 MB |
| A 2,000-page PDF | A small writer in the test: a catalogue, 2,000 pages each with a content stream of a few lines naming its number. Two page trees (one flat `/Kids` of 2,000, one balanced), and each with a classic cross-reference table and with a cross-reference stream and object streams | About 1 MB each |
| A 10-million-game PGN | The generator of `tests/million_games.rs`, ten times longer: games numbered and varied (players, results, a comment holding a `[` in some) so no reader can take a shortcut | About 1.1 GB, which cannot be sparse |

The zip proves listing at scale and zip64 offsets; the 4 GiB are never read. A solid 7z or a
`tar.zst` is the harder case for ranges, and is not in the owner's three; issue K adds one of each
at a smaller size.

### Open, scroll, jump to the end

Each scenario drives the preview the way the app does, through the trait, with a screen of 50 rows
(one page for the PDF):

| Scenario | 4 GB zip | 2,000-page PDF | 10-million-game PGN |
|---|---|---|---|
| Open | `open`, the first view, the root's first 50 children | `open`, the first view, page 1's text | `open`, the first view, the table's first 50 rows (the count still `at-least`) |
| Scroll | 20 screens down the largest folder | 20 pages forward | 20 screens down the table |
| Jump to the end | The last 50 children of the largest folder | Page 2,000 | The last 50 rows, once the count is exact; then the last game's board at its last move |

The baseline drives the old code through the same steps: for the zip the panel's browse path (the
desktop preview lists only 2,000 entries today, so it has no end to jump to); for the PGN the games
table and its query as #862 leaves them, so the baseline is taken after #862 merges.

### Where it runs

The counts do not depend on the system, so the gate runs on Linux only: a test binary of its own,
`crates/coxswain-core/tests/preview_speed.rs`, one `#[test]` that makes the files under its fake
`HOME` and runs the scenarios in order (as `million_games.rs` is the only test of its binary),
built in release (a debug
build reads 1.1 GB too slowly). CI has no release test build today, so it is a step of its own, in
the nightly and Release runs, and on pull requests that change a preview (by `paths`). It costs a
release build of core's tests, and the 1.1 GB file takes about a minute to make and read.

## The migration, all in 2.41.0

> **The owner chose this schedule** (all in 2.41.0, released Sun 27 Dec), and this section is
> rewritten once the work is done. Each issue is one pull request, in milestone 2.41.0, with its own docs, F1 entries,
> texts in every language, pictures and changelog row, and each deletes the code it replaces in
> the same pull request (no legacy).

Release on Sunday 27 December 2026, with no release on 20 December: the rehearsal runs on Saturday
26 December at 06:17 UTC, so every pull request below is merged by Wednesday 23 December, leaving
Thursday for the plugins' security review and the review pass, and Friday for repairs, with
nightly runs of every system after the last merges. Milestone 2.41.0 already holds 23 other open issues.

### The issues

| Id | Issue | Needs | Size |
|---|---|---|---|
| A | **Speed gate:** the counters on `Files`, the three generators, `preview_speed.rs`, its CI step, the baselines (the PGN's after #862) | Nothing | M |
| B | **Contract in core:** `coxswain_core::preview` with the types, the trait, the arena, the `Session` enum, idle, state and reopen; the common texts in every language (Open again, desktop app only, may propose changes, Save, Discard, at least n); a run on each BSD and illumos virtual machine | This design agreed | M |
| R | **One door, first:** the terminal app's F3 chain and the branches of `Preview.svelte` become one call to the `Session` enum, with a `Legacy` arm holding today's branches, so each migration below changes only its own arm and files | B | S |
| C | **Terminal app draws blocks:** one renderer for every block, focus and Tab, the grid's cursor, pick and ask, buttons in Shift+F10, F9 and F1's "This preview", half-block pictures; `tools/preview-check.py` and the terminal scenes | B, R | L |
| D | **Desktop app draws blocks:** one Svelte renderer (reusing `Rows.svelte`'s virtual scroll), Tauri `preview_open`, `preview_event`, `preview_fetch`, `preview_close` | B, R | L |
| F | **Sealed web view** (desktop): the frame, its policy, the session's file addresses with range requests, on WebKitGTK, WKWebView and WebView2; Netron and draw.io move into it | D | L |
| G | **Proposed edits:** the four changes, the copy beside the file, Compare's difference, Save or Discard, the unchanged-file check, atomic replace, Undo (Fable review) | B, C, D | M |
| H | **Games, the chess family:** the adapter over `bragd-boards`; chess, draughts, xiangqi, shogi, bridge, EPD/FEN and Polyglot on the blocks; play by pick and ask with bragd's rules; cozy-chess out; engines, book, opening tree, position search and review; saving a line as a new file; the 10-million-game gate; bills of materials and `msrv-check.py` for bragd's crates; deletes `ChessView.svelte` and both apps' `chess.rs` views. Its pull request title and changelog row name the games tables made again | #862 merged, `bragd-boards` 0.1.0, A, B, C, D, G | L |
| I | **Games, Go:** the same for SGF, on points; deletes `GoView.svelte` and both `go.rs` views | H | S |
| J | **Text, code, logs, hex, command output:** `text` and `bytes`; the terminal viewer and `LogView.svelte` become the `text` block's renderers | A, C, D | M |
| K | **Archives, container images, disk images, comics:** `tree` by range and `pager`; the 4 GB gate, and a solid 7z and a `tar.zst` (Fable review) | A, C, D | M |
| L | **PDF:** a page index at open in `extract/pdf.rs`, `pager` of page text, `media` with the platform viewer in the desktop app; the 2,000-page gate | A, C, D | M |
| M | **Tables:** spreadsheets, SQLite, Parquet, dBase, DuckDB on `table` by range, sort and query | C, D | M |
| N | **Pictures and media:** images, old pictures, fonts, video and audio, tracker music, geodata, KiCad, OpenSCAD, e-books | C, D | M |
| O | **Documents:** Markdown and the diagram kinds, HTML, docx, pptx, notebooks, converted documents, calendar, contacts, mail, MSG, EPUB, certificates, plist, data trees | C, D, F | L |
| P | **BOM and provenance** | C, D | M |
| Q | **Models:** neural models and GGUF (`fields`, `tree`; Netron as `web`) | C, D, F | S |
| E | **Plugins on 0.2:** `preview.wit` replaces `plugin.wit` (and its copy in `plugins/sdk/wit/`); the WebAssembly host implements `Preview` with session caps; the manifest's `kinds` and `edits`; Settings → Plugins lines; the Rust SDK `coxswain-plugin`, the samples and `plugins/componentize`; `--plugin test`; the pages `contract.md`, `design.md`, `first-plugin-rust.md`, `manifest.md`, `security.md`, `install-and-test.md` and `using.md`; deletes `content.rs`'s flattening, `plugin_view.rs` and `PluginView.svelte`. `coxswain-plugin` is packed in the rehearsal and published with the release. Plugins stay behind the `plugins` feature ([#1206](https://github.com/mwo-dk/coxswain/issues/1206)) unless the owner turns it on | C, D, F, G | L |
| S | **The `Legacy` arm goes:** when every preview above has moved, the arm and `viewers::detect_any`'s branches in the apps are deleted; the review pass over the release as a whole | All above | S |

S is a day or less, M one to two days, L two to three days of one agent.

### Order and what runs in parallel

Games come first in the order (decision 9): H gets the first agent free on Monday, and starts on
bragd's published draft types before `bragd-boards` 0.1.0 is out. The others run beside it,
because waiting for bragd would leave them idle.

| When | Runs at once |
|---|---|
| Sun 13 Dec | This design agreed with the owner and with bragd. A and B start |
| Mon 14 Dec | R; C and D start on B's types; H starts on bragd's draft types |
| Tue 15 to Thu 17 Dec | F and G; J, K, M, N and P as C and D merge; H against `bragd-boards` 0.1.0 once #862 has merged |
| Fri 18 to Tue 22 Dec | L; O and Q once F merges; E once F and G merge; I after H |
| Wed 23 Dec | S; the last merges |
| Thu 24 Dec | The plugins' security review (#1206) and the review pass |
| Fri 25 Dec | Repairs |
| Sat 26 Dec | The rehearsal |
| Sun 27 Dec | 2.41.0 |

The critical path is B, R, C and D, then H, which waits for bragd on Tuesday and for #862. It has about
four days of slack; if bragd slips past them, the games stay on their old code in 2.41.0 and move
to 2.42.0 (answer 2).
With ten issues free at once after Monday, the plan needs about eight agents in parallel from
Monday to Thursday, and every preview picture in both apps is taken again (the docs hold 314
pictures; the preview pages are about 30).

## The owner's answers

The owner's answers to the open questions of this design (11–13 Dec 2026). They are numbered
apart from [the ten decisions](#the-ten-decisions) above.

1. **The schedule.** All of it in 2.41.0, released Sun 27 Dec. No release on 20 Dec.
2. **A preview that fails the gate on Friday** stays on its old code; its issue moves to 2.42.0
   and does not hold 2.41.0.
3. **The timer's factor** is 1.25: the tripwire beside the counts allows the new code 1.25 times
   the old one's work.
4. **The gate in CI** runs on pull requests that change a preview, and in the nightly and Release
   runs.
5. **The PDF in the terminal app** draws its pages as pictures with `hayro`, if it passes vetting
   (licence, pure Rust, musl, each BSD's packaged Rust); text pages are the fallback.
6. **The rendered documents** move into the desktop app's sealed web view; the terminal app shows
   them as blocks (headings, text, tables, lists).
7. **Plugins built for 0.1** stop working, and the samples move to 0.2. Plugins are on by default
   in 2.41.0 (#1206) if a Fable security review of this contract, with the fixes of #1300 and
   #1301, passes on Thu 24 Dec; if anything serious is open then, plugins stay off and #1206
   moves to 2.42.0.
8. **The blocks replace** the earlier design's terminal grid a plugin draws into and the
   "interactive picture". No block lets a plugin paint the terminal itself.
9. **Search text stays with today's readers** in 2.41.0, so no store embeds anything again.
   Moving built-ins to the contract's `text` later is a decision for then, with what is redone
   named.
10. **A plugin's game gets no engine** in 2.41.0. Engines serve Coxswain's own games and bragd's.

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
suggests for a button is used only when the preview does not keep it, and reaches the button
only while the focused block does not use it ([The building blocks](#the-building-blocks)). Esc
always closes a plugin's view.

#### What happens to a preview whose plugin is stopped?

After 5 minutes with no user event the session stops, and the next key or click reopens it where
the user was, from the view's `state`, without a word. A session stopped by a cap keeps what it
showed, with a line saying why and an **Open again** button.

#### Can a plugin change a file?

Only by proposing it, and only when its manifest says so: Coxswain shows the difference, asks, and
saves only on Save, with the old file in Undo.

#### Why do the built-in previews need a speed test and plugins do not?

A built-in preview replaces code people use today, so it must not be slower. A plugin is new, and
its caps hold it instead.

---
[← Previous: Separate programs](programs.md) · [Next: The security model →](security.md)
