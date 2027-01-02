[← README](../../README.md) · [Docs index](../README.md) · [Files](README.md)

# Archives as folders

A zip, tar or 7z archive opens like a folder, in both apps. Inside it the usual keys work:
**F5** copies out, **F6** moves out or renames, **F7** makes a folder, **F8** takes things out,
and **F5** from another panel copies into it. Copies between two archives work too. A cpio, a
Debian or RPM package and a Windows cabinet open like folders too, read-only
([cpio, .deb, .rpm and .cab](#cpio-deb-rpm-and-cab)).

![The desktop app's right pane inside ~/Downloads/website-0.3.0.tar.gz/website, tinted, the archive's name marked in the path bar and the archive badge at its right end; the left pane shows an ordinary folder](../screenshots/files-inside-archive.png)

![The terminal app in Classic blue (NC): the left panel inside the archive, titled /home/demo/Downloads/website-0.3.0.tar.gz [archive], the right panel an ordinary folder](../screenshots/tui-archive.png)

<picture><source media="(prefers-reduced-motion: reduce)" srcset="../screenshots/archive.png"><img src="../screenshots/archive.gif" alt="The desktop app in ~/Downloads with website-0.3.0.tar.gz under the cursor: Enter opens it like a folder with the archive badge in the path bar, Enter goes into website, the cursor moves to index.html and F3 shows it in the preview pane"></picture>

*Into a tar.gz with **Enter**, and a file inside previewed with **F3**.*

## Contents

- [How to use it](#how-to-use-it)
- [Formats](#formats)
- [What you see](#what-you-see)
- [What changes, and how safely](#what-changes-and-how-safely)
- [Why not RAR](#why-not-rar)
- [Limits](#limits)
- [Settings and config.toml](#settings-and-configtoml)
- [In the terminal app](#in-the-terminal-app)
- [Questions](#questions)

## How to use it

1. Put the cursor on an archive and press **Enter** (or double-click it in the desktop app). The
   pane now shows the archive's top folder.
2. Move around inside as in any folder: **Enter** goes into a folder, **Backspace** (or `..`)
   goes up. From the archive's top, **Backspace** leads out to the folder that holds it.
3. Use the file keys:

| Key | Inside an archive | Into an archive (the other panel shows one) |
|---|---|---|
| **F5** | Copies the marked files and folders **out**, to the other panel's folder, or into another archive | **Adds** the files to it |
| **F6** | Moves out: copies out, then takes them out of the archive. With a new name, or a folder in the same archive, it **renames** or moves within the archive | Adds the files, then deletes the originals |
| **F7** | Makes a folder inside the archive | |
| **F8**, **Shift+F8** | **Takes out** of the archive, after a question: there is no trash inside an archive | |
| **Enter** on a file | Games (a PGN, SCID or ChessBase database, SGF …) open in the games window (a PGN family file as it is unpacked, an opening book, positions and a Go file up to 64 MB in memory, the others from a copy); an archive inside opens like a folder; any other file: the status line says it must be copied out first ([What Enter and F3 do](../commands/opening-files.md#what-enter-and-f3-do)) | |
| **Space** | The preview pane shows the file: a copy of it is made when the cursor rests on it | |
| **F3** (terminal app) | Views the file: a text, a log or a long file is read out of the archive into the built-in viewer, a copy of it goes to a `viewer` of your own; a games file (PGN, SGF, PDN, KIF, CSA, PBN, EPD, FEN, a Polyglot book, a DhtmlXQ xiangqi game, a SCID or ChessBase database with the files beside it, a `.cbv`) opens in the games view, as outside the archive | |
| **Ctrl+E** on an archive | [Extracts](pack-and-extract.md) it into a new folder | |
| **Alt+F5** | [Packs](pack-and-extract.md) files on disk into a new archive | |

The keys are the same in both apps. You can also type an archive's path into the target of the
[Copy](copy.md) or [Move](move-and-rename.md) dialog, `~/backup/tools.zip` or
`~/backup/tools.zip/bin`: the files are added there.

A locked (encrypted) zip or 7z asks for its password when it is needed:
[Passwords for encrypted zip and 7z](archive-passwords.md).

## Formats

Everything is read and written by Coxswain itself, in pure Rust: no `zip`, `tar` or `7z`
program is needed.

| Format | Endings | Browse, copy out, extract | Copy in, rename, new folder, take out, pack | Passwords |
|---|---|---|---|---|
| Zip | `.zip`, and zips by another name: `.jar` `.apk` `.whl` `.nupkg` `.vsix` | yes | yes (new files Deflate-compressed) | ZipCrypto and AES to read, AES-256 when packing; a changed ZipCrypto zip is locked anew with AES-256 |
| Tar | `.tar` | yes | yes | none in the format |
| Tar with gzip | `.tar.gz`, `.tgz` | yes | yes | none |
| Tar with bzip2 | `.tar.bz2`, `.tbz2`, `.tbz` | yes | yes | none |
| Tar with xz | `.tar.xz`, `.txz` | yes | yes | none |
| Tar with zstd | `.tar.zst`, `.tzst` | yes | yes | none |
| 7z | `.7z` | yes | yes (LZMA2) | AES to read and when packing; also locked file names |
| 7z split into parts | `.7z.001`, with `.002`, `.003` … beside it | yes: the parts read as one | no: read-only | as a 7z |
| Zip split into parts | `.zip.001`, with `.002`, `.003` … beside it (7-Zip's *Split to volumes*, or `split`) | yes: the parts read as one | no: read-only | as a zip |
| Zip split into parts | `.zip`, with `.z01`, `.z02` … beside it (Info-ZIP's `zip -s`, WinZip) | yes: the parts read as one | no: read-only | as a zip |
| RAR | `.rar` | no | no | ([why](#why-not-rar)) |
| cpio | `.cpio` (newc, odc and the old binary header), `.cpio.gz`, `.cpgz`, `.cpio.bz2`, `.cpio.xz`, `.cpio.zst`, `.cpio.lzma` | yes | no: read-only | none |
| Debian package | `.deb`, `.udeb`: its members, `control.tar.*` and `data.tar.*` | yes | no: read-only | none |
| RPM package | `.rpm`: its files, unpacked from gzip, bzip2, xz, zstd or lzma | yes | no: read-only | none |
| Windows cabinet | `.cab` (stored, MSZIP, LZX or Quantum), a set of them read as one | yes | no: read-only | none |
| A lone `.gz`, `.bz2`, `.xz`, `.zst` | | no: it holds one file, not a folder | no | |
| Comic | `.cbz` (a zip of pictures) | yes; the desktop app's preview shows it page by page | yes | as a zip |
| Mailbox | `.mbox`: one `.eml` file a message | yes | no: read-only | none |
| Container image | a `.tar` from `docker save` or `podman save`, an OCI layout's `index.json`: its layers merged | yes | no: read-only | none ([Container images](container-images.md)) |

A comic and a mailbox open like folders, but search does not look into them as archives: a
mailbox is read as mail ([Old pictures and files](../previews/old-formats.md#mailboxes)). A
container image's `.tar` is searched as the files of its merged layers, never its blobs
([Container images](container-images.md#in-search)).

Endings are recognised in any case (`.ZIP`). A file is taken for an archive by its name only,
with one exception: a plain `.tar` holding a container image (a `manifest.json` or `oci-layout`
at its top) opens as that image, its layers merged, read-only.

## What you see

**Desktop app**

- The pane is **tinted** in the accent colour while it shows the inside of an archive.
- In the path bar, the **archive's name is marked** in the accent colour
  (`Downloads › website-0.3.0.tar.gz › website`), so you see where the archive starts.
- A **badge** at the right end of the path bar says *archive*, or *archive, locked* when
  something in the folder you are in (or below it) needs a password. Its tooltip says: *You are
  inside an archive: F5 copies out of it, F6 moves out, F8 takes out; copies into it are added*.
- **Enter** on a file says on the status line: *website-0.3.0.tar.gz is an archive: F5 copies
  this file out of it*.
- The preview pane for a file inside says *Opening it from website-0.3.0.tar.gz…* for a moment,
  then shows the file as it would any other: a picture, a PDF, code, a spreadsheet. A locked file
  says *This file is locked with a password.* with the link *Enter the password*; once given, the
  preview comes, and the password is kept for the rest of the run. On an archive itself (not opened), the preview shows what is in it as a tree; see
  [Media and archives in the preview](../previews/media.md).
- **F8** asks, in a dialog titled *Delete*: *Take "a.txt" out of tools.zip? The archive is
  written anew without it; there is no trash inside an archive.*

**Terminal app**

- The panel's title adds **`[archive]`** after the path:
  `/home/me/Downloads/website-0.3.0.tar.gz/website [archive]`.
- **Enter** on a file, and **F8**, show the same texts as in the desktop app.

The marking is there so that a copy out of an archive is never taken for a copy between two
folders.

Folders inside an archive have no size in the size column, and dates are the ones stored in the
archive (a zip's, which has no time zone, in yours: the time its maker saw, and the time other
tools show for a zip Coxswain made). A folder made inside an archive (**F7**) is dated when it is made, a folder packed from disk (**Alt+F5**) keeps its own date (a zip's dates start in 1980: an older folder gets 1980-01-01), and a file copied out (**F5**, **Ctrl+E**) keeps its date from the archive. Hidden entries (names starting with a dot) follow **Alt+.** as elsewhere.

## What changes, and how safely

**Reading never changes the archive.** Browsing, copying out and extracting only read it.

**Every change writes the archive anew.** Adding, renaming, moving within, making a folder and
taking out all write a complete new archive next to the old one, in a hidden file ending in
`.coxswain-tmp` (`.tools.zip.4711_9f3a1c2b.coxswain-tmp` for `tools.zip`, the middle part naming
the app's run, so two apps never write the same file). Only when it is complete and written to
the disk does it take the old one's place, with a rename in the same folder. Many marked
entries of one archive (taken out with **F8**, copied or moved in with **F5** or **F6**, moved out)
are done in one such writing, not one for each. A move into an
archive (**F6**) deletes the originals only after that; a move out of one takes the entries out of
the archive only after the files that came out, and their folders, are on the disk. If anything fails on the way, or
you stop it ([Stopping it](copy.md#stopping-it)), the new file is removed and the archive is
exactly as it was, byte for byte. One archive is written at a time, also across the apps and
windows that run: a second change waits for the first. Before it writes, Coxswain notes the
archive's folder in this run's list in its cache folder; if the app or the computer stops in the
middle (a crash, the power), the next start removes the hidden files that run left there, and
only those: never another file ending in `.coxswain-tmp`.

On every system but Windows the new archive has the old one's owner, group, permissions, access
rules (an ACL) and extended attributes (not on illumos), and is yours alone while it is written. What you may not give it, such as a group you
are not in, or what the disk refuses, is left out, and the rights it stood for with it. The
set-user, set-group and sticky bits are not kept. Where access rules are no extended attributes
(ZFS, UFS, macOS, an NFSv4 share) they come right after the rename: the power going just then
leaves the archive whole and yours alone, and you set its permissions again.

The new archive is always dated after the old one: when the clock has not moved on since the
old one was written (Windows dates files by a clock that moves in steps of several
milliseconds), it is dated a millisecond later, or two seconds on a FAT disk, which keeps no
finer time. Each list Coxswain keeps of an archive's contents is told apart by its size and
date, so it is never shown for the archive as it is now.

| Format | How it is written anew |
|---|---|
| Zip | Every entry that stays is copied over as it is, compressed and (if locked) still locked: nothing is unpacked. New files are compressed with Deflate. Quick even for large zips. |
| Tar, plain or compressed | Every entry is read and written into the new file, compressed on its way there: gzip and bzip2 at their default level, xz at level 6, zstd at its fastest level. No unpacked tar is written to the disk first. A compressed tar is unpacked and packed again in full, so it takes as long as packing it would, and its size may differ afterwards. An entry that keeps its name keeps it byte for byte: a name that is not UTF-8 (Latin-1, Shift-JIS), a `./` in front of it (as `tar -cf x.tar .` writes) and its link's target stay as they were, also inside a folder you rename. On Windows a tar with a name that is not UTF-8 cannot be opened at all. |
| 7z | 7z cannot copy entries as they are: every entry is unpacked and packed again (LZMA2) on its way from the old file to the new, keeping its dates and attributes. Nothing is written to the temp folder. A 7z with locked contents needs its password for this ([Passwords](archive-passwords.md)). |

Copying **from one archive into another** goes through a folder of its own in the cache
(`scratch/<run>-<n>`, [Where things are kept](../reference/where-things-are-kept.md)), which is
removed afterwards, or at the next start when the app was ended half way. Many marked files go
into the other archive in one writing of it, so that folder holds all of them at once, and the
cache's disk needs room for them as well; files of one folder come out of the first archive in
one pass through it.

A folder moved into an archive is deleted from the disk only if nothing in it changed while it was
packed: a file added to it meanwhile was never packed, so the folder stays, with *… changed while
it was moved into the archive; it was left on the disk*.

Free space needed: room for the new archive next to the old one. When the disk has less free space than the archive and what goes into it, the pack
dialog, and the copy and move dialogs into an archive, say so before you start (*Space may be
short: 1.2 GB free here, and this may need 3.4 GB, as the archive is written beside the old one
first*), in red in the desktop app and on the line under the field in the terminal app. It is a
warning: you can still go ahead.

The new archive is a new file with the old one's permissions, and hard links to the old one
keep pointing at the old contents. An archive reached through a symbolic link (`~/docs.zip`
leading to `/mnt/nas/docs.zip`) is written anew where the link leads, beside the archive
itself: the link stays a link. Files added to a zip keep their Unix permissions (the
executable bit).

## Why not RAR

RAR archives are not opened. Their format may only be read with RAR's own code, under its own
licence, and there is no free code to write them. Coxswain reads and writes every format it
supports with its own pure-Rust code, the same on every system, so RAR is left out. **Enter** on a
`.rar` opens it in the program your system uses for it. A `.cbr` comic (a RAR) can be opened
through an installed 7-Zip instead, read-only, like a disk image
([Disk images, CHM help files and CBR comics](disk-images.md)).

## Limits

- **A file of 8 GiB or more in a tar** has its size in a PAX record beside its header (Python's
  `tarfile` writes it so, as does `tar --format=pax`). Coxswain reads that size, as `tar` and
  Extract do: the list, the preview, **F5**, search and **Ctrl+E** all see the whole file, and a
  tar written anew (**F8**, **F6**, adding a file) keeps it whole, its size then in the header
  itself (base-256, as GNU tar writes it).
- **A sparse file in a tar** (made with `tar -S` or `--sparse`, in GNU tar's old format or in
  the PAX formats 0.0, 0.1 and 1.0) is read as `tar -x` writes it out: its holes (runs of zeros
  the tar does not store) as zeros, at its real size. The list, the preview, **F5**, search and
  **Ctrl+E** all see that file. **F5** and **Ctrl+E** write it with its holes left as holes, as
  `tar -x` does, so it takes no more room on the disk than its data; a tar written anew (**F8**,
  **F6**, adding a file) keeps it sparse, in GNU tar's old format. Before writing it out, Coxswain
  checks the disk has room for its data, or for its whole size on a disk that keeps no holes
  (FAT, exFAT), and otherwise refuses with *… does not fit here: it needs … on the
  disk, and … is free*, writing nothing, so a small tar that claims a huge file cannot fill a disk.
- **An xz that asks for too much memory:** a `.tar.xz`, a packed cpio or an RPM whose xz blocks
  (or plain lzma header) ask for more than 256 MB of memory to unpack (`xz -9` asks for 64 MB)
  is not read: the status line says *Unpacking this needs more than the 256 MB of memory
  Coxswain gives it: it may be made to fill the memory*. A 7z's blocks may have a dictionary
  of 256 MB at most. Use `xz -d` to unpack one made with a larger dictionary on purpose.
- **A 7z whose list of contents gives a part twice** (each folder's sizes or checksums, the
  files' empty ones, their names or times): 7-Zip writes each once, and a crafted list repeating
  one could take hours to read through, so Coxswain's own reader passes it to the 7z library
  instead, which reads its list whole (64 MB of list at most) and opens it or says on the status
  line why it cannot.
- **A tar whose PAX records do not give a file one plain size** (two sizes, one that is not a
  number), or whose sparse map does not add up (pieces that overlap, are out of order or go past
  the file's end, data that is not what the map says, more than 262,144 pieces), does not open:
  the status line says *This tar cannot be opened safely*, and it is not extracted or changed
  (the entries before the first such one may still show in the preview). Other programs read
  such an entry differently, so what is listed could differ from what comes out. Use `tar` or
  `bsdtar` to look at one.
- **An archive inside an archive** opens like the outer one: **Enter** on `mid.zip` inside
  `outer.zip` shows its files, and so on, eight archives deep. A zip or 7z stored in a zip or a
  plain tar as it is (not packed again, as zips of 7z files usually are) is read in place, from
  the outer file's own bytes: nothing is copied and there is no size limit, so a 3 GB 7z in a zip
  opens at once; a 7z split into parts (`2d.7z.001`, `2d.7z.002`, …) stored so is read in place too, its parts one after another. Any other inner archive is copied once
  into the cache folder (`coxswain/nested/`, readable by you alone) and looked into there, so it
  takes disk space as large as it unpacks to (512 MB at most, counted as it comes out, and 2 GB
  for all the copies kept), never memory; a larger one says to copy it out with **F5**. It is **read-only**: the badge (desktop app) and the panel title (terminal app) say
  *Read-only*, and **F6**, **F7**, **F8**, **Shift+F6** and copies into it say on the status line
  that it is an archive inside an archive. Copy it out with **F5** to change it. The copies stay
  while the archive outside them does not change; past eight the oldest goes, and all go when the
  app ends.
- **Text and pictures inside are read as they are unpacked, with no copy on the disk**: the
  desktop app's preview pane shows every line of a text file, and a picture, a PDF, a song, a video or a font up to 64 MB, straight
  from the archive (a player's seeking too, from one unpacking), and **F3** in the
  terminal app shows a file's first 16 MB in the viewer (*Showing the first 16 MB.* on its
  status line when there is more), whatever the file's size.
- **Old pictures, comic pages and thumbnails are made from memory too**: an old picture (TIFF,
  TGA, PCX, Photoshop, JPEG XL …, [Old formats](../previews/old-formats.md)) up to 64 MB is
  decoded from the bytes the archive unpacks, once for the picture and its facts (a TIFF's
  EXIF too), and only its PNG for the preview is kept in the cache, as for one on the disk (a
  locked one's only in this run's own folder, [Archive passwords](archive-passwords.md#is-a-locked-file-copied-to-the-disk-to-be-looked-at)); a
  spoiled picture, or one of more than 64 million pixels, says so under the preview, with no
  copy made, as a copy would show the same; a comic's page is read into memory when it is shown; and in the
  desktop app's thumbnails view ([Views](../panels/views.md)) a picture's tile is a small PNG
  made in memory, one picture at a time, for a picture in a zip, a disk image or one that
  starts its block in a 7z. One further into a solid 7z's block, or in a tar, a package
  (`.deb`, `.rpm`, `.cpio`), a cabinet, a mailbox or a container image, keeps its icon: reaching it unpacks every file before it, again for each tile, and a grid
  of them would hold up the preview. Selected, it shows in the preview as before.
- **Provenance and bills of materials open in their viewers from memory**: a provenance file
  (in-toto, Sigstore, SLSA) or a CycloneDX BOM up to 64 MB is read as it is unpacked, in the
  desktop app's preview pane and with **F3** in the terminal app, as outside the archive; **F3**
  in the viewer shows its source, also from memory. Its subjects are looked for beside it on
  the disk, so inside an archive they show as not found.
- **Logs, JSON Lines and long texts are paged through as they are unpacked**: a log or JSON
  Lines file and any text in the desktop app, and a text over 16 MB in the terminal app, are
  read by their lines (the terminal app's viewer, the desktop app's text preview), nothing
  written to the disk and a few megabytes in memory. Going back to a line far above unpacks
  again from a place kept before it in a tar, else from the file's start ([Logs](../previews/logs.md#logs-inside-an-archive)).
- **Games are read as they are unpacked**: a PGN file (also packed), a draughts, shogi or bridge
  file and a DhtmlXQ game open in the games window with no copy on the disk, and an opening book,
  an EPD or FEN file and a Go file up to 64 MB are unpacked into memory whole and read there
  ([Chess](../previews/chess.md#using-it)).
- **Other files inside are previewed and viewed from a copy**, each for a reason:
  - a program of its own needs a file: an Office file LibreOffice draws (`.doc`, `.odt` …) and
    every file when you set a `viewer` of your own in the terminal app (in the terminal app a
    PDF, song, video or font has no reader of its own: **F3** shows its bytes in hex from
    memory, and **F5** copies it out for a program);
  - drawn by the preview itself, but from a file on the disk: a Word document (`.docx`), a
    Jupyter notebook and a slide deck (`.pptx`), up to 25 MB, as outside the archive (over that
    their viewer refuses them, *Too large to preview*);
  - too large to hold in memory: an old picture, a PDF, song, video or font over 64 MB (the
    preview holds the file whole, a player's seeking included);
  - read by the tables, which jump about in a file on the disk: a workbook (`.xlsx`, `.ods`,
    `.csv` …), a Parquet file, a database, in the desktop app every row as outside
    ([Data files](../previews/data.md#tables-every-row)); in the terminal app **F3** on one
    inside an archive shows its bytes (a CSV file's text), and **F5** copies it out to open as tables;
  - drawn by GDAL, which reads a file: a GeoTIFF of heights or measurements that the picture
    reader cannot draw ([Geodata](../previews/geodata.md));
  - read in pieces from several files: a SCID or ChessBase database and a `.cbv`, and read by
    jumping about in it, an opening book or a Go file over 64 MB (a smaller one is held in
    memory, [Chess](../previews/chess.md));
  - locked, where paging would show lines before the checksum at the end proves the password: a
    locked log, JSON Lines file or long text to page through, and a locked file over 64 MB (a
    locked file the preview or the viewer holds in memory is read from the archive:
    [Passwords](archive-passwords.md#is-a-locked-file-copied-to-the-disk-to-be-looked-at)).

  These are not opened or edited: **Enter** and **F4** say on
  the status line that **F5** copies the file out, since changes to a copy would be lost. The
  copy is made in the cache folder (`coxswain/peek/`, readable by you alone), one at
  a time, and removed when the next is made; copies left by an app that ended go after a day.
  Each copy is in a folder named for the archive (its path, size, date and file identity) and
  the file in it, so two archives that hold a file of the same name, size and date never share
  what is kept of a copy (a ChessBase archive's games, a listing, a preview).
  Files over 256 MB are not copied just to be looked at, counted as they come out, not by the
  size the archive claims: the preview says to copy them out. A game database over it is
  offered to be unpacked beside the archive and opened there, asked first ([Chess
  games](../previews/chess.md#what-happens-with-a-database-too-large-to-open-inside-its-archive)).
- **Names that lead outside** (`../…`, an absolute path, on Windows a drive or a `\`) are not
  listed, so nothing you do in the archive acts outside it. They stay in the archive when it is
  written anew. A tar whose long-name record is over 64 KB is not opened.
- **Batch rename and properties** do not look inside archives. A folder inside shows the
  size of the files in it, as listed; nothing is measured. **Search** does: Find gets the
  files in the archives of your home folder by name and by their text (of a container image,
  the files of its merged layers), and follows their changes
  ([Inside archives](../search/archives.md)). Pack (**Alt+F5**) takes files on
  disk, not entries of another archive.
- **Symbolic links** on disk are left out when added to an archive, since what they point at may
  be anywhere. A move (**F6**) into an archive of a folder that holds one (or a pipe or a
  device) is refused before anything is added, so nothing is deleted that did not go in. When
  copying out of a tar, links and special entries are skipped, and **Ctrl+E** leaves out its
  symbolic links and devices too (hard links come out). A move (**F6**) out of an archive with
  such an entry is refused before anything is taken out, so nothing is lost. Links in a zip come out as small files that hold
  the target, never as links.
- **Changing a locked archive:** in a zip, locked files stay locked, and files you add are
  locked with its password (AES-256). A locked 7z that you change is written anew locked with
  the same password (its names too, when they were), the key made as 7-Zip makes it.
- **A 7z split into parts** by 7-Zip (`games.7z.001`, `games.7z.002`, …) opens from its first
  part: **Enter** on `games.7z.001` shows what the whole archive holds, its parts read one after
  the other, as one file. The other parts stay ordinary files in the list; their facts (in the
  desktop app's preview, above the part's bytes; **Alt+Enter** in the terminal app, on the status line inside an
  archive) say *Part: 2 of a 7z split into
  parts: it opens from games.7z.001*. It is read-only, as a disk image is: the badge and the
  panel title say *Read-only*. All its parts must be there, numbered without a gap; with one
  missing, it does not open, and says which: *games.7z.002 is missing: a 7z split into parts
  opens only with all its parts, numbered without a gap*. **Enter** or **F3** on its first part
  says so on the status line, whole (in the terminal app over two rows at 80 columns), rather
  than showing its bytes. Inside another archive it opens too, its parts copied together into
  the cache folder (the limits above count them together). Search finds one on the disk by its
  own name only; one inside an archive it looks into with all its parts ([Search inside
  archives](../search/archives.md#limits)).
- **A zip split into parts** by Info-ZIP (`zip -s`) or WinZip (`games.z01`, `games.z02`, …,
  `games.zip`) opens from its **last** part, the `.zip`: **Enter** on `games.zip` shows what the
  whole archive holds, its parts read one after the other. The `.z01`, `.z02` … parts stay
  ordinary files; their facts say *Part: 1 of a zip split into parts: it opens from games.zip*.
  It is read-only, its parts must all be there (*games.z02 is missing: a zip split into parts
  opens only with all its parts, numbered without a gap*), and inside another archive it opens
  too, its parts copied together. Search looks into it as into a zip. One so large that it needs
  zip64 (over 4 GB, or more than 65,535 files) is not read: join its parts first with
  `zip -s 0 games.zip --out whole.zip`. A zip cut into equal pieces by 7-Zip (`games.zip.001`)
  is not a split zip: join those with `cat` or `copy /b` first.
- <a id="cpio-deb-rpm-and-cab"></a>**cpio, `.deb`, `.rpm` and `.cab`** open with **Enter** like
  any archive, read-only: the badge (desktop app) and the panel title (terminal app) say
  *Read-only*, and **F6**, **F7**, **F8** and copies into them say so on the status line. **F5**
  and **Ctrl+E** copy out; **Space** and **F3** show a file inside as in any archive, and search
  looks into them. Each is read from its start as it streams by, the format having no list of
  its contents (a cabinet has one). What each shows:
  - a **cpio** (`.cpio`): its files and folders, from the newc header (`070701`, what Linux's
    initramfs and RPM write), the odc one (`070707`, POSIX `cpio -H odc`) or the old binary one
    (`cpio -o` without `-c`, in either byte order). One packed with gzip, bzip2, xz, zstd or
    lzma (`.cpio.gz`, `.cpgz` as macOS names it, `.cpio.bz2`, `.cpio.xz`, `.cpio.zst`,
    `.cpio.lzma`) opens the same: the packing is found by the file's first bytes.
  - a **Debian package** (`.deb`, `.udeb`): its three members, `debian-binary`,
    `control.tar.xz` (or `.gz`, `.zst`) and `data.tar.xz`. **Enter** on `data.tar.xz` opens the
    files the package installs, as an archive inside an archive (above).
  - an **RPM package** (`.rpm`): the files it installs, `usr/bin/…`, read from its payload past
    its lead and headers. The payload may be packed with gzip, bzip2, xz, zstd or plain lzma (RPMs
    from before about 2010).
  - a **Windows cabinet** (`.cab`): its files, stored or packed with MSZIP, LZX or Quantum
    (what Windows setup disks of the 1990s used). A set spread over several cabinets
    (`disk1.cab`, `disk2.cab` …) opens from any one of them as one list of all the files: the
    others are found by the names the cabinets hold for each other, in the same folder (any
    case), and a file that runs over from one into the next comes out whole. With a part
    missing, the files that are whole in the others still show, and one that runs over into the
    missing part says *This cabinet is part of a set: disk2.cab must be in the same folder*. A
    cabinet is unpacked folder by folder, front to back: past 4 GB unpacked in all, it stops
    with *This cabinet would unpack more than 4 GB to reach these files: copy out fewer at a
    time*. Of two files by one name, the first is shown. A name in a cabinet that points
    outside its folder (`..`, a path or a drive) is never followed.

  Symbolic links, devices and hard links in a cpio or RPM are listed but not made when copying
  out (a hard link's bytes come with the last of its names, which comes out as a file); a file
  keeps its date and, on the BSDs, illumos, Linux and macOS, its executable bit. Names that
  lead outside (`../…`) are not listed; a name over 4 KB, or a header that does not add up,
  stops the reading with an error, and a cpio cut short shows what comes before the cut. Search
  looks into an RPM, a packed cpio or a cabinet up to 256 MB, as into a compressed tar; a larger one it finds
  by its own name only. Packages that were already in the search store when
  you installed this version are looked into the next time they change.
- **A part's facts above its bytes:** in the desktop app's preview, a file shown as a hex dump
  (a later part of a split archive, any other binary file with facts) has its facts above the
  dump, not under it, so *Part: …* is the first thing you read.
- **An archive of games:** when more than half of the files it lists are games (chess, Go,
  draughts, shogi, xiangqi, bridge: `.pgn`, `.sgf`, `.pdn`, `.kif`, `.csa`, `.pbn` …), its facts
  say so: *Games: 412 of 430 files are games: open it, and each shows on the board* (under the
  desktop app's preview, in the terminal app's **Alt+Enter**). **Enter** opens it like a folder,
  and the preview (**F3** and **Alt+K** in the terminal app) shows each game on the board.
- **A 7z's list of contents** is read as it is unpacked, holding only each file's name, size
  and date: a 7z of 900,000 small files opens as a folder, and one of its files is shown or
  copied out, in about a second and 200 MB of memory, up to 4 million files. A folder of two
  million files in one opens in about six seconds in the terminal app; while it is shown, its
  listing and the archive's list take about 420 MB. A listing holds each entry's name, not its
  whole path as well, in both apps and on disk too. The list of the archive last browsed is kept for the next look, about
  60 bytes a file; a list of millions is the only one kept, and only while a panel (a tab in
  the desktop app) shows a folder of that archive: once none does, its memory is given back,
  and going in again reads the list again (not yet for an archive inside an archive, whose list stays kept).
  Previews of other archives and a search do not push out the list of one a panel shows; only
  lists too large together (128 MB) do, the others' first. Which names an archive gives twice
  is kept for the run (for the last thousand archives listed, 8 MB together, a zip of millions of files too,
  unless the names given twice take more than 1 MB), so one file read out of an archive listed
  before (**F3**, **F5**, the preview) does not list it again. A list kept in memory is taken
  for the archive only while it is the same file, of the same size and date: another put in its
  place with both the same (a copy that keeps the date) is listed anew, where the file system
  tells files apart (not always on FAT). Sorting a folder of millions takes about each
  name's sort key and 4 bytes more while it sorts. A 7z whose names are locked with a
  password, or one packed with something other than LZMA, LZMA2 or nothing (BCJ, PPMd, BZip2,
  …), and copying a folder of a 7z out, go through a library that reads the whole list into
  memory: there a list over 64 MB unpacked (about 900,000 files) is refused, with a message
  that says how large it is. Search looks only into a 7z whose list is under 16 MB. A file taken
  out of a 7z made of many blocks is unpacked from its own block, not from the start.
- **Large compressed tars** are read from the start the first time they are opened, as the
  format has no list of its contents. That list is then kept in the cache folder
  (`coxswain/archive-index/`, by the archive's path, size, date and, on Unix, its inode), so the
  next time, in this run or a later one, it opens at once while the archive does not change. A
  file taken out of a `.tar.xz` made in blocks (xz 5.6 and later make them by default, and
  `xz -T`) is unpacked from the block it starts in, not from the start: the last file of a 2 GB
  `.tar.xz` comes out in a moment. A `.tar.gz` gets places it can be unpacked from on that first
  reading, one every 4 MB unpacked (with the 32 KB before each, about 2 MB kept for a 1 GB
  tar), a `.tar.zst` of several frames (`pzstd`, `zstd --long` in parts) the place each
  frame starts, and a `.tar.bz2` the place a bzip2 block starts, one every 4 MB unpacked (a few
  bytes each, about 11 KB for a 1.3 GB tar; `bzip2` and `pbzip2` alike); these are kept beside
  its list, so a file taken out of any of them is unpacked from the last such place before it:
  the last file of a 1.3 GB `.tar.bz2` comes out in 0.05 s instead of 19 s. A `.tar.zst` of
  one frame (what `zstd` makes, `-T` too) is still unpacked from the start up to the file. So
  is a `.tar.gz` or `.tar.bz2` you opened with an older Coxswain until it changes, and a
  `.tar.gz` made of a few very large deflate blocks
  (zlib-ng's fastest level): it has no places between them.
- **No overwriting:** a name that already exists inside, or at the target outside, is refused
  with `… exists`, as between folders.
- **Permissions that come out:** a file or folder from a zip or a tar keeps its executable bit,
  never write for the group or for everyone else, and never set-user-ID: a script from an
  archive cannot be changed by other users of the machine.
- **Many files out at once:** several marked files of one folder copied out with **F5** (from
  any kind but a disk image) come out in one pass through the archive, not each read from its
  start.
- **Zip bombs:** a zip whose files share their packed bytes (a few kilobytes that would unpack to
  gigabytes) is not extracted, nor a folder of it, with a message that says so; files of it you
  mark can still be copied out with **F5**. A 7z is unpacked as it is read, so one that unpacks to
  gigabytes takes the disk space it says, not the memory.

## Settings and config.toml

None. The keys are the usual file keys (`copy`, `move`, `new_folder`, `delete`, `delete_forever`,
`open`, `parent`) and `extract` and `pack` in `[keys]` ([Changing keys](../customise/keys.md)).

## In the terminal app

Everything is the same: opening, copying in, out and between, moving, renaming, new folders,
taking out, extracting, packing and passwords. The difference is only in what you see: the
panel title says `[archive]` instead of a tint and a badge, and there is no preview pane.

## Questions

#### Can I look at a file inside an archive without unpacking it?

Yes. Put the cursor on it with the preview pane open (**Space** in the desktop app), or press
**F3** in the terminal app. A text file or a picture is read straight out of the archive, into
memory: the preview pane shows a text's lines (a picture, PDF, song, video or font
up to 64 MB, whole), the terminal
app's viewer its first 16 MB, and nothing is written to the disk. A provenance file or a BOM
opens in its viewer the same way, in both apps. A log, JSON Lines file or longer text
is paged through the same way, all of it, a screen at a time; a PGN file's games likewise. Any other file is copied out, just
that file, into Coxswain's cache folder, and the copy is shown; it goes when you look at the next
file. Nothing next to the archive is written either way. A games file shows as outside the archive: its table of games, a game on its board
([Xiangqi games](../previews/xiangqi.md#using-it)).

#### Why can I not edit a file inside an archive with F4?

The editor would change a copy, and the change would be lost when the copy goes. Copy the file
out with **F5**, edit it, then copy it back with **F5** into the archive: it is replaced there.

#### How do I get one file out of a zip without unpacking all of it?

Press **Enter** on the zip, go to the file and press **F5**. It is copied to the other panel's
folder; nothing else is unpacked.

#### How do I add files to an existing archive?

Open the archive with **Enter** in one panel. In the other panel, mark the files and press
**F5**. They are added to the folder of the archive you have open. Or type the archive's path as
the target of **F5**.

#### Is it safe to change an archive? What if the power goes off?

The archive is written anew into a hidden `.….coxswain-tmp` file next to it and only then renamed
over the old one, once it is on the disk, so the power going just after never leaves an empty
or short file in the archive's place. Until that rename the old archive is untouched; if something fails, the new file
is removed, also when you stop it. After a crash, or the power going, the next start of Coxswain
removes the `.….coxswain-tmp` files that write left (the run notes the folder as it starts), and
nothing else. A folder that does not answer then (a network share gone) is left for the start
after: each folder is looked into on its own, so it holds back neither the others nor the start
(which waits a minute at most). A folder that was being copied out of an archive may stay instead, named in a
notice: [The app crashed during a copy](copy.md#the-app-crashed-during-a-copy-is-a-half-copy-left-in-the-target).

#### Can I change one archive from the desktop app and the terminal app at once?

Yes. Coxswain writes one archive at a time, across all its windows and both apps: a change waits
while another is being written (a lock on `archive-writing.lock` in Coxswain's cache folder), then
starts from the archive as the other left it, so neither change is lost. Another program writing
the same archive at the same moment is not held back by it, nor is a Flatpak's desktop app by a
terminal app outside it (each has its own cache folder); each still writes a new file of its own.

Two copies of a file of the same name into one archive at once (a move from each app): the names are
checked again once the archive is Coxswain's to write, so one goes in and the other is refused with
*… exists in …*. A refused move leaves its file where it was.

#### Why does adding one small file to a big .tar.xz take so long?

A compressed tar cannot be changed in place: Coxswain reads it all, writes it again and
compresses it again. A zip is quicker, since its entries are copied over without unpacking.
Mark all the files first and add them, or take them out, in one go: the archive is then written
once for all of them, not once for each.

#### Why is a large .tar.zst slow to open near its end?

A `.tar.zst` packed as one frame can only be unpacked from its start, so a file near its end
(**F3**, the preview, **F5** of one file) waits until everything before it is unpacked. That is
what `zstd` and `tar --zstd` make, with several threads (`zstd -T0`) too. One packed in several
frames (`pzstd`, or parts packed one by one and joined) gets a place to unpack from at each frame
the first time it is listed, and a file anywhere in it opens quickly after that. To make one
that way: `tar -cf folder.tar folder && pzstd folder.tar` ([Limits](#limits)).

#### Why did F8 not put the file in the trash?

Inside an archive there is no trash: the file is an entry of the archive, and taking it out
writes the archive without it. The question says so. Copy the file out first if you may want it
back. In an archive on a network disk that does not answer, **F8** takes nothing out
([Delete](delete.md#why-is-there-no-trash-inside-an-archive)).

#### Can I copy from one archive straight into another?

Yes. Open one in each panel and press **F5**. The files pass through a work folder in Coxswain's
cache (`scratch/`, removed when the copy ends) and are added to the other archive.

#### Why does a file from a tar say it does not fit, when the tar is small?

It is a sparse file: the tar keeps only its data, and its holes (runs of zeros) take no room
there. The list shows its real size, the size `tar -x` writes out. **F5** and **Ctrl+E** keep the
holes as holes, so on most disks the copy takes only as much room as its data. A disk that keeps
no holes (FAT, exFAT) needs the whole size, written as zeros, and when it is not free the copy is
refused with *… does not fit here*. Copy it to a disk with room, or one that keeps holes (ZFS,
UFS, ext4, XFS, Btrfs, NTFS, APFS). See [Limits](#limits).

#### Can I look inside a .deb or .rpm package without installing it?

Yes: **Enter** on it. An RPM shows the files it installs (`usr/bin/…`); a `.deb` shows
`debian-binary`, `control.tar.xz` and `data.tar.xz`, and **Enter** on `data.tar.xz` shows the
files it installs. **F5** copies a file out, **Space** or **F3** shows it
([cpio, .deb, .rpm and .cab](#cpio-deb-rpm-and-cab)).

#### How do I install a .deb or .rpm now that Enter goes into it?

**Enter** opens it like a folder, so hand it to your installer another way: a
[user-menu](../commands/user-menu.md) entry such as `command = "xdg-open %f"`, or
`sudo apt install ./name.deb` (`sudo dnf install ./name.rpm`) typed at Coxswain's
[command line](../commands/command-line.md).

#### Why can I not add files to a .deb, .rpm, .cpio or .cab?

They are read-only: a package carries checksums and signatures that a changed file would
break, and Coxswain does not write those formats. Copy the files out with **F5**, change them,
and build the package with its own tools (`dpkg-deb`, `rpmbuild`, `makecab`).

#### Why does a .cab say it cannot be read?

It is one of a set and a part is missing (the message names it: put it in the same folder),
packed in a way Coxswain does not read, or damaged. Coxswain reads cabinets that are stored or
packed with MSZIP, LZX or Quantum, alone or in a set.

#### Why does opening a .rar do something else?

RAR is not supported ([Why not RAR](#why-not-rar)), so **Enter** hands it to the program your
system opens `.rar` files with.

#### How do I know I am inside an archive and not a folder?

The desktop app tints the pane, marks the archive's name in the path and shows the *archive*
badge; the terminal app adds `[archive]` to the panel title.

#### Can I open a 7z split into parts (.7z.001, .7z.002)?

Yes: **Enter** on the `.001` file, beside the others or inside another archive. It shows the
whole archive, read-only. The `.002` and later parts are the same archive: open the first
([Limits](#limits)).

#### Can I open a zip split into parts (.z01, .z02, .zip)?

Yes: **Enter** on the `.zip` file, the last part, with the `.z01`, `.z02` … beside it. It shows
the whole archive, read-only. A `.z01` part says on its facts which `.zip` it opens from
([Limits](#limits)).

#### An extract failed. Is anything left behind?

As a rule no. What comes out is written into a hidden folder beside the place it goes to
(`.photos.coxswain-tmp-…`), open to you alone (on Windows it has the access rights of the folder it is in), and gets the archive's name (`photos`) when it is done or
stopped. When it fails, the hidden folder goes again and the status line says why it failed. After a
crash the next start of either app removes it only when Coxswain can show that it is the very folder it
made and that no one else can have put anything in it. Where it cannot, as on a network share or a FAT
disk, a folder with something in it stays and a notice names it, as with
[a copy's](copy.md#the-app-crashed-during-a-copy-is-a-half-copy-left-in-the-target).

What came out is never thrown away because its folder cannot be given its name (a program holds a file
in it on Windows, or a mount such as rclone's renames no folders). Its files are then moved into `photos`
one by one, and what cannot be moved either stays in the hidden folder beside it, which the error and a
notice name and no later start removes: move it from there yourself.

Where others could have put a file into it all the same, a failed extract leaves it when anything is in it, and the
error names it, with *Others may have put something in it: left as it is.*: on ZFS when the folder
extracted into hands down an ACL that lets others add files, on UFS when it hands any ACL down, on a
Mac when its entries cannot be held back meanwhile. Look into it and delete it yourself.
On Windows, and on a network share or a FAT or exFAT disk on any system, a failed extract removes it by
its name, whoever put something in it.
The same holds for a folder copied out of an archive with **F5** and for one copied from a cloud storage.

#### Why does a 7z say its list of contents is too large?

Coxswain reads a 7z's list as it is unpacked, so most 7z files open whatever their length, up to
4 million files. A 7z whose names are locked, one packed in a way Coxswain does not read itself,
or a folder of it being copied out, goes through a library that reads the whole list into memory,
and there a list over 64 MB (about 900,000 files) would take a gigabyte or more, so it is refused.
Copy single files out of it, or unpack it with 7-Zip (`7z x`) ([Limits](#limits)).

#### Can I open an archive inside an archive?

Yes: **Enter** on it, as on any archive, up to eight inside each other, read-only: copy it out with
**F5** to change it. A zip or 7z stored in the outer zip or tar as it is, unpacked, is read in
place, whatever its size; any other is copied once into the cache folder and opened from there
([Limits](#limits)).

When another program puts a changed outer archive at its path while you are inside the inner one,
the inner archive is never read from the new file's bytes. The pane, at its next refresh, already
shows the new inner archive. Only a preview of a file in the old one that is still open says *The
archive this one is inside changed: open it again*; open the file again from the pane.

#### Why does a 7z inside a zip open at once, but another say it is too large?

The one that opens at once is stored in the zip as it is, so Coxswain reads it where it lies in the
zip, copying nothing. The other is packed inside the zip (deflated), so it must be unpacked into
the cache to be read, and one over 512 MB says to copy it out with **F5** first
([Limits](#limits)).

---
[← Previous: Find and replace across files (Alt+R)](find-and-replace.md) · [Next: Pack and extract →](pack-and-extract.md)
