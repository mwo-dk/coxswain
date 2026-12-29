[← README](../../README.md) · [Docs index](../README.md) · [Panels and keys](README.md)

# Folder sizes

Folders show their size without being asked, in both apps, so you can see at a glance where
the space goes. This page explains where the sizes come from, how fresh they are, how to
measure again, and how to switch it off.

![The details view of ~/projects with every column on (Type, Size, Files, Modified, Created): each folder's size and the number of files in it, and on .. the size and files of the folder above, 16.4 GB in 654 files](../screenshots/gui-folder-sizes.png)
*The desktop app with the Files and Created columns on: `rocket` holds 300 MB in 94 files.*

## Contents

- [How to use it](#how-to-use-it)
- [What you see](#what-you-see)
- [Where the sizes come from](#where-the-sizes-come-from)
- [A folder in the preview pane and in Properties](#a-folder-in-the-preview-pane-and-in-properties)
- [Settings and config.toml](#settings-and-configtoml)
- [In the terminal app](#in-the-terminal-app)
- [Questions](#questions)

## How to use it

1. Open a folder. Coxswain measures the folders in it in the background and fills in their
   sizes as they come: the first ones first, one at a time, so they appear quickly.
2. To measure again now, pick **Folder sizes** in the command list (**F9**, type `folder`).
   It measures afresh, whatever is remembered and whether or not automatic measuring is on:
   - Terminal app: every folder in the active panel.
   - Desktop app: the marked folders, or every folder in the tab when none is marked.
3. To switch automatic sizes off: in the desktop app untick *Measure folder sizes
   automatically* in the columns menu (right-click a column header, or **F9** → *Columns and
   folder sizes*); in the terminal app set `folder_sizes = false`.

**Folder sizes** has no key by default (the natural one, Ctrl+Space, belongs to the system on
a Mac). Give it one: `[keys] folder_sizes = ["Ctrl+Q"]` (`dir_sizes` before 2.0, renamed on the
first start; see [Renamed in 2.0](../reference/configuration.md#renamed-in-20)).

## What you see

| | Terminal app | Desktop app |
|---|---|---|
| Before it is measured | `SUB-DIR` in the Size column | An empty Size cell |
| Measured | The size in the Size column | The size in the Size column; with the *Files* column on, the number of files inside, all levels down |
| While measuring on request | – | Status line: `Measuring 12 folders…` |
| The `..` row (the folder above) | Its size in place of `UP--DIR` when it is already known, else `UP--DIR`; always `UP--DIR` inside an archive and in the bin | Its size when it is already known, else an empty Size cell |
| Marked folders | Counted in `… in 3 marked` once measured | Counted in `3 marked (…)` once measured |

## Where the sizes come from

- **Inside the folders search reads** (your home folder unless you chose others; see
  [Choosing the folders](../search/folders.md)): at once. The
  [search helper](../search/helper.md) already knows every file's size from its last walk, so
  a folder's size is a sum it has at hand. This needs *Words inside files* on (Settings → *Finding files*).
- **Everywhere else:** measured by walking the folder, on two threads at most, so the machine
  stays yours. Leaving the folder stops the walk.

**How fresh they are.** A measured size is believed for five minutes, so going back to a
folder shows its sizes at once. Copying, moving, deleting, pasting, packing or extracting with
Coxswain, and undoing it with **Ctrl+Z**, forgets the sizes of the folders involved and of every
folder they are in, and those shown are measured again when it has ended. In both apps,
a change the file watcher sees in a folder on screen does the same. The helper's
sizes follow its own watcher, and its walk every ten minutes.

**What is counted:** the bytes of every file below the folder, as the file system reports its
length. A file with several names (hard links, as Flatpak, pnpm and Timeshift make them)
counts once. Symbolic links are counted as links, never followed. Folders that cannot be read
are skipped. `/proc`, `/sys`, `/dev` and `/run` are never measured.

**What is left out:** the walk stays on the disk the folder is on, as `du -x` does. A disk
mounted below it (a USB disk under `/media`, a NAS under `/mnt`, a separate `/home` seen from
`/`, the snapshots under `/.snapshots`, a Btrfs subvolume, on a Mac the Data volume's
`/Users` and `/Applications` seen from `/`) counts nothing, and a folder that is itself another
disk shows no size in the listing: go into it, or open [Space](space.md) on it, to measure that
disk. A cloud mount on Linux (rclone, onedriver, gvfs) whose files the search settings do not
read is left out too, and a folder inside one shows no size, as listing it is the network's
work. On Windows a drive mounted in a
folder is a link, and links are never followed.

**The folder above (`..`)** is never walked for its row: it shows a size only when one is
already at hand, either measured in the last five minutes (you were just in it, or picked
**Folder sizes** there) or a sum in the search helper's store (inside the folders search
reads). Otherwise the row stays as it was: `UP--DIR` in the terminal app, an empty Size cell
in the desktop app. Inside an archive and in the bin, `..` leads out of it, and the terminal
app shows `UP--DIR` there always. Walking the folder above would mean walking everything beside the folder
you are in, often the whole disk.

## A folder in the preview pane and in Properties

With the cursor on a folder, the desktop app's [preview pane](../previews/README.md)
(**Space**) shows *Contents* (how many folders and files it holds directly), *Files here*
(the size of those files), *Newest*, its **Total size** (a *Calculate* link when it has not
been measured yet) and its *Git* line. With the cursor on `..`, the *Total size* is the folder
above's, filled in when it is already known; *Calculate* measures it when it is not.

**Properties** (**Alt+Enter**, desktop app) walks the folder afresh and shows its size in
bytes and the number of files in it; see [Properties and permissions](../files/properties.md).

## Settings and config.toml

| Setting | config.toml | Type, default |
|---|---|---|
| *Measure folder sizes automatically* (columns menu, desktop app) | – (session) | on |
| Settings → *Behaviour* → *Measure folder sizes* | `folder_sizes` | bool, `true` |
| *Files (in folders)* column | – (session) | off |
| Folder sizes command | `[keys] folder_sizes` | no key |

`folder_sizes` is where the desktop app starts; after that the columns menu switch is kept in
its session. The terminal app reads `folder_sizes` at every start.

## In the terminal app

The same sizes from the same places, in the Size column in place of `SUB-DIR`. It has no Files
column, and nothing on screen says it is measuring: sizes simply fill in. It does not watch
folders, so a change made outside it is noticed after five minutes, on **Ctrl+R** after
that, or with **Folder sizes** in the **F9** list.

## Questions

#### How do I see which files take the space, not only which folders?

Open [Space](space.md) on the folder: **Alt+U**, *Where the space goes* in the preview pane next
to *Total size*, or **Shift+F10** on the folder. Every file shows as a rectangle by its size.

#### Why is a folder's size not shown?

- It is still being measured: large folders take a while, and they are done one at a time.
- You left the folder: the walk stops, and starts again when you come back.
- Measuring is off: *Measure folder sizes* in Settings → *Behaviour* or `folder_sizes = false`
  (both apps), or the columns menu switch (desktop app).
- It is `/proc`, `/sys`, `/dev` or `/run`, which are never measured.
- It is another disk than the folder it is in (a mount point such as `/mnt/nas` or a USB
  disk), or a cloud mount whose files are not read: the listing never walks a whole other
  disk or a cloud drive. Go into it to see its folders' sizes, or open [Space](space.md) on it.
- Desktop app: the Size column is hidden, or the pane is too narrow for it
  ([Views](views.md#what-you-see)).

#### Why does `..` sometimes show no size?

The `..` row shows the folder above's size only when it costs nothing: measured in the last
five minutes, or summed by the search helper because it lies inside the folders search reads.
Anywhere else, finding it would mean walking every folder beside this one, often a whole
disk, just to fill one row, so Coxswain leaves `UP--DIR` (terminal app) or an empty cell
(desktop app). It becomes known when it is measured as a folder of its own: in the folder
two levels up, or, in the desktop app, with the preview pane's *Calculate* link on `..`
(**Space** with the cursor on it), which fills the row too. For five minutes after that, `..`
shows it at once.

#### Why are sizes in my home folder instant, and slow elsewhere?

The search helper keeps every file's size for the folders it reads (your home folder by
default), so those are sums. Other folders are walked. Add a folder under *Settings → Finding
files → Details → Folders → Folders read* to have its sizes at once too, or to *Names only*, which keeps
its sizes without reading its files.

#### A size is out of date. Why?

A change made outside Coxswain deep inside a folder that is not on screen goes unnoticed for
up to five minutes, the time a measured size is believed. Pick **Folder sizes** in the **F9**
list to measure again now.

#### Why does Coxswain's size differ from `du`?

`du` counts the disk blocks a file takes; Coxswain counts the bytes in it, as a file's own
size column does. Sparse files, compression and many small files make the two differ; `du
--apparent-size -x` counts as Coxswain does. Both count a file with two hard links once, and
neither follows a symbolic link. [Space](space.md) counts the blocks, as `du` does.

#### Does measuring slow my machine?

It uses two threads at most, and stops when you leave the folder. A disk mounted below the
folder is never walked, so a network share under `/mnt` costs nothing from `/`; inside a slow
network share the walk takes long, so switch measuring off while you work there.

#### Can I sort by folder size?

Yes: **Ctrl+F6** (or the *Size* header in the desktop app) sorts folders by their measured
size, largest first, before the files. Folders not measured yet come after the measured ones,
by name, and move to their place as their sizes arrive
([Sorting](sorting.md#do-folders-sort-by-their-size)).

#### My `dir_sizes` key stopped working in 2.0. Why?

The action is called `folder_sizes` since 2.0, the same word as the `folder_sizes` switch. The
first start of 2.0 renames it in `config.toml` and lists it in a notice; an old name typed in
afterwards is left out with a notice that names it. See [Renamed in 2.0](../reference/configuration.md#renamed-in-20).

#### Why do folders inside an archive show 0 B?

A folder inside an archive is not on disk, so the walk finds nothing in it. The archive
file itself shows its real size in the folder that holds it; open it to see its files' sizes
([Archives as folders](../files/archives.md)).

---
[← Previous: Views: details, columns, thumbnails](views.md) · [Next: Space: where the space goes →](space.md)
