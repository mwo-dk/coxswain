[← README](../../README.md) · [Docs index](../README.md) · [Plugins](README.md)

# Plugins in the apps

> **A preview, in no release yet.** Settings → Plugins exists only in an app built with
> `--features plugins` ([building Coxswain with plugins](install-and-test.md#building-coxswain-with-plugins);
> the desktop app takes the same flag: `cargo build --release -p coxswain-gui --features plugins`).
> No release turns it on yet ([#1206](https://github.com/mwo-dk/coxswain/issues/1206)).

A plugin shows a type of file Coxswain does not read itself, in both apps, as a
[preview in blocks](../previews/blocks.md): in the desktop app's preview pane, and full screen on
**F3** in the terminal app. Find and Ask read the text it gives ([Find and Ask](#find-and-ask)). **Settings → Plugins**, in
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
shows it. It opens a *session* on the file and answers with a view made of the parts every
[preview in blocks](../previews/blocks.md) has: notes, fields, text, a table, a tree, a picture,
pages, steps, a board or grid, buttons and choices. Coxswain draws them in its own theme and
takes the keys; the plugin answers each thing you do (a pick, a step, a button, a sort) with the
next view. Of a large table, text or tree only what is on screen is asked for.

- **Desktop app:** when the cursor stops on the file, the preview pane says *Reading it with its
  plugin…*, then shows the view. Click into the preview, or press **Shift+F3**, to give it the keys; the keys, the clicks,
  the questions and F1's *This preview* are those of
  [Previews in blocks](../previews/blocks.md#desktop-app-and-terminal-app). A plugin that gives a
  web view (`kinds` with `web` in its manifest) shows its own page there instead: from its
  package's `web/` folder, in a sealed web view of its own that reaches no network, no file but the ranges of the
  file it is served, and nothing of Coxswain's ([What a web view can reach](security.md#what-a-web-view-can-reach)). **Esc** always gives the keys back from it. The function keys, the menu key and **Ctrl+Tab** stay the app's: it takes them before the page sees them. A page that keeps taking the keys by itself is closed.
- **Terminal app:** **F3** on the file opens the plugin's session (the status line says *Reading
  with …* meanwhile) and shows its view full screen, with the keys of
  [Previews in blocks](../previews/blocks.md#keys); **Esc** goes back to the panels. While a
  plugin opens a file, **F3** on another such file says *A plugin is still reading a file: wait
  for it.* and starts nothing; when the cursor has moved on (or a dialog is open) by the time it
  is ready, the status line says *… has read …: F3 on it shows it.* instead of opening it. A
  plugin made for the desktop app only (`kinds = ["web"]`) opens nothing: the status line says
  its name and *Desktop app only*.

The plugin's buttons are in the preview, in **Shift+F10** and in F9, each with the plugin's name
first (*Sample reader: Reverse*), so none can pass for one of Coxswain's own commands. A link to a
web address is shown whole, with the plugin's name, and opens in your browser only when you agree.
A plugin whose manifest says `edits = true` may propose a change to the file (a new file beside
it, an added row): Coxswain shows it in Compare and writes nothing until you choose Save
([Proposed changes](../previews/proposed-edits.md)). Settings → Plugins says *May propose changes
to files* for such a plugin.

Everything a plugin returns is checked against [the contract](contract.md#what-coxswain-checks)
and shown as text: control characters and direction overrides are replaced (joiners and the
direction marks Persian and Hebrew need are kept), and nothing it sends is run. When the plugin
says it cannot read the file, or an answer breaks the contract, the preview's status line (or,
when it fails to open, the preview pane or the terminal app's status line) says so with the
plugin's name, and the view stays as it was. When it runs out of fuel or memory, takes longer than
its time (10 seconds to open, 2 for each call after), or stops, the preview stops: *This preview stopped:* and why, with **Open again**
(in the terminal app **Enter**, or from **Shift+F10**). A preview left alone for 5 minutes is
stopped quietly; your next key, click or scroll opens it again where you were. A plugin shows at
most 4 previews at once: a fifth says *A plugin shows at most 4 previews at once: close one
first*.

The plugin gets the file read-only and the companion files its manifest names, which Coxswain
opens for it beside the file (a link is not followed, on Windows a reparse point neither); a file
only in the cloud is never read by a plugin, nor a companion that is only in the cloud (it counts
as missing).

A plugin is compiled once, when it is installed, and its machine code kept in Coxswain's cache
folder, so its first preview starts at once. When that code is gone (the cache emptied, Coxswain
updated), the next file it shows, or the next file Find and Ask read through it, compiles it
again: that file waits (up to 60 seconds with four cores or more) while other plugins go on. See
[Compiled once, and kept](security.md#compiled-once-and-kept). On OpenBSD and NetBSD nothing is
compiled: an interpreter runs the plugin
([On OpenBSD and NetBSD](security.md#on-openbsd-and-netbsd-interpreted)).

![the desktop app (Nord) with the preview pane on table.smp, a sample file whose type is given to the sample plugin: a split of a field, a table of the columns mission, date and crew with two rows, and the buttons Reverse and Add a row](../screenshots/plugin-preview.png)

![the desktop app (Nord) with the preview pane on page.smp: the sample plugin's own web page from its web/ folder (SAMPLE1 web and an Ask the plugin button), in its sealed frame, with the line Shift+F3: the keys to this page and back · Esc: back to the panels under it](../screenshots/plugin-preview-web.png)

![the desktop app (Nord) with the preview pane on loop.smp, a file the sample plugin loops on: the preview pane shows only the plugin's message, the plugin ran out of fuel](../screenshots/plugin-preview-error.png)

![The terminal app full screen on launches.smp through the sample plugin, in Classic blue: a field Rows 3, a table of the columns mission, date and crew with three rows, the first picked, the buttons Reverse and Add a row, and the key line Tab Next block, Enter Pick, F1 This preview, Esc Close](../screenshots/plugin-preview-tui.png)

## Find and Ask

The text a plugin gives for Find and Ask (its `text`, apart from any view) is what Find (words
and meaning) and Ask read of a file the plugin shows, as of any other reader. The search helper
opens a text session with less than a preview gets: 2 seconds, 64 MiB and 1,000,000,000 fuel a
call, at most 256 calls and 8 seconds for a file's whole text, 16 MiB of it at most, and never for
a file larger than *Largest file read* (`text_max_size`). A plugin may have a large file worked
on up to 4 threads, each part in a sealed instance of its own, with the same text as on one
([Text on several threads](contract.md#text-on-several-threads)); stopping the search
helper (a scan cut short) stops every part, and the file is read at a later scan. A companion is handed in only as the file would be read itself: one that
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
| Kind | *WebAssembly, sealed*: it reads only the files it is handed. A *separate program* runs in the system's sandbox: *not trusted: runs in the sandbox* (where the sandbox cannot be set up, in red: *not trusted: does not run*); once you trust it, *trusted: runs without a sandbox*, with your rights. On NetBSD, illumos and Android, which have no sandbox for programs, it does not run, trusted or not, and a red line says so ([The sandbox](programs.md#the-sandbox)). |
| Trust it | For a separate program only: the tick box **Trust it: run it without a sandbox** in the desktop app (ticking it asks first, with **Trust it** and **Cancel**), the row of that name in the terminal app (**Space** or **Enter**; trusting asks first, **Y** confirms, **Esc** does not). Taking the trust back does not ask. Installing it again drops the trust ([Separate programs](programs.md#trusting-a-program)). |
| Views | What it shows: *Blocks Coxswain draws, in both apps*; *Its own web page in the desktop app, blocks in the terminal app*; or *Desktop app only* (a web page only, which the terminal app cannot show). |
| Changes to files | *Never proposes any*, or *May propose changes to files*: it may propose a change, which you see in Compare and save or discard ([Proposed changes](../previews/proposed-edits.md)). |
| Systems | The systems it is made for; a plugin for another system is listed with why it does not run here. |
| Permissions | What it may ask for beyond reading its files; usually none. |
| Reads | Each type of file it reads, with a tick: untick a part to turn it off, and its files are shown as if the plugin were not there. Under each part that is on, **also for text files**, off at first: tick it for a part that reads a text format told by its first bytes (a game record, a log of its own), so files that are text and start with its bytes go to the plugin too. Off, Coxswain shows text itself. |
| Companion files | Files next to the one shown that it may open, such as `*.idx`: Coxswain opens them and hands them in; the plugin never sees a path. |
| Folder | Where it is installed. |

**Remove** asks first and names the folder it deletes: the plugin's own folder under the plugins
folder, with everything in it (the manifest and the entry file of the version installed), and
nothing else. Its choices go with it: the types given to it, and its parts in `[plugins] off`
and `text`, so none of them comes back for another plugin installed later under the same id.
Replacing it with a version of another name, another publisher, or that reads anything else drops
the types and the ticks for text files too, not the parts turned off
([Replacing a plugin](install-and-test.md#replacing-a-plugin)).

## Install from file

Give the plugin's folder, its `plugin.toml`, or its package as one `.zip`
([what is checked in a .zip](install-and-test.md#a-package-as-one-zip)): the field starts with the file
under the cursor in the active pane, so select the folder or the `.zip` in a pane first and
open Settings. A path typed by hand
may start with `~` (your home folder) or be relative to the active pane's folder. **Show what it is**
reads the package, checks its manifest, checks that it is made for this system and loads it in
the sealed host (a plugin that asks for anything outside the contract is refused here), then
shows every field above. When that plugin is installed already, each field the new version says
otherwise has what it was under it, in red (*was: …*). Below them, in red too, stands what to know
first: that it names Coxswain but is not part of it, that your choices for it are dropped, that it
will show files another plugin shows now ([each line](install-and-test.md#installing)). Nothing is
installed until you press **Install** (or **Replace version …**). What is installed is exactly what was shown: the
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
| Remove | **Enter** or **Delete** on the plugin's row, then **Y** (**Esc** keeps it), *Loading…* until it is done | **Remove**, then **Remove** again |
| Its whole manifest | The box at the bottom: the question, its name, id and publisher, the warnings, its kind, views, changes to files and permissions, then the rest; **v** shows the whole of it in the viewer when it is cut | Every line, always |
| Install from file | **Enter** on *Install from file…*, type the path (the cursor's file is there), **Enter** reads it (*Loading…*), the manifest shows in the box at the bottom, **F2** installs it, *Loading…* again until it is done (**Enter** does not, so one press too many installs nothing unread), **Esc** cancels | Type or keep the path, **Show what it is**, then **Install** (or **Cancel**) |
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
# Separate programs trusted to run without a sandbox: Settings writes these.
trusted = [{ id = "my-tool", program = "9f86d0…", manifest = "2c26b4…", web = "e3b0c4…" }]
```

| Key | What it does |
|---|---|
| `types` | Per extension (lower case, no dot): `"id/read"` for a plugin's part, `"coxswain"` for Coxswain's own viewer. A type not named follows *Not chosen* above. |
| `off` | Parts of plugins turned off, as `"id/read"`. |
| `text` | Parts of plugins that also take files that are text, as `"id/read"`: a text format told by its first bytes. |
| `trusted` | Separate programs trusted to run without a sandbox: each its id and the SHA-256 of its entry (`program`), of its `plugin.toml` (`manifest`) and of its `web/` folder (`web`), as Settings wrote them. A copy that no longer matches does not run; installing or removing one takes it off; a `config.toml` with a mistake trusts none ([Separate programs](programs.md#trusting-a-program)). |

## Questions

#### How do I install a plugin?

Select the plugin's folder in a pane, open Settings (**Ctrl+,** or **F12**) and go to **Plugins**.
The folder is in the *Install from file* field already; **Show what it is** (in the terminal app
**Enter**, **Enter**) shows the manifest, and **Install** (in the terminal app **F2**) installs it.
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
*took too long*, or *broke the contract*. A message of the plugin's own or a broken rule fails
only what you just did, and the view stays; fuel, memory or time stops the preview, and **Open
again** starts it anew where you were. The file is not changed.
Tell the plugin's publisher, or turn its part off under its name in Settings → Plugins so
Coxswain shows the file as text again.

#### Do Find and Ask find what a plugin shows?

Yes: the text a plugin gives for Find and Ask is what they read of that file. Installing a
plugin reads only the files of its types that had no text; choosing it for a type reads that type
again. See [Find and Ask](#find-and-ask).

#### Why does the terminal app say "Desktop app only" for a plugin?

Its manifest gives only a web view (`kinds = ["web"]`), its own web page, which only the desktop
app can show. Settings → Plugins says so on its *Views* line, and **F3** on one of its files says
so on the status line and opens nothing. Open the file in the desktop app.

#### Where are a plugin's buttons?

In its preview, and in **Shift+F10** and F9 while the preview has the focus, each with the
plugin's name first. **F1** in the preview lists them with their keys under *This preview*. A key
a plugin suggests is used only when it is free in the preview.

#### My plugin stopped working after an update. Why?

Plugins are built against a contract version. Contract 0.1 is gone: a plugin built for it is
refused (*not a contract this Coxswain speaks (0.2)*) and shows no files. Ask its publisher for a
version built for 0.2, and install it over the old one.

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
