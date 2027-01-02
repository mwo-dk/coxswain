[← README](../../README.md) · [Docs index](../README.md) · [Panels and keys](README.md)

# Views: details, columns, thumbnails

The desktop app shows a folder in three ways, chosen per tab: **details** with columns,
**Miller columns** that show where you are in the tree, and **thumbnails** that show pictures
as themselves. **Alt+V** goes from one to the next.

![Miller columns: two parent folders, the current folder src and a source file shown in the preview pane](../screenshots/gui-columns.png)
*The columns view: `projects`, `rocket` and `src`, with `main.rs` under the cursor and in the preview pane.*

![Thumbnails of the Pictures folder, with the details view in the right pane and sunset.jpg in the preview pane](../screenshots/gui-thumbnails.png)
*Thumbnails on the left; the right pane stays in details.*

## Contents

- [How to use it](#how-to-use-it)
- [What you see](#what-you-see)
- [The columns menu](#the-columns-menu)
- [Settings and config.toml](#settings-and-configtoml)
- [In the terminal app](#in-the-terminal-app)
- [Questions](#questions)

## How to use it

1. Press **Alt+V**, or click the view button at the far right of the path bar
   (*Details / columns / thumbnails (Alt+V)*). The tab goes details → columns → thumbnails →
   details.
2. Move with the keys of that view:

| View | Keys that differ |
|---|---|
| View | **Left** | **Right** | **Up** / **Down** |
|---|---|---|---|
| Details | A page up (as **PageUp**) | A page down (as **PageDown**) | One row |
| Columns | Out to the parent folder | Into the folder under the cursor | One row in the column |
| Thumbnails | One tile to the left | One tile to the right | One row of tiles |

Help (**F1**) says the same, under the mouse line: *Left and Right in each view: details, a
page up or down · columns, out to the parent folder or into the folder under the cursor ·
thumbnails, one to the left or right (Up and Down move a row).* In details, **Left** and
**Right** are the `page_up` and `page_down` keys of `[keys]`; in columns and thumbnails they
are fixed. Every other key (**Enter**, **Backspace**, **Insert**, **F5**, …) works as in
details.

## What you see

| View | Shows |
|---|---|
| Details | One row per entry: icon, name, colour tag, git glyph, then Type, Size, Modified with its age chip and, in a git repository, Last commit; Files and Created on request ([The columns menu](#the-columns-menu)) |
| Columns | Up to two parent folders, the current folder, and a peek into the folder under the cursor (*Empty folder* when there is nothing in it). The folder you are in is highlighted in its parent's column; folders end in a `›` |
| Thumbnails | A grid of tiles, at least 112 pixels wide: pictures show themselves, videos a frame and HEIC, GIMP and RAW photos their picture (by ffmpeg or ImageMagick, [Media](../previews/media.md#video-and-sound-with-ffmpeg), when one runs without a pull), geodata its map ([Geodata](../previews/geodata.md#the-map)), OpenSCAD models their part ([OpenSCAD models](../previews/openscad.md#the-picture)), KiCad schematics their first sheet and boards a 3D view ([KiCad](../previews/kicad.md#the-preview)), other files and folders their icon; the colour tag is a dot before the name. Inside an archive a picture's tile is made in memory as the archive unpacks it (a small PNG, one picture at a time, up to 64 MB each), with no copy on the disk, for a picture in a zip, a disk image or one that starts its block in a 7z; a picture further into a solid 7z's block or in a tar, a package (`.deb`, `.rpm`, `.cpio`) or a cabinet (reaching it would unpack every file before it, for each tile), a locked one, a larger one and a video show their icon (an old picture, TIFF, PSD …, out of reach this way gets its tile once it has been shown in the preview, from the picture made for that, unless locked) |

In the columns view, a click on an entry in a parent column or in the peek column goes to
that folder with the cursor on the entry.

**The age chip** in the Modified column (and in the preview pane's header) takes the theme's
colours: the accent when the file is new, fading to a dim shade of it over a year (on a log
scale: an hour or less is new, a year or more is old). The letters are black or white, whichever
reads better on the chip. In Nord that is a pale blue fading into the panel; a theme can set its
own two colours ([Colours of the age chips](../customise/own-theme.md#colours-of-the-age-chips)).
Its text is the age: `3m`, `5h`, `2d`, `3w`, `4mo`, `1y`. Hover it for the exact date. To drop
the colour, untick *Colour the age chips* in Settings → *Looks* (`[gui] age_colours = false`):
the age stays as plain text. The terminal app's Modified column shows the date only, so it has
no age colours.

![The desktop app in Nord with two panes in the details view: rocket on the left, Documents on the right, the Modified column of each a row of age chips, 2m and 3h pale blue, fading through 12d and 3mo into the panel's grey at 1y and 2y](../screenshots/gui-details.png)

**Narrow panes drop columns**: below about 620 pixels Type, Files, Last commit and Created go and
Modified shrinks to its age chip; below 340 pixels Size goes too. Widen the pane (drag the
bar between the panes, or **Ctrl+O** for one pane) to bring them back.

## The columns menu

Right-click a column header in the details view (its tooltip: *Right-click for columns and
folder sizes*), or pick **Columns and folder sizes** in the **F9** list. A menu of tick boxes
opens; **Enter** or a click ticks one, and the menu stays open for the next. **Esc** closes it.

| Entry | Shows | Default |
|---|---|---|
| Type | The extension, or *Folder* | On |
| Size | The file's size; a folder's once measured | On |
| Files (in folders) | For folders: how many files are inside, all levels down | Off |
| Modified | The age chip and the date and time | On |
| Last commit | In a git repository: the date and author of the last commit that changed it, *older* beyond the newest 5000 commits; click its header to sort by it ([Last commit per file](git.md#last-commit-per-file)) | On (listed when `[git] last_commit` is on) |
| Created | The date the file was created, where the file system records it | Off |
| Measure folder sizes automatically | Not a column: the switch for [folder sizes](folder-sizes.md) | On |

The name column is always there. The choices apply to every tab.

![The desktop app's Columns and folder sizes menu, opened by a right-click on the column header in ~/projects, with Type, Size, Files (in folders), Modified, Last commit, Created and Measure folder sizes automatically all ticked](../screenshots/panels-columns-menu.png)

## Settings and config.toml

| What | Where | Default |
|---|---|---|
| The view of each tab | The session only | Details |
| The columns | The session only (the columns menu) | Type, Size, Modified, Last commit |
| Last commit at all | `[git] last_commit`, *Settings → Behaviour* | `true` |
| Measure folder sizes automatically | `folder_sizes` (bool) to start with, then the session | `true` |
| Colour the age chips | `[gui] age_colours`, *Settings → Looks* | `true` |
| Keys | `toggle_view` = `Alt+V`; `columns` has no key | – |

## In the terminal app

One view: Name, Size and Modified, as in NC; Modified goes when the panel is narrower than 44
columns. A text grid has no room for Miller columns and cannot draw pictures in every
terminal, so **Alt+V** says *Details/columns/thumbnails is available in the desktop app
(coxswain-gui)*.

## Questions

#### Why does Left jump a page instead of going to the parent folder?

That is the details view: **Left** and **Right** page, as in Norton Commander. In the columns
view (**Alt+V** once) **Left** goes out to the parent folder and **Right** into the folder under
the cursor. **Backspace** goes to the parent folder in every view. F1 lists what Left and Right
do in each view.

#### Why is my photo folder slow in thumbnails?

Thumbnails of pictures are the pictures themselves, decoded at full size by the webview; only
videos and HEIC, GIMP and RAW photos get a small picture, made once by ffmpeg or ImageMagick and
kept in the preview cache, geodata its map, made once by GDAL (a GPX file's by Coxswain), a model its part, made once by
OpenSCAD, and a KiCad file its sheet or 3D view, made once by kicad-cli. A folder of large photos takes a moment, and tiles load as they scroll into
sight. Those small pictures are asked for only once scrolling stops, and only for the tiles on
screen: holding Page Down through a folder of videos starts no ffmpeg for the tiles it passes,
so the ones you stop at come first. Only the rows of tiles on screen are in the page, so a folder of a million files opens
in thumbnails as quickly as in details ([Performance](../reference/performance.md#the-desktop-app)).

#### Why do I not see git glyphs in the columns or thumbnails view?

Only the details view has room for them. The git line in the pane's footer still shows the
repository's state ([Git in the panels](git.md)).

#### Can I turn off the colours of the age chips?

Yes. Open Settings (**Ctrl+,** or **F12**) → *Looks* and untick *Colour the age chips*, or put `age_colours = false` under
`[gui]` in `config.toml`. The Modified column then shows the age (`3m`, `2d`) and the date as
plain text, with no chip. The colours come from the theme, so a theme that sets `age_new` and
`age_old` changes them instead ([Colours of the age chips](../customise/own-theme.md#colours-of-the-age-chips)).

#### Why is the Created column empty?

The file system does not record when files were created: common on older Linux file systems
and network shares.

#### Can each tab have its own view?

Yes. The view belongs to the tab, and **Ctrl+T** opens a new tab in the view of the one you
are in. Each tab's view is kept in the session.

#### Why did Type and Modified's date disappear?

The pane is narrower than about 620 pixels. Widen it, hide the sidebar (**Ctrl+B**) or
switch to one pane (**Ctrl+O**).

#### Can I sort in the columns or thumbnails view?

Yes, with **Ctrl+F3** to **Ctrl+F6**; the order is the tab's, in every view. Only the details
view has headers to click.

#### What does the peek column show for a file?

Nothing: it peeks into folders only. For a file, open the preview pane (**Space**).

---
[← Previous: Tabs, back and forward, one pane or two](tabs-and-panes.md) · [Next: Folder sizes →](folder-sizes.md)
