[← README](../../README.md) · [Docs index](../README.md) · [Plugins](README.md)

# Plugins in the apps

> **A preview, in no release yet.** Settings → Plugins exists only in an app built with
> `--features plugins` ([building Coxswain with plugins](install-and-test.md#building-coxswain-with-plugins);
> the desktop app takes the same flag: `cargo build --release -p coxswain-gui --features plugins`).
> No release turns it on yet ([#1206](https://github.com/mwo-dk/coxswain/issues/1206)).

A plugin shows a type of file Coxswain does not read itself: in the desktop app's preview pane
and in the terminal app's viewer (**F3**), and Find and Ask read the text it gives
([Find and Ask](#find-and-ask)). **Settings → Plugins**, in
both apps, lists the plugins installed, installs one from its folder after showing what it is,
removes one, and says which plugin shows which type of file. Nothing here leaves the machine:
a plugin is installed only by hand, from a folder on the disk.

## Contents

- [A file shown through a plugin](#a-file-shown-through-a-plugin)
- [Find and Ask](#find-and-ask)
- [Opening Settings → Plugins](#opening-settings--plugins)
- [Installed plugins](#installed-plugins)
- [Install from file](#install-from-file)
- [File types](#file-types)
- [The terminal app and the desktop app](#the-terminal-app-and-the-desktop-app)
- [config.toml](#configtoml)
- [Questions](#questions)

## A file shown through a plugin

When the cursor comes to a file an installed plugin reads (by its extension, its first bytes,
or both, as the plugin's manifest says), Coxswain has no viewer of its own for it and the file is
no text, or when the type is given to that plugin under [File types](#file-types), the plugin
shows it:

- **Desktop app:** the preview pane says *Shown by the plugin* with its name and version, then
  the file's title and its content, drawn by Coxswain: text as text, a table as a table (the
  first 200 rows of the first page, with how many there are in all), a tree indented (its first
  2,000 nodes), a picture as a picture, a board game as a board with the piece names on its
  squares and its first 2,000 moves listed. Long text is cut at 1 MiB, saying how much more there
  is. A picture is a PNG (its header is read first; the web view draws it), drawn up to
  16 megapixels and 8 MiB and not animated; a larger or animated one is named with its size and
  its description instead. An SVG from a plugin is refused for now: the pane says *SVG
  pictures from plugins are not supported yet; send a PNG*, until SVGs can be drawn in a process
  of their own with limits ([#1289](https://github.com/mwo-dk/coxswain/issues/1289)). For a game, click the board, then **←** and **→**
  step through the moves, **Home** and **End** go to the start and the end; the buttons under
  the board and the list of moves do the same.
- **Terminal app:** **F3** reads the file with the plugin (the status line says *Reading with …*
  meanwhile) and opens the result in the viewer, its title saying *through* the plugin's name:
  a table with its columns lined up, a tree indented, a game's fields and then the board before
  the first move and after each move, one under the other (the viewer's **/** finds a move), up
  to 4 MiB of lines in all, then a line saying how much more there is. A picture is named with
  its size and its description: the terminal app does not draw it. While a plugin reads, **F3**
  on another such file says so and starts nothing; when the cursor has moved on (or a dialog is
  open) by the time it is done, the status line says it is ready instead of opening it.

Everything a plugin returns is shown as text: control characters and direction overrides are
replaced (joiners and the direction marks Persian and Hebrew need are kept), and nothing it sends
is run or followed. When the plugin fails (it says it cannot read the file, runs
out of fuel or memory, takes longer than 10 seconds, or breaks the contract), the preview pane
or the status line says so with the plugin's name, and nothing else happens. The plugin gets the
file read-only and the companion files its manifest names, which Coxswain opens for it beside the
file (a link is not followed, on Windows a reparse point neither); a file only in the cloud is
never read by a plugin, nor a companion that is only in the cloud (it counts as missing). In the
desktop app a plugin runs once the cursor rests on a file for a moment, one run at a time.

A plugin is compiled once, when it is installed, and its machine code kept in Coxswain's cache
folder, so its first preview starts at once. When that code is gone (the cache emptied, Coxswain
updated), the next file it shows, or the next file Find and Ask read through it, compiles it
again: that file waits (up to 60 seconds with four cores or more) while other plugins go on. See
[Compiled once, and kept](security.md#compiled-once-and-kept).

![The desktop app's preview pane on table.smp, a sample file whose type is given to the sample plugin: Shown by the plugin Sample reader 0.1.0, the title, and a table of three columns and two rows drawn by Coxswain](../screenshots/plugin-preview.png)

![The desktop app's preview pane on game.smp: Shown by the plugin Sample reader 0.1.0, the game's field White A, a board of two squares with the piece wK, the buttons to step through the moves, the key line, and the move list](../screenshots/plugin-preview-game.png)

![The desktop app's preview pane on loop.smp, a file the sample plugin loops on: one red line, Sample reader: the plugin ran out of fuel](../screenshots/plugin-preview-error.png)

![The terminal app's viewer on launches.smp through the sample plugin: its title says through Sample reader, and the table's columns mission, date and crew are lined up with a rule under them](../screenshots/plugin-preview-tui.png)

## Find and Ask

The text a plugin gives with each preview is what Find (words and meaning) and Ask read of a file
the plugin shows, as of any other reader. The search helper calls the plugin with less than a
preview gets: 2 seconds, 64 MiB and fuel to match, and never for a file larger than *Largest file
read* (`text_max_size`). A companion is handed in only as the file would be read itself: one that
*Left out everywhere* (`text_exclude`) names, or one larger than *Largest file read*, counts as missing, so
`server.key` beside `server.crt` is never read for Find and Ask when `*.key` is left out. A plugin
that runs out of time, fuel or memory, or stops, five times in one scan gets no more files in that
scan (a file it declines, or one that cannot be read, counts only when it took more than a second;
a file it gives text for never counts, however long it took). A plugin whose slow calls (each over
half a second, its files opened) took 30 seconds together in one scan gets no more files either,
nor one that cannot be loaded (it does not compile, its compiled code cannot be made now); a
plugin quick on each file reads them all. Files read after a change between scans count towards
the scan before. The rest stay unread for the next scan, and the search store's list of
errors names the plugin once with why: *failed five times*, *took 30 seconds in this scan*, or
*reads no files until the next scan* followed by why it could not be loaded (its report under
*Disk use*, [Disk use](../reference/disk-use.md)). Each scan reads the plugin choices in
config.toml again, so a type given to a plugin by hand, or in an app that closed with Settings
open, counts from the next scan; while config.toml has a mistake, what plugins read is left as
it is. Compare and
a mail's attachments never run a plugin, nor do files inside archives (as the preview). When
config.toml cannot be read, or the plugins folder, a plugin's folder or its `plugin.toml` cannot
be read, the scan leaves what plugins read as it is, and leaves unread the files a plugin may
take (of its extensions, and for a part told by its first bytes the files Coxswain shows as text
that are not text, or all of them when the part is ticked for text files), until all can be; the list of errors says *plugins' choices could not be read: files
plugins read are left as they are* once a scan.

What a user's machine reads again, and nothing more:

| What changed | Read again |
|---|---|
| A plugin installed, its type not chosen | Only the files of its extensions the store has no text for (Coxswain's text files stay as they are); for a part told by its first bytes, the files without text that Coxswain shows as text (no viewer of its own) |
| A type chosen for a plugin, or *also for text files* ticked | Every file of that extension is read again; only those the plugin takes get their passages made again |
| A choice taken back, a tick taken off, a part turned off, the plugin removed | The files that plugin read: their text and passages go at once, and Coxswain's own reader reads them again |
| A new version whose manifest's `content` went up | The files that plugin read, and what it can take now |
| A new version with the same `content` | Nothing |

A part told by its first bytes and ticked for text files reads a text file when that file changes:
which text files start with its bytes is not known before they are read.

## Opening Settings → Plugins

Open Settings (**Ctrl+,** or **F12**, or *Settings* in the action menu, **Shift+F10**) and choose
**Plugins** in the list of areas on the left, below *Games*. `coxswain-gui --settings=plugins`
and `coxswain --settings=plugins` open it at once. A build without plugins has no such area.

![The desktop app's Settings → Plugins: the sample plugin installed, with its name, id, publisher marked not checked, kind, systems, companion files, its two reads as tick boxes, each with "also for text files" under it, its folder and Remove; below, Install from file and File types](../screenshots/plugins-settings.png)

## Installed plugins

Each installed plugin is shown with what its manifest (`plugin.toml`) says:

| Line | What it means |
|---|---|
| Name and version | As the plugin names itself. |
| Id | Its folder's name under the plugins folder. |
| Publisher | What the plugin says. **Not checked**: anyone can write any name there. |
| Kind | *WebAssembly, sealed*: it reads only the files it is handed. A *separate program* would run with your rights and is marked in red with that warning (not installable yet). |
| Systems | The systems it is made for; a plugin for another system is listed with why it does not run here. |
| Permissions | What it may ask for beyond reading its files; usually none. |
| Reads | Each type of file it reads, with a tick: untick a part to turn it off, and its files are shown as if the plugin were not there. Under each part that is on, **also for text files**, off at first: tick it for a part that reads a text format told by its first bytes (a game record, a log of its own), so files that are text and start with its bytes go to the plugin too. Off, Coxswain shows text itself. |
| Companion files | Files next to the one shown that it may open, such as `*.idx`: Coxswain opens them and hands them in; the plugin never sees a path. |
| Folder | Where it is installed. |

**Remove** asks first and names the folder it deletes: the plugin's own folder under the plugins
folder, with everything in it (the manifest and the entry file of the version installed), and
nothing else. Its choices go with it: the types given to it, and its parts in `[plugins] off`
and `text`, so none of them comes back for another plugin installed later under the same id.

## Install from file

Give the plugin's folder, its `plugin.toml`, or its package as one `.zip`
([what is checked in a .zip](install-and-test.md#a-package-as-one-zip)): the field starts with the file
under the cursor in the active pane, so select the folder or the `.zip` in a pane first and
open Settings. A path typed by hand
may start with `~` (your home folder) or be relative to the active pane's folder. **Show what it is**
reads the package, checks its manifest, checks that it is made for this system and loads it in
the sealed host (a plugin that asks for anything outside the contract is refused here), then
shows every field above. Nothing is installed until you press **Install** (or **Replace version
…**, when that plugin is installed already). What is installed is exactly what was shown: the
package is not read again in between. [Installing and testing a plugin](install-and-test.md#installing)
says what is checked and where it goes.

## File types

Every type of file an installed plugin reads, by extension, and what shows it:

- **Not chosen**: Coxswain's own viewer when it has one for that type (it comes first). Text
  is Coxswain's too: a file Coxswain shows as text (source code, a script, notes) stays with
  Coxswain unless you choose a plugin for its type, or tick *also for text files* under the
  plugin's part; a plugin takes a file of a type Coxswain has no viewer for only when the file
  is no text. The row then says who gets which: *text files: Coxswain; others:* and the plugin,
  or, when another plugin's part is ticked for text, *text files:* that plugin. Else the first
  plugin, by id, that reads it.
- **Coxswain (its viewer)** or **Coxswain (as text)**: Coxswain shows it, whatever plugins read it.
- **A plugin's part**: that plugin shows it, even over Coxswain's own viewer.

When several plugins read a type and none is chosen, the row says so in red: the first by id
shows it until you choose. Each plugin is named with its id in brackets, so a plugin cannot pass
for Coxswain's own choice by its name. A choice of a plugin that is no longer installed, or of a
part turned off, counts as none. A part told only by its first bytes (no extension) has no choice
here: untick it under its plugin to turn it off, or tick *also for text files* there.

## The terminal app and the desktop app

| | Terminal app | Desktop app |
|---|---|---|
| Move | **Up**, **Down**; **Left**, **Right** change the area | Click |
| Turn a part on or off | **Space** or **Enter** on its `[x]` row | Its tick box |
| A part also for text files | **Space** or **Enter** on its *also for text files* row, under the part | Its tick box under the part |
| Remove | **Enter** or **Delete** on the plugin's row, then **Enter** (**Esc** keeps it) | **Remove**, then **Remove** again |
| Its whole manifest | The box at the bottom, the question, kind, permissions and companion files first; **v** shows the whole of it in the viewer when it is cut | Every line, always |
| Install from file | **Enter** on *Install from file…*, type the path (the cursor's file is there), **Enter** reads it (*Loading…*), the manifest shows in the box at the bottom, **Enter** installs, **Esc** cancels | Type or keep the path, **Show what it is**, then **Install** (or **Cancel**) |
| A file type's choice | **Enter** takes the next choice | A list to choose from |

![The terminal app's Settings → Plugins: the sample plugin's row with its two parts ticked, Install from file, each part with "also for text files" under it, File types saying that text files of .smp stay with Coxswain and the others go to the sample, and the manifest a field a line in the box at the bottom](../screenshots/plugins-settings-tui.png)

## config.toml

The choices are kept in `config.toml`, and **Open config.toml** under File types opens it:

```toml
[plugins]
# A type by its extension, and what shows it: a part as "id/read", or "coxswain".
types = { foo = "foo-reader/foo", pdf = "coxswain" }
# Parts turned off.
off = ["foo-reader/bar"]
# Parts that also take files that are text.
text = ["foo-reader/log"]
```

| Key | What it does |
|---|---|
| `types` | Per extension (lower case, no dot): `"id/read"` for a plugin's part, `"coxswain"` for Coxswain's own viewer. A type not named follows *Not chosen* above. |
| `off` | Parts of plugins turned off, as `"id/read"`. |
| `text` | Parts of plugins that also take files that are text, as `"id/read"`: a text format told by its first bytes. |

## Questions

#### How do I install a plugin?

Select the plugin's folder in a pane, open Settings (**Ctrl+,** or **F12**) and go to **Plugins**.
The folder is in the *Install from file* field already; **Show what it is** (in the terminal app
**Enter**, **Enter**) shows the manifest, and **Install** (a third **Enter**) installs it.
`coxswain --plugin install <folder>` does the same on the command line.

#### Why does Coxswain still show a file itself when a plugin reads it?

Coxswain's own viewers come first, its text viewer too: a plugin takes a file only when Coxswain
has no viewer for it and the file is no text. Choose the plugin for that type under **File
types**, and it shows it from then on.

#### Two plugins read the same type. Which one is used?

The first by id, until you choose: **File types** marks that row in red, and its list (in the
terminal app **Enter**) picks the other one.

#### Can a plugin read my other files?

A sealed plugin reads only the file it is handed and the companion files its manifest names,
which Coxswain opens for it. It never sees a path, a folder or the network.
[The security model](security.md) has the whole of it.

#### A plugin's preview says it failed. What now?

The line names the plugin and why: the plugin's own message, *ran out of fuel* or *of memory*,
*took too long*, or *broke the contract*. The file is not changed; Coxswain stopped the call.
Tell the plugin's publisher, or turn its part off under its name in Settings → Plugins so
Coxswain shows the file as text again.

#### Do Find and Ask find what a plugin shows?

Yes: the text a plugin gives with its preview is what Find and Ask read of that file. Installing a
plugin reads only the files of its types that had no text; choosing it for a type reads that type
again. See [Find and Ask](#find-and-ask).

#### Is the publisher checked?

No. The publisher line shows what the plugin says about itself; there is no signature yet. Install
a plugin only from a source you trust.

#### What does Remove delete?

The plugin's own folder under the plugins folder, with everything in it, and nothing else on
the disk. In `config.toml` its choices under `[plugins]` go too (`coxswain --plugin remove`
does the same). A plugin folder deleted by hand leaves its choices in `[plugins]`; a choice of a
plugin that is gone counts as none.

---
[← Previous: Installing and testing a plugin](install-and-test.md) · [Next: Questions, collected →](../faq.md)
