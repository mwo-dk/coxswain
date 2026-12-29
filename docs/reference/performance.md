[← README](../../README.md) · [Docs index](../README.md) · [Reference](README.md)

# Performance: what keeps Coxswain quick

Coxswain is meant to feel instant: a key moves the cursor before anything is read from disk, a
folder of 100,000 files lists in a fraction of a second, and nothing that takes a while runs
where it would freeze the window. This page says what each app does for that, and gives the
numbers measured on synthetic data, so you know what to expect and can measure again.

- [What both apps do](#what-both-apps-do)
- [The desktop app](#the-desktop-app)
- [The terminal app](#the-terminal-app)
- [The numbers](#the-numbers)
- [Search quality](#search-quality)
- [Code questions](#code-questions)
- [Measuring again](#measuring-again)
- [Questions](#questions)

## What both apps do

- **Listing** reads a folder once (`read_dir`, one `stat` per entry) and sorts it by the
  language's alphabet (`file2` before `file10`, case ignored): each name's collation key is made
  once, on every core, and the sort compares keys byte by byte (200,000 names in about 90 ms, `perf_sort_200k_names`; 160 ms with the code-point order before).
- **Folder sizes** are measured in the background by two threads, the first folders on screen
  first, and stop when you leave the folder. Sizes under your home folder come from the search
  helper's store at once. See [Folder sizes](../panels/folder-sizes.md).
- **Find** searches an in-memory index of every name (a million names in about 140 MB)
  in a few milliseconds; the index is shared by every window and the terminal app through the
  helper, and loads from its cache in well under a second. See [Names everywhere](../search/names.md).
- **git status** runs on its own thread, so a big repository never holds up the listing; the
  statuses of a folder's entries come from git's answer alone, without reading the folder again.
- **Search follows a changed archive member by member:** a member that kept its size and date
  in the archive keeps its text and vectors; only the changed ones are read again. An archive
  written in the last three seconds (a download) waits until it has settled.
- **Search by meaning on a Mac** runs the built-in model on the GPU through Metal, in batches of
  up to 32 passages, when its results match the CPU's. See [On a Mac's GPU](../search/meaning.md#on-a-macs-gpu).
- **Search by meaning reads only what it shows:** the thousand closest passages are ranked
  by their vectors alone, and the text of a file is read only when one of its passages is
  among the hits.
- **Git's walk never holds a listing:** a folder sorted by commit lists by name at once when
  the walk is not done yet, and is sorted again when it is; the map of last commits is sent to
  the page only when HEAD moved; the repository's `.git` is watched, so a commit brings the
  status and the column up to date without a reread by hand (desktop app).
- **Ask** has Ollama load the chat model while the sources are looked up, asks a model that
  thinks first not to (the first word of `qwen3:8b` in 0.3–0.4 s instead of 15–28 s on an RTX
  4070 laptop GPU, [Thinking](../search/ask.md#thinking)), gives it a context of 8,192 tokens on
  Ollama so the chat model and the embedding model both stay on an 8 GB card (a follow-up's
  first word in 0.06–0.3 s instead of about 7 s), and **Esc** stops the wait for the first word
  at any moment.
- **Anything that takes a while** says so: while files are copied, moved, deleted, extracted
  or packed, the status line reads *Working on …* (the desktop app with a progress bar and
  **Stop**, the terminal app with `· Esc stops`); a folder that takes longer than 150 ms to
  read says *Working on <folder>…* until it arrives.

## The desktop app

- **Only the rows on screen are in the page.** The details view and the Miller columns keep
  a screenful of rows plus a few beyond each edge in the DOM, and empty space of the right
  height for the rest. A folder of 100,000 files costs what a folder of 40 does: it lists in
  about 30 ms once the data is there, and a cursor move takes a millisecond. Every row is
  exactly `font_size × line_height` pixels high, so the list never jumps. Thumbnails do the
  same with rows of tiles: a folder of 100,000 files opens in thumbnails in 15 ms.
- **The page gets the rows in view, not the listing.** The app keeps each tab's listing; the
  page gets the rows around the cursor and in view, 300 beyond on each side, with the count, and asks for more as it
  scrolls. Sorting, marking (mark all, invert, a group by pattern), quick search, a Find hit's row,
  and the count and size of what is marked are worked out by the app on the whole listing. A
  folder of up to 5,000 entries comes whole. A folder of a million files opens in about a
  second, with no pause of the window, and costs the page what a screenful does; rows not
  there yet show empty for a moment while scrolling fast. A list too tall for the web view
  (a million rows, or thumbnails) scrolls through a shorter one, a little faster per turn of the wheel.
- **A listing is sent small.** An entry's path is left out when it is the folder's path and
  the name (the page joins them), and so are flags that are off and tags that are not set.
- **The window's thread does no disk work.** Every command that reads or writes a file, the
  clipboard or the config runs on the async runtime, and its disk work (git, searches, folder
  sizes, duplicates, previews made by tools, the text of a preview, a folder's properties,
  opening a compare, the folders watched, a check of a sync, a virus scan's moves, the parts
  of a join) goes to blocking threads of its own, so a slow or hung share (NFS, sshfs, a cloud
  mount) does not freeze the window. A test names the few commands that stay on the window's
  thread, each one that only reads memory, so a new one that reads the disk cannot slip in.
- **Marking is by row.** A change of marks (Insert, a range, all, a pattern) sets the rows'
  marks and makes a path only for the marked entries, not for every entry of the folder; the
  marks follow their entries when the folder is sorted again. In a compare of folders, each
  listing's states are looked up for its folder, not searched for in the whole compared tree.
- **Each tab keeps its scroll position**; switching tabs brings the list back where it was.
- **Tabs in the background are read when shown.** A session's tabs are read as each one becomes
  the tab on show, not all at start, and a folder that changes while its tab is in the background is
  read again when you switch to it.
- **Previews wait for the cursor to settle.** Text, data and images load 80 ms after the
  cursor stops; previews made by tools (LibreOffice, LaTeX) wait longer and only start by
  themselves when the tool is quick. A preview that comes back for a file you have moved on
  from is dropped. Highlighting runs on a worker, off the window's thread, and a newer
  preview drops the one still being highlighted; it stops at 200,000 characters, bigger text
  shows plain.
- **Find** shows at most 500 hits (the count still says how many there are); duplicates
  show 500 groups; the BOM tree draws the branches that are open.
- **Folders watched** reread themselves at most four times a second while something writes
  into them.
- **The session** is saved 600 ms after the last change, and git status writes the state file
  only when a repository moves up the recent list.

## The terminal app

- **A frame is built from the rows on screen only**, about half a millisecond with 100,000
  entries in both panels, whether or not anything is marked (the marked bytes are kept, not
  summed every frame).
- **Sorting again sorts the entries it has**; it does not reread the folder.
- **A folder that takes longer than 0.15 s to read** (a million files take seconds) is read
  on a thread: the panel shows only `..`, so you can leave, the status line says *Working on
  "files"…*, and the keys keep working. The folder appears, and its folders are measured, when
  it is read. Folders the panel already shows stay on screen while they are read again.
  The same holds at start: the panels are drawn at once, and a big starting folder fills in
  when it is read (both panels on the same folder share one reading).
- **Searches, git status, folder sizes, Ask and the update check** run on threads and arrive
  between frames; the main loop polls for keys every 200 ms (30 ms while a search is out).
- **Copy, move, delete, extract and pack** run on a thread of their own; the keys keep
  working, and the status line says *Working on …* with the item it is on (`(2/3)`). One runs
  at a time; **Esc** stops it at the file it is on, and so does quitting, which waits for that,
  so no half-copied file is left ([Stopping it](../files/copy.md#stopping-it)).
- **A history's commits** are read by git on a thread, so a long history (or a rarely changed
  file in a big repository, which git has to walk the whole history for) never holds up keys.

## The numbers

Measured on 2026-10-01 on a 22-core Linux machine, tmpfs, release builds, headless Chromium
for the page. "Before" is version 1.23.1, and 1.26.0 for the rows about JSON size,
thumbnails, highlighting, the terminal app's copies and histories, and archives, and 1.27.3
for the rows about the search store and git (measured on 2026-10-03). A folder of 100,000
files and 1,000 subfolders; an index of a million names in a thousand folders.

### Listing and sorting (coxswain-core)

| What | Before | After |
|---|---|---|
| List 100,000 entries (read_dir + stat) | 101 ms, +27 MB | 101 ms, +27 MB |
| Sort 100,000 by name (natural order, before collation) | 93–111 ms | 82 ms |
| Sort by extension | 101–131 ms | 91 ms |
| Sort by time / size | 25 ms / 8 ms | 20 ms / 6 ms |
| Measure the folder's size (dir_size) | 30 ms | 30 ms |

### Find (a million names)

| What | Time |
|---|---|
| Build the index from disk | 88 ms, 138 MB |
| `mod_500_7` (111 hits) | 0.5 ms |
| `*.rs` (111,000 hits, 500 shown) | 4 ms |
| `mod 12 3` (two words, 13,680 hits) | 7 ms |
| `src99/ toml` (a path part) | 4.5 ms |
| Same, scoped to one folder | 1–15 ms |
| Save / load the cache | 16 ms / 62 ms |

### The desktop app

| What | Before | After |
|---|---|---|
| A listing's body for 100,000 entries (list, sort, icons) | 200 ms | 200 ms, on a blocking thread |
| Its JSON (sent to the page whole then; now only the rows in view, see below) | 26 MB, 29 ms to write, 64 ms to parse | 14 MB, 15 ms to write, 50 ms to parse, 1 ms to join the paths |
| Page: show 1,000 rows | 222 ms | 37 ms |
| Page: show 20,000 rows | 4.0 s, 576 MB heap | 33 ms, 15 MB |
| Page: show 100,000 rows | not done after 10 minutes | 32 ms, 37 MB |
| Page: move the cursor one row (20,000 rows) | 60–90 ms | 1 ms |
| Page: cursor to the end / home (100,000 rows) | – | 15 ms / 11 ms |
| Page: reread the same folder (20,000 rows) | 1.25 s | 4 ms |
| Page: the folder sorted the other way (20,000 rows) | 18.9 s | 12 ms |
| Page: thumbnails, show 1,000 / 20,000 / 100,000 files | 115 ms / 2.9 s, 716 MB / – | 6 ms / 17 ms, 13 MB / 14 ms, 36 MB |
| Page: thumbnails, folder sorted the other way (20,000) | 16.1 s | 7 ms |
| Page: thumbnails, cursor one tile (20,000) | 50 ms | 0.5 ms |
| Page: a short folder after scrolling far down a long one | blank (no rows drawn) | its rows |
| Page: highlighting a 170 KB source file | 30 ms (by its type), 180 ms (guessed), on the window's thread | on a worker; 0.4 ms on the window's thread |
| Page: a disk-touching command (save session, tags, notes, rename plan, clipboard) | on the window's thread | on the async runtime |
| Start-up pieces: default config and keymap, texts, state file | 0.1 ms, 3 ms, 0.2 ms | the same |

### The desktop app: a folder of a million files

Measured on 2026-10-21 on a 22-core Linux machine, release builds, in the screenshot sandbox
(GTK's Broadway, headless Chromium). "Before" is version 2.32.1. A folder of 1,000,000 empty or
small files and 50 subfolders; the second number is for 200,000 files.

| What | Before | After |
|---|---|---|
| Open the folder: its first rows on screen | 4.0 s / 0.6 s | 1.2 s / 0.3 s |
| Longest pause of the window while it opens | 2.1 s / 0.24 s | none over 0.1 s |
| The web view's memory, the folder open | 2,056 MB / 572 MB | 188 MB / 194 MB |
| The same after **End** and **Ctrl+A** (all marked) | 7,236 MB / 1,775 MB | 285 MB / 320 MB |
| The app's own memory, the folder open | 532 MB / 452 MB | 500 MB / 372 MB |
| Scrolling 3,000 pixels a frame for 4 seconds | 30 frames a second, slowest 105 ms | 39 frames a second, slowest 73 ms |

### The terminal app

| What | Before | After |
|---|---|---|
| Start with 100,000 entries in both panels (list, sort) | 471 ms | 390 ms |
| A frame, nothing changed (200×50) | 0.55 ms | 0.54 ms |
| Down + a frame | 0.56 ms | 0.54 ms |
| A frame with every entry marked | 16.6 ms | 0.54 ms |
| Sort by size | 286 ms (a reread) | 6 ms |
| Copy, move, delete, extract, pack | on the main loop: no keys until done | on a thread: keys at once, `(2/3)` progress |
| A history's list of commits (git log) | on the main loop | on a thread |

### Archives and git history (both apps)

A zip, a tar.gz and a solid 7z (as 7-Zip makes them) of 10,000 files.

| What | Before | After |
|---|---|---|
| Preview of a file in a solid 7z, any but the first | failed (`ChecksumVerificationFailed`) | 29 ms |
| F5, F6, F8 of files in a solid 7z; search reading its text | failed after the first file skipped | works |
| Preview of the first file in a tar.gz | 31 ms (unpacked to the end) | 0.3 ms |
| Preview of the first file in a zip | 14 ms | 9 ms |
| Archives whose listing is kept | 1 (the preview of another pushed it out) | 4 |
| A history's commits and its *Last commit* column | `git log` twice (three times sorted by commit) | once, kept until HEAD moves |
| A last-commit walk git was stopped in (4 s) | kept as if whole until HEAD moved | looked at again |

### The search store and git (both apps)

A zip of 10,000 small text files under the home folder; 400 files of 100 KB with their
vectors from an embedding server that answers at once (so the store's own work is measured).

| What | Before | After |
|---|---|---|
| The store follows one member added to the zip (`refresh`) | 1,490 ms (every member read again) | 105 ms (one member read) |
| A member that did not change | a new row, read and embedded again | keeps its row, text and vectors |
| An archive still being downloaded | unpacked again at every change | waits until three seconds after its last write |
| Search by meaning, `similar` / `passages` over 400 files × 100 KB | 21 ms (the text of every candidate read) | 2–3 ms (the text of the ten files shown) |
| A folder sorted by commit | listed after git's walk (seconds in a big repository) | listed at once by name, sorted when the walk answers; from the cache after |
| The map of last commits on a reread of the folder | sent to the page every time | sent when HEAD moved |
| The status and the *Last commit* column after a commit from the command line | stale until a reread by hand | current within a moment (`.git` is watched) |
| A file's history past a rename | stopped at the rename | goes on (`git log --follow`) |
| Ask: Esc while the model loads | waited for the first word, up to five minutes | stops within 100 ms; Ollama loads the model while the sources are looked up |
| Name index after many archive edits | the entries left behind stayed until the hourly rebuild | rebuilt when a quarter of the nodes are gone |

### Large files and archives: memory (coxswain-core)

Peak memory and time of each reader and archive kind on large and deeply nested inputs, made by
`memory_table` in `crates/coxswain-core/tests/memory.rs` (each case in a process of its own, its
peak resident memory from `/proc`). Readers are given no size limit here: today
`[search] text_max_size` (20 MB) keeps the larger files out of the search store, and every
reader keeps at most 4 MB of text. Measured on 2026-10-21 (the `.xls`, `.xlsb`, `.epub` and `.html` rows on 2026-10-25) on a 32-thread Linux machine, NVMe,
release build, under other load.

| Case | Input MB | Seconds | Peak RSS MB | Result |
|---|--:|--:|--:|---|
| pdf 20 MB, text only (2,000 pages) | 33 | 1.71 | 107 | 4096 KB of text, 256 passages (read 1.69 s) |
| pdf 150 MB, text and pictures (1,000 pages) | 153 | 0.61 | 156 | 2811 KB of text, 256 passages (read 0.59 s) |
| docx, 60 MB document.xml | 22 | 0.07 | 11 | 4081 KB of text, 256 passages (read 0.05 s) |
| docx, 200 MB document.xml | 75 | 0.08 | 11 | 4081 KB of text, 256 passages (read 0.06 s) |
| xlsx, 60 MB sheet, 200,000 strings | 16 | 0.27 | 21 | 4096 KB of text, 256 passages (read 0.24 s) |
| xls, 60 MB in sheets, 200,000 strings | 75 | 0.32 | 29 | 4096 KB of text, 256 passages (read 0.23 s); 162 MB before 2.34 |
| xls, the same, passages from the whole file | 75 | 10.31 | 25 | 112 MB of text read twice, 256 passages |
| xlsb, 60 MB sheet, 200,000 strings | 21 | 0.50 | 28 | 4096 KB of text, 256 passages (read 0.46 s); 88 MB before 2.34 |
| xlsb, the same, passages from the whole file | 21 | 7.29 | 23 | 88 MB of text read twice, 256 passages |
| pptx, 60 MB slide | 22 | 0.15 | 12 | 4096 KB of text, 256 passages (read 0.13 s) |
| odt, 60 MB content.xml | 23 | 0.08 | 11 | 4081 KB of text, 256 passages (read 0.05 s) |
| epub, 60 MB chapter | 24 | 0.40 | 12 | 4096 KB of text, 256 passages (read 0.34 s); 68 MB before 2.34 |
| epub, the same, passages from the whole file | 24 | 4.22 | 4 | 61 MB of text read twice, 256 passages |
| html, 60 MB | 63 | 0.06 | 11 | 4096 KB of text, 256 passages (read 0.03 s); 65 MB before 2.34 |
| html, the same, passages from the whole file | 63 | 3.35 | 4 | 61 MB of text read twice, 256 passages |
| html, a 30 MB picture inside a tag | 31 | 0.03 | 8 | its two paragraphs; 34 MB before 2.34 |
| log 300 MB | 315 | 0.32 | 301 | 4096 KB of text, 256 passages (read 0.30 s) |
| csv 300 MB | 315 | 0.29 | 303 | 4096 KB of text, 256 passages (read 0.27 s) |
| txt 300 MB | 315 | 0.32 | 303 | 4096 KB of text, 256 passages (read 0.30 s) |
| zip, 500 MB entry: list | 301 | 0.12 | 1 | 1 entries |
| zip, 500 MB entry: peek | 301 | 0.09 | 2 | refused: big.txt is too large to look at here: copy it out of the archive to open it |
| zip, 500 MB entry: copy out | 301 | 1.77 | 1 | 524 MB out |
| zip in zip in zip (inner 200 MB): list outer | 120 | 0.06 | 1 | 2 entries |
| zip in zip in zip: peek the 2nd level | 120 | 0.11 | 1 | 120 MB copy |
| zip in zip in zip: copy out the 2nd level | 120 | 0.07 | 1 | 120 MB out |
| tar 2 GB: list | 2097 | 0.03 | 1 | 21 entries |
| tar 2 GB: peek the last entry | 2097 | 0.96 | 1 | 0 MB copy |
| tar.gz 2 GB: list | 955 | 4.10 | 1 | 21 entries |
| tar.gz 2 GB: peek the last entry | 955 | 7.83 | 1 | 0 MB copy |
| tar.xz 2 GB: list | 722 | 26.23 | 2 | 21 entries |
| tar.xz 2 GB: peek the last entry | 722 | 53.30 | 2 | 0 MB copy |
| tar.zst 2 GB: list | 721 | 6.19 | 3 | 21 entries |
| tar.zst 2 GB: peek the last entry | 721 | 10.38 | 6 | 0 MB copy |
| container image, 10 layers of 50 MB: list | 524 | 0.26 | 2 | 11 entries |
| container image, layers: peek a file at the end of the last layer | 524 | 0.00 | 2 | 0 MB copy; 0.07 s before 2.35 |
| container image, layers: copy out the last layer's 50 MB file | 524 | 0.04 | 2 | 52 MB out; 0.10 s before 2.35 |
| container image, layers: list again, in a new run | 524 | 0.00 | 2 | 11 entries |
| container image, 10 gzip layers of 50 MB: list | 303 | 2.95 | 3 | 11 entries |
| container image, gzip layers: peek a file at the end of the last layer | 303 | 0.28 | 3 | 0 MB copy; 2.69 s before 2.35 |
| container image, gzip layers: copy out the last layer's 50 MB file | 303 | 0.45 | 2 | 52 MB out; 1.65 s before 2.35 |
| container image, gzip layers: list again, in a new run | 303 | 0.00 | 2 | 11 entries; 1.95 s before 2.35 |
| 7z solid, 300 MB in 31 files: list | 108 | 0.00 | 1 | 31 entries |
| 7z solid: peek the last entry | 108 | 2.93 | 4 | 0 MB copy |
| pgn 2 GB, 7 million games: games table | 1982 | 19.86 | 332 | 7000000 games (first 1,000 after 0.20 s) |
| pgn 2 GB: search text | 1982 | 0.09 | 10 | 4096 KB of text, 256 passages (read 0.07 s) |
| sgf 300 MB collection: games list | 315 | 1.26 | 53 | 100000 games, capped |
| sgf 300 MB: search text | 315 | 0.68 | 9 | 4096 KB of text, 256 passages (read 0.63 s) |

Large listings, archives inside archives and search inside archives, before and after 2.35
(measured on 2026-10-26, same machine and build; *before* is `master` at 2.33.1). The `.tar.bz2`
list *after* is its list kept from the run before; listed the first time it takes as long as before.

| Case | Input MB | Before: s / peak MB | After: s / peak MB | Result after |
|---|--:|--:|--:|---|
| zip, 200,000 entries: list | 38 | 0.38 / 69 | 0.11 / 31 | 200000 entries |
| zip, 200,000 entries: peek the last entry | 38 | 0.52 / 97 | 0.04 / 25 | 0 MB copy |
| 7z, 900,000 games, a 90 MB list: list | 16 | refused | 0.99 / 194 | 900000 entries |
| 7z, 900,000 games: peek the last entry | 16 | refused | 3.31 / 186 | 0 MB copy |
| tar.bz2 2 GB: list | 755 | 52.42 / 2 | 0.00 / 1 (kept) | 21 entries |
| tar.bz2 2 GB: peek the last entry | 755 | 0.10 / 2 | 0.13 / 2 | 0 MB copy |
| tar.gz in tar.gz (inner 200 MB): peek an entry of the inner | 96 | 0.78 / 4 | 0.97 / 6 | 0 MB copy |
| search inside archives: zip and tar.gz of 200 × 1 MB, zip of 100 MB | 302 | 10.77 / 144, 255 texts | 8.87 / 110, 401 texts | every file read |

What the numbers say:

- **Memory grows with the input** in plain text, code, CSV and logs (the whole file is read to
  keep its first 4 MB), in PDF (about the file's size), and in EPUB and web pages, which hold a
  chapter or the page whole (about its size). Word, OpenDocument, spreadsheet and presentation
  files are parsed as they are unpacked and stay near 10 to 20 MB whatever the part's size.
- **Archives stay flat in memory**: entries are copied out as they are unpacked. Time is what
  grows: a compressed tar is unpacked from its start to be listed, as is a solid 7z for each
  entry taken out of it. An entry of a tar listed before is unpacked from a place near it when
  there is one (an `.xz` in blocks, any `.gz` or `.bz2`, a `.zst` of several frames): the last
  file of a 1.3 GB `.tar.gz` comes out in 0.05 s instead of 2 s, of a 1.3 GB `.tar.bz2` in
  0.05 s instead of 19 s; out of a `.tar.zst` of one frame it is unpacked from the start.
- **A container image** is read through once, every layer, the first time it opens; its merged
  tree is then kept, so a later run opens it at once, and a file in a gzip layer is unpacked
  from the last place before it (one every 4 MB) instead of from its layer's start: the end of
  the last of ten 50 MB gzip layers in 0.28 s instead of 2.69 s.
- **An archive inside an archive** is not opened; its peek is a copy on disk, flat in memory.
- **A zip's directory and a 7z's list are read as they come** (2.35): a zip of 200,000 entries
  is listed in half the memory, one of its files found without building its directory; a 7z of
  900,000 files is listed holding about 200 bytes a file, where before its list was refused
  (and took 600 MB under 64 MB). Search reads text, code, CSV and logs inside archives as they
  are unpacked, writing what it read every 64 MB, so it reads every file and holds less.
- **A PGN collection's table** is kept on the disk (52 bytes a game, [Large
  databases](../previews/chess.md#large-databases)), not in memory: Lumbra's Gigabase, 12.3
  million games in a 12 GB PGN file, is read in 100 s at 74 MB of memory at most (before: 48
  bytes a game in memory, stopped at 10 million games), shows its first games within 0.2 s and
  opens again in under 2 ms; its search text stops after 4 MB. An SGF collection is read game by game
  as it streams by (before, whole up to 64 MB: 100 MB at its peak and 68,257 games); its list
  fills while it is read, up to 100,000 games.

### Search by meaning: whole documents

Since 1.39.0 every passage of a file gets a vector (up to 256 a file), where before only the
first 8 did. That is more vectors to keep, sieve and make; measured on a laptop with 22 cores
and an RTX 4070 Laptop GPU.

**A large store**: 20,000 files of 100 passages each, 2 million vectors of 1,024 numbers
(bge-m3's), made by `perf_meaning_large_store` in `store.rs`:

| What | Number |
|---|---|
| `search.db` | 4.1 GB (2 GB of it the vectors, a byte a number) |
| The signs in memory (one bit a number, plus 9 bytes a passage) | 274 MB (114 MB with the built-in model's 384 numbers) |
| Reading the signs from the store, once per start of the helper (after its first pass, in the background) | 10 s |
| The sieve over 2 million passages, on all cores | 5–9 ms |
| Scoring the 1,000 kept by their full vectors | 6–8 ms |
| Cutting a 30,000-word text into its passages (for each file shown) | 0.6 ms |

A search by meaning on such a store takes about 20 ms besides the question's own vector. The
signs are read on a connection of their own, so word search goes on meanwhile, and they are
kept up to date as files change, without reading them again. A file written while they are
being read or searched never waits for them: its change waits until the search is done.

**Finding the right file** (`meaning_eval`, ignored, in `crates/coxswain-core/tests/`): this
documentation's 93 pages (123,000 words, 31 of them longer than 1,500 words) as the files, and
34 questions whose answers lie past the first 960 words of their page, 9 of them in Danish and
2 that name the page more than its words. The questions paraphrase the sections' headings, so
they are on the easy side once the section has a vector:

| Engine | Before (first 960 words) recall@1 / @5 / MRR | After (whole documents) |
|---|---|---|
| Built-in model, CPU | 0.47 / 0.59 / 0.54 | 0.88 / 0.97 / 0.92 |
| Ollama bge-m3, GPU | 0.47 / 0.74 / 0.61 | 1.00 / 1.00 / 1.00 |

**What it costs**, on the same 93 pages, per 1,000 files of that kind, with *Read now* (no
rests):

| Engine | First pass before | After | `search.db` before | After |
|---|---|---|---|---|
| Built-in model, CPU (two threads) | 40 min | 60 min | 16 MB | 21 MB |
| Ollama bge-m3, RTX 4070 Laptop GPU | 1.9 min | 3.9 min | 23 MB | 40 MB |

On the CPU the built-in model takes passages 8 at a time (on a Mac's GPU 32), shortest first
so each batch is padded only to about its own length, and the passages of several short files
together (64 at least), so their batches are full: 400 Markdown files of under 3 KB (1,320
passages) got their vectors in 186–201 s instead of 215–309 s (about a quarter less, measured on
a shared 32-thread Linux machine, so the spread is wide); mixing files without sorting made it
slower (400 s). With one file at a time, the model got 15
passages of 100 words a second on its two threads, where one by one gave 12
(`perf_meaning_cpu_and_gpu`). Without *Read now* the helper works while the machine is
[idle](../search/idle-reading.md) and rests as long as it worked, so the first pass takes twice as long and more. Short files cost what they did: a file of up to 960 words has the same passages as
before, plus the line with its name.

## Search quality

How often search by meaning and Ask find the right file, measured on 5 October 2026 (before any
change to ranking), so later changes can be measured against it.

**Method.** `crates/coxswain-core/tests/search-quality/` holds 38 documents of the kind people
keep: Markdown and text notes, recipes, invoices in `invoices/2025/` and `invoices/2024/`, a
CV, meeting notes, a CSV, a Mermaid and two draw.io diagrams, Danish house rules and
recipes, and three long documents of about 1,900–2,000 words (an employee handbook, a project
report, the Danish minutes of a housing association meeting). `questions.tsv` has 32
questions written the way a user asks, each with the file or files that answer it and a phrase
of the passage that holds the answer:

| Kind | Questions | What it tests |
|---|---|---|
| meaning | 13 | Paraphrases of what a short file says, in English and Danish |
| late | 6 | The answer is past the first 960 words of a long file |
| cross | 5 | A Danish question for an English file, or an English one for a Danish file |
| name | 3 | The question names the file or its folder (*my cv*, *invoices from 2025*) |
| words | 3 | The question shares its key words with the file |
| diagram | 2 | The answer is a box or an arrow in a diagram |

The test copies the corpus to a folder of its own, scans it with a store of its own, and
asks each question of three lists, taking the first 20 of each: words alone (`Store::search`,
as *Text in files* without meaning), meaning alone (`Store::similar`), and the combined list
*Text in files* shows (`helper::with_meaning`: the word hits, then the meaning hits the words
missed). Recall@k is the share of questions with an expected file in the first k; MRR is the
mean of 1 / the rank of the first expected file (0 when it is not there). For Ask, it takes
the excerpts `Store::passages` sends to the chat model (10 passages before 2.10.0) and checks whether one of them comes
from the expected file, and whether one holds the answer's phrase.

**Built-in model** (multilingual-e5-small), 38 files read and embedded in 15 s:

| List | Recall@1 | Recall@5 | MRR |
|---|---|---|---|
| Words alone (*Text in files*) | 0.09 | 0.09 | 0.09 |
| Meaning alone | 0.69 | 0.91 | 0.78 |
| Combined list (words, then meaning) | 0.69 | 0.91 | 0.78 |

Ask: the right file among the 10 passages for 31 of 32 questions, the passage that answers
for 24 of 32.

| Kind | Meaning recall@5 | Combined recall@5 | Ask: passage that answers |
|---|---|---|---|
| meaning | 0.92 | 0.92 | 13 of 13 |
| late | 0.83 | 0.83 | 0 of 6 |
| cross | 0.80 | 0.80 | 3 of 5 |
| name | 1.00 | 1.00 | 3 of 3 |
| words | 1.00 | 1.00 | 3 of 3 |
| diagram | 1.00 | 1.00 | 2 of 2 |

**Ollama, bge-m3**, the same corpus:

| List | Recall@1 | Recall@5 | MRR |
|---|---|---|---|
| Words alone (*Text in files*) | 0.09 | 0.09 | 0.09 |
| Meaning alone | 0.75 | 0.81 | 0.78 |
| Combined list (words, then meaning) | 0.78 | 0.84 | 0.81 |

Ask: the right file among the 10 passages for 26 of 32 questions, the passage that answers
for 23 of 32.

| Kind | Meaning recall@5 | Combined recall@5 | Ask: passage that answers |
|---|---|---|---|
| meaning | 1.00 | 1.00 | 13 of 13 |
| late | 0.50 | 0.67 | 0 of 6 |
| cross | 0.60 | 0.60 | 3 of 5 |
| name | 0.67 | 0.67 | 2 of 3 |
| words | 1.00 | 1.00 | 3 of 3 |
| diagram | 1.00 | 1.00 | 2 of 2 |

**After 1.39.0** (whole documents, the name line, the bonus for several close passages, and
for bge-m3 and other models that are not e5 a cut-off measured on this corpus: at least 0.45
and within 0.15 of the best, where it was 0.5 and 0.10), the same corpus and questions:

| List | Built-in recall@1 / @5 / MRR | bge-m3 recall@1 / @5 / MRR |
|---|---|---|
| Meaning alone | 0.78 / 0.94 / 0.84 (was 0.69 / 0.91 / 0.78) | 0.97 / 1.00 / 0.98 (was 0.75 / 0.81 / 0.78) |
| Combined list | 0.78 / 0.94 / 0.84 (was 0.69 / 0.91 / 0.78) | 0.97 / 1.00 / 0.98 (was 0.78 / 0.84 / 0.81) |
| Ask: the right file among the 10 passages | 30 of 32 (was 31) | 32 of 32 (was 26) |
| Ask: the passage that answers | 29 of 32 (was 24) | 31 of 32 (was 23) |
| Ask, *late* questions | 5 of 6 (was 0) | 6 of 6 (was 0) |
| Files shown by meaning, on average | 10.8 | 2.3 (no question without one; was 1 for 19 questions and 0 for 6) |

**After 2.10.0** Ask fills the chat model's context instead of taking ten passages
([How much it reads](../search/ask.md#how-much-it-reads)); the test gives `Store::passages` what
`ask::budget` allows a server's model with the default `ask_context` of 8,192 tokens (about
20 KB):

| Ask | Built-in | bge-m3 |
|---|---|---|
| The right file among the sources | 32 of 32 (was 30 of 32 on 2.9.1) | 32 of 32 (was 32) |
| The passage that answers | 30 of 32 (was 29) | 32 of 32 (was 31) |

With `qwen3:8b` on Ollama (RTX 4070 laptop GPU, 8 GB), asked about this repository itself, the
prompt grew from about 1,600 to 5,500–6,100 tokens, and with the model loaded the first word came
after 0.6–1.2 s where it came after 0.5–1.0 s.

The scores behind the cut-off: e5 gives unrelated text 0.76–0.82 and the answer 0.81–0.91;
bge-m3 unrelated text 0.30–0.55 and the answer 0.48–0.72. At 0.5, bge-m3 dropped the diagram
answer (0.48); within 0.10 or 0.20 of the best made no other difference on this corpus. The
weaknesses below are as measured before 1.39.0; the first, the fourth and the fifth are what it
mends.

**What is weak, by these numbers:**

- **Answers past the first 960 words are never sent to Ask** (0 of 6 with either model). A
  file gets vectors for its first 8 passages of 120 words only (`meaning::passages`), so the
  expenses chapter of the handbook (word 1,459) or the roof decision in the minutes (word
  1,102) has no vector. The file is still often found, by its early passages (5 of 6 with the
  built-in model), but Ask gets the wrong part of it.
- **Words alone find almost nothing for a question** (0.09; 0.62 with 1.40.0's fallback to any of the words): *Text in files* wants every word
  of the query in the file, and a question has words the file does not (*how*, *I*, *my*).
  The 3 hits are questions whose every word is in the file.
- **The combined list is the meaning list with word hits put first**, not merged: with the
  built-in model it is no better than meaning alone, and a word hit that is a poorer match
  would push a better meaning hit down (1.40.0 fuses them by rank).
- **bge-m3 shows too few meaning hits**: one file for 19 of 32 questions and none for 6. The
  cut-off (scores at least 0.5, and within 0.10 of the best) was set from e5's and bge-m3's
  scores on a few examples; on this corpus it drops right answers (1.39.0: 0.45 and 0.15). The built-in model, with
  its own cut-off, shows 3–20 files.
- **File names and folders are not in the passages**: *my cv* and *invoices from 2025* are
  found because the text says *Data engineer* and *INVOICE*, not because of
  `cv/curriculum-vitae.md` or `invoices/2025/`. bge-m3 misses *my cv*.
- **No reranking**: the passages are ranked by one vector each. Danish questions for English
  files rank the right file 3rd or 4th with the built-in model and miss it with bge-m3.

**After 1.40.0: words and meaning fused.** Words now fall back to *any* of the longer words
when fewer than 10 files have them all, and the two lists are fused by reciprocal rank
([how](../search/meaning.md#how-words-and-meaning-are-ranked-together)), where the combined
list used to be the word hits followed by the meaning hits. *Fused* is the one list by fused
score; *Find as shown* is what Find shows for a question: *In files* (five rows), then *About
this* (five rows). The same 32 questions:

| List | Built-in recall@1 / @5 / MRR | bge-m3 recall@1 / @5 / MRR |
|---|---|---|
| Words alone | 0.62 / 0.75 / 0.68 (was 0.09 / 0.09 / 0.09) | 0.62 / 0.75 / 0.68 (was 0.09 / 0.09 / 0.09) |
| Meaning alone | 0.78 / 0.94 / 0.84 | 0.97 / 1.00 / 0.98 |
| Combined before (words, then meaning) | 0.78 / 0.94 / 0.84 | 0.97 / 1.00 / 0.98 |
| Fused | 0.78 / 0.94 / 0.84 | 0.97 / 1.00 / 0.98 |
| Find as shown | 0.78 / 0.91 / 0.83 | 0.84 / 1.00 / 0.92 |

And the 34 questions of `meaning_eval` over the documentation's pages, whose answers sit past
the first 960 words:

| List | Built-in recall@1 / @5 / MRR | bge-m3 recall@1 / @5 / MRR |
|---|---|---|
| Words alone | 0.62 / 0.76 / 0.67 (was 0.38 / 0.44 / 0.41) | 0.62 / 0.76 / 0.67 (was 0.38 / 0.44 / 0.41) |
| Meaning alone | 0.88 / 0.97 / 0.92 | 1.00 / 1.00 / 1.00 |
| Combined before (words, then meaning) | 0.85 / 0.97 / 0.89 | 0.91 / 1.00 / 0.94 |
| Fused | **0.91 / 0.97 / 0.93** | 0.97 / 1.00 / 0.99 |
| Find as shown | 0.91 / 0.94 / 0.93 | 0.97 / 1.00 / 0.98 |

With the built-in model the fused list beats both words and meaning on the documentation and
ties meaning on the small corpus; with bge-m3 meaning alone is at or near the ceiling, and the
fused list stays within one question of it where the old combined list lost three to six.

**The weights**, tried with `COXSWAIN_EVAL_SWEEP=1` (k 10 or 60; meaning 1 or 2 against words 1;
a file with only some of the words 0, 0.25, 0.5 or 1): k made almost no difference; meaning at 2
gained one or two questions at recall@1 in every run; any weight for files with only some of the
words lost questions (they are many, and push files found by meaning alone down), so they count
by meaning alone and are shown only when meaning finds them too. Chosen: k 60, words 1, some 0,
meaning 2 (`find::WEIGHTS`).

To measure again, with the built-in model installed or Ollama running with `bge-m3`:

```sh
cargo test --release -p coxswain-core --test search_quality -- --ignored --nocapture
COXSWAIN_EVAL_ENGINE=ollama cargo test --release -p coxswain-core --test search_quality -- --ignored --nocapture
```

Each question's line shows its rank in the four lists (words, meaning, fused, as shown; `-`: not in the first 20), `P` when the
passage that answers went to Ask (`f`: only other passages of the file, `-`: none), and how many
files meaning found.

## Code questions

How well Ask answers questions about code, measured on 8 October 2026 with
`crates/coxswain-core/tests/code_eval.rs` ([Ask about code](../search/ask-code.md)): 20
questions about this repository at a fixed commit (490 files read) and 4 each about small
projects in Python, TypeScript, Java, Go and C, each with the files that hold the answer and the
facts the answer must name (`tests/code-eval/questions.tsv`). Run it by hand, with a home of its
own: `HOME=… XDG_CACHE_HOME=… COXSWAIN_EVAL_ENGINE=ollama COXSWAIN_EVAL_ASK=qwen3:8b cargo test --release -p coxswain-core --test code_eval -- --ignored --nocapture`
(the test's first lines list the other settings). bge-m3 and qwen3:8b on Ollama, RTX 4070 Laptop GPU (8 GB),
`ask_context` 8,192. *File*: a file that holds the answer was among the sources; *read*: the share
of the facts in the sources; *answer*: the share the answer names.

| Corpus | Before (2.17): file · read · answer | Code read as code (2.18): file · read · answer |
|---|---|---|
| This repository | 13/20 · 0.75 · 0.51 | 16/20 · 0.79 · 0.57 |
| Python | 4/4 · 1.00 · 0.79 | 4/4 · 1.00 · 0.88 |
| TypeScript | 4/4 · 1.00 · 0.88 | 4/4 · 1.00 · 0.88 |
| Java | 4/4 · 1.00 · 0.88 | 4/4 · 1.00 · 0.88 |
| Go | 4/4 · 0.88 · 0.75 | 4/4 · 0.88 · 0.88 |
| C | 3/4 · 0.75 · 0.62 | 4/4 · 1.00 · 0.88 |
| All 40 | 32/40 · 0.84 · 0.65 | 36/40 · 0.88 · 0.72 |

The repository's passages: 12,722 before, 11,077 after (code in fewer, whole items); the first
pass took 15 to 25 minutes with bge-m3. The wait for the first word was 11 to 18 s for this
repository's questions (about 19 KB read each) and 1 to 4 s for the small projects; the machine
was in use meanwhile, so these times vary by half either way. What still fails: questions whose
answer is in code but whose docs say it in other words (*how does the search helper start?*
reads the docs' pages), and answers the model gets wrong with the right file in front of it.

**The map for a question about code, measured and left out.** Giving a question that is about
code (most of what was found is code, or it names something in code) the project's map too,
not only a question about the whole project, made this repository's answers worse with qwen3:8b:

| This repository, 20 questions | File | Read | Answer |
|---|---|---|---|
| Code read as code, the map for questions about the whole project (2.18) | 16/20 | 0.79 | 0.57 |
| The map for code questions too, in a fifth of the room, the last excerpts dropped | 14/20 | 0.81 | 0.51 |
| The same in an eighth, the excerpts found again in the rest | 16/20 | 0.81 | 0.48 |

The small projects were the same either way (20/20, 0.88 answer). So 2.19 only tells a question
about code ([A question about code](../search/ask-code.md#a-question-about-code)) and says so;
the excerpts stay as they were.

**A model for code questions** ([Ask about code](../search/ask-code.md#a-model-for-code-questions)):
the same 40 questions with `ask_code_model = "qwen3-coder:30b"` beside `qwen3:8b`, on the 8 GB
card. The 20 taken for questions about code: facts in the answer 0.81 with `qwen3:8b`, 0.85 with
the coder; first word 6 s against 17 s, as Ollama loads the coder again for each question (15 to
19 s, it does not fit the card) and `qwen3:8b` again after it (10 s). The other 20: 0.64 and 0.59,
the same model both times, which is how much two runs differ.

## Measuring again

The benchmarks are tests that are ignored unless asked for. They make their data under
`$COXSWAIN_BENCH_DIR` (the temp folder by default) and keep it for the next run.

```sh
export COXSWAIN_BENCH_DIR=/tmp/coxswain-bench
cargo test --release -p coxswain-core --test perf -- --ignored --nocapture   # list, sort, index, store, meaning
cargo test --release -p coxswain-core --test memory -- --ignored --nocapture # large files and archives (Linux; 6 GB of data in $COXSWAIN_BENCH_DIR/memory)
cargo test --release -p coxswain --bin coxswain -- --ignored --nocapture perf_ # terminal frames
cargo test --release -p coxswain-gui -- --ignored --nocapture perf_            # a listing as JSON
```

**Search by meaning on the CPU and on a Mac's GPU:** with the model downloaded (`coxswain
--meaning on`), from a checkout of the repository:

```sh
cargo test --release -p coxswain-core --test perf perf_meaning_cpu_and_gpu -- --ignored --nocapture
```

It turns 256 passages of about 120 words into vectors twice, on the CPU only and where `auto`
puts the model, and prints passages per second for each, with where it ran and, on the GPU, how
many times as fast the probe was: `cpu : 4 passages/s` and `auto: … passages/s (Runs { metal:
true, faster: …, … })`. The CPU line is from a busy Linux machine with two threads; on Linux and
Windows both lines are the CPU.

The page is measured with the real details view (or thumbnails, with `&view=grid`) mounted
in a browser: `cd gui && npx vite --port 1421`, then open `http://localhost:1421/bench/index.html?n=100000` (or headless:
`chromium --headless=new --dump-dom <that url>` and read the `<pre id="out">`).

## Questions

#### Why does a huge folder still take a moment to open?

Reading 100,000 entries means 100,000
`stat` calls (about 100 ms on a fast disk, more on a network share), and the app sorts them; the
desktop app's page gets only the rows around the cursor, so a million files open in about a
second. After 150 ms the status line says *Working on <folder>…* so you know it is coming.

#### Why does holding Down stay smooth in a folder of 100,000 files?

Only the rows on screen
exist in the page; a cursor move changes two of them and scrolls. The preview waits 80 ms
after the last move before it reads anything.

#### Why is the program file so large?

It carries its readers with it, so nothing has to be installed for a preview: about 200
languages for colouring code, readers for PDF, Office files, e-mail, archives and pictures
(JPEG XL, EXR, TIFF …), a search store, and the built-in model's code for search by meaning. The
released programs have no symbol table, which keeps the terminal app about 11 % and the desktop
app about 13 % smaller; the memory they use while running is not affected by any of it.

#### Can I keep working while the terminal app copies?

Yes: the copy runs on a thread, the
status line says which item it is on, and the keys work meanwhile. A second copy waits until
the first is done (the status line says so). **Esc** stops it, and quitting stops it too and
waits for the file it is on, so nothing is left half-copied
([Stopping it](../files/copy.md#stopping-it)).

#### Why does F3 show plain text for a big file?

Both apps read a text of any size by its lines, a screen at a time
([Logs](../previews/logs.md)), and highlight it only up to 16 MB: past that a file is read for
its lines, not its syntax, and shows plain. A log is coloured by its levels instead.

#### Does the file watcher cost anything when nothing changes?

No: it sleeps in the kernel's
notification and wakes at most four times a second while files change.

---
[← Previous: Licences and bills of materials](bills-of-materials.md) · [Next: Systems →](../systems/README.md)
