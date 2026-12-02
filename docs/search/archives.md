[← README](../../README.md) · [Docs index](../README.md) · [Search](README.md)

# Inside archives

Find looks inside your zip, 7z and tar archives. A file in `website.tar.gz` is found by its
name, `main.rs`, and by its words (*In files*), by its meaning (*About this*), and by Ask, just like a
file on disk. A hit is shown as a path through the archive, `…/website.tar.gz/src/main.rs`, and
**Enter** opens the archive's folder in the panel with the cursor on the file. When an archive
changes, by Coxswain or by anything else, what search knows of it changes with it.

![The desktop app's Find at Everywhere with main.rs typed: under Names three hits, main.rs in /home/demo/projects/lander/src, in /home/demo/projects/rocket/src and one inside /home/demo/Downloads/rocket-src.zip/rocket/src, the folder showing the path through the archive, and History with the commits that changed it](../screenshots/gui-search-archives.png)

## Contents

- [How to use it](#how-to-use-it)
- [What you see](#what-you-see)
- [Which archives](#which-archives)
- [When an archive changes](#when-an-archive-changes)
- [Locked archives](#locked-archives)
- [Limits](#limits)
- [Settings and config.toml](#settings-and-configtoml)
- [In the terminal app](#in-the-terminal-app)
- [Questions](#questions)

## How to use it

Nothing to do: *Look inside archives* is on from the start.

1. **Alt+F7** or **Ctrl+F** opens Find, searching *Everywhere*.
2. Type a name, as for any file: `main.rs`, `ext:md report`, `website src/`. Entries inside
   archives are among the *Names*. Words: files inside archives are under *In files* too, with
   their passage under the name.
3. **Ctrl+F** inside Find limits it to the panel's folder and below, archives in it included.
   When the panel is inside an archive, it searches that folder of the archive.
4. **Enter** on a hit goes to it.

| Key | Desktop app | Terminal app | Does |
|---|---|---|---|
| **Alt+F7**, **Ctrl+F** | yes | yes | Open Find; inside it, *Everywhere* ⇄ the panel's folder |
| **Shift+F7** | yes | yes | Open Find at *In files* |
| **Tab** / **Shift+Tab** | yes | yes | The next / previous kind: All → Names → In files → About → Ask |
| **Enter** | yes | yes | The active panel opens the folder inside the archive, cursor on the file |
| **F3** / **F4** | F4 | yes | As for any file inside an archive ([Archives as folders](../files/archives.md)) |

The formats are those Coxswain opens as folders: zip (and jar, apk, whl, nupkg, vsix), 7z, tar,
and tar compressed with gzip, bzip2, xz or zstd (`.tar.gz`, `.tgz`, `.tar.bz2`, `.tar.xz`,
`.tar.zst` …), cpio, Debian and RPM packages and Windows cabinets (`.cpio`, `.cpio.gz` and the
other packed ones, `.deb`, `.rpm`, `.cab`; a `.deb`'s `data.tar.xz` as an archive inside it). Files inside are read with the same readers as files on disk, by their
extension: a PDF in a zip is read as a PDF ([Documents it reads](documents.md)). A plain `.tar`
that is a container image (`docker save`, `podman save`) is searched as the files of its merged
layers, what **Enter** shows in it, never its blobs: one larger than 256 MB only once it has
been opened ([Container images](../files/container-images.md#in-search)). So is an OCI layout
folder, from its `index.json`.

## What you see

- **Names:** a hit inside an archive shows its name, and as its folder the path through the
  archive: `main.rs   /home/demo/projects/website.tar.gz/src`. A folder only named in the paths
  of an archive's files (`src`) is a folder hit like any other. The archive itself is still a
  file hit of its own.
- **Text:** the same name and folder, and under them the passage that matched, your words
  highlighted.
- **Enter:** the active panel goes into the archive at that folder, the cursor on the file. The
  desktop app tints the pane and shows the *archive* badge in the path bar; the terminal app's
  panel title says `[archive]`. **Backspace** or `..` leads back out, as in any archive.
- **Settings → Finding files:** the *Words* line, *Files read: …*, counts the files read
  inside archives.

## Which archives

Search looks inside the archives in the **folders whose text is read**: your home folder unless
you chose others ([Choosing the folders](folders.md)), less the folders left out there: hidden
folders, folders named `node_modules`, `target`, `build` … (`text_exclude`), folders marked
*Names only*, and folders holding a `.nosearch` file.

**Caches and programs' folders are left out too**, even when they are not hidden and even when
you add one to *Folders read*:

| Left out | Where |
|---|---|
| By name, wherever it is | `.cache`, `.cargo`, `.npm`, `.m2`, `.gradle`, `.rustup`, `.pnpm-store`, `node_modules`, `target` |
| Linux | `~/.cache`, `~/.local/share`, `/var/cache` (pacman, apt), `/var/lib` |
| macOS | `~/Library/Caches`, `~/Library/Application Support` |
| Windows | `AppData\Local` (with the temp folder in it), `AppData\Roaming` |

Elsewhere on the machine an archive is found by its own name only.

This keeps the name index small and quick: a whole machine holds thousands of archives that are
nobody's documents, such as a package cache or the jars of an installed program. On one Linux
machine with 10,800 cached packages (46 GB), looking into every archive took the name index's
build from under a second to a minute, and its memory from 0.8 to 2.6 GB.

To have the archives on another disk looked into, add that folder to *Folders read*.

### Everywhere

*Archives everywhere* (`archives_everywhere = true`) looks
inside every archive the name index sees: the whole machine, caches, package stores and
programs' folders included. Their entries are found **by name**; their text is still read only
in the folders read, less caches. Expect a larger name index that takes longer to build: see
[Does looking inside archives make search slower or bigger?](#does-looking-inside-archives-make-search-slower-or-bigger).

## When an archive changes

The name index and the text store both note each archive's size and date. When either
changes, the archive is listed again: entries that are gone leave the index and the store, new
ones come in, and the store reads the text of the members that changed (their size or their
date in the archive), while the rest keep their text and their vectors. An archive written in
the last three seconds (a download under way) waits until it has settled, so it is not unpacked
at every step of the download. It makes no difference who changed it:

- **Coxswain's own changes** (copying into an archive with **F5**, moving in or renaming inside
  with **F6**, taking out with **F8**, a new folder with **F7**): the archive is
  written anew and put in place of the old one, the file watcher sees it, and Find has the
  new names within a second or two, the new text a few seconds later.
- **Anything else** (a build that writes a new `.tar.gz`, a download, a zip tool): the same,
  through the file watcher.
- **Without the watcher** (`watch = false`, or a change it missed): the names at the next
  hourly rebuild of the name index, the text at the next walk of the store, within ten minutes.

An archive that has not changed is not read again: the hourly rebuild takes its entries from
the index it had.

## Locked archives

Search never uses a password, not even one you gave in this run to open an archive, and never
sends one anywhere: what it knows of a locked archive is what anyone can see.

| Archive | Names found | Text read |
|---|---|---|
| A zip with locked files | Yes, all of them: a zip's names are never locked | Only the files that are not locked |
| A 7z with locked contents and open names | Yes | No |
| A 7z with locked names | No: it is found by its own name only | No |

## Limits

| Limit | Value | What happens past it |
|---|---|---|
| Entries of one archive | the first 50,000 | The rest are not found |
| A compressed tar, to be listed | 256 MB | It is found by its own name only, since a compressed tar must be unpacked from its start to be listed; once you have opened it, its kept list is used and its files are found by name too ([Archives as folders](../files/archives.md#limits)) |
| A 7z or compressed tar, to be read for text | 256 MB | Its names are found, its text is not read |
| One file inside | 20 MB (`text_max_size`), except text, code, CSV and logs | Its name is found, its text is not read. Text, code, CSV and logs are read as they are unpacked, whatever their size, as on disk: their first 4 MB of text kept (256 MB with [Long files](long-files.md) set to *Everything*) |
| Copied out of one archive to be read | 128 MB | PDFs, Word files and the other documents after that are found by name only; text, code, CSV and logs are never copied, so this does not hold them back |
| How deep | 64 folders | Deeper entries, and entries named with `..`, are left out |
| A 7z's packed list of contents | 16 MB, unpacked | Search does not look into it; it is found by its own name. As a folder it opens however long its list is, up to 4 million files ([Archives as folders](../files/archives.md#limits)) |
| A 7z split into parts (`.7z.001`) on the disk | | Found by its own name only; it opens as a folder ([Archives as folders](../files/archives.md#limits)) |
| An archive split into parts inside an archive (`2d.7z.001`, `2d.7z.002` … in a zip; `.zip.001` …; `.zip` with `.z01` …) | 256 MB for all its parts when copied | Looked into with all its parts, as any archive inside one is: read in place when they are stored there as they are (any size, its text read up to 256 MB as for any 7z), else copied out together, but not out of a compressed tar or a 7z, where it is found by its own name only; its files are named through the part it opens from (`.7z.001`, `.zip.001`, the `.zip`), the other parts are found by their own names |
| A zip split into parts (`.zip.001`, its parts beside it) | | Looked into as one zip, from its first part; the later parts are found by their own names |
| A zip split into parts (`.zip` with `.z01` …) | | Looked into as a zip, its parts read as one; one needing zip64 is found by its own name only ([Archives as folders](../files/archives.md#limits)) |

- **An archive inside an archive** (a zip, tar or 7z inside another) is looked into too, three
  deep, up to 256 MB each (any size when it is a zip or 7z stored as it is in a zip or tar, read
  in place): its files are found by name and by their text, named through it
  (`bundle.zip/site.tar.gz/notes.txt`), and **Enter** on a hit opens it as any archive inside
  an archive opens. To be read it is copied into Coxswain's cache folder (`coxswain/search-nested/`,
  readable by you alone) and the copy is deleted at once. A deeper one, or a larger one, is found
  by its own name only. Its files count towards the archive's 50,000.
- **Folder sizes and Duplicates** see an archive as the one file it is on disk; its contents are
  never counted twice.
- Text, code, CSV and logs inside are read as they are unpacked, never copied to the disk. Other
  files (PDFs, Word files, workbooks, …) are unpacked one at a time into Coxswain's cache folder,
  readable by you alone, read, and deleted at once: their readers need a file.

## Settings and config.toml

*Settings → Finding files → Details → What is read → Look inside archives* (desktop app); `archives` under `[search]` in
`config.toml`.

| Key | Type | Default | Does |
|---|---|---|---|
| `archives` | bool | `true` | Look inside archives, for names and for text. `false`: archives are found by their own names only, and what the store had read inside them is removed |
| `archives_everywhere` | bool | `false` | Look inside every archive the name index sees, caches too, for their names ([Everywhere](#everywhere)). *Settings → Finding files → Details → What is read → Archives everywhere*, shown while the switch above is on |

```toml
[search]
archives = true
archives_everywhere = true
```

The folders looked into follow `text_roots`, `text_exclude` and `names_only`
([Choosing the folders](folders.md)).

## In the terminal app

The same: the same index and store, kept by the same [helper](helper.md), the same hits and the
same **Enter**. Its Settings have the same switches (**F12** → *Finding files* → *What is
read*), and the helper starts again with them; set by hand in `config.toml`, `archives` and
`archives_everywhere` are taken at the helper's next start.

## Questions

#### Does Find look inside my zip files?

Yes, when the zip is in a folder that is read (your home folder by default, not inside a hidden
folder or a cache): by name (*Names*, everywhere or in one folder), and by their words (*In files*). A
zip elsewhere is found by its own name only; see [Which archives](#which-archives).

#### I added a file to a zip. When can I find it?

Within a second or two by name, and a few seconds later by its text, whether Coxswain or another
program changed the zip; only the new file is read, the other members keep their text. Without
the file watcher, at the next hourly rebuild (names) or within ten minutes (text).

#### Why is a file in my .tar.xz not found?

One of these: the archive is larger than 256 MB (a compressed tar is listed by unpacking it,
so larger ones are found by their own name only, until you have opened one once); the file is past the archive's first 50,000
entries; the archive is not in a folder that is read, or is in a hidden one; it is a container image
larger than 256 MB not opened yet ([Container images](../files/container-images.md#in-search)); or, for its text,
a document (PDF, Word file, …) larger than 20 MB or after the first 128 MB of documents copied
out of the archive. Text, code, CSV and logs are read whatever their size.

#### Does Find look inside a zip inside a zip?

Yes, three archives deep, each up to 256 MB: a file in `bundle.zip/site.tar.gz` is found by its name
and its text as any file in an archive is, its path through both. **Enter** on the hit opens the
inner archive as a folder ([Limits](#limits)). An archive split into parts inside one (a game
collection's `2d.7z.001`, `2d.7z.002` … in a zip) is looked into with all its parts: its files
are named through the part it opens from (`go.zip/2d/2d.7z.001/game.sgf`). A zip already in the search
store is looked into so once it changes; nothing is read again for this.

#### Why are the jars in ~/.m2, or the archives in ~/.cache, not looked into?

They are a program's archives, not yours, and would fill the results and the name index: caches,
package stores, build output and programs' data folders are left out, hidden or not
([Which archives](#which-archives)). Tick *Archives everywhere* in
*Settings → Finding files → Details → What is read* (or `archives_everywhere = true`) to have their
entries found by name.

#### Why does a 7z say its list of contents is too big?

Coxswain reads a 7z's list as it is unpacked, holding only the names and sizes, so a 7z of
900,000 files opens as a folder in about a second and 200 MB of memory. It says its list is too
big only when it must hand the 7z to the library that reads the list whole into memory: its names
are locked with a password, it is packed in a way Coxswain does not read itself, or a whole folder
of it is copied out; then a list over 64 MB unpacked is refused. Search looks only into a 7z whose
list is under 16 MB. Open a larger one with 7-Zip if you trust where it came from.

#### Can search find files in a locked archive?

Their names, when the archive shows its names without a password: every zip does, a 7z with
open names does. Their text, never: search uses no password, even one you gave in this run. See
[Locked archives](#locked-archives).

#### Does looking inside archives make search slower or bigger?

A little, and only for the archives in the folders read. On a test tree of 200,000 files and
260 archives holding 145,000 entries, the name index took 70 ms to build instead of 25 ms (35 ms
when its archives had not changed) and its cache 8.1 MB instead of 4.6 MB; a search took the
same time. On a whole Linux machine with 3.4 million names, a home folder with few archives
made no difference to see.

Caches are where most of a machine's archives are. On a test home laid out as on macOS, with
10,000 files and 20 zips in projects and 400 zips in `Library/Caches` and
`Library/Application Support` (500 entries each), the name index took:

| Archives | Names | Build | Memory |
|---|---|---|---|
| Off | 10,600 | 2 ms | 5 MB |
| Looked into, caches left out (the default since 1.30.0) | 20,600 | 15 ms | 15 MB |
| Everywhere (and the default before 1.30.0, where caches are not hidden) | 221,000 | 90 ms | 52 MB |

#### How do I turn it off?

Untick *Look inside archives* in *Settings → Finding files → Details → What is read*, or set `archives = false`
under `[search]` in `config.toml`. The helper starts again with it; what was read inside archives
is removed from the store at its next walk.

#### Can I open a file that was found inside an archive?

**Enter** goes to it: the panel opens the archive's folder, cursor on the file. From there it is a
file inside an archive like any other: the desktop app's preview pane shows it and **F3** in the
terminal app views it, from a copy of just that file, and **F5** copies it out to change it
([Archives as folders](../files/archives.md)).

---
[← Previous: Git history in search](history.md) · [Next: Choosing the folders →](folders.md)
