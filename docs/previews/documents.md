[← README](../../README.md) · [Docs index](../README.md) · [The preview pane](README.md)

# Documents: PDF, Word, EPUB, notebooks, mail, calendars

PDFs, Word documents, e-books, Jupyter notebooks, e-mails, AsciiDoc and reStructuredText,
Typst, PostScript and XPS, calendars and address cards are shown as documents, so you can read
one without starting the program it belongs to.

![The desktop app with launch-report.pdf under the cursor in the Documents folder: the preview pane at the right shows the PDF's first page in the webview's PDF viewer, with page number and zoom controls above it](../screenshots/gui-pdf.png)
*A PDF, fitted to the pane's width. The Documents folder beside it holds one of each kind.*

## Contents

- [How to use it](#how-to-use-it)
- [Formats](#formats)
- [Typst](#typst)
- [PostScript and XPS](#postscript-and-xps)
- [What you see](#what-you-see)
- [Settings and config.toml](#settings-and-configtoml)
- [In the terminal app](#in-the-terminal-app)
- [Questions](#questions)

## How to use it

1. Put the cursor on the document and press **Space** or **F3**.
2. Scroll in the pane with the mouse. A PDF has its viewer's own controls: page, zoom, search.
3. For AsciiDoc, calendars and contacts, **Rendered / Source** switches to the text.
4. **Enter** opens the document in its program.

| Key | Desktop app | Terminal app |
|---|---|---|
| **Space** / **F3** | Shows or hides the pane | **F3** opens the document's preview full screen, in [blocks](blocks.md); a PDF its pages ([PDFs in the terminal app](#pdfs-in-the-terminal-app)) |
| **Tab** | Moves through the preview's parts | The same; to the *Source* (or *Bytes*) tab too |
| **↑** **↓** **PgUp** **PgDn** **Home** **End** **Space** | After a click in the document: scroll it; **←** **→** scroll a wide one (a wide table) sideways | Move through the text |
| **Shift+F3** | Gives the document the keys (as a click in it does), and gives them back | – |
| **Esc** | After a click in the document: gives the keys back to the panels (from a web page's own search field too); a second **Esc** hides the pane | Closes the preview |
| **F1** … **F12**, **Menu**, **Ctrl+Tab** | The app's, after a click in the document too: **F5** copies and **F8** deletes the file under the cursor, as from the list | The same |
| **Enter** | Opens the file in its program | The same |

## Formats

| Files | Preview | Done by |
|---|---|---|
| `.pdf` | The PDF, with paging and zoom, fitted to the pane's width; in the terminal app its pages, as pictures and as text | The webview's own PDF viewer; in the terminal app [hayro](https://github.com/LaurenzV/hayro) draws the pages and Coxswain's PDF reader reads their text |
| `.docx` | Headings, paragraphs, lists, tables and embedded pictures | [mammoth](https://github.com/mwilliamson/mammoth.js) |
| `.epub` | The book's title and its first chapter with real text (covers and title pages are skipped), its first megabyte | Read in Rust |
| `.ipynb` | Markdown cells, highlighted code with its `In [n]` number, and outputs: text, errors, tables, PNG and SVG plots | marked, highlight.js |
| `.msg`, `.mbox` | An Outlook message as an `.eml` is: *Subject*, *From*, *To*, *Date*, its text and a table of its attachments; a mailbox lists its messages and opens like a folder of them | Built in: [Old pictures and files](old-formats.md#outlook-messages) |
| `.eml` | *Subject*, *From*, *To*, *Date*, the text of the message (every text part, HTML made plain, and of a plain and an HTML form the one a mail program shows, as the search reads it) and a table of its attachments with their sizes | Read in Rust, with [mail-parser](https://crates.io/crates/mail-parser) for the headers |
| `.adoc`, `.asciidoc` | Headings, lists, tables, admonitions, table of contents; diagram blocks (`[plantuml]`, `[d2]`, `[mermaid]` …) drawn ([Diagrams in the document](../files/asciidoc-pdf.md#diagrams-in-the-document)); **Build PDF** above it ([Build PDF of AsciiDoc](../files/asciidoc-pdf.md)) | [Asciidoctor.js](https://asciidoctor.org/), in secure mode (no file includes) |
| `.rst`, `.rest` | reStructuredText as a page: in the documents' viewer (desktop app), as lines of styled text (terminal app) | pandoc, installed or in a container ([Previews made by tools](tools.md)) |
| `.typ` | The PDF Typst builds ([Typst](#typst)) | `typst`, installed or in its container |
| `.ps`, `.eps` | The PDF Ghostscript makes of it ([PostScript and XPS](#postscript-and-xps)) | Ghostscript (`gs`), installed or in a container |
| `.xps`, `.oxps` | The PDF GhostXPS makes of it | `gxps`, installed (no image has it) |
| `.ics` | A table of the events: *Title*, *Starts*, *Ends*, *Where*, *Note* | Built in |
| `.vcf` | A table of the cards: *Name*, *Organisation* (title, organisation), *E-mail*, *Phone* | Built in |

Other document formats have their own pages: [HTML pages](html.md), [PowerPoint and older
Office files](office.md) (`.doc`, `.odt`, `.rtf` go through LibreOffice), and
[LaTeX](latex.md).

![A YAML tree with its first level open, a SQLite database, a certificate and an e-mail with its subject, sender, recipients, date, its text in the app's font and its attachment](../screenshots/gui-previews-data.png)
*The e-mail preview (right): the header facts, the attachment with its size, then the text.*

## Typst

A `.typ` file is built into a PDF the moment it is shown (Typst takes a fraction of a second),
and shown in the PDF viewer, as a [LaTeX](latex.md) document is. *Render with* above it
chooses the installed **typst** or **podman typst:latest**; the first container run waits for a
click on **Build PDF**, which says *First run pulls ghcr.io/typst/typst:latest (about 29 MB)*.

- **What it sees:** `--root` is the git repository the file is in, else its own folder, so
  `#image("../figures/plot.png")` inside a repository is found. The container sees that folder
  read-only.
- **Packages:** an installed typst fetches a `@preview/…` package it does not have from Typst
  Universe, by its own design ([What does reach the network](safety.md#what-does-reach-the-network)).
  The container has no network, so there such a document stops with typst's *failed to download
  package*; install typst, or build it once with typst so the package is in its cache.
- **A file that is part of another** (`#include "chapter.typ"`) is built by itself: open the
  main file to see the whole document.

| Installed | Container (`[preview.images] typst`) |
|---|---|
| `typst compile --root <root> file.typ <cache>/file.pdf` | `ghcr.io/typst/typst:latest` (Apache-2.0, Typst's own image; about 29 MB to download, 65 MB on disk): `typst compile --root /src …` |

## PostScript and XPS

Since macOS 14 Preview no longer opens PostScript, and Windows dropped its XPS viewer: Coxswain
shows both, as the PDF Ghostscript makes of them, in the PDF viewer. A picture (`.eps`) gets a
page the size of its bounding box (`-dEPSCrop`).

- **Ghostscript always runs with `-dSAFER`.** PostScript is a programming language; without
  `-dSAFER` a file could read or write your files. Then `-dBATCH -dNOPAUSE -sDEVICE=pdfwrite`.
- **Installed first:** `gs` (on Windows `gswin64c`), from your system's package (`pkg install
  ghostscript10`, `sudo apt install ghostscript`, `brew install ghostscript`, `winget install
  --id ArtifexSoftware.GhostScript -e`).
- **Else a container:** the default image is OCRmyPDF's (`docker.io/jbarlow83/ocrmypdf-alpine:latest`,
  about 310 MB to download, 850 MB on disk), which has Ghostscript and also makes PDFs searchable
  ([Make PDF searchable](../files/searchable-pdf.md)): one pull serves both. Ghostscript has no
  image of its own.
- **XPS and OpenXPS** need GhostXPS (`gxps`), Ghostscript's XPS interpreter, installed: no
  package manager Coxswain knows has it, and none of the images does, so the preview says
  *gxps is not installed. No image for gxps: set [preview.images] gxps in the config* with the
  **Settings → Previews** button, which opens *Preview tools*. An image you trust with `gxps` in it
  can be set in `config.toml` (`[preview.images] gxps`).
- **Licence:** Ghostscript and GhostXPS are AGPL-3.0. Coxswain runs them as separate programs
  and ships none of their code, so its own licence is not touched.
- **Search:** with Ghostscript installed, Find reads the text of `.ps` and `.eps` files too
  ([Scans, pictures and older Office files](../search/scans.md)); without it, a PostScript file
  is read as the plain text it is.

## What you see

Word documents, notebooks, AsciiDoc and pandoc's pages are drawn in the desktop app by the
documents' viewer, in a [sealed web view](safety.md#sealed-web-views): no script of the file
runs, nothing is fetched from the web, and a web address you click shows its whole address and
asks *Open this address in your browser?* first.

- **PDF:** the viewer's toolbar above the page, opened at page width, and above it a
  **Make PDF searchable** button with its key. On a PDF with no text on its pages (a scan) the
  line before the button says *No text in this PDF: it looks like a scan. Make it searchable,
  and Find reads its words.* ([Make PDF searchable](../files/searchable-pdf.md)).
- **Typst, PostScript, XPS:** *Render with*, then the PDF. With neither the program nor a
  container: *Install gs, or install podman or docker and pull its image (310 MB).*, the line
  that installs it with **Copy**, and
  **Settings → Previews** ([Installing what is missing](tools.md#installing-what-is-missing)).
- **EPUB:** the book's title, then two tabs: *First chapter* (the first chapter with real text, drawn
  with its headings, lists and links) and *All the text* (every chapter, as search reads it).
- **Notebook:** each code cell with *In [n]* beside it and its output under it.
- **E-mail:** a list of facts, the plain text of the message (the first 200,000 characters),
  and a table of its attachments, name and size.
- **Calendar:** a table, one row per event, *No events* for an empty file; **Contacts:** a
  table, one row per person, *(no name)* where the card has none, *No contacts* for an empty
  file. **Rendered / Source** at the top right switches to the file's text in the desktop app;
  the terminal app has a *Source* tab.
- A Word document or notebook over 25 MB says *Too large to preview*.

## Settings and config.toml

reStructuredText, Typst, PostScript and XPS are [previews made by tools](tools.md):

| config.toml | Default |
|---|---|
| `[preview.images] pandoc` | `"docker.io/pandoc/core:latest"` |
| `[preview.images] typst` | `"ghcr.io/typst/typst:latest"` |
| `[preview.images] ghostscript` | `"docker.io/jbarlow83/ocrmypdf-alpine:latest"` (its entry point is not `gs`; Coxswain runs `--entrypoint gs`) |
| `[preview.images] gxps` | `""`: no image; one you set is run with `--entrypoint gxps` |
| `[preview.tools] typst`, `postscript` (Ghostscript and GhostXPS), `markup` (pandoc) | `[preview] prefer`; `"local"`, `"container"` or `"off"`, also in *Settings → Previews → [Preview tools](tools.md#preview-tools-in-settings)* |

The PDFs for scans have `[preview.images] ocrmypdf` ([Make PDF searchable](../files/searchable-pdf.md#settings-and-configtoml)).

## In the terminal app

### PDFs in the terminal app

**F3** on a PDF opens its pages full screen, drawn in [blocks](blocks.md). The file is read once,
when it opens, and its pages listed; each page is then read or drawn only when it is shown, so
the last page of a 2,000-page PDF comes as quickly as the first.

![The terminal app with launch-report.pdf full screen: the tabs Pictures, Text and Bytes, Page 1 of 1 above the first page drawn in half blocks, and the Go to page button below](../screenshots/tui-pdf.png)

- **Pictures** (the first tab) draws the page, fitted to the screen, in half blocks: two pixels
  a character cell. It shows what the page looks like, not its small print.
- **Text** (the second tab) gives the page's words, as search reads them; **Up**, **Down**,
  **Page Up** and **Page Down** scroll a long page. A page with no text (a scan) says *This page
  has no text (a scanned page has only a picture).*
- **/** in a page's text searches it: type the words and press **Enter**; the lines that hold
  them are marked, **N** goes to the next and **Shift+N** to the one before. The search stays as
  you turn the pages; **/** and **Enter** on an empty line clears it.
- **Bytes** (the third tab) shows the file itself in hex, as the built-in viewer does for any
  file that is no text.
- **Left** and **Right** (or **Page Up** and **Page Down** on the page line) turn the page,
  **Home** and **End** go to the first and the last. *‹ Page 3 of 12 ›* above the page says where
  you are.
- **Go to page** (the button under the pages, **G**, also in **Shift+F10** and **F9**) asks for a
  page number.
- **Tab** moves between the tabs, the page and the button; **Esc** closes the PDF.

A PDF over 256 MB, or one that cannot be read (damaged, or locked with a password), says so and
names the desktop app, which shows it in the system's viewer. *Make PDF searchable* stays in the
action menu on the file ([Make PDF searchable](../files/searchable-pdf.md)).

### Other documents

**F3** opens the document's preview full screen, made of [blocks](blocks.md); **Tab** moves
between its parts and **Esc** closes it. **Enter** in the panel opens the document in its
program.

| File | What **F3** shows |
|---|---|
| `.docx` | Its text, then a *Bytes* tab with the file as hex |
| `.ipynb` | Its cells as text (code and outputs), then a *Source* tab with the JSON |
| `.adoc` | Readable text (headings underlined, lists with bullets, links as their text) with **Build PDF** above it, then a *Source* tab |
| `.eml`, `.msg` | *Subject*, *From*, *To*, *Date*, the text, a table of attachments |
| `.epub` | The title, the *First chapter* and *All the text* tabs |
| `.ics`, `.vcf` | The table of events or cards, then a *Source* tab |
| `.rst` | pandoc's page as lines of styled text (headings, lists, tables, links) |
| `.typ`, `.ps`, `.eps`, `.xps` | The engine to *Render with*, then the PDF's text a page at a time (`‹ Page 1 of 3 ›`, **←** and **→**) |

A link in the text opens, after you are asked, in your browser. The contents are searchable in
both apps: [Documents search reads](../search/documents.md).

## Questions

#### After a click in a document, why do the arrows scroll it and not move the cursor?

The click gave the document the keys, so the arrows, **PgUp**, **PgDn** and **Space** scroll it,
and **Tab** goes from link to link. **Esc** gives the keys back to the panels and leaves the
pane open, also from a field of the page's own, such as a search box in a saved web page; when
the page uses that **Esc** itself (it closes something of its own), the next one gives them back. The
function keys **F1** to **F12**, with or without **Shift**, **Ctrl** or **Alt**, the **Menu** key
and **Ctrl+Tab** stay the app's all the time: **F3** hides the pane, **F5** copies, **F6** moves
and **F8** deletes the file under the cursor in the list, asking first as always, and **F9**
opens the command list, from inside the document too. A held key repeats as it does in the list.

#### Why does a wide table make the page scroll sideways?

A table keeps its columns as wide as their words, as in a browser, rather than squeezing them to a
letter a line. Scroll sideways with **←** and **→** after a click in the document, or with
**Shift** and the mouse wheel.

#### Why does the EPUB show only the first chapter?

The pane is for a quick look. It skips the cover and title pages and shows the first chapter
that has real text, so you see what the book is about. Press **Enter** to read it in your
e-book reader. A chapter longer than a megabyte shows its first megabyte. MOBI, Kindle, FictionBook, LIT and Palm books are shown the same way through
calibre, with their cover too, once calibre is installed or its image pulled ([E-books](ebooks.md)).

#### Why does a PostScript file need Ghostscript?

A browser cannot draw PostScript, and since macOS 14 neither can Preview. Ghostscript turns it
into a PDF, with `-dSAFER` so the file cannot touch yours. Install `gs`, or let its container
(OCRmyPDF's image, about 310 MB) make it after one click.

#### Why does my Typst document fail in the container but build with typst?

It imports a package from Typst Universe (`#import "@preview/…"`). The container has no network,
so it cannot fetch it; an installed typst can, and keeps it in its cache (`~/.cache/typst`).
When a preview made that cache, [Disk use](../reference/disk-use.md#outside-coxswains-folder)
lists it as *Typst*, with its size and Clear.

#### Why is an XPS file not shown?

It needs GhostXPS (`gxps`), which no package manager Coxswain knows has and no container image
of Coxswain's carries. Get it from Ghostscript's site and put it on `PATH`, or set an image with
`gxps` under `[preview.images] gxps`.

#### A Word document or notebook says "Too large to preview".

Files over 25 MB are not rendered as documents: reading them would hold up the pane. Press
**Enter** to open it in its program.

#### Why does my `.docx` look plainer than in Word?

mammoth reads the document's structure (headings, lists, tables, pictures), not its page
layout, fonts and colours. For the exact look, install LibreOffice and open it with **Enter**,
or save a PDF.

#### Why is a `.doc` (not `.docx`) file not shown?

The older `.doc` format needs LibreOffice. Install it, so `soffice` is found, or set an image
for `[preview.images] libreoffice`. See [PowerPoint and Office](office.md).

#### Do plots in a notebook show?

In the desktop app, yes: PNG and SVG outputs are shown, as are HTML outputs such as pandas
tables (cleaned first). Interactive outputs that need JavaScript (widgets, Plotly) do not run.
The terminal app shows a cell's text outputs.

#### Can I open an attachment from the e-mail preview?

No, the preview's table lists attachments with their sizes only. Open the `.eml` with
**Enter** in your mail program to save one.

#### Why does F3 in the terminal app show a PostScript file's text and not its pages?

A terminal draws characters. The preview makes the PDF as the desktop app does and shows its
text a page at a time; **←** and **→** turn the pages. Press **Enter** to open the PDF's
original in its program.

#### Why are a PDF's pages coarse in the terminal app?

A terminal draws characters, not pixels: each cell shows two pixels, one above the other, so a
page of 80 columns is 80 pixels wide. That shows the layout, pictures and headings; for the
words press **Tab** to the **Text** tab, and for the page itself use the desktop app or **Enter**
(your PDF viewer). Terminals that show pictures (kitty, sixel) are not used for pages yet.

#### Why does a PDF page say it has no text?

The page is a picture, as a scan is: there are no words in it, only pixels. The **Pictures** tab
shows it; *Make PDF searchable* in the action menu adds the words
([Make PDF searchable](../files/searchable-pdf.md)).

#### Why does the PDF viewer look different on Windows or macOS?

It is the webview's own viewer: WebKitGTK's on Linux, WebKit's on macOS, WebView2's on Windows.
Each has its own toolbar.

---
[← Previous: Logs: follow, filter, columns](logs.md) · [Next: HTML pages, sandboxed →](html.md)
