[← README](../../README.md) · [Docs index](../README.md) · [The preview pane](README.md)

# Safety, speed and limits

Previews show other people's files: downloads, attachments, repositories you have just cloned.
So no preview runs a script from a file, writes next to it, or reaches the network on its own.
And the pane stays quick: heavy libraries load only when a file needs them, and large files are
shown in part.

![The desktop app with launch-news.html, a page saved from the web, under the cursor in ~/Downloads: the preview shows it with its own stylesheet beside it and empty boxes where its pictures on the web would be](../screenshots/previews-safety.png)

## Contents

- [How to use it](#how-to-use-it)
- [What a preview never does](#what-a-preview-never-does)
- [Sealed web views](#sealed-web-views)
- [Speed](#speed)
- [Limits](#limits)
- [Settings and config.toml](#settings-and-configtoml)
- [In the terminal app](#in-the-terminal-app)
- [Questions](#questions)

## How to use it

Nothing to do: all of this holds for every preview. To see a file with its scripts, or in full,
open it outside the pane:

| Key | Desktop app | Terminal app |
|---|---|---|
| **Enter** | Opens the file in its program (a browser runs a page's scripts) | The same |
| **F4** | Opens the file in your editor | The same |
| **Space** / **F3** | Shows or hides the pane | **F3** opens the file in the built-in viewer |

## What a preview never does

- **Run a file's scripts.** Every rendered result is HTML cleaned by
  [DOMPurify](https://github.com/cure53/DOMPurify) before it reaches the page: Markdown,
  notebooks, Word documents, slides, EPUB chapters, AsciiDoc, reStructuredText, Graphviz and
  HTML notebook outputs. Mermaid runs with `securityLevel: "strict"`; AsciiDoc in secure mode,
  without includes. HTML files are shown in a frame that allows no scripts at all ([HTML
  pages](html.md)). A page's own scripts run only when you press **Alt+Q** on it, in a sealed
  window of their own with no network ([Run a page's own scripts](html-scripts.md)). A rendered file's own `<style>` sheets are dropped (only a diagram keeps
  its own), and what it draws stays inside the preview: nothing it places "fixed" can cover the
  window.
- **Follow a link to a second file.** A file a preview reads besides the one shown (a file picked
  to compare a BOM with, a plugin's companion file) is opened without following a link and only
  when it is a plain file, so one swapped for a link after it was handed in is not read. Pick the
  file the link points to instead.
- **Serve a file as a web page.** PDFs, pictures, video and fonts reach the page through the
  app's own file protocol. It answers as HTML only for the preview of an `.html`, `.htm` or
  `.xhtml` file, asked for as a page: under a sandbox that runs no script and a policy that
  allows only that page's folder and nothing from the web ([HTML pages](html.md)). Any other
  file that holds a page is served as plain text whatever its name, so a `.pdf` that is really a
  web page shows its text and runs nothing. Only a file that starts the way a PDF does (`%PDF-`) opens in the PDF viewer;
  every other answer carries a sandbox that lets nothing in it run.
- **Let a viewer reach past its own file.** Netron and draw.io's viewer run in a [sealed web
  view](#sealed-web-views), which reads only what that preview serves it and sends nothing
  anywhere.
- **Write next to your files.** Tool results, LaTeX's auxiliary files and LibreOffice's profile
  go to the cache folder. Containers see your folders read-only. The only things that write are
  extracting an archive, when you press **Ctrl+E**, and Make PDF searchable, Convert video or
  audio, Convert or edit pictures, Convert geodata, Export 3D model and Export from KiCad, a new file
  next to the original, when you confirm.
- **Change a database.** SQLite and DuckDB files are opened read-only; counting SQLite rows
  stops after two and a half seconds for the whole database.
- **Let a document run programs.** LaTeX runs without `-shell-escape`, and latexmk without the
  `latexmkrc` a project may carry (it is Perl); only your own `~/.latexmkrc` is read. pandoc
  runs with `--sandbox`, PlantUML may include files from the diagram's folder only (an
  installed `plantuml` is not run in a folder whose name holds a `"`: it says *plantuml is not
  available*, and the container draws it; in a folder whose name holds a `:`
  (`;` on Windows) it draws the diagram but includes nothing), an installed
  `d2` runs with `--bundle=false`, so it fetches none of the icons and pictures a diagram names
  from the web, and containers have no network. LibreOffice converts a document in a profile of
  its own with all macros off (macro security "very high" behind that), no trusted folders, links never updated,
  links from untrusted documents blocked, and no recalculation of a spreadsheet as it loads, so
  a document neither runs its macros nor fetches what it links: a picture, a section or an
  object linked to a web address stays out, and so does a `WEBSERVICE` formula's answer. This
  holds for the search index and for the preview alike; LibreOffice in a container has no
  network at all. ffmpeg reads real media formats only
  (`-protocol_whitelist file`, `-format_whitelist`), so no playlist in a file reaches another
  file; ImageMagick runs under Coxswain's policy (picture formats only, no helper programs);
  GDAL reads with the one driver of the file's kind (`-if`), so a file cannot point it at an
  address or another file, and writes no `.aux.xml` beside it; OpenSCAD has no way to write files
  or run programs from a model. In
  their containers ffmpeg, ImageMagick and GDAL see the one file (GDAL a shapefile's folder,
  as a shapefile is several files), OpenSCAD and KiCad their file's folder. Every container,
  LaTeX's and the other documents' too, runs on a read-only root with no network, no
  capabilities and bounded memory and processes. What a container writes back is taken only
  as a plain file of its own, read from its folder without following links: a link (to your
  `~/.ssh` key, say), a hard link or a FIFO left there is refused, so a program made to
  misbehave cannot hand Coxswain another of your files or make it wait for ever.
- **Run what a repository names.** A folder may be a repository someone else made (a
  download, an unpacked archive), and its `.git/config` can name programs. The git line, the
  diff and [Git history](../panels/git-history.md) run git without any of them: no file system
  monitor, none of the repository's filter drivers (git would run them on every file it looks
  at), no signature checker, no external diff or textconv, and no fetch of missing objects.
  Your own git config (git-lfs, say) still holds.
- **Reach the web.** The webview is held to the app's own pages and your disk by a content
  security policy: a picture at an `https://` address in a Markdown file, notebook or book
  stays an empty box, and no preview can report that it was opened. A web link you click in a
  rendered file opens in your browser.
- **Download a tool by itself.** Pulling a container image, the one big download, waits for a
  click, and the preview says what will be pulled, and how big it is, beforehand. Only
  *Keep images up to date* in *Settings → Previews*, when you turn it on, looks for newer builds
  of the images you already pulled whose registry is in their name and asks (both apps), or pulls them again by itself (the desktop app) ([Keeping images up to date](containers.md#keeping-images-up-to-date)).

### What does reach the network

| What | When |
|---|---|
| Pulling a container image | After your click on the engine or **Pull**; weekly or monthly for the images already pulled when *Keep images up to date* is on: *Weekly* or *Monthly* (desktop app, not on battery), or, with *Check weekly, then ask me* or *Check monthly, then ask me*, only a lookup of the newest build at the registry (both apps), the pull after your **Update** |
| tectonic's package bundle | When tectonic builds a document; tectonic's own design |
| Typst Universe packages (`@preview/…`) | When an installed typst builds a document that imports one it does not have yet; typst's own design ([Typst](documents.md#typst)) |

Nothing else: every library (Mermaid, KaTeX, draw.io's viewer, Netron, Graphviz, …) ships inside
the app, and previews of every kind are blocked from the web.

## Sealed web views

Netron's model graphs ([Neural networks](neural-networks.md)), draw.io's diagrams
([Diagrams](diagrams.md#what-you-see)) and the rendered documents (Markdown, Mermaid, Graphviz,
AsciiDoc, HTML pages, Word, notebooks, slide decks and pandoc's pages:
[Documents](documents.md#what-you-see), [HTML pages](html.md)) are drawn by programs written for
a web page, in the desktop app's web view. Each preview of one runs in a **sealed web view**: a
frame of its own that can read only what that preview serves it and can send nothing anywhere.
The terminal app has no web view; it shows documents as [blocks](blocks.md), and models and
draw.io diagrams as it did before.

| What the frame gets | How |
|---|---|
| Its viewer's own page, scripts and styles | Served by the app from inside itself, at addresses of this one preview only |
| The file previewed | Served read-only at an address of this preview, whole or a range at a time; Netron reads a model up to 512 MB |
| Files beside it (a model's weights, external data; a page's or a Markdown file's pictures, style sheets, video and sound) | Only when the viewer asks, only from inside the file's folder and at most three folders down (eleven for documents), never a hidden file or folder (no `.ssh`, no `.git`), no link out of it, at most 64 (1,024 for documents), each added by the app. A style sheet's `@import` is not followed |
| The diagram (draw.io) | Sent by the app as a message |
| An AsciiDoc document's diagrams drawn by a program (PlantUML, D2 …) | Asked of the preview by message, by their number in the document; the app draws them, never a diagram the frame makes up |
| A web address the user clicked (documents) | Sent to the app, which shows the whole address and asks *Open this address in your browser?* before anything opens |

| What the frame cannot do | Why |
|---|---|
| Fetch, load or send anything on the network, or from another preview's addresses | Its content security policy allows scripts, styles, pictures, fonts and fetches from this preview's addresses alone, and no frames, workers, forms or base address |
| Run text as code | No `eval`. Only the documents' viewer may compile WebAssembly (`'wasm-unsafe-eval'`), for Graphviz; Netron, draw.io and a plugin's view never may |
| Run the document's own scripts | The documents' viewer cleans every document with DOMPurify before it is shown: a page's `<script>` and `onclick=` are removed |
| Reach the app's page, its calls or its files | The frame is sandboxed to scripts alone: it has no origin, so no storage and no access to the page around it. The app's calls are set up in the app's own page only, never in a frame inside it, on WebView2 too (which runs the app's start-up scripts in every frame) |
| Go to another page | The sandbox lets it open no window and move no page but its own, and the app's own policy lets a frame show only the app's files and sealed views, never a web page or the app itself. No frame may go to a page it makes itself (`data:`, `blob:`), which could start without the view's policy, nor to a sealed view that is closed (WebKit asks the app for each page a frame goes to; on WebView2 the app's policy holds) |
| Connect past its policy | A page can ask the engine to open a connection early (`preconnect`), which no engine checks against the policy. The web view's own network goes to a proxy inside the app that answers nothing, so such a connection reaches no server and looks up no name (FreeBSD, the other BSDs, illumos, Linux and Windows; see macOS below) |
| Save a file | No page of the app may start a download, so no link or page in a frame can put a file in your Downloads folder |
| Leave a trace | Nothing is cached, and the addresses stop answering when the preview closes |

**On macOS** WKWebView lets a page's `preconnect` and WebRTC connect past the policy, and Coxswain
puts no proxy in front of it (that needs macOS 14). Netron and draw.io's viewer, Coxswain's own
code that makes no such connection, keep their sealed views there; a plugin's page, in a build with
plugins, gets none on macOS ([Interactive previews](../plugins/interactive.md#two-kinds-of-view-negotiated)).

**On Windows** WebView2 sends WebRTC's STUN requests over UDP, past the proxy that holds the rest
of its traffic; neither the policy's `webrtc 'block'` nor Chromium's switch that keeps WebRTC to
the proxy stopped them. Netron and draw.io's viewer open no WebRTC connection and keep their
sealed views; a plugin's page gets none on Windows either.

The same frame and policy hold on every system's web view: WebKitGTK (Linux and the BSDs),
WKWebView (macOS) and WebView2 (Windows). Each pull request's checks run a probe in a sealed web
view on Linux and Windows that reads what it is served and tries every way out it knows
(a fetch, a picture, a script, a style sheet, a font, a socket, a form, a pop-up, a new page, a
frame inside it, a download, WebRTC, the app's own calls by every channel) to a listener on the
same machine and to the app; the check fails if either hears anything. On Windows the probe
leaves WebRTC out (see above); on macOS the check runs Netron and draw.io only. The listener
hears connections, not name lookups: on Linux and the BSDs WebKitGTK's WebRTC and DNS
prefetching are switched off by the app, so a page cannot make one. On Linux the same check
runs a page with its own scripts in their window ([Run a page's own scripts](html-scripts.md)):
it tries the same ways out, reads of its own file, the files beside it, other views and the
app's files, storage and cookies, and leaving its page, and then a page that loops for ever
runs while the app must keep answering.

## Speed

- The pane waits 80 ms after the cursor stops before it loads, so holding an arrow key stays
  smooth; facts come after 120 ms.
- Tools wait longer: LibreOffice 0.6 s, LaTeX 0.8 s, others 0.15 s.
- The libraries behind the heavier previews (Mermaid, KaTeX, mammoth, the YAML and TOML
  parsers, Graphviz, Asciidoctor, pptx-to-html, draw.io, Netron) load the first time a file
  needs them, so they add nothing to startup.
- Tool results come from the [preview cache](tools.md#the-preview-cache) after the first run.

## Limits

| What | Limit | Then |
|---|---|---|
| Markdown, data files, an HTML file's **Source** | First 512 KB | *Showing the first 512 KB* |
| Commands a formula defines (`\def`, `\newcommand`), in Markdown and notebooks | Their uses bring 10,000 letters and KaTeX commands in one formula, 50,000 in a document; what KaTeX's own commands bring is not counted | [The formula shows as its LaTeX](text-and-code.md#why-does-my-formula-show-in-red-as-its-latex) |
| A formula as written, in Markdown and notebooks | 10,000 characters, 200,000 for all in a document together; an accent counts as ten | The same |
| A Mermaid diagram, in its own file, Markdown, notebooks and AsciiDoc (desktop app) | 50,000 characters (*Too large to preview*); Mermaid's own bounds on edges (5,000), nodes (10,000), layout work and output size (its own message, such as *Edge limit exceeded*); a drawing not done after two minutes is given up on (*Took too long*) | [In place of the diagram](diagrams.md#a-mermaid-diagram-says-too-large-to-preview-why) |
| Text, code, logs, JSON Lines | None: read by their lines, a screen at a time ([Logs](logs.md)) | The first 20,000,000 lines are found; a line is read to 1 MB |
| Highlighting | Files up to 16 MB, a few hundred lines at a time | Larger ones stay plain |
| Hex dump of a binary file | None: 16 bytes a row, read where the screen is | – |
| Git diff | First 512 KB | – |
| Tables (spreadsheets, CSV, databases, dBase, Parquet) | None: every row, read where the screen is ([Data files](data.md#tables-every-row)) | – |
| A Parquet file | 1 GB of memory for a column, whatever the file says of itself. Its footer (the list of its columns and row groups): at most 256 MB, and at most 512 MB of memory for what the Parquet library and the preview make of it, counted before it is read; a schema at most 100 levels deep | The table says what was too much, how deep the fields are nested, or how large the footer is. Two things no writer of today makes are not read either: levels in the old `BIT_PACKED` encoding, and Brotli with its large-window extension |
| Trees (JSON, YAML, TOML) | 500 entries per level | *… n more* |
| Archives | Every entry; only the rows on screen are made, a picked file's first 64 KB shown | A compressed tar over 16 MB (a container image over 256 MB) whose list is not kept waits for *List what is inside* |
| Word, notebooks, PowerPoint quick view | 25 MB | *Too large to preview* |
| Coxswain's own `index.bin`, or a file that starts like it | 1 GB, and only as long as its header says | Shown as an ordinary file, not read whole ([Data files](data.md#coxswains-own-index-and-store)) |
| A file read whole through the app's file protocol | 512 MiB | Refused; video and audio are read in pieces |
| draw.io | 32 MB | Cut off, does not parse |
| A neural network model drawn by Netron, and each file next to it that it reads | 512 MiB | *Netron cannot draw it:* and the reason; the facts still show |
| E-mail text | 200,000 characters | – |
| Certificates (`.pem` `.crt` `.cer` `.der`) and property lists (`.plist`, as read, as built and as the XML shown) | 64 MB; a property list, binary, XML or text, at most 512 levels deep | *Too large to preview* |
| What a tool prints as the preview (PlantUML's and D2's pictures and the other diagram kinds, reStructuredText's page, DuckDB's tables) | 50 MB; 8 MB for a diagram inside an AsciiDoc document | *Too large to preview*, never a cut result |
| Tool runs | `[preview] timeout`, 120 s, for all the steps of one preview together | *Stopped after 120 s (the timeout in [preview])* |
| A tool's own output kept (GDAL's descriptions and the like) | 4 MB | The rest is read and dropped |
| [Geodata](geodata.md) maps | 8 layers, 50,000 features a layer, 400,000 points in all, 64 MB of a layer's shapes | The rest is left out of the map; past 64 MB, *Too many shapes to draw* |
| GPX files read by Coxswain | 64 MB, 400,000 points | *Too many shapes to draw*; past the points, the rest is left out |
| GDAL's facts of a file | 20 s | No facts |

## Settings and config.toml

Only the tool timeout: `[preview] timeout` (10 to 3600 seconds, default 120), *Settings →
Previews → Timeout (seconds)*. The limits above are fixed.

## In the terminal app

No preview pane, so none of this applies there: **F3** shows the file in the built-in viewer, which
shows its text as it is.

## Questions

#### Can opening a folder of downloads in Coxswain harm my machine?

A preview never runs a file's scripts, writes next to files, or starts a program with the file
except the tools on [Previews made by tools](tools.md), which read it and write only to the
cache. A repository among the downloads cannot make git run its programs either. What a file
*is* still matters when you press **Enter**: that opens it in its program (on Windows through
the shell itself, so nothing in its name is read as a command).

#### Can Netron or draw.io send a model or diagram anywhere?

No. Each runs in a [sealed web view](#sealed-web-views): it reads only the file it is shown (and
a model's own weights from its folder), and its policy lets it connect nowhere else. A link in
Netron's side panel does nothing.

#### Why are pictures from the web missing in a Markdown preview?

Because files use web pictures to report that they were opened. The documents' viewer runs in a
[sealed web view](#sealed-web-views), which loads nothing from the web, so an `https://` picture
in a Markdown file, notebook or page is left out. A picture beside the file (`img/plot.png`) is
shown. Press **Enter** to open the
file in a program that fetches it.

#### Can an office document report that it was opened?

Not through Coxswain. A Word, OpenDocument or older Office file can link a picture, a section
or an object to a web address, which LibreOffice could fetch, depending on its settings. When
Coxswain has LibreOffice make a preview or read a file for the search index, its own profile
keeps every link from being fetched or updated, so the pane shows an empty frame where the
linked picture would be. Press **Enter** to open the file in LibreOffice itself, where its own
settings decide about links.

#### Why does the preview only show the start of a big file?

Reading a whole large file would make the pane slow as you move through a folder. Markdown and
data files show their first 512 KB. Press **F4** or
**Enter** for the whole file. Plain text, code, logs and tables are not cut: the preview reads only the
lines and rows on screen, and a hex dump only the bytes on screen.

#### A document or slide deck says "Too large to preview".

Files over 25 MB are not rendered as documents or slide decks. Open it with
**Enter**.

#### Why does a PDF show as text?

Because it is not a PDF inside: its bytes do not start with `%PDF-`, and it may be a web page
under a `.pdf` name, which is a common trick in attachments. The preview shows such a file as
plain text instead of running it as a page. Press **Enter** to open it in its program.

#### Does the preview slow down startup?

No. The pane's libraries are loaded the first time a file needs one, not when the app starts.

#### Does a preview leave anything behind?

Only in the cache folder: tool results and LibreOffice's profile. *Settings → Previews →
Previews made so far → Clear* removes the results.

---
[← Previous: Containers](containers.md) · [Next: Previews in blocks →](blocks.md)
