[← README](../../README.md) · [Docs index](../README.md) · [Panels and keys](README.md)

# What can I do with this? The action menu and hints

**Shift+F10** (or the **Menu** key) opens a short menu of what you can do with the file or folder
under the cursor, or with the marked ones: open, view, edit, copy, move, rename, pack, extract,
delete, properties, git history, Find, and on `..` the panels themselves. Only the actions that fit are listed, each with its key, so
the menu also teaches the keys. The status line helps the same way: it shows one short hint
that fits what is under the cursor, such as *Alt+F5 packs it into an archive · Shift+F6 renames
it*.

<picture><source media="(prefers-reduced-motion: reduce)" srcset="../screenshots/action-menu.png"><img src="../screenshots/action-menu.gif" alt="The desktop app: the cursor on the folder src, Shift+F10 opens What to do with &quot;src&quot; with Open, Features and questions, Settings, Path to command line, Copy, Move, Rename and the rest under their headings; Down runs through the list to the Git group, Git history, History of all branches, Against upstream, Git branches, Git worktrees, Fetch from the remote (Alt+F), Pull (fast-forward only) (Alt+D), Open in your git tool and Git config, each with its key, and on to Panels and tabs; Up steps back one and Esc closes it"></picture>

![The terminal app's action menu on a file, scrolled to its end: What to do with "README.md", with Rename, Delete, Properties, Compare files and the rest under Files, Pack under Archives, Find, Find in files and Ask under Search, then Git: Git history, History of all branches, Against upstream, Git branches, Git worktrees, Who changed each line, History of this function, Fetch from the remote (Alt+F), Pull (fast-forward only) (Alt+D), Open in your git tool (Alt+G) and Git config (Alt+C), and Space view and Compare folders under Panels and tabs, the cursor on the last; the key bar ends in 12 Settings](../screenshots/action-menu-tui.png)

- [Opening the menu](#opening-the-menu)
- [What it lists](#what-it-lists)
- [Hints on the status line](#hints-on-the-status-line)
- [Settings and config.toml](#settings-and-configtoml)
- [In the terminal app](#in-the-terminal-app)
- [Questions](#questions)

## Opening the menu

| How | Desktop app | Terminal app |
|---|---|---|
| **Shift+F10** | Yes | Yes |
| The **Menu** key (beside the right Ctrl) | Yes | Only where the terminal passes the key on (kitty, foot, WezTerm with the kitty keyboard protocol); Shift+F10 works everywhere |
| The **⋯** button at the end of the row under the mouse or the cursor (the corner of a thumbnail) | Yes | – |
| Right-click on a row | Yes, by default (*Right-click* is *Opens the action menu*) | When *Right-click* is set to *Opens the action menu* |
| **Ctrl+right-click** on a row | Yes, when *Right-click* is set to marking | – |
| **F9**, *What can I do with this?* | Yes | Yes |

The menu opens in the middle of the window. Its title says what it is about: *What to do with
"report.pdf"*, *What to do with 3 items*, or *What to do with this folder* when the cursor is on
`..` and nothing is marked.

| Key | In the menu |
|---|---|
| **Up** / **Down** | Move |
| **Enter** | Run the action (a click does too in the desktop app) |
| Letters | Filter by name, as in the [command list](command-list.md) |
| **Esc** | Close without doing anything |

An action runs as if you had pressed its key: *Copy* opens the copy dialog with the other
panel's folder filled in, *Rename* asks for the new name with the old one filled in, *Delete*
asks first (unless you turned that off).

## What it lists

The actions that fit, under the headings of the [command list](command-list.md), in this order:
opening first, then the app (Features and questions, Settings), so Settings is near the top,
then looking, files, archives, search, git and the panels; in each heading the most used first
(*Moving*, *App*, *Viewing*, *Files*, *Archives*, *Search*, *Git*, *Panels*).

| Under the cursor (or marked) | The menu lists |
|---|---|
| Anything, anywhere | Find (**Alt+F7**, **Ctrl+F**), Search inside files (**Shift+F7**), Ask your files (**Ctrl+F7**) under *Search*; [Features and questions](features.md) and [Settings](../customise/settings.md) (**Ctrl+,**, **F12**) under *App* |
| A file | Open, View (**F3**), Edit (**F4**), Path to command line (**Ctrl+Enter**), Folder notes (**Alt+N**, desktop app), Copy (**F5**), Move (**F6**), Rename (**Shift+F6**), Delete (**F8**), New folder (**F7**), Copy to clipboard (**Ctrl+C**, desktop app), Properties (**Alt+Enter**), Colour tag (**Alt+T**, desktop app), Pack into an archive (**Alt+F5**), Make checksums (**Alt+H**), Split file (**Alt+X**), Scan for viruses (**Alt+I**); on a list of checksums Verify checksums; on `name.001` Join parts; on a PDF also Make PDF searchable (**Alt+P**), on a video or a song Convert video or audio, on a picture Convert or edit pictures, on geodata Convert geodata, on an OpenSCAD model Export 3D model, on a KiCad schematic or board Export from KiCad, on an e-book Convert e-book, on a recording or video [Transcribe speech](../search/transcripts.md), on an AsciiDoc document Build PDF of AsciiDoc, on a draw.io diagram Export draw.io diagram, Space view (**Alt+U**, on the panel's folder) |
| A folder | Open, Path to command line, Folder notes, Copy, Move, Rename, Delete, New folder, Copy to clipboard, Properties, Colour tag, Pack into an archive, Make checksums, Find duplicates (**Ctrl+D**, desktop app), Space view (**Alt+U**) |
| An archive (zip, tar, 7z …) | What a file has, and Extract archive (**Ctrl+E**); Open goes into it like a folder |
| Several marked | Copy, Move, Delete, New folder, Copy to clipboard, Batch rename (**Ctrl+M**, desktop app), Colour tag, Pack into an archive, Make checksums, Scan for viruses; Extract archive when an archive is among them; Make PDF searchable when a PDF is among them; Convert video or audio and Convert or edit pictures when a video, a song or a picture is; Convert geodata when geodata is; Export 3D model when a model is; Export from KiCad when a schematic or board is; Convert e-book when an e-book is; Build PDF of AsciiDoc and Export draw.io diagram when such files are among them; Find duplicates when a folder is among them |
| `..`, nothing marked | New folder, Folder notes, Find duplicates (in this folder), Space view (**Alt+U**, this folder), the git and ZFS entries for this folder, and under *Panels*: Other panel here (**Alt+O**), Swap panels (**Ctrl+U**), Panels on/off (**Ctrl+O**), New tab (**Ctrl+T**), and once the panel has two tabs or more Close tab, Next tab, Previous tab, Move tab left, Move tab right and Move tab to the other panel ([Tabs](tabs-and-panes.md)); under *App* also [Show keys as they arrive](../customise/keys.md#which-keys-reach-coxswain) |
| In a git repository | Also Git history (**Ctrl+G**) History of all branches (**Alt+A**) and Against upstream (**Alt+Y**) for the one entry or the folder, Git branches (**Alt+B**), Git worktrees (**Alt+W**), Git config (**Alt+C**) and Open in your git tool (**Alt+G**) |
| In a git history | History of all branches (**Alt+A**): every branch's commits, or this branch's again; Against upstream (**Alt+Y**): the commits not pushed and not merged, or this branch's again |
| In the list of branches | Open, Switch to branch (**Alt+S**), New branch here |
| On ZFS | Also ZFS snapshots (**Alt+Z**) for the folder; inside a snapshot, back to the list |
| On FreeBSD, a file | Also Files of this package |
| Inside an archive | Open, View (a file), Copy, Move, Rename, Delete, New folder: the changes write the archive anew |
| A disk image, CHM or CBR, while *Open disk images, CHM and CBR like folders* is off | Also *Open disk images, CHM and CBR like folders*, which turns it on ([Disk images](../files/disk-images.md)) |
| Inside a disk image, CHM, CBR, mailbox or container image | Open, View (a file), Copy: it is read-only |
| In a git history, a ZFS snapshot or a package's list | Only what reads: Open, View, Copy; nothing that changes. In a git history Open is offered on a commit or a folder, not on a file (**F3** views it) |

Actions that work on one entry (Open, View, Edit, Rename, Properties) are offered when one
entry is the subject: the one under the cursor with nothing marked, or the one marked entry
when the cursor is on it. With several marked, the menu offers what works on all of them.

A few entries need a look at the file itself: a disk image named `.img` or `.vhd`, a chess
opening book, a Palm e-book (`.pdb`), an OCI layout's `index.json`, a blob in a model store. On a
network share that has stopped answering the menu does not wait for that: when nothing comes for
a second it opens with what the name tells, at once the next time, and it has every entry again
when the share is back. A disk asleep that needs longer than that to start is the same: open the
menu once more when it runs. Many marked files are all looked at, as long as answers keep coming.

The keys shown are the ones in force: rebind *Rename* in `[keys]` and the menu shows your key.

## Hints on the status line

While the command line is empty, the status line shows one short hint that fits what is under
the cursor, in a dim colour. The first ones teach the menu itself; then they teach keys.
Before the hint, on an entry where **Enter** does more than open a folder or hand a file to its
program, the line says what it does, for as long as the cursor is there: *Enter: Open archive*,
*Enter: Open games*, *Enter: Open container image* … ([What Enter and F3 do](../commands/opening-files.md#what-enter-and-f3-do)).

![The terminal app with the cursor on README.md: the command line reads /home/demo/projects/rocket> and, dimmed after it, Shift+F10 / Menu: what you can do with this](../screenshots/action-menu-hint-tui.png)

| Under the cursor | Hint |
|---|---|
| The `index.json` of an OCI image layout | *An OCI image layout: Enter on index.json opens the image like a folder, read-only* ([Container images](../files/container-images.md)) |
| A local model file, or a blob in Ollama's store | *Alt+Enter shows what this model holds and whether it fits this machine* ([Your local models](../files/local-models.md)) |
| A file or folder (not `..`) | *Shift+F10 / Menu: what you can do with this* |
| A folder measured at 1 GB or more, or a drive's top folder (not `/tmp`, `/proc` and the like) | *Alt+U shows where the space goes here, every file as a rectangle by its size* ([Space](space.md)) |
| Anywhere | *Alt+F7 / Ctrl+F finds anything on this machine* |
| Anywhere | *F1 → Features: everything Coxswain can do, with questions answered* ([Features and questions](features.md)) |
| Anywhere | *Ctrl+, / F12 opens Settings: theme, keys, language and every other option* ([Settings](../customise/settings.md)) |
| A file or folder | *Alt+letter jumps to a name: type how it starts* ([Quick search](quick-search.md)) |
| `..`, nothing marked | *Ctrl+U swaps the panels · Alt+O shows this folder in the other one · Ctrl+O panels on or off* |
| `..`, nothing marked, once that one is used up | *Ctrl+T opens a tab here · Ctrl+Tab / Alt+PageDown the next tab · Alt+Shift+PageDown moves the tab along* ([Tabs](tabs-and-panes.md)) |
| Several marked | *F5 copies them to the other panel · F6 moves them* |
| Files inside an archive | *Inside an archive: F5 copies files out to the other panel* |
| Files inside a disk image, CHM, CBR, mailbox or container image | *Read-only here: F5 copies files out to the other panel* |
| A disk image while opening them is off | *Shift+F10 / Menu → Open disk images, CHM and CBR like folders looks inside it* ([Disk images](../files/disk-images.md)) |
| An archive | *Ctrl+E extracts it* (the line already starts *Enter: Open archive*, [What Enter and F3 do](../commands/opening-files.md#what-enter-and-f3-do)) |
| A PDF, or PDFs marked | *Alt+P makes a scanned PDF searchable: a copy with its words in it* ([Make PDF searchable](../files/searchable-pdf.md)) |
| A KiCad schematic or board | *Shift+F10 / Menu on a KiCad schematic or board: export it as PDF, SVG, a bill of materials or Gerbers* ([KiCad](../previews/kicad.md#export-from-kicad)) |
| An OpenSCAD model | *Shift+F10 / Menu on an OpenSCAD model: export it as STL or 3MF* ([OpenSCAD models](../previews/openscad.md#export-3d-model)) |
| Geodata (GeoPackage, shapefile, GeoJSON, KML, GPX) | *Shift+F10 / Menu on geodata: convert it to GeoPackage, GeoJSON, a shapefile, KML or GPX* ([Geodata](../previews/geodata.md#convert-geodata)) |
| A video, a song or a picture | *Shift+F10 / Menu on a video, a song or a photo: convert it, cut a clip, make it smaller or turn it* ([Convert video or audio](../files/convert-media.md), [Convert or edit pictures](../files/edit-pictures.md)) |
| A MOBI, Kindle, FictionBook, LIT or Palm book, or books marked | *Shift+F10 / Menu → Convert e-book makes it an EPUB, AZW3 or PDF* ([E-books](../previews/ebooks.md)) |
| One recording or video | *Shift+F10: Transcribe speech makes what is said in it searchable* ([Transcripts of speech](../search/transcripts.md)) |
| An AsciiDoc document | *Shift+F10: Build PDF of AsciiDoc writes a PDF of it next to it* ([Build PDF of AsciiDoc](../files/asciidoc-pdf.md)) |
| A draw.io diagram | *Shift+F10: Export draw.io diagram writes a PNG, SVG or PDF of it next to it* ([Export draw.io diagram](../files/drawio-export.md)) |
| A folder | *Alt+F5 packs it into an archive · Shift+F6 renames it* |
| A file | *F3 views it · F4 edits it · Shift+F6 renames it* |
| A branch in the list of branches | *Alt+S switches to the branch under the cursor* |
| In a git repository | *Alt+B shows the branches · Ctrl+G the history* |
| In a git repository | *Commit or push: Alt+G opens your git tool here* ([Open in your git tool](git.md#open-in-your-git-tool)) |
| In a git, Mercurial or Jujutsu repository | *Alt+F fetches from the remote, Alt+D pulls (fast-forward only)* ([Fetch and pull](fetch-and-pull.md)) |
| In a Subversion or CVS working copy | *Alt+D updates the working copy from the server* ([Fetch and pull](fetch-and-pull.md)) |
| On ZFS | *Alt+Z shows the ZFS snapshots of this folder* |

The rules:

- **One at a time**: the first in the table that fits and is not used up.
- **Three times each**: a hint counts once each time it comes up anew, not each time the
  cursor moves: walking down a column of folders shows *Alt+F5 packs it …* once; it comes up
  anew after another hint, or when the cursor goes to another kind of entry (a file after a
  folder, several marked, into an archive). After three times it is not shown again, and the
  next one that fits takes its place. The counts are kept in
  `state.json` ([Where things are kept](../reference/where-things-are-kept.md)).
- **Never in the way**: no hint while you type a command, during quick search, while a dialog
  is open, or while the status line says something else (*Copied "report.pdf"*).
- **Your keys**: the hint names the keys in force; a hint whose action you unbound is skipped.
- **An action you only run from the menu**: after the third time you run an action from the
  action menu or **F9** without ever pressing its key, the status line names the key and where to
  change it (*Space view has the key Alt+U. Change it in Settings → Keys or under [keys] in
  config.toml; F9 → Show keys as they arrive shows whether it reaches Coxswain*). It comes three
  times at most, never for an action whose key you have used, and never for an action with no
  key. A key that does nothing may never arrive:
  [Which keys reach Coxswain](../customise/keys.md#which-keys-reach-coxswain).

### The hint in Find

Find has one hint of its own, shown in place rather than on the status line: the first three
times Find opens, the empty list says, dimmed under *Type a name …*, *Ctrl+F again searches only
in rocket* (the search key in force and the active panel's folder). It goes once the scope is
*In rocket*, and it counts and resets with the others. See [Find](../search/find-file.md#the-scope-everywhere-or-this-folder).

To see them all again: *Settings → Behaviour → Show the hints again* in the desktop app, or
`coxswain --hints reset` (the terminal app's command line; it resets them for both apps). To
turn them off: *Settings → Behaviour → Show hints*.

### The hint after an undo

One more hint comes with a message rather than by itself: when **Ctrl+Z** says that an older
operation *waits until then*, the status line adds, the first three times, *To get past it: change,
move or rename the file*. It counts and resets with the others and is off when hints are off. See
[Undo](../files/undo.md#what-is-tried-again).

## Settings and config.toml

| Setting (Settings → Behaviour) | `config.toml` | Default | Does |
|---|---|---|---|
| *Right-click* | `right_click = "mark"` or `"menu"` | unset: `"menu"` in the desktop app, `"mark"` in the terminal app | `mark`: a right-click marks the row, as in Norton Commander. `menu`: it puts the cursor on the row and opens the action menu, as in a file explorer. In the desktop app **Ctrl+right-click** does the other one |
| *Show hints* | `hints = true` | `true` | The hint on the status line |
| *Show the hints again* (button, desktop app) | – | – | Every hint shows three times again, and which actions you have run is forgotten ([What is noted](tips.md#what-is-noted)); `coxswain --hints reset` does the same |

| Action | Config name | Default keys |
|---|---|---|
| What can I do with this? | `action_menu` | `Shift+F10`, `Menu` |
| Rename | `rename` | `Shift+F6` |

## In the terminal app

The same menu and the same entries, minus what only the desktop app has (the clipboard, Batch
rename, Colour tag, Folder notes, Find duplicates). *Panels on/off* (**Ctrl+O**) there hides
the panels and shows the terminal with the last output, *Panels hidden · any key brings them
back* under it ([The command line](../commands/command-line.md#the-output-flashed-by-in-the-terminal-app-where-is-it)).
*Settings* shows **F12** there, the key every terminal passes on. It is drawn as a dialog with the headings in bold; letters filter it. The hint sits
on the command line after the prompt, dimmed, and goes as soon as you type. Right-click with
the mouse follows the *Right-click* setting; there is no **⋯** button and no Ctrl+right-click.
On a page of the [full guide](full-guide.md#translate-this-page), **Shift+F10** opens that page's
menu: *Translate into <language>* (*Show the English page* on a translation; with no model for
it, or the app in English, choosing it says why), **Esc** back to the page.

## Questions

#### How do I zip a folder?

Put the cursor on it and press **Shift+F10**, then pick *Pack into an archive* (or press
**Alt+F5** straight away). A dialog asks where to put it, with the other panel's folder and the
folder's name and `.zip` filled in: `~/Backups/photos.zip`. Change the ending to `.7z`,
`.tar.gz` or another to pick the format, then **Enter**. Mark several files first (**Insert**)
to pack them together. See [Pack and extract](../files/pack-and-extract.md).

#### How do I rename a file?

Put the cursor on it and press **Shift+F6** (or **Shift+F10**, then *Rename*). The *Rename*
dialog opens with the name filled in; change it and press **Enter**. The cursor follows the new
name. **F6** renames too: type a name instead of a folder. Many files at once: mark them and
press **Ctrl+M** in the desktop app ([Batch rename](../files/batch-rename.md)).

#### Why does Shift+F10 not open the right-click menu of my desktop?

Coxswain has its own: the right-click menu of a file manager is the action menu here. It lists
Coxswain's actions on the entry, not the desktop's *Open with* list; **Enter** opens a file in
its default program.

#### The Menu key does nothing in the terminal app.

Most terminals send nothing Coxswain can read for that key. Use **Shift+F10**, which every
terminal passes on, or bind another key to `action_menu` in `[keys]`.

#### Can right-click open the menu instead of marking?

In the desktop app it does by default, and **Ctrl+right-click** marks. In the terminal app: *Settings →
Behaviour → Right-click → Opens the action menu*, or `right_click = "menu"` in `config.toml`. Both
apps follow the setting once you have set it.

#### Why is an action I expected missing from the menu?

It does not fit what is under the cursor there. Rename, Edit and Properties need one entry, and
are left out when several are marked; nothing that changes files is listed in a git history, a
ZFS snapshot or a package's list, which are read-only; Extract only shows for archives. Every
action is still in **F9**.

#### How do I get the same folder in both panels, or swap them?

Put the cursor on `..` with nothing marked and press **Shift+F10**: under *Panels* are *Other
panel here* (**Alt+O**), which opens this folder in the other panel, and *Swap panels*
(**Ctrl+U**), which swaps the two panels' folders. *Panels on/off* (**Ctrl+O**) switches the
desktop app between one pane and two, and in the terminal app hides the panels to show the
command output. With two tabs or more, *Move tab to the other panel* is there too. See
[Tabs, back and forward, one pane or two](tabs-and-panes.md).

#### Why did a hint disappear for good?

Each hint shows three times, then makes room for the next. *Settings → Behaviour → Show the
hints again*, or `coxswain --hints reset`, brings them all back.

#### Does the menu work on the marked files or on the one under the cursor?

On the marked ones when there are any, as **F5** and **F8** do; its title says which (*What to
do with 3 items*). With nothing marked, on the one under the cursor.

---
[← Previous: The full guide, built in](full-guide.md) · [Next: Feature tips →](tips.md)
