[← README](../../README.md) · [Docs index](../README.md) · [Plugins](README.md)

# The plugin design

> **A design, built in part.** Both apps built with `--features plugins` install plugins and
> preview files through them ([Plugins in the apps](using.md)); the terminal app also tests them
> ([Installing and testing a plugin](install-and-test.md)). Where those pages and this one
> differ, they are how it is. This page records the decisions made in
> [#863](https://github.com/mwo-dk/coxswain/issues/863), as [Interactive previews, one
> contract](interactive.md) (#1325) changed them, for publishers and contributors. Trusted
> programs, services, the private cache and SDKs for other languages are not built; the examples
> for them show screens and keys as designed, not as they are.

A plugin teaches Coxswain a file format. It opens a session on a file it is handed, shows a view
of it in both apps, answers what the user does in it, and gives the text Coxswain searches and
asks about. The aim is that Coxswain itself knows nothing about chess or any
other game in the end: plugins bring that knowledge, and Coxswain hosts them.

## Contents

- [Two kinds, one contract](#two-kinds-one-contract)
- [What a plugin may read](#what-a-plugin-may-read)
- [What a plugin shows](#what-a-plugin-shows)
- [Theming](#theming)
- [Large files](#large-files)
- [Trusted programs and services](#trusted-programs-and-services)
- [Installing](#installing)
- [File types and choosing a plugin](#file-types-and-choosing-a-plugin)
- [Search, meaning and caches](#search-meaning-and-caches)
- [Games move to bragd's plugin](#games-move-to-bragds-plugin)
- [SDKs, guides and tools for authors](#sdks-guides-and-tools-for-authors)
- [The list of plugins](#the-list-of-plugins)
- [Open points](#open-points)
- [Examples for users](#examples-for-users)
- [For authors](#for-authors)

## Two kinds, one contract

| | WebAssembly component | Separate program |
|---|---|---|
| What it is | One `.wasm` file | A program Coxswain starts |
| Runs on | Every system, the same file | The systems its author builds it for |
| Sandbox | Sealed: no files, network or processes except what Coxswain hands it | The OS sandbox; or none, when the user trusts it. On a system without one (NetBSD, illumos, Android) no program runs ([below](#trusted-programs-and-services)) |
| Talks over | The `.wit` interface, called directly | The same interface as JSON messages over stdin/stdout, or HTTP or gRPC |
| For | Rust, C/C++, Go (TinyGo), JavaScript/TypeScript, Python, C# | Languages that do not target WebAssembly well (Java, Julia), and existing programs such as UCI chess engines |
| When installed | The manifest is shown | The manifest is shown, with a clear trust warning |

Both kinds have **one contract**: a single `.wit` interface,
[`preview.wit`](contract.md) (`coxswain:preview@0.2.0`). Coxswain's own previews speak it too, as
a Rust trait, so a plugin's preview works like theirs. The SDKs are generated from it, and a
separate program will speak the same calls as JSON messages, so one SDK design serves both kinds.
Only WebAssembly components are installed today.

No plugin is ever loaded into Coxswain's own process: there are no DLLs or shared libraries. A
plugin that crashes ends only itself.

The runtime is wasmtime with Cranelift, built on FreeBSD, illumos, Linux, macOS and Windows. The
spike found it does not build or run on NetBSD and OpenBSD; there the interpreter `wasmi` runs
plugins ([#1198](https://github.com/mwo-dk/coxswain/issues/1198),
[On OpenBSD and NetBSD: interpreted](security.md#on-openbsd-and-netbsd-interpreted)).

## What a plugin may read

- **The file it was handed**, read-only.
- **The companion files its manifest names**, by pattern. A ChessBase `.cbh` comes with its
  `.cbg`, `.cba` and the rest; a SCID `.si4` with its `.sg4` and `.sn4`.

Coxswain opens these files and hands them in. A plugin never sees a path, a folder or anything
else on the disk, and gets no network. The one exception is a trusted program, which the user
has chosen to give full rights ([below](#trusted-programs-and-services)).

## What a plugin shows

A preview is a *session*: the plugin opens the file, answers with a view, and answers each thing
the user does (a pick, a step, a button, a sort, a query) with the next view
([The contract](contract.md#a-session)). A view is one of two kinds, which the manifest names
(`kinds`) and the app chooses from:

| Kind | What the plugin gives | Where | What Coxswain does |
|---|---|---|---|
| Blocks | Building blocks: notes, fields, text, bytes, a table, a tree, a picture, pages, steps, a grid, buttons, choices, media, tabs, splits | Both apps | Draws them in its own theme, with its own keys and menus, as it draws its own previews ([Previews in blocks](../previews/blocks.md)); fetches the part of a large block that is on screen |
| Web | Its own page: HTML, JavaScript, CSS from its package's `web/` folder | Desktop app | Runs it in a sealed frame with a strict content security policy: no network, no Tauri API, no access to Coxswain's page; files only as ranges its view serves; messages to and from its own session ([What a web view can reach](security.md#what-a-web-view-can-reach)) |

A plugin with a web view gives blocks too, for the terminal app, unless it is made for the desktop
app only. Every plugin gives plain text for Find and Ask through calls of its own, so search works
without drawing anything.

History, in short: contract 0.1 had one call, `read-file`, that returned a finished preview
(text, a table, a tree, a picture, a game) for Coxswain to draw once; the terminal app flattened
it to text. Before that, the design had the plugin draw into a terminal grid, and an
"interactive picture" as a fallback. Contract 0.2 replaces both: no block lets a plugin paint the
terminal itself, and a picture block's regions do what the interactive picture would have done.
Plugins built for 0.1 must be built again.

## Theming

- **Blocks:** a plugin names no colour. Text comes in named roles (`heading`, `link`, `added`,
  `warning` and the others) and things in marks (`selected`, `target`, `hit` …), which each app
  maps to the user's theme. A grid's pieces of a family an app knows (`chess:wN`, `go:b`) are drawn
  in the app's own art.
- **Web view:** the frame is told whether the theme is light or dark (its colour scheme); the rest
  is the plugin's own.

The role and mark names are a **versioned part of the contract**: a plugin written against one
version keeps working when Coxswain's own themes change.

## Large files

A large file (a log of gigabytes, a table of millions of rows, an archive's tree) is never sent
whole. A view says how many lines, rows or nodes a block has, exactly or *at least* while the
plugin is still counting; Coxswain fetches what is on screen and a screen around it, and keeps it
while the block's revision stays. A plugin still at work says `busy`, and Coxswain sends it ticks
until it is done. A session keeps what it read between calls, so a plugin can index a file once
and answer each fetch from the index.

A large file's text for Find and Ask can be made on several threads: the plugin cuts the file
into chunks, and Coxswain works them in sealed instances of their own, up to four at a time, and joins
their texts in order ([Text on several threads](contract.md#text-on-several-threads)).

## Trusted programs and services

### Trusted programs

A separate program runs in the system's sandbox ([Separate programs](programs.md#the-sandbox)).
It may run **unsandboxed**: at full native speed, with threads and the user's files. It runs
that way only when the user trusts it explicitly:

- per plugin, never for all;
- after a plain warning that the program can do anything the user can;
- Settings → Plugins marks it as **unsandboxed** from then on.

It still runs as a process of its own, never inside Coxswain.

### Services over HTTP or gRPC

A plugin can also be a service. The messages are the same over stdin/stdout, HTTP and gRPC:
HTTP with JSON first, gRPC generated from the same schema.

| | Local service (`localhost`) | Remote service |
|---|---|---|
| Counts as | A trusted program | File contents leaving the machine |
| Turning it on | As a trusted program | Opt-in, per plugin |
| Settings shows | That it is trusted | The host the files go to |
| Connection | Coxswain connects out | Coxswain connects out, over TLS only |
| First use | | Asks once, for each plugin |

Coxswain only ever connects out. It never opens a listening port.

## Installing

Version one installs plugins **by hand only**: Settings → Plugins → *Install from file*
([#1200](https://github.com/mwo-dk/coxswain/issues/1200)), and already today
[`coxswain --plugin install`](install-and-test.md#installing) in a build with plugins. Before
installing, Coxswain shows the plugin's manifest:

| Shown | For example |
|---|---|
| Name, publisher, version | bragd games, bragd |
| The formats it reads | `.pgn`, `.si4`, `.sgf`, … |
| Its kind | Sealed WebAssembly, or a separate program with a trust warning |
| Its views | Blocks in both apps, its own web page in the desktop app, or the desktop app only |
| Changes to files | Whether it may propose any |
| The companion files it may open | `.sg4`, `.sn4` beside a `.si4` |

There is no online catalogue in version one, because nothing leaves the machine unless the user
asks. A catalogue and signed packages may come later, opt-in.

## File types and choosing a plugin

- A plugin declares what it reads **by extension and by the first bytes** of the file.
- A plugin may come **in parts**. Bragd's game plugin has a part each for chess, Go, shogi and the
  others.
- Coxswain's own viewers come first, its text viewer too: a plugin takes a file only when
  Coxswain has no viewer for it and the file is no text, unless the user gives that type to the
  plugin.
- Settings → Plugins → *File types* lists every type and the plugin that reads it. When several
  plugins claim one type, the user picks. Any part of a plugin can be turned off.
- *Open with…* on a single file overrides the choice once.

## Search, meaning and caches

Search, meaning and caches stay Coxswain's.

- **Text:** a plugin gives a file's text through a text session of its own, in pieces from a
  cursor. Coxswain indexes and embeds it in its own store, as it does for its built-in readers.
- **Content version:** each plugin is a reader with its own content version, as `readers` in the
  store works today. Only a raised content version reads that plugin's formats again. A bug-fix
  release of a plugin that keeps its content version redoes no vectors.
- **A private cache:** each plugin gets a cache store of its own, as a handle, never a path, for
  things like analysed games or a position index. It has a size cap, shows in
  [Disk use](../reference/disk-use.md), and is deleted when the plugin is uninstalled.

## Games move to bragd's plugin

> **Being replaced.** Games come from bragd's crates compiled in (#862), with bragd's rules, through the same contract as plugins; they are not a sealed plugin. [Interactive previews, one contract](interactive.md) (#1325) is the newer design.

bragd, the owner's board-game app, builds one sealed game plugin. It reads chess, Go, shogi,
xiangqi, draughts, bridge, shatranj, senet and Ur. Coxswain ships it preinstalled and updates it
with each release.

Once the plugin matches today's game features (for example [chess](../previews/chess.md),
[Go](../previews/go.md), [shogi](../previews/shogi.md), [xiangqi](../previews/xiangqi.md),
[draughts](../previews/draughts.md), [bridge](../previews/bridge.md)), Coxswain deletes its own
game code: `chess/`, `go.rs`, `xiangqi.rs`, `shogi.rs`, `draughts.rs`, `bridge.rs` and their Svelte
views. A game returns a position for every move, so no game rules live in Coxswain.

This replaces the shared crate planned in [#862](https://github.com/mwo-dk/coxswain/issues/862).
Other publishers may publish game plugins too.

## SDKs, guides and tools for authors

| What | Plan |
|---|---|
| SDKs | Rust, C/C++, Go, JavaScript/TypeScript, Python and C# for WebAssembly components; Java for separate programs. All generated from the one `.wit` |
| Guides in `docs/plugins/` | A first plugin in 15 minutes for each language; the contract reference, generated from the `.wit`; the security model; theming; the blocks and the web view; services; publishing |
| Samples | A sample plugin per language |
| `coxswain --plugin test <plugin> <files>` | Runs a plugin without the UI and checks its output against the contract |
| Conformance suite | Run by `coxswain --plugin test`, and in an author's own CI: contract tests, malformed and fuzzed inputs, limits on time and memory, theming checks, and the UI frame's content security policy |
| IDE extension, VS Code first | A new plugin from a template, `.wit` support, running the test suite, and a live preview of a file through the plugin being written |

The IDE extension and the conformance suite are tools for authors to use themselves. Coxswain
does not run them on anyone's behalf.

## The list of plugins

The list will be a page in this area: one line per plugin, saying what it reads, with a link to
the plugin's own page (on GitHub or any website). Publishers add their line by pull request.
Review checks the line and the link only.

Coxswain builds, tests, hosts and vouches for nothing on the list, and the apps never fetch it.

| Plugin | What it reads | Its page |
|---|---|---|
| *None yet* | | |

## Open points

- **Engine analysis** (settled in [Engines stay outside](interactive.md#engines-stay-outside): engines are outside the contract). Today's chess analysis runs an engine the user chose. In a sealed plugin
  that needs either a narrow permission, "may run the engine the user chose", or a trusted-program
  part of the plugin. Not decided.
- **The spike's checks** ([#1024](https://github.com/mwo-dk/coxswain/issues/1024)):
  - wasmtime builds and runs on FreeBSD, NetBSD, OpenBSD and illumos with each system's packaged
    Rust; if not, an interpreter such as `wasmi` covers those systems;
  - a plugin's speed against today's built-in readers on a large SCID or PGN file.

Related: removable disks, [#1010](https://github.com/mwo-dk/coxswain/issues/1010).

## Examples for users

> **As designed, not yet built.** The screens and keys below show how the design is meant to
> work. Names of buttons and settings may change before it ships. Games now come from bragd's
> crates compiled in, not from a plugin ([Games move to bragd's plugin](#games-move-to-bragds-plugin)),
> so the first two examples show only how installing and choosing work.

Settings opens with **Ctrl+,** or **F12** in the desktop app, and **F12** in the terminal app.

### Installing bragd's game plugin and opening a PGN file

Bragd's plugin comes preinstalled. These steps show installing it, or a newer copy, by hand.

1. Open Settings and go to **Plugins**. Press **Install from file** and pick
   `bragd-games.wasm`.
2. A dialog shows the manifest before anything is installed:
   - **Name:** bragd games. **Publisher:** bragd. **Version:** its version.
   - **Kind:** sealed WebAssembly: no files, network or programs beyond the file it is handed.
   - **Reads:** `.pgn`, `.cbh`, `.si4`, `.sgf` and the other game formats Coxswain reads today,
     part by part (chess, Go, shogi, xiangqi, draughts, bridge, shatranj, senet, Ur).
   - **May also open:** the companion files of a base, such as `.cbg` and `.cba` beside a
     `.cbh`, and `.sg4` and `.sn4` beside a `.si4`.
3. Press **Install**. The plugin appears in the list, marked *sealed*.
4. In a panel, move the cursor to `games.pgn`. The preview pane shows the plugin's view: the board,
   in the theme's colours, and the list of games.
5. In the terminal app **F3** on the same file shows the same board and list in blocks, full
   screen; it takes the keys while it is open.
6. Find with the words of a player's name finds the file: the plugin returned the games' text.

### Bragd for chess and Go, another publisher for shogi

1. Install the other publisher's shogi plugin from file, as above. Its manifest says it reads
   `.kif` and `.kifu`.
2. Open Settings → Plugins → **File types**. `.kif` now has two plugins that claim it: bragd games
   (shogi part) and the new one.
3. Pick the new plugin for `.kif` and `.kifu`.
4. Optionally turn off bragd's shogi part altogether. Chess and Go stay with bragd.
5. A `.kif` file now opens in the new plugin; a `.pgn` or `.sgf` file still opens in bragd's.

### A company format drawn as a sunburst

A company's in-house format has a plugin that ships no web page. Its view is a picture block: a
sunburst, each ring a level, each segment a region with a tip, beside a tree of the same levels.

1. Move the cursor to the file. The preview shows the sunburst and the tree.
2. Hover over a segment. Its tip shows at once: Coxswain has the regions, so this needs no call
   to the plugin.
3. Click a ring segment. Coxswain sends the plugin a pick of that region; the plugin answers with
   the next view, that segment at the centre.
4. Go back to the level above with the plugin's *Back* button (also in **Shift+F10**).
5. In the terminal app the picture is drawn in half blocks, coarse; the tree beside it carries the
   detail, and **Enter** on a node picks it.

### A trusted program for your own Java tool

1. Settings → Plugins → **Install from file**, and pick the tool's manifest.
2. The manifest says **Kind: separate program**. Coxswain shows a plain warning: *this program
   runs with your rights: it can read and change your files and use the network*.
3. You choose to trust it, for this plugin only.
4. Settings → Plugins lists it marked **unsandboxed**. You can take the trust back there.
5. If the tool crashes, its preview says so; Coxswain keeps running.

### A company service plugin on a server

1. Install the service plugin's manifest from file. It names a remote host.
2. The service is **off** until you turn it on: remote services are opt-in, per plugin.
3. Turn it on. Settings → Plugins names the host your files' contents go to, and requires TLS.
4. The first time you open a file it reads, Coxswain asks once: *send this file's contents to
   the host?* You answer once, for this plugin.
5. Coxswain only connects out to the host. It opens no port on your machine.

### Open with… for one file

1. Move the cursor to a `.kif` file normally read by your chosen shogi plugin.
2. Open **Open with…** (for example from the action menu, **Shift+F10**) and pick bragd games.
3. This file opens in bragd's shogi part this once. The choice in Settings → Plugins → *File
   types* is unchanged.

### A plugin update that raises its content version

1. A new version of a plugin is installed from file. Its manifest raises its content version,
   because it now returns better text (say, the comments inside games).
2. Coxswain reads that plugin's formats again, and only those: their text is indexed again and,
   with search by meaning on, embedded again.
3. Files of other formats, and of other plugins, are not read again.
4. A later bug-fix version that keeps the same content version reads nothing again and redoes no
   vectors.
5. The plugin's private cache is its own to keep or rebuild; it shows in Settings → Disk use.

## For authors

What exists today:

- [A first plugin in Rust](first-plugin-rust.md), [in Python](first-plugin-python.md), [in JavaScript](first-plugin-javascript.md) and [in Go](first-plugin-go.md): a CSV preview with each SDK
  (`coxswain-plugin` on crates.io), built for `wasm32-unknown-unknown`, tested and installed.
- `plugins/sample/` in the repository: every block, a web view, a proposal, and each way a plugin
  can break the contract, as the host's tests use it.
- `plugins/samples/tinygo/`: a TSV preview in Go, built with TinyGo and `wit-bindgen-go`.
- [The manifest](manifest.md), [the contract](contract.md) and [`coxswain --plugin
  test`](install-and-test.md#testing-a-plugin-on-files).

SDKs for C/C++, JavaScript/TypeScript, Python and C#, and Java for separate programs, are planned
([#1205](https://github.com/mwo-dk/coxswain/issues/1205)); until then, those languages use the
`.wit` with their own component toolchains ([Which languages can implement
it?](contract.md#which-languages-can-implement-it)).

---
[← Previous: Plugins](README.md) · [Next: A first plugin in Rust →](first-plugin-rust.md)
