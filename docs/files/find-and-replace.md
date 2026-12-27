[← README](../../README.md) · [Docs index](../README.md) · [Files](README.md)

# Find and replace across files (Alt+R)

**Alt+R** replaces a piece of text, or a regular expression, in many files at once: the marked
files and folders, or the files [Find](../search/find-file.md) lists. Before anything is written,
every change is shown with its file, its line, the line before and after; untick any change or
a whole file, then write. Each file keeps its encoding, its line endings and its permissions, and
**Ctrl+Z** puts the whole batch back in one step. Both apps have it, with the same key, on every
system, Windows included.

![The desktop app's Find and replace in rocket: Find fuel, Replace with propellant, docs/launch-plan.md and src/engine.rs with their changes, each line shown before and after, one change unticked and struck through, and the button Replace 5 in 2 files](../screenshots/find-replace-gui.png)

- [How to use it](#how-to-use-it)
- [What you see](#what-you-see)
- [What is left out](#what-is-left-out)
- [How a file is written](#how-a-file-is-written)
- [Undo](#undo)
- [In the terminal app](#in-the-terminal-app)
- [config.toml](#configtoml)
- [Questions](#questions)

## How to use it

1. Mark the files and folders to change (folders are looked through, all the way down). With
   nothing marked, the entry under the cursor is taken; on `..`, the whole folder.
   Or search with [Find](../search/find-file.md) (**Alt+F7**, **Ctrl+F**) and press **Alt+R** there,
   or click *Replace in these files* under the list: the files Find lists are taken, and with
   *In files* what you searched for is typed into *Find* already.
2. Press **Alt+R**, or choose *Find and replace* in the action menu (**Shift+F10**) or in the
   **F9** command list.
3. Type what to find and what to put in its place, and tick the options you need.
4. Press **Enter** (*Preview*). Coxswain looks through the files; the line under the options
   counts the files looked at and the changes found. **Esc** stops it and keeps what it found
   so far.
5. Look through the changes. Untick a change, or a file's line to leave the whole file as it is.
6. Press **Enter** (*Replace 42 in 7 files*). **Esc** or *Cancel* closes without writing
   anything.

| Option | Does |
|---|---|
| *Regular expression* | *Find* is a regular expression ([Rust syntax](https://docs.rs/regex/latest/regex/#syntax)); *Replace with* may use its groups, `$1` or `${name}`. `^` and `$` match at each line's start and end |
| *Match case* | Letters match only in the same case; unticked, `Colour` finds `colour` and `COLOUR` |
| *Whole words* | Only whole words match: `cat` finds `cat` but not `concat` |

Without *Regular expression* both fields are plain text: `$1`, `*` and `.` mean themselves.

## What you see

- The title says *Find and replace in rocket* (the folder or file), or *in 3 items*.
- Under the options, one line: before the preview what the fields take; while it looks,
  *Looking: 1,234 files, 56 changes · Esc stops*; afterwards *42 changes in 7 files ticked*,
  with *· 3 left out* when some files were left out.
- The list: each file with its path from the folder and its number of changes, then each
  change: its line number, the line before (red, *−*) and after (green, *+*). A long line is
  cut around the change, with *…*. An unticked change shows its *after* struck through.
- *Left out* (a fold in the desktop app, rows at the end in the terminal app): each file that
  had a match but cannot be changed, and why.
- While it writes: *Writing file 3 of 7 · Esc stops*; a click beside the dialog does nothing. **Esc** then stops after the file being
  written; the files done so far stay done, and can be undone.
- Afterwards the dialog closes, the panels are read again, and the status line says
  *Replaced 42 in 7 files · Ctrl+Z undoes it*. A file that could not be written opens a list
  of each such file and why.

A preview keeps at most 20,000 changes: past that it stops and says *stopped at 20,000 changes:
narrow the search*.

## What is left out

| What | Why |
|---|---|
| Binary files (a zero byte outside UTF-16) | Not text: counted in *left out*, without a line each |
| Files over 16 MB | The same limit as the [built-in editor](../commands/editor.md); listed |
| Read-only files | Listed, when they hold a match |
| Files with other hard links | Writing one would change it under its other names too, outside what you chose; listed |
| Another user's file (on Unix) | Written anew it would become yours; listed |
| Files with an ACL, extended attributes or file flags (`chflags`) | Written anew they would lose them; listed (SELinux's label is no reason). Where Coxswain cannot tell, the file is left as it is |
| On Windows: a file with other permissions or another owner than a new file in its folder would get, other data streams (the mark of a downloaded file among them), extended attributes, or attributes beyond hidden, archive and not indexed (system, compressed, encrypted, sparse) | Written anew it would lose them, or be opened to others; listed as *Has extra permissions or attributes: left as it is.* |
| On Windows: a file on a network share, or on a disk that is not NTFS or ReFS (FAT, exFAT, a file system mounted by a program such as WinFsp or Dokan) | It may be opened by its path, so a junction swapped in there could lead the write elsewhere; listed as *On a network share, where the server would open it by its path: not written.* |
| Not caught on Windows: a disk mounted by a program (WinFsp, Dokan) that calls itself NTFS and a local disk | Coxswain cannot tell it from a real one; such a program may open files by their path, so a junction swapped in there in the moment of writing is not ruled out |
| Programs that run as their owner or group (setuid, setgid) | Written anew they would lose that, or keep it for new content; listed |
| Links, to files or folders | Never followed: a link out of the folder would change files elsewhere; listed |
| `.git`, `.hg`, `.svn`, `.jj`, `_darcs` folders | A repository's own files: a change there breaks it; not looked into |
| Files only in the cloud (OneDrive, Dropbox, iCloud) | Not downloaded to be read; listed |
| A file whose encoding has no letter for the new text | A Windows-1252 file given `€` is fine, given `ł` is not; listed |

Inside an archive, a git history, a ZFS snapshot or a package's list of files there is nothing
to write: **Alt+R** says *Find and replace works on folders on a disk, not here.*

## How a file is written

- **Its encoding, as found.** UTF-8 (with or without its byte order mark), UTF-16 (by its mark)
  or, when the file is not UTF-8, Windows-1252, which holds Latin-1 too. The text is written back
  in the same encoding.
- **Its line endings, as found.** Only the matched text changes: `\r\n`, `\n` and a mix of them
  stay where they are.
- **Safely.** The new text goes to a file beside it, made for you alone, given the file's group
  and then its permissions, and renamed over the file in the same folder: a failure halfway
  leaves the file as it was. On Windows the file beside it is made and renamed through the
  folder's own handle as well, and keeps the file's hidden attribute and its creation date. On
  FreeBSD, NetBSD and macOS it keeps its creation date too; Linux cannot set one.
- **Only the files previewed, as previewed.** The preview goes through the folders by their
  handles, never through a link (on Windows never through a junction or mount point either), and notes each file it read and each folder on the way to one:
  which file it is and where, and for a file its content. The writing goes the same way, only
  into those folders, and writes a file only while it is still that file at that place with that
  content. A file saved by another program, moved, swapped or put there meanwhile, or a folder
  renamed or swapped in, is left as it is: *Not the same file any more: left as it is.* So is a
  file made read-only since the preview. When its entry last changed (its ctime) does not count:
  FreeBSD's UFS moves it by itself, up to seconds after a file is saved, which would leave a
  quick second replace undone.
- **A write by another program meanwhile is kept.** The file is looked at once more right before
  the new one takes its place, at the replace and at its undo. Written meanwhile, or given other
  permissions, an ACL, extended attributes or another owner, it is left as it is. On Windows a file another program
  has open to write is left too, with Windows' own words for it. A write in the very moment
  between that look and the rename is not caught, on any system, nor one that puts the old time back
  ([the whole list](../previews/proposed-edits.md#what-if-another-program-writes-the-file-while-save-is-at-work)).
  Folders on another disk or mount are not gone into: *On another disk or mount: not gone into.*
- Each file is written whole or not at all; the files are done one after the other.

## Undo

**Ctrl+Z** puts every file of the batch back as it was, in one step ([Undo](undo.md)). Before it
writes, Coxswain keeps each file as it was in a folder of its own in the system's temporary
folder, readable only by you; undo writes it back, in the same folder and only to the very file
the replace wrote (known by its content alone when the system would not describe it after the write), and removes it. A file changed again since the replace (saved, replaced,
moved) is left as it is, with a line saying why; the others go back. One refused for a reason that can
pass (open in another program on Windows, its disk taken out) keeps its copy, and **Ctrl+Z** tries it
again ([what is tried again](undo.md#what-is-tried-again)). Like every undo, it lasts
for the app run. The copies of a run that has ended go at the next start of either app or the
search helper; until then [Disk use](../reference/disk-use.md#the-rows) lists them as
*coxswain-replace-…/* under *Your own files, kept aside by Coxswain*, whose **Remove** takes only
those of runs that have ended, at once (before 2.36.0, only once they were ten minutes old).

## In the terminal app

The same key, options, preview, writing and undo, full screen:

| Key | Does |
|---|---|
| **Tab**, **Shift+Tab** | Next or previous field or box: *Find*, *Replace with*, the three options, the list |
| Typing, **Backspace**, **Ctrl+U** | Edit the field; **Ctrl+U** clears it |
| **Space** | Tick or untick the option, the change or the file under the cursor |
| **Enter** | Preview; in the list, write the ticked changes |
| **↓** | From the fields into the list, once there is a preview |
| **↑**, **↓**, **PageUp**, **PageDown**, **Home**, **End** | Move in the list |
| **Esc** | Stop what runs; in the list, back to the fields; else close |

In Find, the key line ends with *Alt+R replace in these*.

![The terminal app's Find and replace in Classic blue: Find fuel, Replace with propellant, docs/launch-plan.md ticked and src/engine.rs unticked as a whole, each change with − before and + after lines, and the files left out as too big](../screenshots/find-replace-tui.png)

## config.toml

None. The key is `replace` in `[keys]` ([Changing keys](../customise/keys.md)).

## Questions

#### Can I see what will change before anything is written?

Yes: nothing is written until you press **Enter** on the preview. Every change is listed with its
file, line, before and after, and you can untick any change or a whole file first.

#### How do I undo a replace?

Press **Ctrl+Z**. Every file of the batch goes back as it was, in one step. A file that changed
again since is left as it is, and the list says so. After several replaces in one file, press it
once for each: the newest goes back first.

#### Why was a file not changed?

It is in *Left out* with its reason: binary, over 16 MB, read-only, a link, only in the cloud, or
in an encoding that has no letter for the new text. A file that changed after the preview (saved,
moved, swapped or made read-only), or one in a folder renamed or swapped since, is left as it is
too: preview again.

#### Does it change my line endings or the file's encoding?

No. Only the matched text changes; `\r\n` stays `\r\n`, a UTF-16 file stays UTF-16, a Latin-1
file stays Latin-1 (as Windows-1252), and the permissions stay.

#### Why does `$1` not work?

With *Regular expression* unticked, `$1` is plain text. Tick it, and put the part to keep in
brackets in *Find*: `colou?r(s?)` with `color$1`. `$1_x` means group 1 followed by `_x`; a named
group is `${name}`.

#### Does it follow links or touch my git repository?

No. Links to files and folders are never followed, and the `.git`, `.hg`, `.svn`, `.jj` and
`_darcs` folders are not looked into.

#### Can I replace in Find's results?

Yes. Search with **Alt+F7** (or **Ctrl+F**), then press **Alt+R** in Find, or click *Replace in
these files* under the list. The files Find lists are taken; with *In files* the words you
searched for are typed into *Find* already.

---
[← Previous: Batch rename (Ctrl+M)](batch-rename.md) · [Next: Archives as folders →](archives.md)
