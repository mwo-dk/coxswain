[← README](../../README.md) · [Docs index](../README.md) · [Plugins](README.md)

# The security model

> **A preview for plugin authors.** No release of Coxswain carries plugins yet: see
> [Installing and testing a plugin](install-and-test.md#building-coxswain-with-plugins). Before
> one does, the whole framework gets a security review of its own
> ([#1206](https://github.com/mwo-dk/coxswain/issues/1206)).

A plugin reads files that may come from anyone, and is itself code from someone you may not know.
The model assumes both can be hostile: a plugin cannot reach anything it was not handed, cannot
hold Coxswain up, and cannot pass off its output or its manifest as something else.

## Contents

- [What a plugin can reach](#what-a-plugin-can-reach)
- [The sealed WASI](#the-sealed-wasi)
- [What a plugin cannot do](#what-a-plugin-cannot-do)
- [Limits on every call and session](#limits-on-every-call-and-session)
- [What comes back is checked](#what-comes-back-is-checked)
- [An SVG is drawn in a process of its own](#an-svg-is-drawn-in-a-process-of-its-own)
- [What a web view can reach](#what-a-web-view-can-reach)
- [Installing is a boundary too](#installing-is-a-boundary-too)
- [Compiled once, and kept](#compiled-once-and-kept)
- [On OpenBSD and NetBSD: interpreted](#on-openbsd-and-netbsd-interpreted)
- [What is not covered yet](#what-is-not-covered-yet)
- [Questions](#questions)

## What a plugin can reach

| It can | How |
|---|---|
| Read the file it is asked about | `read(0, offset, length)`, read-only, at most 1 MiB a call |
| Read that file's companions | Files 1, 2, …: only those its manifest names, beside the file, up to the first one that is missing |
| Read a file the user picks for it | Only after it asks (`pick-file`) and the user picks one: the next number, read-only |
| Learn their sizes | `size(file)` |
| Compute, and keep what it learned while its preview is open | One instance a session, within its fuel and memory |
| Show a view | Blocks Coxswain draws, or a web page from its own `web/` folder in a [sealed frame](#what-a-web-view-can-reach) |
| Propose a change to the file | Only with `edits = true` in its manifest; Coxswain shows it and writes only when the user chooses Save |
| Write to stdout and stderr | Into one buffer: the first 64 KiB are kept for `coxswain --plugin test`, the rest dropped |
| Read a clock | Its own: it starts at 0 when the session starts and moves only as the plugin reads it or waits. Coxswain's own calls still tell it roughly how time goes ([below](#why-does-a-plugin-get-random-numbers-but-not-the-time)) |
| Get random numbers | From the system, at most 1 MiB a call |

That is all. The plugin is a WebAssembly component run by wasmtime, compiled with Cranelift (on
OpenBSD and NetBSD by wasmi, an interpreter: [below](#on-openbsd-and-netbsd-interpreted)). Its
linker holds the contract's `host` interface and a [sealed WASI](#the-sealed-wasi), nothing else.

## The sealed WASI

Toolchains for other languages (TinyGo, componentize-js, componentize-py, componentize-dotnet)
make components that import WASI 0.2 for their runtimes: stdio, clocks, random, the
environment, files and sockets. Coxswain gives every one of those imports, sealed so that none
reaches anything:

| WASI | What the plugin gets |
|---|---|
| Environment and arguments | None; no working folder |
| stdin | Closed at once |
| stdout, stderr | One buffer, the first 64 KiB kept, the rest counted and dropped |
| Terminal | None |
| `exit` | Ends the call, as an error |
| Monotonic clock | The plugin's own: 0 when the session starts, one microsecond on at each reading; a wait (a sleep) passes at once and moves it on to the wait's end. No real time, so nothing can be timed with it |
| Wall clock | 1 January 2000, 00:00 UTC, plus that clock |
| Random | The system's randomness, at most 1 MiB a call (TinyGo's components do not load without it) |
| Files | No preopened folder, so no file or folder can be opened |
| Sockets | A network with which every TCP or UDP socket and every name lookup is refused (*access denied*) |

Nothing in it blocks, so the wall time keeps counting in the plugin's own code. Each WASI call
costs fuel as a read does (a thousand, and one per 8 bytes it moves), from a budget of its own as
large as the call's fuel, since the host cannot reach the plugin's: a plugin that calls WASI can
use at most twice its fuel. The
handles it gives out (streams, waits, the network) are counted: at most 10,000 at once. A
component that imports a function or type outside the contract and WASI 0.2 (`wasi:http`, a
newer WASI, anything else) is still refused at install. The tests run a TinyGo plugin
(`plugins/samples/tinygo/`) that tries each way out and checks that it gets nothing.

## What a plugin cannot do

- **Open a file or a folder, or learn a path.** It gets numbers, not names. A folder handed in
  by mistake is refused before the call.
- **Reach the network, the system's clock, the environment or another process.** Its WASI is
  [sealed](#the-sealed-wasi): no folders, every socket refused, no environment, a clock of its
  own. A component importing a function or type outside the contract and WASI 0.2 is refused when
  it is loaded (at install), naming the import.
- **Keep anything between previews.** Each preview gets a session of its own: a fresh instance
  with fresh memory, dropped when the preview closes. Only the view's `state` (at most 64 KiB)
  comes back, to the same plugin, when Coxswain reopens a session it stopped.
- **Write anything itself.** Files are opened read-only, and there is no call that writes. A
  plugin whose manifest says `edits = true` may propose a change to the file it shows; Coxswain
  keeps it aside, shows it in Compare with the plugin's name, and writes only when the user
  chooses Save ([Proposed changes](../previews/proposed-edits.md)). One proposal at a time: while
  it waits the session gets no other event, and its answer to the user's decision cannot be
  another proposal. Never inside an archive, never a file the user cannot write, and a new file
  never over another.
- **Pass for Coxswain.** Its name goes before its buttons in **Shift+F10** and F9 and before the
  question when it asks to open a web address; a button id starting with `app:` (the app's own
  actions) is refused, and a key it suggests is used only when it is free in the preview.
- **Open a web address by itself.** A link is shown whole, with the plugin's name, and opens in
  the browser only when the user agrees.
- **Run on threads of its own or share memory.** Threads and shared memory are left out of the
  engine's build; a component with a second memory is refused at load, or when the call starts.

## Limits on every call and session

| Limit | Default | When it is passed |
|---|---|---|
| Fuel, a call | 5,000,000,000 (about one per instruction with wasmtime, sized for interpreters [on OpenBSD and NetBSD](#on-openbsd-and-netbsd-interpreted); reads cost by their size) | *the plugin ran out of fuel* |
| Fuel, a session | A store of 100 calls' worth. Each user event and each open fills it up again; its web page's messages at most once a minute, and only while you are using the page: Coxswain's window in front, the page holding the keys (given by a click on it or **Shift+F3** (*Keys to the preview*), never taken by its own script), and a key pressed or a click in it within the last minute (a message its own script sends otherwise counts as a tick; a pointer resting over the page does not count); ticks (sent four times a second while a view is busy), fetches and a proposal's bytes do not, and a tick or a message takes at least a twentieth of a call's fuel, so a plugin busy for ever empties it | *the plugin ran out of fuel* |
| Memory, a session | 256 MiB, all the instance's memories together, for as long as the preview is open | *the plugin ran out of memory* |
| Wall time | 10 seconds to open, its start and its `open` together; 2 seconds for every call after, as the terminal app waits for each call while it draws; a proposal's bytes within 30 seconds in all. A tick may take the 2 seconds too, so a busy plugin can keep one core at work until its session's fuel is gone. When the thread that times the calls cannot be started, no call is made | *the plugin took too long* |
| Sessions | 4 previews of one plugin at once; Find and Ask's text sessions counted apart | *A plugin shows at most 4 previews at once: close one first* |
| Idle | 5 minutes with no key, click, scroll or message from its web page while it holds the keys and you are using it (ticks do not count, nor a pointer resting over the page) | The session is dropped quietly, and the next input opens a new one at the last view's `state` |
| Answer | 64 MiB of strings and bytes, 1,000,000 strings, and each field's own limit; a tile no larger than its pixels can need | *the plugin broke the contract* |
| Kept | 64 MiB of one large block's revision (its lines, rows, nodes, tiles and pages, each counted once however often it is fetched again; a tile by its bytes, as what it becomes on screen is held by the tile limits above and by the few tiles the apps keep at once, those near the view), 192 MiB of all a view's blocks, which the apps keep until the revision changes | The fetch fails |
| Stack | 512 KiB of wasm stack, on a thread of its own | A trap, never a crash of Coxswain |
| Size of the `.wasm` | 64 MiB, checked before compiling; no function over 512 KiB of code, 4,096 variables, 32,000 blocks and branches, 2,000,000 variables times blocks, or 4,000 blocks taking values ([why](#compiled-once-and-kept)) | Refused at install, or at load |
| Compiling | 60 seconds with four cores or more (longer with fewer), 4 GiB, in a process of its own | That process is stopped; *compiling took longer than 60 s* |
| Tables and instances | 8 tables, 100,000 elements, 16 instances | Refused |
| WASI handles | 10,000 at once | A trap |
| Output | 64 KiB of stdout and stderr kept | The rest is dropped; the call goes on |

A trap (a panic, `unreachable`, a stack overflow, a read over 1 MiB) or a cap passed stops the
session, never the program: the preview says *This preview stopped:* and why, with **Open
again**. A plugin's own error message, or an answer that breaks a rule, fails only that call.
`coxswain --plugin test` shows the fuel and memory each file used. Its fuel numbers do not compare between wasmtime and the interpreter on OpenBSD and NetBSD ([below](#on-openbsd-and-netbsd-interpreted)).

Find and Ask's text sessions run in the search helper with less: 2 seconds, 64 MiB and
1,000,000,000 fuel a call; one fuel store for a file's whole text, at most 256 `text` calls, a
cursor that must grow at each, and four times 2 seconds for them all. A plugin that cuts a file
into chunks for several threads gets 4 instances at most (fewer on fewer cores), each with its
own 64 MiB, sharing that one fuel store, those 256 calls and that time; Coxswain itself holds at
most about 84 MiB of their text while it joins it (17 MiB a part and the 16 MiB joined, at worst); its chunks are checked before any work starts
([Text on several threads](contract.md#text-on-several-threads)). A plugin that keeps failing
in a scan gets no more files in it ([Find and Ask](using.md#find-and-ask)).

## What comes back is checked

- While an answer is copied out of the plugin's memory, its bytes are counted, its lists and the
  records of its strings among them: past 64 MiB the call fails before Coxswain allocates the rest.
  Then its strings are counted, every one, empty ones too: more than 1,000,000 fail it.
- Then every limit and shape of [the contract](contract.md#what-coxswain-checks) is checked
  before anyone sees the answer: the view is a tree (each child at a later index with one parent,
  nested at most 16 deep), every index in range, shares adding up to 100, a grid's cells, a tree
  node never its own child, only files that were handed in, tiles that are PNGs within 16,384
  pixels a side and 64 megapixels, media and picture types from an allowed list, button ids, a
  web block alone at the root of a web view with its entry inside the package's `web/` folder,
  and a proposal from a plugin that may make one.
- A session stays the plugin's that opened it: when it is opened again (after an idle stop, or
  Open again) and the file is now another plugin's, it is refused, never handed to that one with
  the files picked for the first.
- Files after the first (companions, a file picked) are opened without following a link and must
  be plain files, by the apps and by the plugin alike: one swapped for a link after it was handed
  in is read by neither.
- Nothing asks the user anything unasked: a proposal or a request for another file in answer to
  a tick or to its web page's message is dropped, and the desktop app does not take a request for
  another file yet. A question the view asks, its status line and a proposal's line carry the
  plugin's name first, as its buttons do in Shift+F10 and F9.
- A plugin's error message is cut to 1 KiB, its control and direction characters replaced, so it
  shows as one plain line.
- Every text of an answer is made fit to show before either app sees it: control characters and
  direction overrides replaced, and private-use characters, which a font draws as anything (joiners
and direction marks kept, a tab kept in lines), a link's
  address in printable ASCII with the rest percent-encoded; never shown as markup. Pictures and media are decoded by
  Coxswain itself, from the types it allows: JPEG, PNG, WebP, GIF and AVIF for pictures; sound,
  video, PDF and fonts for media. A plugin's SVG is never parsed in Coxswain's own process: it
  is drawn in a process of its own ([below](#an-svg-is-drawn-in-a-process-of-its-own)).

## An SVG is drawn in a process of its own

An SVG can make its renderer do almost any amount of work: `<use>` chains that multiply, a
marker on each of 100,000 vertices, nested patterns, filters (also from a style sheet), masks
and clip paths that each take a layer the size of the picture. So a plugin's SVG picture is
never drawn in the app: the app starts itself again (`--plugin-svg`, refused when its input is a
terminal), hands it the SVG and the size, and takes back a PNG, which both apps then show as
they show a plugin's own PNG tile.

| Limit | Value | When it is passed |
|---|---|---|
| The SVG | 8 MiB | *an SVG of more than 8 MiB* |
| Its elements | 1,000,000, each copy that `<use>` makes counted (resvg's own limit): a `<use>` chain that multiplies is refused as this picture's fault and the preview goes on, unless its 2 seconds run out first | *not an SVG that can be drawn: … nodes limit reached* |
| The picture | The block's size, at most 4,096 pixels a side and 16 megapixels; a larger block is drawn smaller, keeping its shape | Drawn smaller |
| Time | 2 seconds of processor time (on Windows user time, which the system looks at only now and then, so it can pass them), which that process sets on itself, so a picture is not stopped because the computer is busy with something else; and 10 seconds by the clock, after which it is stopped by its own PID. The preview then stops as at any cap: *This preview stopped:* with **Open again** | *drawing the SVG took longer than 2 s* (or *10 s*) |
| Fuel | The pictures of a view your opening, key or click made are drawn as you scroll to them without fuel for 6 seconds of drawing in all (the draw that passes the 6 seconds still finishes); past that, each pays fuel for its time (a call's fuel for 2 seconds, at least a twentieth of a call), so the store's 100 calls pay for at most about 200 seconds more before pictures are refused until your next key or click. A picture of a view a tick or a web frame's message made takes one call's fuel from the session's store, which only your keys and clicks fill again: at most 100 such pictures a fill, fewer as the ticks take their share | *the plugin's SVG is not drawn: its session has no fuel left until the next key or click* |
| Memory | 1 GiB | That process ends, and the preview stops as at any cap |

How the memory cap is held, by system:

| System | How |
|---|---|
| FreeBSD, NetBSD, illumos, Linux | The process's address space (`RLIMIT_AS`) |
| OpenBSD | Its data size (`RLIMIT_DATA`: OpenBSD has no address-space limit; the data size holds the heap and every anonymous mapping), never above the hard limit of your login class, so a class below 1 GiB caps it lower |
| macOS | The address space is not enforced there: Coxswain watches the process's footprint every 10 ms and stops it past 1 GiB, so it can pass the cap for that long |
| Windows | A job object of its own |

The 1 GiB counts the program as well as the drawing. The terminal app is small, so nearly all of
it is left for drawing; the desktop app's program, with its web engine's libraries, already
takes about a third, which leaves it about 690 MiB. A layered SVG that the terminal app draws
can therefore fail in the desktop app where the cap is the address space.

A process that cannot set its limit draws nothing and says so; on macOS, which may refuse the
address space it does not enforce, the watch on the footprint is the limit instead, and a
footprint that cannot be read stops the process as one past the cap. Its processor time ends it also
when Coxswain has ended while it draws, and on Unix it leaves no core file. The PNG it hands
back is checked like a plugin's own tile, and must be the size asked for.

The drawing is resvg's, built without fonts, raster pictures or gzip: **text in a plugin's SVG
is not drawn** (draw it as paths, or send a PNG), a picture inside the SVG (`<image>`,
`feImage`) is not drawn, and nothing the SVG names is read: no file by path or `file:`, no web
address, no other SVG through `<use>`, no style sheet through `@import`. Drawn once a revision,
however often the apps redraw it.

Neither app waits for the drawing. The terminal app runs the session on a thread of its own and
the desktop app runs each fetch off its window's thread, so while a picture is drawn its alt
text (or *Reading…*) stands in its place, dimmed in the terminal app and in italics in the
desktop app, and the keys keep working: scrolling, Tab between blocks, Esc to close. What the
plugin itself must answer (a button, the next page) waits until the drawing is done, and comes
then.

## What a web view can reach

A plugin whose manifest names `web` may show its own page in the desktop app's preview pane. The
page, its scripts, styles and pictures come from the package's `web/` folder, copied at install,
and from nowhere else.

- **Its own addresses only.** Each open view is a session with a random 128-bit token. Its
  addresses are `sealed://localhost/<token>/web/<path>` for the plugin's files and
  `sealed://localhost/<token>/file/<n>` for the file ranges the view serves (on Windows
  `http://sealed.localhost/<token>/…`). A path with `..`, a root, a drive or an empty part is
  refused, and nothing outside `web/` is served, a link out of it included.
- **A strict policy on every answer.** Scripts, styles, pictures, fonts, media and fetches from
  that session's addresses alone; no other frames, no forms, no `base`. So it reaches no network,
  and nothing it reads leaves the machine.
- **No origin, and a web view of its own.** The page is sandboxed to scripts: no storage, no
  cookies, no pop-ups. It runs in a web view of its own, laid over the preview pane, so in a web
  process of its own: that view has none of Coxswain's calls (no invoke key, no IPC script, no
  handler for them), goes only to its own session's pages, opens no window, downloads nothing,
  asks for no camera, microphone, place or notification, opens no file chooser, prints nothing
  and shows no dialog or context menu, with WebRTC, name prefetching, the clipboard, storage and
  the inspector off before it loads.
- **It cannot stop Coxswain.** Coxswain asks the page's process for an answer every second; after
  ten seconds without one it ends that process, and the pane says *The plugin's page stopped
  answering and was closed.* with **Open it again**. The rest of the app answers all the while.
- **Files read-only, by range.** It gets only the ranges of the files handed in that its view
  names, at most 64, with range requests; never a path.
- **One way out.** A message to its own session, at most 1 MiB and 256 a second (more are
  dropped), which the plugin answers; and the page closes with the preview. On FreeBSD, the
  other BSDs and Linux a page that sends a message longer than that, more than about 4 MiB of messages in one
  second, or more than 256 a second for three seconds in a row is closed as one that stopped
  answering.

The terminal app shows no web view: a plugin with `kinds = ["web"]` alone is *Desktop app only*.
On macOS the web view's network is not sealed yet, so there a plugin is offered blocks only, as
in the terminal app; one whose only view is its web page says so where its preview would be
(*This plugin shows only its own web page, which Coxswain does not give plugins on this system
yet*).

## Installing is a boundary too

- A package is a folder, or one `.zip`; only `plugin.toml`, its entry file and, for a plugin with
  a web view, its `web/` folder are read, all plain files and folders (a link is refused, never
  followed), within their sizes: `web/` at most 48 files, 16 MiB, four folders deep.
- A `.zip` must be a plain zip (nothing before or after it, no zip64, a directory that adds up,
  its two headers of each file agreeing), and every entry in it is checked before one is
  unpacked: at most 64, plain files and folders only, none locked, printable ASCII names that are
  a path on every system (no `..`, no device name such as `NUL`), none twice. Only the manifest,
  the entry and `web/` are unpacked, each counted against its cap as it is, so a zip bomb stops there
  ([A package as one .zip](install-and-test.md#a-package-as-one-zip)).
- [The manifest's parser](manifest.md) refuses anything it does not know, and every text that
  could disguise itself (control, direction, invisible, private-use characters). Its `id`,
  `version` and `entry` are plain names, so none can reach outside the plugin's folder.
- The plugin must name this system, and its entry must load in the host, so a forbidden import is
  refused now, not at first use.
- The install dialog shows the manifest with each text set apart (so right-to-left letters cannot
  reorder the line), the publisher marked *not checked*, and asks first. File names of a package
  in a message are plain, with no escape codes. A plugin that names Coxswain is said not to be
  part of it, and one that comes before an installed plugin by its id is said to take its types.
- An installed plugin is replaced only when you agree, each changed field shown with what it was.
  A replacement of another name, another publisher or that reads anything else gets none of the
  types and ticks you gave the one before
  ([Replacing a plugin](install-and-test.md#replacing-a-plugin)).
- In the terminal app **Enter** reads a package and only **F2** installs it.
- Remove deletes the plugin's own folder and nothing else; a link in its place is left alone.
- Nothing is downloaded: installing is by hand, from a folder or a `.zip` you give.

## Compiled once, and kept

Cranelift turns a plugin into machine code once, when it is installed, and Coxswain keeps that
code in its cache folder (`plugins/`, a row of [Disk use](../reference/disk-use.md#the-rows)), so
a preview starts at once. Previews, Find and Ask all run that kept code, so the cache folder is
trusted as the plugins folder is: it is yours alone, and a file in it that is not wholly
Coxswain's is compiled again.

- **In a process of its own.** The app starts itself again (`--plugin-compile`, refused when its
  input is a terminal), hands it the `.wasm` and the key it must make, and stops that process, by
  its own PID, after 60 seconds on a machine of four cores or more (Cranelift runs on every core,
  up to 8 threads; 120 seconds on two cores, 240 on one). Past that the install fails with
  *compiling took longer than 60 s* (install it again to try once more). A plugin that does not
  compile is not tried again until Coxswain next starts. One that failed for a reason that may
  pass (out of time, the compiling process could not start, was stopped from outside or ended
  without saying why the first time in a run, Coxswain
  updated while it ran, the cache folder could not be written) is tried again by a preview, or
  by Find and Ask, 10 minutes after it failed, twice at most in one run; until then its files
  are not read for Find and Ask but left for a later scan. Two previews of a plugin not compiled
  yet start one compile; the second waits for it.
- **Its memory is bounded.** The compiling process is held to 4 GiB and writes no core file: on
  Linux, the BSDs and illumos by a resource limit on its address space, on Windows by a job. macOS
  does not enforce that limit, so there Coxswain watches the process's footprint (compressed
  memory included) while it waits and stops it past 4 GiB (*compiling took more than 4 GiB*).
- **What bounds a compile.** In that process: the deadline and the memory limit. The screen below
  is a filter for the shapes known to be costly, so that ordinary plugins never come near them; it
  is not the bound. A program that cannot start that process (a library using Coxswain's core)
  compiles in its own, with no deadline or memory limit: there only the screen bounds it, with a
  cap on the whole file as well (below). The apps compile there too when the cache folder cannot be
  used.
- **What would make Cranelift take gigabytes, or minutes, is refused before it compiles.** Each
  function is validated and counted first, in time linear in its size:

  | Count | What it is | Cap | Why |
  |---|---|---|---|
  | Code | The function's size | 512 KiB (128 KiB in the app's own process) | Compiling time grows faster than size |
  | Variables | Parameters, locals, and the most values its stack holds at once | 4,096 | 50,000 locals in 64 KiB took 3.5 GB |
  | Blocks and branches | Every block, `else`, branch, `br_table` target and return; `call_indirect`, `call_ref`, `table.get`, `table.grow` and `table.init` count 4 each, `table.copy` 6, `table.fill` 2 (wasmtime makes several blocks of each; plain calls cost little: 64,000 took 0.9 s) | 32,000 | Time grows with their square: 20,000 `if`s took 3.2 s, 32,000 8 s, 64,000 26 s, 125,000 `br_if`s 125 s; 25,000 `table.copy`s 9 s and 0.9 GB |
  | Variables × blocks | Values live across blocks | 2,000,000 | 62 locals read after 32,000 `if`s took 0.37 GB; eight such functions at once 2.8 GB |
  | Blocks taking or giving values | An `if` with a result, a block with a function type | 4,000, carrying 20,000 values | 16,000 `if`s with a result took 1.6 GB, 4,000 0.12 GB; 1,000 values carried through 19,990 blocks passed 4 GiB |

  | Blocks and branches in the whole file | In the app's own process only | 64,000 | Two functions at the cap: three took 15.5 s on one thread |

  The measurements are of one function compiled on 8 threads in a release build. At the caps the
  dearest shapes found take 8 seconds and 0.2-0.4 GB a function, under 3 GB for eight at once;
  60 functions of 7,999 `call_indirect`s each took 4.5 s and 1.8 GB, 60 of 5,333 `table.copy`s
  6.8 s and 2.5 GB. A `select` of any type and `memory.grow` cost little (25,000: 0.03 s and
  0.18 s).
- **Adapters between components.** wasmtime makes adapter functions where one component inside a
  plugin calls another; the screen does not see them. Measured: an adapter that copies through
  memory (a large record, a string, a list) needs two memories, which the engine does not allow,
  so such a plugin is refused before anything is compiled; one without memory passes at most 16
  values, and 2,000 of them took 0.19 s and 73 MB.
- **The caps, measured** ([#1216](https://github.com/mwo-dk/coxswain/issues/1216)). The smallest
  components of other languages' toolchains embed their interpreter. Their largest functions:

  | Toolchain | `.wasm` | Largest function | Variables | Blocks and branches | Variables × blocks | Blocks with values | Compiled, one core / every core | Peak | Kept |
  |---|---|---|---|---|---|---|---|---|---|
  | componentize-py 0.25 | 18 MB | 417 KiB | 280 | 16,299 (419,715 in the file) | 246,240 | 1 | 24-27 s / 3 s | 0.5 GB | 40 MB |
  | jco 1.18 (componentize-js) | 12 MB | 168 KiB | 186 | 9,795 (502,725) | 780,084 | 1,254 | 24-31 s / 3-5 s | 0.6 GB | 43 MB |
  | TinyGo 0.40, the sample | 0.9 MB | 17 KiB | 117 | 636 (13,528) | 66,780 | 8 | well under 1 s | | |
  | Rust (`wasm32-unknown-unknown`), the sample | 62 KB | 10 KiB | 28 | 401 (3,090) | 11,228 | 0 | well under 1 s | | |

  So the caps leave room of two (blocks) to fifteen (variables) times the largest seen, and 64
  MiB for the whole `.wasm`. componentize-py and componentize-js are too large to compile in the
  app's own process (8 MiB, 64,000 blocks in all); they need the apps, and the cache folder.
- **The boundary is your own account.** wasmtime runs whatever machine code it is given back, so
  the cache folder is trusted as yours: it is used only when it is yours alone (on Unix: owned by
  you, writable by nobody else, reached without following a link; on Windows: not a link or a
  junction, and held open while it is used so that it cannot be renamed away or swapped). On Unix
  a kept file is used only when it is a plain file you own, writable by nobody else, with no
  second name, opened through the folder without following a link; on Windows only when it is no
  link (Windows has no owner or second-name check here). Every kept file must be named after its
  key, and its header
  (Coxswain's mark, the key in full, the length and the SHA-256 of the code) matches before
  wasmtime sees a byte. That header guards against damage and mix-ups; it is no signature: a
  program running as you could write a valid file, as it could change Coxswain itself. The key is
  made of the plugin's SHA-256, Coxswain's version and the engine's settings, so a file never
  serves another plugin, another version or another engine. A file that fails a check is deleted
  and the plugin compiled again. Files are written under a temporary name only you can read and
  renamed, so none is seen half written.
- **A folder that fails the check is not used.** Nothing in it is loaded and nothing is written to
  it. Each plugin is then compiled in the app's own process when Coxswain first needs it, under the
  tighter caps above, and not kept. One past those caps (componentize-py's and componentize-js's are)
  does not load: it says *the plugin cache … cannot be used: … is not this user's alone*, and is
  tried again later, as above. A notice names the folder and why, once (terminal app: the status
  line; desktop app: *Settings → What's new*). Make the folder yours alone again
  (`chmod 700 ~/.cache/coxswain/plugins`, or remove it and the link in its place: it is made
  again), or clear it in Disk use. On a disk that keeps no owners or modes (exFAT, a network
  share mounted open to all) it stays so: set `XDG_CACHE_HOME` to a folder on a disk that does.
- **Bounded.** One kept plugin is at most 256 MiB, the folder 1 GB, temporary files counted: past
  it the ones used longest ago go. Code another version of Coxswain compiled goes once it has not
  been used for a day. Removing a plugin deletes its compiled code too (unless another installed
  plugin has the same `.wasm`), also from a folder that fails the check above (only plain files
  named after its code, never through a link), even when it is being
  compiled at that moment (the compile drops what it wrote; on a Windows file system that keeps a
  deleted lock file listed until it is closed, such as FAT or a network share, that code stays
  until the cap or **Clear** takes it), and so does an install you decline, in
  whatever way you leave it, or a `--plugin test` of a package that is not installed; **Clear** in Disk use deletes all of
  it.

## On OpenBSD and NetBSD: interpreted

wasmtime does not run on OpenBSD and NetBSD: on OpenBSD the code Cranelift makes stops at the
system's branch protection, and the newest wasmtime needs a newer Rust than OpenBSD packages; on
NetBSD wasmtime does not handle the system's signals. There Coxswain runs plugins in wasmi, an
interpreter written in Rust ([#1198](https://github.com/mwo-dk/coxswain/issues/1198)). A plugin
needs nothing different: the same component, the same contract, the same
[sealed WASI](#the-sealed-wasi) and the same [limits](#limits-on-every-call-and-session).

| | With wasmi |
|---|---|
| Fuel | Sized for interpreters. wasmi charges a loop's whole body at each turn, so an interpreter's plugin (JavaScript, Python) is charged about 115 times what wasmtime counts; a call therefore gets 128 of wasmi's fuel for each of its own, and what it used is shown divided by 128. A JavaScript plugin then uses about as much fuel as with wasmtime; a compiled one (Rust, Go) much less, so for it the wall time below, not the fuel, is what ends a long computation. The fuel `coxswain --plugin test` shows does not compare between the two engines. Reads and WASI calls cost the same |
| Wall time | A call runs a million of wasmi's fuel at a time, which is never less than the instructions it runs that do work; between those Coxswain looks at the clock and the Stop, so a call stops at its deadline as it does with wasmtime, at most tens of milliseconds late. A module's start function runs the same way |
| Memory, tables, instances, stack | The same caps: 256 MiB of memory, 100,000 table elements, 16 instances, 512 KiB of stack, each call on a thread of its own |
| What comes back | Read and checked by Coxswain itself, value by value, within the same 64 MiB; a list is counted by what Coxswain makes of it, so a long list of empty items stops at the cap too |
| Stop and parts | A Stop, and [text on several threads](contract.md#text-on-several-threads), work the same: each part is an instance of its own, and the Stop is looked at between slices and after every call to Coxswain, so a slow read counts against the deadline too |
| Calls back into Coxswain | None from the plugin's `cabi_realloc` or a post-return (the canonical ABI's rule), and at most 4 calls into the plugin within each other |
| Compiling | None: wasmi translates the plugin when it loads, in the app's own process, under the same screens of each function as at install. Nothing is kept in the cache folder |
| Speed | An interpreter: a plugin's own work takes many times longer than with wasmtime. A preview of a small file opens at once; one that computes a lot reaches its deadline sooner, usually before its fuel runs out |

wasmtime runs a component as it is; with wasmi Coxswain takes it apart itself, so it reads the
shape the toolchains make (cargo-component and wit-bindgen, TinyGo, componentize-js,
componentize-py) and refuses, when it loads, one it does not: async functions, strings not in
UTF-8, a component start function or value, an export of a module or component, a component
nested in any other way than wit-component's adapter, or a function whose types hold more than
20,000 types. It refuses, too, an import of a WASI function whose type is not the one
WASI 0.2 gives. CI runs every plugin test on both engines.

## What is not covered yet

- **Separate programs** run in the system's sandbox, not sealed as a WebAssembly plugin is: Capsicum
  on FreeBSD, `pledge` and `unveil` on OpenBSD, Landlock and a seccomp filter on Linux, the system's sandbox profile on macOS, an
  AppContainer in a one-process job on Windows ([The sandbox](programs.md#the-sandbox)). There a
  program reads its own folder and the system's libraries, but not your files, and makes no
  connection and starts no program. It can still see what those libraries hold, and on macOS
  the details (not the contents) of any file and the command lines and environment other
  programs started with; Coxswain wipes the keys its settings name by a variable from its own
  ([The sandbox](programs.md#the-sandbox)). On NetBSD, illumos and Android there is
  no sandbox, and no program runs. A trusted program runs without one, with your rights. Either way Coxswain
  holds it to its deadlines, memory and answer caps, and checks its answers as a WebAssembly
  plugin's.
- **A plugin's web view on macOS and Windows**: none. WKWebView lets a page's `preconnect` and
  WebRTC out, past any policy, and WebView2 sends WebRTC's STUN over UDP past the proxy that holds
  the rest of its traffic, so there a plugin shows its blocks only, or says once that it needs a web
  view ([Interactive previews](interactive.md#two-kinds-of-view-negotiated),
  [#1404](https://github.com/mwo-dk/coxswain/issues/1404)). The same holds on illumos, where the
  desktop app could not keep the app's keys from a plugin's page.
- **Reading a hung network file system** can hold a call past its wall time: the deadline is
  checked in the plugin's code, not inside a read.
- **A web view runs in the desktop app's web engine**, in a process of its own held by its
  policy and settings; a fault in the engine itself is not covered by them, and the memory its
  page takes is not limited.
- **No signed packages** and no catalogue: the publisher is what the plugin says.
- **Scrolling alone in a plugin's web page** is not seen by Coxswain: the page is another
  document, whose wheel events never reach the app. Someone who only scrolls in it for more than a
  minute stops counting as using it, so its messages count as ticks until they click or type in it
  again; its session may then stop as idle after 5 minutes, and opens again at its state
  with the next input.

## Questions

#### Can a plugin read my other files?

No. It reads the file it was handed and that file's companions, by number, and has no way to name
any other file.

#### Can a plugin send my data somewhere?

No. It has no network (every socket and name lookup is refused), no files to write and no other
process; what it returns goes only to Coxswain's own panes, after being checked. A web view's
page reaches only its own session's addresses. A link to a web address opens only when you agree,
after seeing it whole.

#### Why does a plugin get random numbers but not the time?

A clock would let it measure how long things take, the first step of timing attacks; random
numbers tell it nothing about your machine. It has no clock to read, but it is not kept from time
altogether: a busy view is ticked about four times a second, so counting ticks gives it the time to
about a quarter of a second, a session opened again after an idle stop knows that five minutes have
passed, and the page of a web view has its web engine's own clock and can tell the plugin the date
in a message. TinyGo's runtime imports random numbers, so without
them its plugins would not load.

#### What happens when a plugin hangs or loops?

Its fuel runs out, or its time passes, and its preview stops with *This preview stopped:*
and why, and **Open again**. Coxswain goes on. A plugin that keeps itself busy on ticks empties
its session's fuel store the same way. A plugin's web page that loops runs in a web process of
its own: after ten seconds without an answer Coxswain ends it, and the pane says *The plugin's
page stopped answering and was closed.* with **Open it again** (**Shift+F3**, then **Enter**).

#### Why is the text in my plugin's SVG not drawn?

Coxswain draws a plugin's SVG without fonts, so no font on your system is looked up or read for
it. Turn the text into paths when you make the SVG, or draw the picture as a PNG tile yourself
([An SVG is drawn in a process of its own](#an-svg-is-drawn-in-a-process-of-its-own)).

#### Can an SVG from a plugin hang Coxswain?

No. It is drawn in a process of its own, which gets 2 seconds of processor time, 10 seconds by the
clock and 1 GiB of memory, and is stopped past any of them. The preview then stops, as at any
cap: it says *This preview stopped:* and why, with **Open again**, so one such picture costs one
wait: 2 seconds, or up to 10 on a busy computer. Each revision of a
picture is drawn once. The pictures of a view get 6 seconds of drawing (and the one draw that
passes them) before each draw costs the plugin fuel; the session's store then pays for about 200
seconds more at most, as it does for the plugin's own calls, and after that no picture is drawn
until your next key or click. Neither app waits for them meanwhile: the picture's alt text
stands in its place and the keys keep working, while what the plugin must answer waits its turn.

#### Can a plugin change my file?

Only by proposing a change, and only when its manifest says `edits = true` (Settings → Plugins
says *May propose changes to files*). Coxswain shows the change in Compare with the plugin's name
and writes nothing until you choose Save; **Ctrl+Z**, once the preview is closed, takes it back. See
[Proposed changes](../previews/proposed-edits.md).

#### Why does installing a plugin take a few seconds?

That is Cranelift compiling it, once, in a process of its own, so that every preview after it
starts at once. A Rust plugin takes well under a second; one from componentize-py or
componentize-js, which carries a whole interpreter, a few seconds on a machine with several
cores. See [Compiled once, and kept](#compiled-once-and-kept). On OpenBSD and NetBSD nothing is
compiled: the plugin is read when it is first used ([On OpenBSD and NetBSD](#on-openbsd-and-netbsd-interpreted)).

#### Does the engine install signal handlers in Coxswain?

Yes: wasmtime's own, for SIGSEGV, SIGILL and SIGFPE, with which it turns a plugin's
out-of-bounds access into a trap. Turning them off would need its Spectre mitigations off too.
They act only on faults in the plugin's compiled code; any other fault goes on to Coxswain's
usual handling. On OpenBSD and NetBSD, where wasmi runs plugins, the engine installs none: an
interpreter checks every access itself.

#### Why are plugins slower on OpenBSD and NetBSD?

wasmtime, which turns a plugin into machine code, does not run there, so wasmi interprets it
instead. The limits are the same, so a plugin that does a lot of work in one call can reach its
deadline there and say *the plugin took too long* where it would not elsewhere. See
[On OpenBSD and NetBSD: interpreted](#on-openbsd-and-netbsd-interpreted).

---
[← Previous: Interactive previews, one contract](interactive.md) · [Next: Installing and testing a plugin →](install-and-test.md)
