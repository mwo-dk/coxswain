[← README](../../README.md) · [Docs index](../README.md) · [Files](README.md)

# Undo (Ctrl+Z)

**Ctrl+Z** undoes the last file operation: a copy, a move or rename, a batch rename, a new
folder, a move to the trash, a pack, an extract, a find and replace or a change of permissions and dates. Press it again for the one before, up to 20
back. Both apps have it, with the same key.

Before anything goes back, Coxswain checks that each file is still as the operation left it.
What changed since is left alone, with a line saying why; the rest is undone. Undo never
overwrites a file, and what it takes away (a copy, a new archive) goes to the trash, not away
for good.

<picture><source media="(prefers-reduced-motion: reduce)" srcset="../screenshots/undo.png"><img src="../screenshots/undo.gif" alt="The desktop app: report.pdf is moved with F6 to the other pane, the status line says Moved &quot;report.pdf&quot; · Ctrl+Z undoes it, then Ctrl+Z puts it back and the status line says Undone: move &quot;report.pdf&quot; to Backups"></picture>

- [What can be undone](#what-can-be-undone)
- [How to use it](#how-to-use-it)
- [What you see](#what-you-see)
- [The trash, system by system](#the-trash-system-by-system)
- [What is checked first](#what-is-checked-first)
- [The history](#the-history)
  - [What is tried again](#what-is-tried-again)
- [In the terminal app](#in-the-terminal-app)
- [config.toml](#configtoml)
- [Questions](#questions)

## What can be undone

| Operation | Keys | Undo does | Only when |
|---|---|---|---|
| Copy | **F5**, *Copy here* when dropping, **Ctrl+V** after **Ctrl+C** | Moves the copies to the trash | the copy is unchanged: same size and modification time, for a folder every file in it too |
| Move or rename | **F6**, **Shift+F6** (rename), *Move here* when dropping, **Ctrl+V** after **Ctrl+X** | Moves each file back to where it was, under its old name | the file is unchanged, and nothing is at the old place now |
| Batch rename | **Ctrl+M** (desktop app) | Gives every file its old name back, swaps too | as for a rename |
| New folder | **F7** | Removes the folder (each folder of a path typed as `a/b/c`) | the folder is still empty |
| Move to the trash | **F8**, **Delete** | Takes the files out of the trash, back where they were | the trash can give them back (below), and nothing is at that place now |
| Pack | **Alt+F5** | Moves the new archive to the trash | the archive is unchanged |
| Extract | **Ctrl+E** | Moves the folder it made to the trash | the folder and everything in it are unchanged |
| [Find and replace](find-and-replace.md) | **Alt+R** | Writes every file of the batch back as it was, from the copy kept aside | the file is unchanged since the replace |
| [Permissions and dates](permissions-and-dates.md) | **Alt+M** | Gives every file its old permissions (or attributes) and dates back | the entry is unchanged since the change, in the same folder |
| [A preview's proposed change](../previews/proposed-edits.md) | **F2** (Save) in its Compare | Writes the file back as it was, from the copy kept aside; a new file goes to the trash | the file is unchanged since Save |

A stopped operation ([Stopping it](copy.md#stopping-it)) is undone as far as it went: the
items copied, extracted or trashed before the Stop, a folder copied or extracted in part, and
for a move across disks each file and folder that went over, after which the folders it made
there are removed once empty. A stopped pack made nothing, so there is nothing to undo.

Never undone:

- **Shift+F8** and **Shift+Delete**, deleting for good. The question says so: *Permanently delete
  "report.pdf"? This cannot be undone.*
- Anything inside an archive (copying into one, taking out of one, a new folder in one): the
  archive is written anew, and there is nothing to go back to. A copy *out* of an archive, or out
  of a [git history](../panels/git-history.md), can be undone like any copy.
- A copy into a folder that was already there and got merged: undo would take away files that
  were there before. Coxswain does not keep that copy in the history. The same goes for a folder
  another program makes at that place while the copy or the extract runs: it is never undone.
- Changing permissions in Properties (**Alt+Enter**), tags and notes, git switches, scripts from the user menu.

## How to use it

1. Do the operation. When it can be undone, the status line ends in *· Ctrl+Z undoes it*.
2. Press **Ctrl+Z**, at once or later in the same run.

Or open the command list with **F9**: in the *Files* group the entry reads *Undo: move
"report.pdf" to Backups*, saying what it would undo, and **Enter** on it does. **F1** lists it
the same way. With nothing to undo it is just *Undo*, and **Ctrl+Z** says *Nothing to undo*.

In the desktop app, while you type in the command line, **Ctrl+Z** undoes the typing, as in any
text field; with the command line empty it undoes the last file operation.

## What you see

| When | Status line |
|---|---|
| After an operation that can be undone | `Moved "report.pdf" · Ctrl+Z undoes it`, `Copied 3 items · Ctrl+Z undoes it`, `Created photos · Ctrl+Z undoes it` (the terminal app names the whole path) |
| While undo works | `Working on move "report.pdf" to Backups…` |
| When it is done | `Undone: move "report.pdf" to Backups`, `Undone: rename a.txt → b.txt`. What a move, rename or delete brought back has the cursor on it, in each pane that shows its folder |
| Nothing left to undo | `Nothing to undo` |
| After **F8** on a Mac or in the Flatpak | `Moved "report.pdf" to the bin · Ctrl+Z cannot bring it back here: restore it from the system's bin` |

When some items were left as they are, a dialog titled *Undo move 3 items to Backups: some items
were left as they are* lists each one with its reason under *Details*, and the others are undone:

| Reason | Means |
|---|---|
| *changed since, so it is left as it is* | its size or modification time is not what the operation left |
| *no longer there* | it was moved, renamed or deleted since |
| *something else is there now, so nothing was overwritten* | a file or folder of that name is at the place it would go back to |
| *no longer empty, so it is left as it is* | a new folder that has something in it now |
| *no longer in the bin* | it was restored or the trash was emptied |
| *cannot go to the bin from here, so it is left as it is* | Termux on the phone's storage, or illumos on another ZFS dataset than your home folder's: Coxswain's own trash takes only what it can rename in |

The panels are read again afterwards, and the marks are cleared.

## The trash, system by system

Undoing a move to the trash asks the trash for the file back. Not every system lets an app do
that:

| System | **F8** undone | How |
|---|---|---|
| FreeBSD, NetBSD, OpenBSD | yes | the freedesktop.org trash (`~/.local/share/Trash`, or `.Trash-<uid>` at the top of another disk) |
| illumos | yes | Coxswain's own trash in `~/.local/share/Trash`, for files on your home folder's ZFS dataset ([illumos](../systems/illumos.md)) |
| Linux | yes | the same trash your desktop and file manager use; not in the Flatpak, whose trash is the host's (it says so) |
| Termux on Android | yes | Coxswain's own trash in Termux's home ([Termux](../systems/termux.md)) |
| macOS | no | the Trash gives nothing back to apps; the status line says so: use Finder's *Put Back* |
| Windows | yes | the Recycle Bin |

On FreeBSD, the other BSDs and Linux the file comes back as the bin's own **Restore** brings it
([Bin](bin.md#restore-delete-for-good-empty)): never over a file that took its place since, and
from the bin in your home folder to another disk too. Undo of a copy moves the copy to the bin,
and is refused, leaving the copy, where a disk's bin could not put it back
([Delete](delete.md#why-does-f8-say-other-users-can-change-a-folder)).

The other operations undo the same way on every system. What undo takes away goes to the same
trash, so you can get it back from there too.

## What is checked first

For each item, before it goes back:

- **Is it there, and unchanged?** The size and modification time it had right after the
  operation must still be the same. For a copy, a pack or an extract every file and folder inside
  is compared, so an edit deep in a copied folder keeps the whole copy. A file rewritten with as
  many bytes within a few thousandths of a second after the operation keeps its time too, as the
  system's file clock ticks no finer, and so is not seen; what undo takes away still goes to the
  bin, never away for good, and where the bin cannot take it, it is left as it is.
- **Is the place free?** Nothing may be where the file goes back to. A rename that only changed
  the case (`Notes` → `notes`) goes back where case does not count.
- **A new folder must be empty.**

Then undo uses the same code as the operations themselves: a move back across disks goes file by
file, each original deleted only after its copy is checked, as **F6** does, and files only in the
cloud (OneDrive, Dropbox, iCloud) are moved, never downloaded. Undo runs in the background, so
the keys keep working. As for every file operation, another one does not run meanwhile: the
terminal app does not start it and the status line says why, the desktop app starts it when the
undo is done.

## The history

- The last **20** operations, the newest first: **Ctrl+Z** undoes the newest, again the one
  before, and so on.
- For this run of the app only: quitting forgets it. The desktop app and the terminal app each
  keep their own.
- An operation leaves the history when it is undone, also when some of its items were refused.
  Fix what was in the way and do those by hand.
- A find and replace and a preview's saved change are the exception, as Coxswain holds the only
  copy of the files as they were: [what was refused for a reason that can pass](#what-is-tried-again)
  stays in the history with its copy, and **Ctrl+Z** tries it again.
- There is no redo: an undo is not itself undone. Do the operation again (**F5**, **F6** …).
- An operation that failed halfway keeps what it did do: undo takes back those items.

### What is tried again

For a [find and replace](find-and-replace.md) and [a preview's saved change](../previews/proposed-edits.md),
the refused files stay in the history when the reason can pass. After the list of them, the status
line names what the next **Ctrl+Z** undoes: *Undo: replace in "a.txt" · Ctrl+Z undoes it*.

| Refused because | Kept to try again |
|---|---|
| On Windows, another program has the file open (Windows' own words for it) | yes |
| Its folder is not there, or another folder is in its place (a disk taken out, a share not mounted, a folder renamed) | yes |
| The file itself is not there (moved, renamed or deleted) | yes: it works once the file is back in its folder |
| No room on the disk, a disk made read-only, a folder or file you may not write or read | yes |
| The file has a second name (a hard link), an ACL, extended attributes, file flags or another owner now | yes |
| Its permissions changed while it was being written back | yes |
| The file has other content now, or another file, a link or a folder is in its place (for a preview's change, a file with the very content Save wrote counts as it; so it does for a find and replace whose new file the system would not describe when it was written) | no: it is left as it is, and the copy goes |
| The copy kept aside is gone | no |

The first time something is refused, the next **Ctrl+Z** tries it again at once. When it is refused
again, also when other files of it went back that time, the one after goes on to the next older
operation, and comes back to what was kept once the older ones are through. When one refused more
than once goes back after all, what blocked it has gone, and it may have blocked others too (one
hard link to several files, a disk put back): the next **Ctrl+Z** tries the other changes refused
more than once again, the newest first, so their files go back together. The status line always
names the operation the next **Ctrl+Z** works on, and how many of its files are ready.

The order is kept file by file. While a find and replace or a preview's saved change of a file is
kept to try again, an older one of the same file waits: it is not tried, and keeps its copy. The
other files of that older one go back all the same, so a file that is gone for good holds back only
its own older changes. A file counts as the same through a link to its folder too, and on Windows
and macOS with other capitals in its name.

Every other operation (a move, a rename, a copy, a delete, a new folder, changed permissions and
dates) is never kept, and only one thing makes it wait. A move, a rename, a copy, a pack, an extract,
a new folder, a preview's new file or a sync waits while a kept change's file is there, still in the
folder it was changed in, and that file, or a folder it is in, is what the undo would take away.
Undone first, it would take the file away from the change, which could then never go back. While
it waits, nothing older than it is undone either, so every operation still goes back in the order
it was done.

Say you renamed `Work` to `Projects`, then made a find and replace of `Projects/2026/report.txt`,
and that file has a second name (a hard link) by now. **Ctrl+Z** is refused for `report.txt`, and
the status line says *Undo: replace in "report.txt" · Ctrl+Z undoes it · rename Work → Projects
waits until then*. Every **Ctrl+Z** tries the replace again, and nothing older is undone. Once the
second name is gone, **Ctrl+Z** puts `report.txt` back as it was, the next one renames `Projects`
back to `Work`, and the ones after that go on with the older operations. A file straight in the
renamed or moved folder is no example: writing it changed the folder's date, so that rename or move
is refused as *changed since* in any case, and waiting changes nothing for it.

The first few times a change waits, the status line adds how to get past it: *To get past it: change,
move or rename the file*, in both apps (a [hint](../panels/action-menu.md#the-hint-after-an-undo), so not with hints turned
off); **F1** → Features → Undo answers it too.

To get past a wait without clearing what blocks the change: change the file's content (the next
**Ctrl+Z** then gives that change up: the file is not the one it wrote), move or rename the file, or quit the app,
which ends the history. When the copy kept aside cannot be opened (its folder in the temporary
folder made unreadable, say), only moving the file helps.

Nothing waits for a change whose file is already gone (you moved or deleted it yourself), or whose
folder is another one of that name by now (deleted and made again): the operations before it are
undone as they come, and a folder can be moved back while that change is still kept. It stays in
the history with its copy: it goes back once the file is back in the folder, where that folder was
when the change was made, and never into a file in another folder that has that name by now. When
you put the file back before the move or rename of its folder is undone, the **Ctrl+Z** that comes
to that move or rename finds it there and undoes nothing: the status line names the change as what
the next **Ctrl+Z** undoes, and says the move or rename waits until then.

Several find and replaces on the same file are undone one after the other, the newest first. An undo
writes the file anew, and Coxswain knows that new file as the one the older replace wrote. Only a file
it wrote itself counts: when another program put a file of that name there, also one with the very
same content, the find and replaces from before that are refused and not kept. Coxswain knows its file
by the disk, the file's number on it and its content. A disk gives a deleted file's number to a new
file, so where the system also tells when a file was made (its birth time), a file made after the
replace's is not the replace's file: on FreeBSD and NetBSD, on Linux (ext4, btrfs, XFS, tmpfs and
other disks that keep it) and on macOS. A time set back on the file (`touch -d` with an older date,
which on FreeBSD, NetBSD and macOS moves the birth time back too) does not matter: the undo still
goes ahead. The check guards the undo of four kinds of operation: a find and replace, a preview's
change, attributes, and a folder sync. Move, rename, copy, new file and new folder are undone by path
and time stamp, as before. Linux's overlayfs (containers, some live systems) gives a file a new birth
time when it copies it up, so there Coxswain uses none and undo behaves as without it. On
Windows NTFS gives a reused number a new sequence part, so it never matches there. On OpenBSD (whose
disks keep no birth time), illumos and Android, on Linux's overlayfs, on Windows on a FAT or exFAT disk or a network drive,
and on any disk that keeps no birth time, a file made in place of a deleted one with the very content
the replace wrote, which got its number, counts as the replace's file and is written over by the
undo; nothing in it is lost, as it holds just what the replace wrote. The one exception is
a replace whose new file the system would not describe right after writing it (a network share that
dropped, say): Coxswain then knows that file by its content alone, so a file of that name with the
very same content counts as it, and is written over by the undo.

What you do while an undo runs is newer, and is undone first. A file changed by a newer find and
replace or preview's change just then is refused by the running undo, and waits for the newer one like
any older change. Quitting the app ends all this, as it
ends the history.

The other operations keep no copy: the files are where the operation put them, and what was refused
is done by hand.

## In the terminal app

The same key, history, checks, status lines and trash. It has no batch rename or clipboard, so
there is nothing of those to undo; files dropped on the terminal (*Copy here*, *Move here*) are
undone as F5 and F6 are. **F9** and **F1** show *Undo: …* as in the
desktop app.

## config.toml

| Setting | Default | Does |
|---|---|---|
| `[keys] undo` | `["Ctrl+Z"]` | The key for undo; `undo = []` turns the key off (F9 still has it) |

There is no setting for the length of the history. See [Changing keys](../customise/keys.md).

## Questions

#### Can I undo a delete?

A move to the trash (**F8**, **Delete**): yes, with **Ctrl+Z**, on FreeBSD and the other BSDs,
illumos, Linux, in Termux and on Windows. The file comes back where it was, under its name, unless something else
is there now. On a Mac and in the Flatpak the trash gives nothing back to apps, so the status
line says *Ctrl+Z cannot bring it back here* right after **F8**; restore it from the system's
trash (Finder's *Put Back*). Deleting for good (**Shift+F8**) cannot be undone.

#### Why can't I undo Shift+F8?

**Shift+F8** deletes for good, as `rm` does: the file is not kept anywhere, so there is nothing
to bring back. That is why it asks *Permanently delete …? This cannot be undone.* Use **F8** when
you may want it back.

#### Undo said "changed since". I only opened the file.

Opening does not change a file, but saving it does, and some programs write when they open (an
editor's backup, a picture viewer's rotation). Undo compares the size and the modification time
to what the operation left. Move or delete it yourself if you still want to.

#### Can I undo two find and replaces on the same file?

Yes. **Ctrl+Z** puts the file back as it was before the newer one, and **Ctrl+Z** again as it was
before the older one. When another program wrote or replaced the file in between, it is left as it is,
and the list says so.

#### Undo says a change waits. How do I get past it?

A newer find and replace or saved change of a file cannot go back yet (a hard link, an ACL), so an
older operation that would take that file away (a rename or move of its folder, say) waits, and
the status line says *… waits until then*. Clear what blocks the newer change and press **Ctrl+Z**
again; or change the file's content, or move or rename the file: the next **Ctrl+Z** then gives
that change up, and the one after it goes on to the older operation. Quitting ends the history. See
[What is tried again](#what-is-tried-again).

#### Can I undo after restarting Coxswain?

No. The history lives in memory, for the app run. After a restart, a move to the trash can still
be restored from [the bin](bin.md) with *Restore from the bin* (on a Mac with *Put Back* in Finder).

#### Why is there no redo (Ctrl+Y)?

Redoing is the operation once more: press **F5**, **F6** or **F8** again. Keeping both directions
in step with a disk that changes underneath is where undo tools lose files, so Coxswain keeps
only the way back.

#### Why was my copy not offered for undo?

It went into a folder of the same name that was already there, and the two were merged. Undo
would have to tell your files from the copied ones; it does not guess. Copies into an archive are
not undone either.

#### Does undo in one pane affect the other?

Undo is for the operation, not the pane: **Ctrl+Z** in either pane undoes the newest operation,
wherever it was. Both panes are read again afterwards.

#### Can I undo several at once?

Press **Ctrl+Z** again for each. One press undoes one whole operation, however many files it
had.

---
[← Previous: Delete](delete.md) · [Next: The bin →](bin.md)
