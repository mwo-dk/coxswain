[← README](../README.md) · [Docs index](README.md)

# What's new in 3.0

Coxswain 3.0 changes how every preview is made, in both apps: one contract, which the built-in
previews and the board games share (and plugins, once a release has them). Your keys and your `config.toml` are unchanged (but
for a few inside the terminal app's BOM preview, [below](#do-i-need-to-change-my-keys-or-my-configtoml)). The
full list, version by version, is the [changelog](changelog.md).

## Contents

- [Previews you work in, in both apps](#previews-you-work-in-in-both-apps)
- [Every row, every page, every entry](#every-row-every-page-every-entry)
- [Games on the same parts](#games-on-the-same-parts)
- [A preview can propose a change](#a-preview-can-propose-a-change)
- [Sealed web views](#sealed-web-views)
- [For plugin authors](#for-plugin-authors)
- [Nord and one pane in the desktop app](#nord-and-one-pane-in-the-desktop-app)
- [Questions](#questions)

## Previews you work in, in both apps

A preview is made of parts: a table, a tree, a board, pages, steps, a picture, text, buttons. The
terminal app and the desktop app draw the same parts from the same preview, so a file shows the
same in both:

- **Tab** moves between the parts, the arrows move the cursor in one, **Enter** picks;
- a question a preview asks is a small dialog (the terminal app) or menu (the desktop app);
- a preview's buttons are also first in **Shift+F10**, **F9** and **F1** under *This preview*, with
  their keys;
- in the terminal app, **F3** opens the preview full screen, pictures drawn with kitty's or sixel
  pictures where the terminal shows them, in half blocks elsewhere.

Every kind of file moved: text, code, logs and hex; archives, container and disk images, comics;
PDFs; tables; pictures, fonts, tracker music and maps; video, sound and the pictures a program
makes; documents, calendars, contacts, mail, e-books and certificates; BOMs and build provenance;
models. A file no preview reads is shown as its text or its bytes. See
[Previews in blocks](previews/blocks.md).

## Every row, every page, every entry

A preview reads only what is on screen, so size no longer cuts it short:

- a workbook, a CSV file, a database, a dBase table and a Parquet file show every row, sorted with
  **S** and filtered with **/** ([Tables: every row](previews/data.md#tables-every-row));
- an archive is a tree of every entry, a 4 GB zip scrolls at once
  ([Archives in the preview](previews/media.md#archives));
- a binary file's hex dump is the whole file, a log is read a screen at a time with Follow and
  Stop at errors as buttons ([Text and code](previews/text-and-code.md#what-you-see));
- in the terminal app a PDF opens page by page, page 2,000 as quickly as page 1
  ([PDFs in the terminal app](previews/documents.md#pdfs-in-the-terminal-app)).

## Games on the same parts

Chess, draughts, xiangqi, shogi, EPD and FEN positions, opening books, bridge deals and Go open in
the same parts in both apps, played by the rules of bragd, the board-game app Coxswain shares its
game readers with. The keys are as before. New: Go's *Place stones* tries a stone of your own,
checked by the rules ([Go games](previews/go.md#placing-stones)), and draughts of other countries are
played by their own rules ([Draughts](previews/draughts.md#which-draughts)).

## A preview can propose a change

A saved game line, a review or a changed value comes as a proposal: Compare shows the difference,
**F2** saves and **Esc** discards. Save writes only over the very file the preview read, whole or
not at all, and **Ctrl+Z** undoes it. A file inside an archive is never changed. See
[Proposed changes](previews/proposed-edits.md).

## Sealed web views

In the desktop app, rendered documents, Netron's model graphs and draw.io diagrams are drawn in a
sealed web view: it reads only the file shown (and what lies beside a page, such as its pictures),
a range at a time, and can reach nothing else. See
[Sealed web views](previews/safety.md#sealed-web-views).

## For plugin authors

**No release loads plugins yet**, 3.0 included: they are behind the cargo feature `plugins`, for
authors who build Coxswain themselves. In such a build a plugin's preview is made of the same parts
as a built-in one, in both apps, and may propose changes the same way. Plugins are built with
`coxswain-plugin` 3, the Rust SDK, from one `preview.wit`; one built for 2.x must be built again. See
[Plugins](plugins/README.md) and [A first plugin in Rust](plugins/first-plugin-rust.md).

Plugins can also be written in Python, JavaScript and Go, with SDKs made from the same
`preview.wit`. The Python and JavaScript ones are published on PyPI and npm with Coxswain's
releases, the Go one is used from a clone of the repository; each has its page: [Python](plugins/first-plugin-python.md),
[JavaScript](plugins/first-plugin-javascript.md) and [Go](plugins/first-plugin-go.md).

## Nord and one pane in the desktop app

The desktop app's theme is Nord unless you chose one: if you used Coxswain before 3.0 and never
chose one, a notice says so once. A new install starts with one pane; the button at the right of the path bar, or
**Ctrl+O**, shows a second. A theme you chose and a layout you saved are kept, and the terminal app
is unchanged. See
[Why did the desktop app change to Nord?](customise/themes.md#why-did-the-desktop-app-change-to-nord)
and [Tabs, back and forward, one pane or two](panels/tabs-and-panes.md).

## Questions

#### Do I need to change my keys or my config.toml?

No. `config.toml` and the app's keys are as in 2.x, and only the desktop app's defaults changed:
a theme you chose and a layout you saved are kept. Inside the terminal app's BOM and
provenance previews a few keys changed: **f** searches (was **/**), **x** keeps only the new
risks (was **n**), **z** zooms the sunburst out (was Backspace), and **Tab** reaches *Group by*
(was **m**); see [Cryptography bills of materials](previews/bom.md#using-it).

#### Why does my plugin no longer load?

No release loads plugins yet, so a plugin loads only in a build made with `--features plugins`.
There, a plugin built for 2.x is refused: build it again with `coxswain-plugin` 3; see
[A first plugin in Rust](plugins/first-plugin-rust.md).

#### How do I get Cyber back in the desktop app?

Settings → *Looks*, *For*: *Desktop app*, then the Cyber swatch, or **F9**, `theme`, *Theme:
Cyber*.

#### Where do I see what else is new?

Settings → *Overview* in the desktop app; `coxswain --whats-new` (or `--whats-new all`) in the
terminal app; the [changelog](changelog.md).

---
[← Previous: README](../README.md) · [Next: Docs index →](README.md)
