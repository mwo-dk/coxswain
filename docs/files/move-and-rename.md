[← README](../../README.md) · [Docs index](../README.md) · [Files](README.md)

# Move and rename (F6)

**F6** moves the marked files, or the one under the cursor, to another folder, or renames it
when you type a new name. It is one key for both, as in Norton Commander. The desktop app's
F-key bar says *Move*; the terminal app's keeps Norton Commander's *RenMov*.

![The dialog Move or rename "report.pdf": To: edited to report-final.pdf, the buttons Move and Cancel, and the line Enter Move · Esc Cancel](../screenshots/files-move.png)

## Contents

- [How to use it](#how-to-use-it)
- [What you see](#what-you-see)
- [Settings and config.toml](#settings-and-configtoml)
- [In the terminal app](#in-the-terminal-app)
- [Questions](#questions)

## How to use it

**To move:**

1. Mark the files, or put the cursor on one.
2. Press **F6**. A dialog titled *Move or rename "report.pdf"* (or *Move or rename 3 items*)
   opens, its field *To:* filled in with the other panel's folder, and *Enter Move · Esc Cancel*
   under the buttons.
3. Press **Enter** (or click *Move*).

**To rename:** press **Shift+F6** on the file (or **Shift+F10**, then *Rename*, in the
[action menu](../panels/action-menu.md)). A dialog *Rename "report.pdf"* opens with the name
filled in; change it (`report-final.pdf`) and press **Enter** (or click *Rename*). The cursor
follows the new name. **F6** renames too: replace the whole target with the new name. A bare
name is taken from the active panel's folder, so the file is renamed where it is.

| Target you type | Result |
|---|---|
| A folder that exists | The files are moved into it |
| A name or path that does not exist | One file or folder is moved there under that name: a rename, or a move and rename in one |
| A relative path, `~/…` | As for [copy](copy.md): from the active panel's folder, or your home folder |
| An archive, or a folder inside one | The files are added to the archive, then the originals are deleted |

| Key | Desktop app | Terminal app |
|---|---|---|
| Open the dialog | **F6** | **F6** |
| Rename in place, the name filled in | **Shift+F6** | **Shift+F6** |
| Move or rename | **Enter** or *Move* | **Enter** |
| Cancel | **Esc**, *Cancel*, or an empty field | **Esc**, or an empty field |
| Clear the field | select and type | **Ctrl+U** |

For many names at once, use [Batch rename (Ctrl+M)](batch-rename.md) in the desktop app.

## What you see

- While it runs, the status line shows the item it is on, in the desktop app with a progress bar
  and **Stop**, in the terminal app with `· Esc stops`
  ([Stopping it](copy.md#stopping-it)). Then it says `Moved "report.pdf"` or `Moved 3 items`
  (`Stopped: 2 of 5 moved` when stopped); marks are cleared and both panels are read again.
- After renaming one file in place, the terminal app keeps the cursor on it under its new name.
- A newline, a tab or another control character in a name shows in the Rename field as its
  picture: `␊` for a newline, `␉` for a tab, `␛` for an escape, `␡` for delete, and `␦` for
  the rarer C1 characters. What you do not change is kept as it was, so the file keeps its
  newline. A name left as it was shown renames nothing, and the status line says nothing.
  Typing a picture (`␊`) writes the character itself. The same in both apps.
- A target that exists is an error: a dialog titled *Could not move "report.pdf"*, with the
  cause and, under *Details*, `… exists`; nothing is written over
  ([When something goes wrong](copy.md#when-something-goes-wrong)).

## Settings and config.toml

None. The key is `move` in `[keys]` ([Changing keys](../customise/keys.md)).

## In the terminal app

The same key, dialog and rules. The only difference: the terminal app puts the cursor on a
file you renamed in place; the desktop app keeps the cursor at the same row.

## Questions

#### How does a move across disks work?

On the same disk a move is a rename: instant, whatever the size. Across disks (or file systems)
the system cannot rename, so Coxswain moves **file by file**: it copies one file, checks that
the copy was written to the disk (on Windows too, where its own copy would leave that to the
cache) and is as long as the original (and that the original did not
change meanwhile), deletes the original, and goes on to the next. Folders are made on the other
disk under their own names, and a folder of the original is removed once its files have gone.
So every file is in one place at any time, apart from the moment between a checked copy and
its original's deletion; a move that fails or is stopped half way leaves each file either here
or there, never in both or neither. Any other failure to rename (no permission, say) is
reported as it is; nothing is copied then.

On FreeBSD, the other BSDs, illumos, Linux and macOS the copy keeps what a rename keeps, as far
as the other disk and your rights allow: each file's and folder's date and permissions, its
extended attributes (a SELinux label, a tag; not on illumos), its ACL on FreeBSD, NetBSD,
illumos and Linux (when its group came too) and on macOS, its owner
(run as root) and its group (one you are in), and two names of one file (a hard link) stay one
file there (up to 65,536 such files in one move; past them, or when the file or its copy changed
meanwhile, each name is a file of its own). A
folder that you may not write (`555`, a read-only checkout) is opened for the move and has its
own permissions again on the other disk, or where it was when the move fails or is stopped; one
with an ACL on FreeBSD, NetBSD, illumos or an NFSv4 server is not opened, as that could drop the
ACL, so the move is refused unless you may write there without it (as root); a `chmod u+w` of your
own before the move may drop the ACL too. When
a copy's ACL was set in part and cannot be taken off again, the move fails and the original stays. A
folder the move made on the other disk is yours alone (`700`) while its files go in, and stays
so when the move fails or is stopped, so undo can empty and remove it; it gets its original's
permissions, and as root its owner and group, once everything in it is over; a file gets its
owner, group and extended attributes while it is still closed to everyone else, before it has
its name. A file or folder whose group the other disk or your rights do not take gives its group
and others only what both had (`664` becomes `644`, `705` becomes `700`), and one whose ACL does
not come over (the other disk has none or another kind, or an NFSv4 server keeps another than the one it was given)
is its owner's alone (`600`, `700`), so it is never open to
more people than its original, but for an ACL the folder it goes into gives what is made in it.
On macOS the ACL comes last, once the original
is gone, and with it the permissions for others; a file whose ACL says it may not be deleted
(`everyone deny delete`) stays where it is, as its original could not be removed, and
what a folder with such an ACL holds is brought back.
On Linux the rule for an ACL that does not come over holds for an NFSv4 server's too, when it says
more than the permissions do. On ZFS a file or folder whose ACL denies deleting it also stays where
it is, and nothing is left on the other disk. A link gets
its owner (run as root) and group on FreeBSD, Linux and macOS, and no extended attributes; on
NetBSD, OpenBSD and illumos it is yours. On a disk that shows another owner for a folder just
made, the folder stays yours alone (`700`). When root's move of
another user's folder stops half way, that user cannot open the folder it left until it is undone
or moved again. A
file that also has a name outside what you move ends up as two files, one on each disk. A link's
own date is not kept.

What a failed move brings back keeps its contents, but its folders' dates are those of the
moment it came back, and two names of one file may come back as two files. After **Stop** in a
folder you may not write, **Ctrl+Z** cannot move the files back into it (it is `555` again):
the undo says so and they stay on the other disk; `chmod u+w` that folder and undo again.

#### A move to another disk failed half way. Where are my files?

Back where they were. When it fails rather than being stopped (a full disk, an unreadable file,
a pipe in the folder, a file that changed), what had gone over is moved back and the error
shown. If even that fails, the error names both places and **Ctrl+Z** takes back what stayed
over there. The source itself under another path (a bind mount) is refused as already there.

#### I stopped a move to another disk. Where are my files?

Each file is in one place. The ones moved are on the other disk, the rest where they were, and
the one it was on keeps its original (its copy is removed). Folders it emptied are gone; a
folder half moved is there on both disks, each with its part. The status line says
`Stopped: 2 of 5 moved` (the marked items wholly moved), and **Ctrl+Z** moves back exactly the
files and folders that went, then removes the folders it made over there once they are empty.
Stop with **Esc** on the progress line in the terminal app, **Stop** (or **Esc** on it) in the
desktop app ([Stopping it](copy.md#stopping-it)). A move within one disk is a rename and is
over before Stop matters.

#### Can I change only the case of a name, `Notes` to `notes`?

Yes, also on macOS and Windows, where `notes` already "exists" as the same folder: Coxswain sees
that it is the folder itself and renames it. Where case counts (Linux), `notes` is another name
and the rename is refused only if a `notes` is really there.

#### Why did my move fail with "exists"?

Something of that name is already in the target folder. Coxswain never writes over it: the
dialog *Could not move …* lists it under *Details* (`/home/me/b/report.pdf exists`). Rename one
of them first, or move the other one out of the way.

#### What if another program makes a file of that name meanwhile?

That file stays, and the move or rename is refused as *exists*; your file keeps its old name and
place. The system does it in one step, on these:

| System | In one step |
|---|---|
| FreeBSD 15.1 and later, Linux, Android 11 and later, macOS | Yes, but on a disk that has no rename that refuses to replace (some network disks) |
| FreeBSD before 15.1, the other BSDs, illumos, Android before 11 | No |
| Windows | Yes |

Where it cannot, Coxswain looks right before it renames, and a file or an empty folder made in the
instant between the two would be replaced. The same rule holds for
[Batch rename](batch-rename.md#what-if-something-fails-half-way) and for **Ctrl+Z** of either; a
[copy](copy.md#what-if-another-program-makes-a-file-of-that-name-while-the-copy-runs) is safer
there, as it has another way for files.

#### Can I move a folder into itself?

No. Coxswain refuses it with *A folder cannot be moved into itself*, also when one of the two
paths goes through a link (on FreeBSD `/home` is a link to `/usr/home`), and inside an archive.
Nothing is changed. The same for `a.zip`, or a folder holding it, moved into `a.zip` itself.

#### How do I rename inside an archive?

Open the archive with **Enter**, put the cursor on the file or folder and press **F6** with the
new name. The archive is written anew with the new name; see
[Archives as folders](archives.md#what-changes-and-how-safely).

#### I moved files into a zip. Are the originals in the trash?

No. A move into an archive adds the files to it and then deletes the originals for good, as a
move between disks does. Copy with **F5** if you want to keep them.

#### Why was my folder not moved into the archive?

It holds a symbolic link, a pipe or a device, which an archive leaves out. Moving it would
delete what never went in, so the move is refused before anything is added or deleted:
*Could not move …*, with `… is a link, a pipe or a device, which an archive leaves out, so
nothing was moved`. Copy it with **F5** instead (the links are left out, the originals stay).

#### My file has a newline in its name. Will Rename spoil it?

No. The field shows the newline as `␊` (a tab as `␉`), and what you leave alone stays the
character it was. Press **Enter** without changing anything and nothing is renamed. To take the
newline out, delete the `␊`; to put one in, type `␊`.

#### Can I undo a move or rename?

Yes: **Ctrl+Z**, in both apps, right after it or later in the same run, while nothing has
changed the file since. See [Undo](undo.md).

---
[← Previous: Copy (F5)](copy.md) · [Next: New folder (F7) →](new-folder.md)
