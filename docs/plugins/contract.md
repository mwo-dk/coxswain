[← README](../../README.md) · [Docs index](../README.md) · [Plugins](README.md)

# The contract, preview.wit

> **A preview for plugin authors.** No release of Coxswain carries plugins yet: see
> [Installing and testing a plugin](install-and-test.md#building-coxswain-with-plugins).

The contract between Coxswain and a plugin is one WebAssembly interface file,
`crates/coxswain-core/wit/preview.wit`, package `coxswain:preview@0.2.0`. A plugin opens a
*session* on a file and answers with a *view*: building blocks that both apps draw (notes,
fields, text, tables, trees, pictures, pages, steps, grids, buttons, choices), or a sealed web
page in the desktop app. Each thing the user does (a pick, a step, a button) is an event, and the
plugin answers it with the next view. Large blocks are never sent whole: a view says how many
lines or rows there are, and Coxswain fetches what is on screen. Coxswain's own previews speak
the same contract as a Rust trait, so a plugin's preview is drawn and used like theirs
([Previews in blocks](../previews/blocks.md)). The whole file is [at the end of this
page](#the-whole-file), word for word: a test fails when this page and the file differ.

The design behind it, with its decisions, is [Interactive previews, one
contract](interactive.md).

## Contents

- [The shape](#the-shape)
- [What the plugin imports: files by number](#what-the-plugin-imports-files-by-number)
- [A session](#a-session)
- [Views and blocks](#views-and-blocks)
- [Fetching what is on screen](#fetching-what-is-on-screen)
- [Events and answers](#events-and-answers)
- [Proposed changes](#proposed-changes)
- [Text for Find and Ask](#text-for-find-and-ask)
- [Text on several threads](#text-on-several-threads)
- [Limits](#limits)
- [What Coxswain checks](#what-coxswain-checks)
- [Versions](#versions)
- [The whole file](#the-whole-file)
- [Questions](#questions)

## The shape

| Part | Direction | What it holds |
|---|---|---|
| `types` | both | The records and variants: `offer`, `view`, the blocks, `event`, `next`, `want`, `chunk`, `proposal`; types only |
| `host` | Coxswain to the plugin | `size` and `read`: the files handed in, read-only, by number |
| `preview` | the plugin to Coxswain | The resource `session`: `open`, `open-text`, `event`, `fetch`, `text`, `proposed`, `decided` |
| `switching` | the plugin to Coxswain | Optional: `switched(session, kind)`, the first view of the kind a session [switched to](#switching-the-kind-of-view) |
| world `previewer` | | Imports `host`, exports `preview`: what every plugin is |
| `parallel` (in `parallel.wit`) | the plugin to Coxswain | `split` and `work`: Find and Ask's text on several threads, for a plugin that wants it |
| world `threads` (in `parallel.wit`) | | Exports `parallel`, beside `previewer`'s |
| world `switcher` | | `previewer` and `switching`: a plugin whose sessions can switch their kind of view (the Rust SDK builds for it) |

A component may also import WASI 0.2, which Coxswain gives [sealed](security.md#the-sealed-wasi)
(no folders, sockets, environment or real time): other languages' toolchains import it for their
runtimes. A component that imports a function or type from anywhere else (`wasi:http`, another
interface) is refused when it is loaded, naming the import.

## What the plugin imports: files by number

File 0 is the file the preview is of; 1, 2, … are its companions, in the order the manifest's
`companions` names them, up to the first one that is missing; after them come the files the user
picked for this session (`pick-file`, below). The plugin never sees a path.

| Function | Returns |
|---|---|
| `size(file)` | Its size in bytes; none when there is no such file |
| `read(file, offset, length)` | Up to `length` bytes from `offset`: fewer at the end, none past it or for no such file. `length` over 1 MiB stops the session |

Each call costs fuel: about a thousand instructions' worth, and a `read` one more for every 8
bytes asked for (asked, not read: a large read at the end of a file costs as much as one in the
middle).

## A session

A `session` is one open preview. It lives while the preview is open, in one sealed instance of
the plugin with its own memory, so the plugin keeps what it read (an index of rows, the game
shown) from one call to the next.

| Function | Called | Answers |
|---|---|---|
| `open(kind, offer, state)` | When the preview opens; again, with the last view's `state`, when Coxswain reopens a session it stopped | The session, the kind of view chosen, the first view |
| `open-text(kind)` | By the search helper, for Find and Ask: no view | A session that answers `text` |
| `event(event)` | For each thing the user does | What comes next (`next`) |
| `fetch(block, revision, want)` | For the part of a large block on screen | A `chunk` |
| `text(cursor)` | For Find and Ask | Up to 1 MiB of text and the next cursor |
| `proposed(offset, length)` | For the bytes of a proposed change | Up to 1 MiB of them |
| `decided(saved)` | When the user saved or discarded a proposed change | What comes next |

`kind` is the id of the manifest's `[[reads]]` entry the file matched, so one plugin can read
several formats. The `offer` says which app asks (`terminal` or `desktop`), the kinds of view it
draws, richest first (the desktop app `[web, blocks]`, the terminal app `[blocks]`), the user's
language as a BCP 47 tag for the plugin's own labels, and the preview's size in cells or CSS
pixels. The plugin answers with a kind that is both in the offer and in its manifest's `kinds`
([The manifest](manifest.md#the-plugin-table)); any other fails the open. A plugin whose
manifest names `web` alone opens no session in the terminal app: the app says *Desktop app only*.

An error from the plugin is a short message for the user (at most 1 KiB is shown); it fails that
call and the session goes on. How a session ends is under [Limits](#limits).

## Views and blocks

A `view` is a title (at most 256 bytes), a flat list of placed blocks, and these:

| Field | What it is |
|---|---|
| `blocks` | At most 256. Block 0 is the root. A container (`tabs`, `split`) names its children by index, always a later one, so the view is a tree |
| `focus` | The block and the thing in it the cursor starts on |
| `busy` | Work still going on that changes the view by itself (a list still filling): Coxswain sends `tick` about four times a second while it is true |
| `ask` | A question to answer before anything else, with its options: which piece to promote to, which record to keep |
| `status` | A line for the status bar |
| `state` | At most 64 KiB the plugin needs to come back to this view in a new session (the page, the game, the step) |

Each block is placed with an `id`, unique in the session, and a `revision`. A fetch names both.
When a large block's content changes other than by growing (sorted, filtered, another game), give
it a new revision: Coxswain drops what it fetched for it. With the same id and revision it keeps
what it fetched across views, so a step on a board does not fetch the list of games again.

| Block | Sent | What it holds |
|---|---|---|
| `note` | Whole | A short text as lines of spans, at most 64 KiB |
| `fields` | Whole | Name and value pairs |
| `text` | By range of lines | A line count, a language for Coxswain's own highlighting (`rust`, `json`, or empty for the plugin's roles), whether to wrap |
| `bytes` | Read by Coxswain | A range of a file handed in, drawn as hex and characters |
| `table` | By range of rows | Columns, a row count, the column sorted by, whether a query may filter it |
| `tree` | By parent and range | At most 16 columns after the label, a count of roots, the column sorted by |
| `picture` | Tiles, or read by Coxswain | Its size, where its pixels come from (PNG tiles the plugin makes, or a range of a file in JPEG, PNG, WebP, GIF, AVIF or SVG that Coxswain decodes or draws), an alt text, up to 4,096 regions with tips |
| `pager` | By page | A page count and the page shown; each page is a view of its own |
| `timeline` | By range of step labels | A step count and the current step |
| `grid` | Whole | A board, a calendar, a seating plan: at most 64 × 64 cells on cells or on points, edge labels, at most 64 arrows |
| `buttons` | Whole | Buttons, each with an id, a label, a suggested key, whether it is enabled, and a prompt for a line of text |
| `choice` | Whole | One of several options |
| `media` | Read by Coxswain | A PDF or a font from a range of a file, shown by the desktop app; sound and video are not played yet (the desktop app plays only its own previews' files, by path, and shows a line that says so instead); the terminal app shows the alt text |
| `tabs` | Whole | Tab labels and their children |
| `split` | Whole | Up to 8 children side by side or one above another, with their shares in percent |
| `web` | | The sealed web view: an entry page in the package's `web/` folder and the file ranges it is served. Only in a view of kind `web`, alone, as the root |

A picture keeps its proportions in both apps, except that the terminal app stretches a chart to
fill its area: a bar at least eight times as tall as it is wide whose regions span its whole
height, or a picture split into two or more regions that are columns of its whole height (a graph
over time). A picture with one region over all of it is no chart.

Text is made of spans, each in a named `role` (`plain`, `heading`, `dim`, `strong`, `emphasis`,
`code`, `link`, `keyword`, `string`, `number`, `comment`, `added`, `removed`, `changed`, `match`,
`warning`, `error`) that each app maps to the user's theme; a plugin names no colour. A span in
the role `link` carries where it goes: an `https:` or `http:` address opens in the browser after
Coxswain shows it whole, with the plugin's name, and the user agrees; anything else comes back as
`follow`. A target is shown, and comes back, with every byte outside printable ASCII and every `%`
percent-encoded (`#Größe` comes back `#Gr%C3%B6%C3%9Fe`); one with a control or direction
character is refused. A grid cell's symbol is `family:code`: a family an app knows is drawn in its own art
(`chess:wN`, `shogi:+R`, `xiangqi:rC`, `go:b`, `draughts:wK`), any other as its code in text.

How each block looks and which keys it takes, in both apps:
[Previews in blocks](../previews/blocks.md).

## Fetching what is on screen

| `want` | Of a block | At most a call | Answered as |
|---|---|---|---|
| `lines(range)` | `text`, or the step labels of a `timeline` | 10,000 lines | `lines` |
| `rows(range)` | `table` | 1,000 rows, one cell a column | `rows` |
| `children(parent, range)` | `tree`; no parent: the roots | 1,000 nodes | `nodes`, each with its id, label, one value a column and a count of children |
| `tile(level, column, row)` | `picture` with tiles | One PNG tile: 32 MiB, 16,384 pixels a side, 64 megapixels | `tile` |
| `page(n)` | `pager` | One page | `page`, a view whose blocks hold no pager |
| `hits(range)` | `text` or `table` with a query | 10,000 numbers | `hits`: the rows or lines that match |

A `chunk` holds what was asked for and up to 10,000 marks on the things in it (`selected`,
`target`, `last`, `alert`, `hit`, `pickable`). A fetch for a revision the block no longer has is
answered with the error `stale`, and Coxswain fetches again.

Lines may carry their own numbers (`numbers` in the chunk, one a line, from 1): a log under a
filter keeps the file's line numbers. A span of a fetched line marked `pickable` can be picked
(`span(row, index)` as the target): a column's value, a folded trace's marker. A text block's
`header` is a line drawn above its lines, scrolled sideways with them: column names.

## Events and answers

| Event | When |
|---|---|
| `pick(block, target)` | The user picked a thing: a row, a node, a cell, a page or step, a region of a picture |
| `press(id, line)` | The user pressed a button, with the line typed for one with a prompt |
| `choose(id, option)` | The user chose an option of a choice |
| `answer(option)` | The answer to the view's question; none for **Esc** |
| `step(block, step)` | The user stepped in a timeline or pager: by a count, or to the first or last |
| `sort(block, column, descending)` | The user sorted a table or tree |
| `query(block, text)` | The user typed a query in a table or text, or in the preview's own search (no block) |
| `follow(target)` | The user followed a link that is no web address |
| `picked(file)` | The file asked for with `pick-file`, by its new number; none when cancelled |
| `tick` | The view is busy and a quarter of a second has passed |
| `message(text)` | The sealed web view sent a message, at most 1 MiB |

| Answer (`next`) | What Coxswain does |
|---|---|
| `view(view)` | Draws the new view |
| `same` | Nothing changed |
| `propose(proposal)` | Shows the change and asks ([below](#proposed-changes)) |
| `pick-file(prompt)` | Asks the user for another file (a second bill of materials to compare with); it comes as `picked` |
| `reply(text)` | Sends a message to the sealed web view, at most 1 MiB; only in a view of kind `web` |
| `switch(kind)` | Asks `switching::switched` for the first view of that kind and draws it ([below](#switching-the-kind-of-view)) |

Buttons are pressed by a click, by their key, from the action menu (**Shift+F10**) or from F9's
command list. A button's id may not start with `app:`, the prefix of the app's own actions. A key
a button suggests is used only when it is free in the preview. **Ctrl+S** is refused, and the call
fails: it saves a [proposed change](#proposed-changes), and the key that proposes one must not be the
key that saves it. In the menus and before a link's
question Coxswain puts the plugin's name first (*Sample reader: Reverse*), so nothing a plugin
gives passes for Coxswain's own.

### Switching the kind of view

A session opens with the kind of view it chose from the offer, and may change it later: a slide
deck shows its slides at once in the web view, then its pages as blocks once they are made. It
answers an event (a tick, a press, a message from its web page) with `switch(kind)`, and Coxswain
calls `switched(session, kind)` of the interface `switching` for the new kind's first view, checks
it as a view of that kind, and draws it in place of the old one; what was fetched for blocks the
new view does not keep goes, as after any new view. In the desktop app the sealed web view is opened
anew for the new view's page, and closed when the view becomes blocks. A switch is refused, the call fails and the view stays, when the kind is the one shown, is
not in the app's offer (the terminal app offers blocks only) or not in the manifest's `kinds`, and
when the plugin does not export `switching`. So a plugin changes its own kind only to one the
offer holds: after a refused switch it is still drawn as the old kind.

`switching` is optional, so plugins built for `previewer` before it existed load as before: it was
added to 0.2 without a new minor. A plugin that switches builds for the world `switcher`. The Rust
SDK does: a session's `Plugin::switch`, asked after each `Reply::View`, names the new kind, and
`switched` is answered with `Plugin::view`. The other SDKs have the same: Go's `Switcher`
(`Switch() (Kind, bool)`, optional, on the session), JavaScript's `switch()` with
`export const switching = exportSwitching(preview)`, and Python's `Plugin.switch()`; each is
built for the world `switcher`. A plugin built for `previewer` as before keeps the kind it opened
with. A [separate program](programs.md) switches with no export: Coxswain sends it the call
`switched` after its `switch`, and it answers the new kind's view.

## Proposed changes

A plugin whose manifest says `edits = true` may answer an event with a proposed change to
file 0. From any other plugin a proposal fails the call with *… may not propose changes to files:
its manifest does not say edits = true*.

| `change` | What it is |
|---|---|
| `new-file(name, length)` | A new file beside file 0: a saved line, an export. A name with a separator, `..` or nothing in it is refused; a name taken gets a free one (`name (2).pgn`) |
| `append(length)` | Bytes added at the end of file 0 |
| `splice(range, length)` | A range of file 0 replaced by new bytes |
| `whole(length)` | File 0's whole new content |

The proposal carries a one-line summary. Coxswain fetches the new bytes with `proposed`, 1 MiB a
call, at most 64 MiB or four times the file's size, whichever is more. It shows the change in
Compare with the plugin's name and the summary, and writes nothing until the user chooses Save;
then it calls `decided`. While a change waits, the session gets no other event, and its answer to
`decided` cannot be another proposal or file pick. A change to a file inside an archive, or one
the user cannot write, is refused. What the user sees and what Save checks:
[Proposed changes](../previews/proposed-edits.md).

## Text for Find and Ask

The search helper opens a session with `open-text` (no view) and calls `text` from cursor 0 on:
each call gives up to 1 MiB of text and the next cursor, none at the end. An empty text is not
the end. The walk is bounded whatever the plugin answers: each cursor must be larger than the
last, at most 256 calls, 16 MiB of text in all (the rest is left out), and four times one call's
deadline for the whole walk. A walk past these fails, and Find and Ask get no text from the file.
Those sessions run with less than a preview: 2 seconds a call, 64 MiB of memory and
1,000,000,000 fuel ([Find and Ask](using.md#find-and-ask)).

The Rust SDK gives no text unless the plugin says what: `Plugin::text`.

## Text on several threads

A large file's text can be made on several threads, each in a sealed instance of its own
(`crates/coxswain-core/wit/parallel.wit`, the same package). A plugin that exports `parallel`
beside `preview` is asked first: `split(kind, 64)` cuts file 0 into at most 64 chunks, each an
offset and a length in bytes. Coxswain checks every chunk before any work starts: at least a
byte each, in order, not overlapping, within the file; one that breaks a rule fails the file.
Then `work(kind, offset, length, cursor)` gives each chunk's text call by call, as `text` does
(at most 1 MiB a call, a cursor that grows), on 4 instances at once (fewer on a machine with
fewer cores), a round of that many chunks at a time. The texts are joined in the chunks' order
and cut at 16 MiB as `text`'s are, so the text is the same on any number of threads. The parts
of a round count their text together: a part whose chunk begins past the cut stops at its next
call.

| | One instance | All of them together |
|---|---|---|
| Memory | 64 MiB, as a text session | 4 instances at most, so 256 MiB; in Coxswain, the round's text and the text joined so far: at worst, when an early chunk is slow, 17 MiB a part and the 16 MiB joined, about 84 MiB |
| Fuel | One call's, 1,000,000,000 | One text session's store, 100 calls' worth |
| Time | 2 seconds a call | Four times one call's deadline |
| Calls | | 256, `split` included |

A part that fails (a refusal, a trap, a cap) fails the file, as one instance would at that
chunk, and stops the parts after it; a Stop of the search helper stops every part at its next
tenth of a second (its start and `open-text` too, on one instance), and the file waits for a
later scan. A plugin that does not export
`parallel`, or whose `split` gives fewer than two chunks, is read through `open-text` and
`text`. Each instance has its own memory: what one keeps is not seen by the others, so `work`
reads its chunk itself.

One caveat: the parts share the time and the fuel store, and a part past the cut draws on them
until its next call. So a plugin close to those caps on one instance may pass them on several,
and its file then fails where one instance would have read it.

Every SDK has it. In the Rust SDK, implement `Parallel` (`split`, `work`) beside `Plugin` and add
`export_parallel!` beside `export!`. In the Go SDK, give a `coxswain.Parallel` to
`coxswain.ExportParallel` in `init` (the world needs `coxswain:preview/threads` beside `previewer`; a Go plugin
without it builds as before and exports no `parallel`). In the JavaScript SDK, extend `Parallel` and add
`export const parallel = exportParallel(MyParallel)`, built against the world `previewer-threads`
of the package's `wit/world.wit`. In the Python SDK, subclass `Parallel` and call
`export_parallel(MyParallel)`, built with `-w previewer-threads` and the SDK's `wit/world.wit`.
Each SDK's sample reads on threads: see "Can Find and Ask read my large file on several threads?"
in [Rust](first-plugin-rust.md#can-find-and-ask-read-my-large-file-on-several-threads),
[Go](first-plugin-go.md#can-find-and-ask-read-my-large-file-on-several-threads),
[JavaScript](first-plugin-javascript.md#can-find-and-ask-read-my-large-file-on-several-threads)
and [Python](first-plugin-python.md#can-find-and-ask-read-my-large-file-on-several-threads).

`parallel.wit`, word for word:

```wit
/// Text for Find and Ask on several threads (#863, decision 9): a plugin that exports `parallel`
/// beside `preview` has file 0 cut into chunks, and each chunk's text made in a sealed instance
/// of its own, at most 4 at once. Coxswain joins the chunks' texts in the chunks' order, so the
/// text is the same however many threads there are. A plugin that does not export it, or whose
/// `split` gives fewer than two chunks, is read through `open-text` and `text` as before.
///
/// Limits. `split` gives at most 64 chunks: byte ranges of file 0, each at least one byte, in
/// order, not overlapping, within the file; Coxswain checks them all before any work starts, and
/// fails the file otherwise. Each instance has the memory one text session has; one call's fuel
/// and deadline are those of a `text` call; all the instances share one text session's store of
/// fuel, its 256 calls and its time. A part that fails fails the whole file and stops the
/// others, as a Stop does. As with `text`: at most 1 MiB a call, a cursor that grows, 16 MiB of
/// text in all.
interface parallel {
  /// File 0 cut into at most `parts` chunks for the manifest's `[[reads]]` entry `kind`: each
  /// an offset and a length in bytes.
  split: func(kind: string, parts: u32) -> result<list<tuple<u64, u64>>, string>;

  /// Text of the chunk at `offset`, `length` bytes long, from a cursor of the plugin's own (0 at
  /// the chunk's start), at most 1 MiB: the text and the next cursor, none at the chunk's end.
  /// An instance may be handed several chunks one after another, in no set order.
  work: func(kind: string, offset: u64, length: u64, cursor: u64) -> result<tuple<string, option<u64>>, string>;
}

/// What a plugin that also works on threads exports beside `previewer`'s, whose `host` it reads
/// file 0 with.
world threads {
  export parallel;
}
```

## Limits

Every answer is counted while it is lifted out of the plugin's memory, so an answer past a limit
fails the call without costing Coxswain the memory.

| What | At most |
|---|---|
| One answer | 64 MiB of strings and bytes, each list element counted at the host's size of it; 1,000,000 strings |
| A label, id, name, key, question, option, column name, language, media type, prompt, tip, status line, summary | 1 KiB |
| A list, unless said otherwise (blocks, columns, fields, buttons, options, tabs, lines of a note) | 256 items |
| A span | 64 KiB; a line 4,096 spans and 1 MiB (64 KiB in a table cell) |
| A link | 2 KiB |
| An alt text | 4 KiB |
| A view's title | 256 bytes |
| A view's state | 64 KiB |
| Nested containers | 16 deep |
| A picture | 16,384 pixels a side, 64 megapixels; 4,096 regions |
| A grid | 64 × 64 cells, a symbol 32 bytes, 64 arrows |
| A web view | 64 file ranges served; a message either way 1 MiB |
| An error message | 1 KiB is shown |

| Cap | Per call | Per session |
|---|---|---|
| Fuel | 5,000,000,000 (about one per instruction; reads cost by their size) | A store of 100 calls' worth. Each user event and each `open` fills it up again; the web page's messages at most once a minute, and only while the user is using the page: Coxswain's window in front, the page holding the keys (given by a click on it or **Shift+F3** (*Keys to the preview*)), and a key pressed or a click in it within the last minute (otherwise a message counts as a tick); ticks, fetches and a proposal's bytes do not, and a tick or a message takes at least a twentieth of a call's fuel. Normal use never empties it; a plugin busy for ever does |
| Time | 10 seconds for the component's start and `open` together, 2 seconds for every call after | Stopped after 5 minutes with no user input (a key, a click, a scroll, a message from the web page while the user is in it, as for fuel; ticks do not count) |
| Memory | | 256 MiB, all the instance's memories together |
| Sessions | | At most 4 preview sessions of one plugin at once; *A plugin shows at most 4 previews at once: close one first*. Text sessions for Find and Ask are counted apart |
| The `.wasm` file | | 64 MiB; one function at most 512 KiB of code, 4,096 variables, 32,000 blocks and branches, 2,000,000 variables times blocks and 4,000 blocks taking values; compiled within 60 seconds on four cores or more ([why](security.md#compiled-once-and-kept)) |

A session idle for 5 minutes is stopped quietly; the next input, a scroll included, opens a new
one with the last view's `state`, so the user comes back where they were. After such a reopen
every block counts as a new revision. A trap (a panic, `unreachable`, a stack overflow, a read
over 1 MiB) or a cap passed (fuel, memory, time) stops the session: the preview says *This preview
stopped:* and why, with **Open again**, which opens a new session at the last state. A plugin's
own error, or an answer that breaks a rule, fails that call only, and the view stays.

## What Coxswain checks

Every view, chunk and proposal is checked before anyone sees it. One that breaks a rule fails the
call with *the plugin broke the contract:*, the first rule broken and how many more
(*(and 2 more)*):

- every index (`shown`, `chosen`, `current`, `focus`, a container's children) is in range;
- each child has one parent, at a later index, and every block but the root is a container's
  child; block ids are not used twice;
- containers are nested at most 16 deep; a pager's page holds no pager;
- a split's shares add up to 100, one a child; a grid has `columns` × `rows` cells and edge labels
  of that length, and its arrows stay inside it; tabs have one label a child;
- a `file` is one handed in, and a range does not end before it starts;
- a picture's file is JPEG, PNG, WebP, GIF, AVIF or SVG; an SVG is drawn by Coxswain in a
  process of its own ([Security](security.md#an-svg-is-drawn-in-a-process-of-its-own));
  a media block's type is `audio/*`, `video/*`, `application/pdf` or `font/*` (sound and video
  are accepted but not played yet);
- a tile starts with the PNG signature and header, and its header says at most 16,384 pixels a
  side and 64 megapixels;
- a tree's node is not its own child, and no node id comes twice in one answer; a row or node has
  one cell a column;
- a fetch answers what was asked, for a block of that kind, no more items than asked;
- a chunk's line numbers are one a line got, none of them 0, or there are none;
- a button's id is not empty and does not start with `app:`;
- a span carries a link only in the role `link`;
- the kind answered is in both the offer and the manifest; a `web` block appears only in a view of
  kind `web`, alone, as the root; its entry is a relative path inside the package's `web/` folder
  (no `..`, no root, no drive, no empty part);
- a proposal comes only from a plugin with `edits = true`; a new file's name is a plain name:
  at most 255 bytes, no leading dot, no `/`, `\` or `:`, no trailing dot or space, no control or
  disguising character, and no device name (`CON`, `PRN`, `AUX`, `NUL`, `CONIN$`,
  `CONOUT$`, `COM0` to `COM9`, `LPT0` to `LPT9`, with any ending);
- a `text` answer is at most 1 MiB and its cursor grows.

The texts a plugin returns may hold anything a file holds; the apps replace control characters
and direction overrides when they show them (joiners and direction marks stay), and show nothing
as markup.

## Versions

The manifest's `contract` names the `major.minor` a plugin was built against. Before 1.0 it must
be Coxswain's own, `0.2` now: any minor may change the contract. From 1.0 a plugin of the same
major and a minor not newer than Coxswain's runs.

Within 0.2, `switching` was added as an optional interface, with the world `switcher`: a plugin
that exports nothing new loads as before, and one that exports it also loads in a Coxswain that
does not know it yet, whose switch is then refused.

0.2 replaces 0.1 whole. Contract 0.1 (`plugin.wit`, one `read-file` call returning a finished
preview) is gone: a manifest that says `contract = "0.1"` is refused with *plugin.toml,
plugin.contract: not a contract this Coxswain speaks (0.2)*, and a plugin built for 0.1 must be
built again against `preview.wit`.

## The whole file

```wit
/// The interactive preview: one contract for any file type, spoken by Coxswain's own previews
/// (as the Rust trait `coxswain_core::preview::Preview`, in process), by bragd's boards crate
/// (through one adapter implementing the same trait, compiled in) and by sealed plugins (this
/// `.wit`). A plugin opens a session on a file, answers with a view, and answers each user event
/// with the next view. Large content is never sent whole: a view names its large blocks and their
/// sizes, and Coxswain fetches only the ranges or tiles on screen.
///
/// Limits. Every value a plugin returns is checked while it is lifted out of the plugin's memory,
/// as in 0.1: at most 64 MiB of strings and bytes in one answer, and 1,000,000 strings. Unless a
/// field says otherwise, a label, id, name, key, question, option, column name, language, media
/// type or alt text is at most 1 KiB, and a list at most 256 items (a line at most 4,096 spans). Strings are UTF-8; texts from
/// files may hold anything, and Coxswain replaces control and direction characters when it shows
/// them. Coxswain also checks, and fails the call when one does not hold: every index (`shown`,
/// `chosen`, `current`, `focus`, a container's children) is in range; each child has one parent,
/// at a later index; `shares` add up to 100; a grid has `columns` x `rows` cells; a `file` is one
/// handed in, and a range is clamped to its size; the kind answered is in both the offer and the
/// manifest; a `web` block appears only in a view of kind `web`, alone, as the root.
///
/// A plugin imports `host`, and WASI 0.2 if its toolchain needs it, which Coxswain gives sealed:
/// no folders, no sockets, no environment, no real time. Coxswain refuses a component that
/// imports anything more. A button's id may not start with `app:` (the app's own actions).
///
/// The manifest's `contract` names this package's `major.minor`; before 1.0 the minor must match.
/// 0.2 replaces 0.1 whole: a plugin built for 0.1 is refused, and is built again against this.
package coxswain:preview@0.2.0;

interface types {
  /// A file Coxswain opened for the plugin, read-only: 0 is the file handed in, 1 and up its
  /// companion files in the order the manifest names them, then any file the user picked for
  /// the session (`next::pick-file`). The plugin never sees a path.
  type file = u32;

  /// Which app asks.
  enum app {
    terminal,
    desktop,
  }

  /// The two kinds of view (decision 4). The manifest names the kinds a plugin gives; the app
  /// offers the kinds it draws, and the plugin answers with the richest it supports.
  enum kind {
    /// Building blocks Coxswain draws, in both apps.
    blocks,
    /// A sealed web view: the plugin's own HTML, JavaScript and CSS in a frame with no network,
    /// no Coxswain API, and no files but the ones Coxswain serves it read-only. Desktop app only.
    web,
  }

  /// What the app offers when it opens a session.
  record offer {
    app: app,
    /// The kinds this app draws, richest first: the desktop app [web, blocks], the terminal
    /// app [blocks]. At most 2.
    kinds: list<kind>,
    /// The user's language, as a BCP 47 tag ("da", "de-CH"), for the plugin's own labels.
    language: string,
    /// The preview's size when it opens, in cells (terminal) or CSS pixels (desktop). A hint:
    /// Coxswain lays the blocks out and fetches what fits.
    width: u32,
    height: u32,
  }

  /// A range of items a large block numbers itself (lines, rows, pages, steps, bytes), from
  /// `start` up to, not including, `end`. `start` <= `end`.
  record range {
    start: u64,
    end: u64,
  }

  /// How many there are: an exact count, or at least this many while the plugin is still
  /// counting (a log being followed, a large file on its first pass). A count that only grows
  /// keeps its block's revision, so what Coxswain fetched stays.
  variant count {
    exact(u64),
    at-least(u64),
  }

  /// A named role a span of text is drawn in; each app maps it to the user's theme. The names
  /// are a versioned part of this contract.
  enum role {
    plain,
    heading,
    dim,
    strong,
    emphasis,
    code,
    link,
    keyword,
    %string,
    number,
    comment,
    added,
    removed,
    changed,
    match,
    warning,
    error,
  }

  /// A run of text in one role. Text at most 64 KiB.
  record span {
    text: string,
    role: role,
    /// For role `link`: where it goes. An `https:` or `http:` address opens in the user's
    /// browser after Coxswain shows it and the user agrees; anything else is sent back as
    /// `follow`. At most 2 KiB; none for other roles. Coxswain shows the whole address, with
    /// the plugin's name, before it opens one.
    link: option<string>,
  }

  /// One line of text: its spans in order, at most 4,096 of them and 1 MiB in all (64 KiB in a
  /// table cell).
  type line = list<span>;

  /// A name and its value: a header field, a property. Value at most 64 KiB.
  record field {
    name: string,
    value: string,
    /// The role the value is drawn in: `plain` for most; an expired date in `error`.
    role: role,
  }

  /// A thing the user can pick in a view, named by the block it is in. Picking is the general
  /// form of "click this": a row, a tree node, a cell, a page, a step, a region of a picture.
  variant target {
    /// A row of a table block, or a line of a text block.
    row(u64),
    /// A node of a tree block, by the id the plugin gave it.
    node(u64),
    /// A cell (or point) of a grid block: column, then row, from the top left.
    cell(tuple<u32, u32>),
    /// A page of a pager block, or a step of a timeline block.
    item(u64),
    /// A region of a picture block, by its index in `regions`.
    region(u32),
    /// A span of a fetched text line: the line's row, then the span's index in the line. Only
    /// spans the chunk marks `pickable` are picked (a log's column value, a fold's marker).
    span(tuple<u64, u32>),
  }

  /// How a thing is marked; each app draws each mark its own way (a tint, a frame, a dot).
  flags marks {
    /// Picked: the thing the user acts on (a piece, a record, a node).
    selected,
    /// Where a pick can go next (a legal square; a folder a file can move to; a record a value
    /// can be copied into).
    target,
    /// What changed last (the last move; the row just edited).
    last,
    /// Needs attention (a king in check; a row that does not parse).
    alert,
    /// A search hit.
    hit,
    /// Can be picked at all; things without it ignore a pick.
    pickable,
  }

  /// A thing and its marks, for marks on things fetched by range.
  record marked {
    target: target,
    marks: marks,
  }

  // ---------------------------------------------------------------------------------------
  // The building blocks. A view is a flat list of blocks; containers (tabs, split) name their
  // children by index in that list, always a later index, so a view is a tree with no cycles.
  // Small blocks come whole. Large ones (text, bytes, table, tree, pager, timeline, a tiled
  // picture) come as a size and an id; Coxswain fetches what is on screen with `fetch`.
  // ---------------------------------------------------------------------------------------

  /// Text by lines, fetched by range. Coxswain highlights it with its own grammars when
  /// `language` is set ("rust", "json"); otherwise it is drawn in the plugin's roles. Folding
  /// (a stack trace, a section) is the plugin's: a button, or a pickable marker span, and the
  /// rows under a new revision, each keeping its own number (`chunk.numbers`).
  record text-block {
    lines: count,
    language: string,
    wrap: bool,
    /// A line drawn above the lines, scrolled sideways with them: column names.
    header: option<string>,
  }

  /// Bytes of a file, drawn by Coxswain as hex and characters; Coxswain reads them itself.
  record bytes-block {
    file: file,
    range: range,
  }

  /// A table: columns now, rows by range. Sorting and filtering are events (`sort`, `query`),
  /// answered with the same block id and a new revision, so a million rows are never sent.
  record table-block {
    columns: list<string>,
    rows: count,
    /// The column sorted by, and whether descending; none when in file order.
    sorted: option<tuple<u32, bool>>,
    /// Some when the user may type a query that filters the rows (the plugin decides what it
    /// matches): the query now, empty for none, which the query box shows.
    query: option<string>,
  }

  /// A tree, or a list (a tree of one level), with columns beside the labels. Children are
  /// fetched by parent and range, so a folder of a million entries in an archive opens at once.
  /// Sorting by a column is the `sort` event, as for a table.
  record tree-block {
    /// Names of the columns after the label (size, date); at most 16.
    columns: list<string>,
    roots: count,
    sorted: option<tuple<u32, bool>>,
  }

  /// Where a picture's pixels come from.
  variant picture-source {
    /// Tiles the plugin makes, each a picture: None, one picture fetched as tile (0, 0, 0);
    /// Some(n), tiles of n x n pixels at levels 0 (full size) up, each half the last, fetched as
    /// Coxswain zooms and pans. A tile is a PNG, told by its signature; at most 32 MiB, 16,384
    /// pixels a side, 64 megapixels.
    tiles(option<u32>),
    /// A range of a file handed in, which Coxswain decodes itself as it does an image today
    /// (JPEG, PNG, WebP, GIF with its animation, AVIF), or SVG (`image/svg+xml`), which Coxswain
    /// draws at the block's size (at most 4,096 pixels a side) in a process of its own with a
    /// memory cap and a 2-second limit, without fonts (text is not drawn) and without reading
    /// anything the SVG names; at most 8 MiB. An app that cannot decode a type (the terminal app
    /// and AVIF) shows the alt text.
    file(tuple<file, range, string>),
  }

  /// A picture.
  record picture-block {
    width: u32,
    height: u32,
    source: picture-source,
    /// What it shows, for a reader, and for the terminal when it can draw no picture. At most
    /// 4 KiB.
    alt: string,
    /// Parts the user can point at or pick; at most 4,096.
    regions: list<region>,
  }

  /// A part of a picture: a rectangle in full-size pixels and its tooltip.
  record region {
    x: u32,
    y: u32,
    width: u32,
    height: u32,
    tip: string,
  }

  /// A pager: numbered pages, one shown at a time (a PDF's pages, slides, a comic). Each page
  /// is fetched as a view of its own, whose blocks may not hold another pager; block ids are
  /// unique in the whole session, pages included.
  record pager-block {
    pages: count,
    current: u64,
  }

  /// A timeline: numbered steps with labels, one current (a game's moves, a log's events, a
  /// file's versions). Labels are fetched by range; picking a step is an event.
  record timeline-block {
    steps: count,
    current: u64,
  }

  /// Whether a grid's things sit in its cells (chess, draughts, a calendar) or on the points
  /// where its lines cross (Go, xiangqi).
  enum grid-on {
    cells,
    points,
  }

  /// What a grid's arrow keys do while it has the focus: move a cell cursor that enter picks
  /// (cursor), or walk the session's line as a game's board does (step: left and right
  /// `step.by(-1)` and `by(1)`, home and end `first` and `last`, up and down `aside(-1)` and
  /// `aside(1)`, enter picks `item(0)`, the position shown; no cursor drawn, a click still
  /// picks a cell).
  enum grid-keys {
    cursor,
    step,
  }

  /// A grid: a board, a calendar, a puzzle, a seating plan. Sent whole: at most 64 x 64.
  record grid-block {
    on: grid-on,
    keys: grid-keys,
    columns: u32,
    rows: u32,
    /// Row by row from the top left, `columns` x `rows` of them.
    cells: list<cell>,
    /// Labels along the edges ("a".."h"; "Mon".."Sun"), or empty: `columns` and `rows` long.
    column-labels: list<string>,
    row-labels: list<string>,
    /// Arrows from one cell to another (a plan, a link between two records); at most 64.
    arrows: list<tuple<tuple<u32, u32>, tuple<u32, u32>>>,
  }

  /// One cell of a grid.
  record cell {
    /// What it holds, named `family:code`. A family an app knows is drawn in that app's own art
    /// and the theme's colours (`chess:wN`, `shogi:+R`, `xiangqi:rC`, `go:b`, `draughts:wK`);
    /// `text:` draws its code as text (`text:17`, a day of a month); any other family draws its
    /// code as text too. Empty when the cell is empty. At most 32 bytes.
    symbol: string,
    marks: marks,
  }

  /// Buttons: actions the user can take. Each is pressed by a click, by its key, from the
  /// action menu (Shift+F10) or from F9's command list, while the preview has the focus;
  /// Coxswain puts the plugin's name before its labels there, so they cannot pass for its own.
  record buttons-block {
    buttons: list<button>,
  }

  record button {
    /// The plugin's own id, sent back in `press`.
    id: string,
    label: string,
    /// A key the plugin suggests ("n", "ctrl+right"); used only when it is free in the
    /// preview, and then shown beside the label and in F1's "This preview" part. May be empty.
    /// Never Ctrl+S, which saves a proposed change: the call fails.
    key: string,
    enabled: bool,
    /// Non-empty: Coxswain asks the user for a line of text first, with this prompt (go to a
    /// page, a new value), and sends it with the press.
    prompt: string,
    /// The line the prompt starts with: the value now, to change. May be empty.
    value: string,
    /// What the button does, in a sentence: the desktop app's tooltip (the terminal app shows
    /// the label only). May be empty.
    tip: string,
  }

  /// A choice: one of several options (a variation to follow, a sheet, a log level).
  record choice-block {
    id: string,
    label: string,
    options: list<string>,
    chosen: u32,
  }

  /// Something the app's own viewer or player shows from a range of a file, which Coxswain
  /// feeds by range: sound, video, a PDF, a font's sample. The media type must be one Coxswain
  /// allows (audio/*, video/*, application/pdf, font/*). Desktop app; the terminal app shows
  /// `alt` (at most 4 KiB). Sound and video are not
  /// played yet: the desktop app plays only its own previews' files, and says so in their place.
  record media-block {
    file: file,
    range: range,
    mime: string,
    alt: string,
  }

  record tabs-block {
    labels: list<string>,
    children: list<u32>,
    shown: u32,
  }

  /// Blocks side by side (`across`) or one above another, with their shares of the space; a
  /// share of 0 is as much room as the block draws in (a row of buttons or a choice).
  record split-block {
    across: bool,
    /// At most 8.
    children: list<u32>,
    /// Shares in percent, one per child, adding up to 100.
    shares: list<u8>,
  }

  /// The sealed web view (kind `web` only).
  record web-block {
    /// The entry page, a relative path inside the package's `web/` folder: no `..`, no link
    /// out of it.
    entry: string,
    /// Ranges of the files handed in that the frame may read, served read-only at addresses of
    /// this session only, by their index in this list (`serves/0`, `serves/1`, …), with range
    /// requests. At most 64.
    serves: list<tuple<file, range>>,
  }

  /// One block of a view.
  variant block {
    /// A short text, sent whole: at most 64 KiB, as lines.
    note(list<line>),
    /// Name and value pairs, sent whole.
    fields(list<field>),
    text(text-block),
    bytes(bytes-block),
    table(table-block),
    tree(tree-block),
    picture(picture-block),
    pager(pager-block),
    timeline(timeline-block),
    grid(grid-block),
    buttons(buttons-block),
    choice(choice-block),
    media(media-block),
    tabs(tabs-block),
    split(split-block),
    web(web-block),
  }

  /// A block in a view, with the id fetches and events name it by. When a large block's content
  /// changes other than by growing (sorted, filtered, another game), its revision changes, and
  /// Coxswain drops what it fetched for it; with the same id and revision it keeps its fetched
  /// ranges across views, so a step on a board does not fetch the game list again.
  record placed {
    id: u32,
    revision: u32,
    block: block,
  }

  /// A question the view asks before the event it came from is done: which promotion piece;
  /// which of two records to keep; overwrite or rename. Coxswain shows it at the thing picked (a
  /// menu at it in the desktop app, a dialog in the terminal app) and sends `answer`: an option,
  /// or none when the user pressed Esc, and the plugin answers with the view before the pick.
  record ask {
    question: string,
    /// An option may name a symbol (`chess:wQ`), drawn as it is in a grid.
    options: list<string>,
  }

  /// What the user sees. At most 256 blocks; block 0 is the root.
  record view {
    /// At most 256 bytes.
    title: string,
    blocks: list<placed>,
    /// The thing focused when the view opens, and its block.
    focus: option<tuple<u32, target>>,
    /// Work still going on that changes this view by itself (a list still filling, a page
    /// still being made, checks against the disk). While it is true, Coxswain sends `tick`
    /// about four times a second; ticks do not count as use for the idle time.
    busy: bool,
    /// A question to answer before anything else.
    ask: option<ask>,
    /// A line for the status bar. May be empty.
    status: string,
    /// What the plugin needs to come back to this view in a new session (the page, the game,
    /// the step), at most 64 KiB, handed to `open` when Coxswain reopens a session it stopped.
    state: list<u8>,
  }

  // ---------------------------------------------------------------------------------------
  // Fetching what is on screen.
  // ---------------------------------------------------------------------------------------

  /// What Coxswain asks for.
  variant want {
    /// Lines of a text block, or step labels of a timeline. At most 10,000 a call.
    lines(range),
    /// Rows of a table block. At most 1,000 a call.
    rows(range),
    /// Children of a tree node (none: the roots), by range. At most 1,000 a call.
    children(tuple<option<u64>, range>),
    /// One tile of a picture block: level, column, row.
    tile(tuple<u32, u32, u32>),
    /// One page of a pager block, as a view of its own.
    page(u64),
    /// The numbers of the rows or lines that match the block's query, in a range of them: for
    /// next and previous hit beyond what is fetched. At most 10,000 a call.
    hits(range),
  }

  /// A node of a tree.
  record node {
    /// The plugin's own id, unique in the tree; children are fetched by it.
    id: u64,
    label: line,
    /// One value per column of the tree block.
    cells: list<string>,
    /// How many children it has; zero for a leaf.
    children: count,
  }

  /// What a fetch answers.
  variant got {
    lines(list<line>),
    rows(list<list<line>>),
    nodes(list<node>),
    tile(list<u8>),
    page(view),
    hits(list<u64>),
  }

  /// A fetch's answer with the marks on the things it holds (search hits, the selected row); at
  /// most 10,000 marks.
  record chunk {
    got: got,
    marks: list<marked>,
    /// For lines got: each line's own number, from 1, one per line (a file's line under a
    /// filter); empty when the lines are numbered by their rows.
    numbers: list<u64>,
  }

  // ---------------------------------------------------------------------------------------
  // Events: the user did something; the plugin answers with the next view.
  // ---------------------------------------------------------------------------------------

  variant step {
    by(s64),
    first,
    last,
    /// Sideways, to another line at the same place (another variation); negative is up.
    aside(s64),
  }

  variant event {
    /// The user picked a thing: clicked it, or pressed Enter on it.
    pick(tuple<u32, target>),
    /// The user pressed a button, by its id, with the line typed for a button with a prompt.
    press(tuple<string, option<string>>),
    /// The user chose an option of a choice block.
    choose(tuple<string, u32>),
    /// The answer to the view's question: an option, or none for Esc.
    answer(option<u32>),
    /// The user stepped in a timeline or pager block: by a count (negative is back), or to its
    /// first or last item.
    step(tuple<u32, step>),
    /// The user sorted a table or tree block by a column.
    sort(tuple<u32, u32, bool>),
    /// The user typed a query in a table or text block, or in the preview's own search (none).
    query(tuple<option<u32>, string>),
    /// The user followed a link that is no web address.
    follow(string),
    /// The user picked the file asked for by `next::pick-file`, by its new number; none when
    /// the user cancelled.
    picked(option<file>),
    /// The view said it is busy, and a quarter of a second has passed.
    tick,
    /// The sealed web view sent a message, at most 1 MiB.
    message(string),
  }

  /// A change to file 0 the plugin proposes (decision 7). The new bytes are fetched with
  /// `proposed`, at most 1 MiB a call; their length is at most 64 MiB or four times the file's
  /// size, whichever is more, and the disk must have room for it.
  variant change {
    /// A new file beside file 0, by its name: a saved line, an export. A name with a separator,
    /// `..` or nothing in it is refused; a name already taken gets a free one (`name (2).pgn`),
    /// so nothing is overwritten.
    new-file(tuple<string, u64>),
    /// Bytes added at the end of file 0.
    append(u64),
    /// A range of file 0 replaced by this many new bytes.
    splice(tuple<range, u64>),
    /// File 0's whole new content.
    whole(u64),
  }

  record proposal {
    /// One line saying what changes, shown with the plugin's name.
    summary: string,
    change: change,
  }

  /// The answer to an event.
  variant next {
    /// A new view.
    view(view),
    /// Nothing changed (a pick on a thing that cannot be picked).
    same,
    /// A change to a file, which Coxswain shows, asks about, saves and puts in Undo. Only from
    /// a plugin whose manifest says `edits = true`; refused for a file inside an archive or one
    /// the user cannot write.
    propose(proposal),
    /// Ask the user to pick another file for this session (a second BOM to compare with), with
    /// this prompt; the file comes as `picked`.
    pick-file(string),
    /// For the sealed web view: a message to its frame, at most 1 MiB.
    reply(string),
    /// A new view of the other kind the app offered (`web` to blocks, or back); Coxswain then
    /// asks for it with `switching::switched` and draws the new kind. Refused, the view kept, for
    /// the kind shown, a kind not in the offer or the manifest, or from a plugin that does not
    /// export `switching`. Switch only to a kind the offer holds.
    switch(kind),
  }

  /// A short message for the user, at most 1 KiB.
  type error = string;
}

/// What Coxswain gives a plugin: its files, read-only, by number, as in 0.1.
interface host {
  use types.{file};

  /// The size of a file in bytes; none when the plugin was handed no such file.
  size: func(file: file) -> option<u64>;

  /// Up to `length` bytes of a file from `offset`: fewer at its end, none past it. `length` is
  /// at most 1 MiB. Reading costs fuel by the bytes read.
  read: func(file: file, offset: u64, length: u32) -> option<list<u8>>;
}

/// What every plugin exports: sessions.
interface preview {
  use types.{offer, kind, view, event, next, want, chunk, error};

  /// One open preview (decision 6). It lives while the preview is open. Coxswain drops it when
  /// the preview closes, after 5 minutes with no user input (a key, a click, a scroll; ticks do
  /// not count), or when it passes a cap. The next input, a scroll's fetch included, opens a new
  /// one with the last view's `state`, so the user comes back where they were; after a reopen
  /// every block counts as a new revision, and the apps drop what they fetched.
  ///
  /// Caps per call: fuel, a deadline, the answer's size. Per session: memory, at most 256 MiB;
  /// fuel, a store of 100 calls' worth that each event the user makes (not a tick, not a
  /// fetch) fills up again, so normal use never empties it and a plugin busy for ever on ticks
  /// or fetches does. At most 4 preview sessions of one plugin at once; text sessions for Find and Ask
  /// (`open-text`) are counted apart, at most one a search thread. A cap passed ends the session
  /// with a message, and the preview says why.
  resource session {
    /// Open file 0 for `offer`'s app. `kind` is the id of the manifest's `[[reads]]` entry it
    /// matched; `state` is the last view's state when Coxswain reopens a session it stopped.
    /// The answer is the kind of view chosen and the first view.
    open: static func(kind: string, offer: offer, state: option<list<u8>>)
      -> result<tuple<session, kind, view>, error>;

    /// Text for Find and Ask only, with no view: the indexing helper's way in.
    open-text: static func(kind: string) -> result<session, error>;

    /// The next view after a user event.
    event: func(event: event) -> result<next, error>;

    /// Part of a large block: block id, the revision it was fetched for, what is wanted. A
    /// stale revision fails the call; Coxswain fetches again with the new one.
    fetch: func(block: u32, revision: u32, want: want) -> result<chunk, error>;

    /// Text for Find and Ask from a cursor of the plugin's own (0 at the start), at most 1 MiB:
    /// the text and the next cursor, none at the end. An empty text is no end.
    text: func(cursor: u64) -> result<tuple<string, option<u64>>, error>;

    /// Bytes of the last proposal, by offset into its new bytes, at most 1 MiB a call.
    proposed: func(offset: u64, length: u32) -> result<list<u8>, error>;

    /// What the user decided about the last proposal; the next view, or same.
    decided: func(saved: bool) -> result<next, error>;
  }
}

/// Optional: the view of the kind a session switched to (`next::switch`). Added in 0.2 without
/// a new minor, so it is not in `previewer`: a plugin built for `previewer` loads as before, and
/// its `switch` is refused. A plugin that switches builds for `switcher`.
interface switching {
  use types.{kind, view, error};
  use preview.{session};

  /// The first view of `kind`, asked for right after the session answered `switch(kind)`; it is
  /// checked like any view, as one of that kind.
  switched: func(session: borrow<session>, kind: kind) -> result<view, error>;
}

/// A plugin: sessions on files.
world previewer {
  import host;
  export preview;
}

/// A plugin whose sessions can switch their kind of view (the Rust SDK builds for this).
world switcher {
  include previewer;
  export switching;
}
```

## Questions

#### Why does a plugin get file numbers and not paths?

So it can read only what it was handed. A path would tell it where it is and invite it to ask
for more; numbers give it the file, its companions, the files the user picked for it and nothing
else.

#### Why does the plugin not send the whole table?

A table of a million rows would cost memory and time to send, check and draw, most of it never
seen. The view says how many rows there are; Coxswain fetches the rows on screen and a screen
before and after, and asks again when the user scrolls. A sort or a filter is an event, answered
with the same block and a new revision.

#### Can a plugin keep state between files?

No. Each preview has a session of its own, with an instance and memory of its own, alive while
the preview is open. Within a session the plugin keeps what it likes from call to call; nothing
survives into the next session but the view's `state`, which Coxswain hands back when it reopens
a session it stopped.

#### Why does an answer that breaks a rule fail instead of being cut?

Coxswain cannot know which part of an answer matters to the plugin. A plugin built with the Rust
SDK's helpers stays within the limits by itself; `coxswain --plugin test` names the first rule
each call broke.

#### My plugin was built for 0.1. What do I change?

Everything that returns a preview. `read-file` is gone: implement a session instead (`open`, then
a view; the SDK's `Plugin` trait), send large tables and texts as blocks with a count and answer
`fetch`, give Find and Ask their text with `text`, and set `contract = "0.2"` in the manifest.
[A first plugin in Rust](first-plugin-rust.md) shows the whole of a small one.

#### Can a plugin change from its web view to blocks while the preview is open?

Yes, if it exports `switching` (the Rust SDK's `Plugin::switch`): it answers an event with
`switch(kind)` and gives the new kind's view from `switched`. Only to a kind the app offered and
the manifest names, so the terminal app never switches to a web view. A plugin without
`switching`, such as one built for `previewer` before it existed, keeps the kind it opened
with, and its `switch` fails the call. A [separate program](programs.md) needs no export: it
answers the call `switched`. [Switching the kind of view](#switching-the-kind-of-view)

#### Which languages can implement it?

Any that can make a WebAssembly component importing the contract and WASI 0.2 at most. Four have
an SDK made from this file, a sample and a page: [Rust](first-plugin-rust.md),
[Python](first-plugin-python.md) (componentize-py), [JavaScript](first-plugin-javascript.md)
(jco with componentize-js, built with `--disable http fetch-event`, since the sealed WASI gives no
`wasi:http`) and [Go](first-plugin-go.md) (TinyGo). The Python and JavaScript components are
large (about 18 and 13 MB) and are compiled once, at install, in a few seconds
([Compiled once, and kept](security.md#compiled-once-and-kept)).

---
[← Previous: The manifest](manifest.md) · [Next: Separate programs →](programs.md)
