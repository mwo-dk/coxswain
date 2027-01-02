[← README](../../README.md) · [Docs index](../README.md) · [Files](README.md)

# Copy (F5), and when something goes wrong

**F5** copies the marked files, or the one under the cursor, to the other panel's folder or to
any path you type. It never writes over anything, and one failure does not stop the rest.

![The desktop app's dialog Copy 3 items: To: with the other pane's folder /home/demo/Backups, the buttons Copy and Cancel, and the line Enter Copy · Esc Cancel](../screenshots/files-copy.png)

## Contents

- [How to use it](#how-to-use-it)
- [What you see](#what-you-see)
  - [Stopping it](#stopping-it)
  - [When something goes wrong](#when-something-goes-wrong)
- [Settings and config.toml](#settings-and-configtoml)
- [In the terminal app](#in-the-terminal-app)
- [Questions](#questions)

## How to use it

1. Mark the files to copy (**Insert** or **Shift+Down**), or put the cursor on one.
2. Press **F5**. A dialog titled *Copy "report.pdf"* (or *Copy 3 items*) opens, its field *To:*
   filled in with the other panel's folder. Under the buttons *Copy* and *Cancel* a line says
   *Enter Copy · Esc Cancel*.
3. Press **Enter** (or click *Copy*) to copy there, or change the target first.

| Target you type | Result |
|---|---|
| A folder that exists | The files are copied into it |
| A path that does not exist | A single file or folder is copied under that name: copy and rename in one |
| A relative path | Taken from the active panel's folder: `backup/`, `../old` |
| `~` or `~/…` | From your home folder |
| An archive, or a folder inside one | The files are added to it ([Archives as folders](archives.md)) |

| Key | Desktop app | Terminal app |
|---|---|---|
| Open the dialog | **F5** | **F5** |
| Copy | **Enter** or *Copy* | **Enter** |
| Cancel | **Esc** or *Cancel* | **Esc** |
| Clear the field | select and type | **Ctrl+U** |

An empty target cancels too. **F5** is also *Copy* in the F9 command list
([The command list](../panels/command-list.md)).

## What you see

- While it runs, the status line says *Working on …* with the item it is on and how many there
  are (`Working on "b.txt"… (2/3)`); you can keep moving about meanwhile, in both apps. The
  desktop app shows a progress bar there with a **Stop** button; the terminal app's line ends in
  `· Esc stops`. See [Stopping it](#stopping-it).
  When it is done, the status line says `Copied "report.pdf"` or `Copied 3 items`, the marks
  are cleared and both panels are read again.
- One file operation runs at a time. In the terminal app another asked for meanwhile is not
  started (the status line says what is still running); in the desktop app it waits its turn
  and starts when the one before it ends. Quitting stops the copy at the file it is on (as
  **Esc** does) and waits for that, so no half-copied file is left behind: the desktop app,
  when its last window closes, waits up to ten seconds. The terminal app's
  status line then says *A file operation is still running: Coxswain quits when it is done. F10
  again quits now and leaves it half done.*: a second **F10** leaves at once, for a copy stuck
  on a network disk that no longer answers.
- Folders are copied with everything in them. Symbolic links are copied as links, not as what
  they point at; on Windows a junction is copied as a junction, which needs no Developer
  Mode. Pipes, sockets and devices are not copied (`… is a pipe, a socket or a device,
  which is not copied`): a pipe would wait for ever.
- A new folder is copied under a passing name beside the target (`.photos.coxswain-tmp-…`) and
  gets its name only when it is complete, so a copy that fails half way leaves nothing behind
  and can simply be tried again. Until then others are kept out of it where the system allows that; on
  Windows it has the access rights of the folder it is in. When the app itself is
  ended half way (killed, a crash, the power gone), the next start of either app removes that
  passing copy, and only what the run that ended made (noted in `staging/` in the cache folder);
  one it cannot be sure of [stays, and a notice names it](#the-app-crashed-during-a-copy-is-a-half-copy-left-in-the-target).
  The same holds for a
  file copied out of an archive, a history or a version-control export, and for one Sync folders
  brings over: each comes in under a passing name and takes its own only when whole, so a kill
  never leaves a cut-off file under the real name. A copy you stop keeps what it copied (below). A move to
  another disk goes file by file instead ([Move and rename](move-and-rename.md#how-does-a-move-across-disks-work)).
- **Nothing is ever written over.** A file that already exists at the target is an error
  (`/home/me/b/a.txt exists`), and a folder cannot be copied into itself (*A folder cannot be
  copied into itself*), also not through a link to the same place (on FreeBSD `/home` is a
  link to `/usr/home`).

### Stopping it

A copy can be stopped while it runs, in both apps, without a question:

| | Desktop app | Terminal app |
|---|---|---|
| Stop | **Stop** on the progress bar, or **Esc** while the bar's Stop button has the focus | **Esc** while the status line shows the progress (`· Esc stops`) |

![The desktop app copying two marked items from Big to Backups: the status line says Working on disk.img… (2/2) with a progress bar and a Stop button, and the half-copied file waits in Backups under a passing name, .disk.img.coxswain-tmp-2_45afcd18-40](../screenshots/files-copy-stop.png)

![The terminal app in Classic blue copying two marked items, tree and disk.img, from Big to Backups: the status line says Working on "disk.img"… (2/2) · Esc stops, and the half-copied file waits in Backups under a passing name starting .disk.img.coxswain-tmp](../screenshots/tui-copy-stop.png)

The line says `Stopping…` until the file it is on is dealt with, within a second also for a
large file (a file over 8 MB is copied in steps of a megabyte, under a passing name beside the
target, and Stop is looked at between them). What has no steps of its own finishes first: one
item going to the trash or deleted for good, a smaller file on a slow network disk, a file out
of a disk image (7-Zip unpacks it).
Then:

- **The file it was on is removed**: there is never a half-copied file.
- **What was copied stays**, whole. A folder it was copying keeps the files done so far, under
  its own name (until then it has a passing name, `.name.coxswain-tmp-…`, like one copied out of
  an archive).
- **The rest is not started**, nor, in the desktop app, an operation waiting its turn behind it.
- The status line says how far it got: `Stopped: 120 of 400 copied`, counting the marked
  items, with *Ctrl+Z undoes it* after it. **Ctrl+Z** ([Undo](undo.md)) moves exactly what was
  copied to the trash.

Moves, deleting to the trash, extracting and packing stop the same way; what each leaves is on
its own page: [Move and rename](move-and-rename.md#i-stopped-a-move-to-another-disk-where-are-my-files),
[Delete](delete.md#can-i-stop-a-delete), [Pack and extract](pack-and-extract.md#can-i-stop-packing-or-extracting).

### When something goes wrong

An operation on several files goes on past a failure. At the end a dialog says what could not be
done, in three parts, the same in both apps:

| Part | Example |
|---|---|
| The title: what failed | *Could not copy "report.pdf"* for one item; for several, how many went through and how many did not: *2 of 3 copied; 1 could not be copied* |
| The cause, in one line: the first failure's reason, without the path and the system's error number | *Permission denied*, *No space left on device* |
| *Details*: the raw text, each file that failed with its reason, one per line | `/home/me/a.txt: /home/me/b/a.txt exists` |

In the desktop app *Details* is a fold-out under the cause; in the terminal app the raw text is
below a *Details:* line. When the cause is all there is, there is no *Details*. Everything else
was done. **Enter** or **Esc** (or *Close*) closes it; the line under it says *Enter Close*.

The other file operations report the same way, under their own title, counted the same way
when there were several items: *Could not move …* or *2 of 3 moved; 1 could not be moved*
([move](move-and-rename.md)), *Could not delete …* and *Could not move … to the bin*, or
*2 of 3 moved to the bin; 1 could not be moved to the bin* ([delete](delete.md)), *Could not
create …* ([new folder](new-folder.md)), *Could not pack …* (an archive is made whole or not at
all, so several items read *0 of 3 packed; 3 could not be packed*) and *Could not extract …* or
*1 of 2 extracted; 1 could not be extracted* ([pack and extract](pack-and-extract.md)), *Could not paste*
([clipboard](clipboard.md)), *Could not switch to main* ([git branches](../panels/git-branches.md)).

![The error dialog 1 of 3 copied; 2 could not be copied: the cause Permission denied, Details unfolded with a line per file, the Close button and the line Enter Close](../screenshots/files-copy-error.png)

## Settings and config.toml

None. The key is `copy` in `[keys]` ([Changing keys](../customise/keys.md)).

## In the terminal app

The same: **F5**, the same dialog title, field and key line, the same rules and the same error
dialog (the raw text below a *Details:* line). The field is
edited with the keyboard only: **Backspace** removes a character, **Ctrl+U** clears it.

## Questions

#### How do I overwrite a file that exists?

Coxswain never overwrites. Delete the old one first (**F8**, [Delete](delete.md)), or copy
under another name by typing it into the target: `report-old.pdf`.

#### What if another program makes a file of that name while the copy runs?

That file stays, and the copy is refused as *exists*. The copy has a passing name until it is
whole, and takes its own only where nothing is. Where the system or the disk cannot do that in
one step, Coxswain looks first and renames right after, and what is made in the instant between
the two would be replaced:

| System | What could be replaced |
|---|---|
| FreeBSD before 15.1, the other BSDs, illumos, Android before 11 | An empty folder, by a copied folder; a file only on a disk without hard links, such as a USB stick |
| FreeBSD 15.1 and later, Linux, Android 11 and later, macOS | The same, only on a disk that has no rename that refuses to replace (some network disks) |
| Windows | Nothing |

The passing name itself is never written through. A file, or a link to one, that another user
put at a file's passing name (in a folder others can write) makes that file's copy fail with
*exists*, and what the link leads to is left as it was; a folder's copy takes another passing
name.

An extract has the same rule, a whole disk image's too. A move or a rename has it as well, with one difference
([Move and rename](move-and-rename.md#what-if-another-program-makes-a-file-of-that-name-meanwhile)).

#### I copied a folder onto a folder of the same name, and got errors.

The folders are merged: files that are new are copied in, and each file that exists in both is
left as it was and listed under *Details* in *Could not copy …*. Nothing in the target is lost.

#### Where did "Something went wrong" go?

Since 2.0 the error dialog's title says what failed: *Could not copy "report.pdf"*. Under it is
the cause in one line, and the full list of what failed under *Details*. See
[When something goes wrong](#when-something-goes-wrong).

#### How many of my files were copied?

The title says it when there were several: *2 of 3 copied; 1 could not be copied*. The ones that
failed are listed under *Details*, one per line with its reason; everything else is in the
target.

#### The error says only "Permission denied". Which file?

The cause line leaves the path out to stay short. Unfold *Details* (desktop app) or read below
*Details:* (terminal app): each file that failed is there with its path and the system's own
words.

#### How do I copy a file and give the copy a new name?

Type the new name, or a path ending in it, into the target: `../drafts/report-v2.pdf`. When
that path does not exist, the file is copied under that name. This works for one file or one
folder; with several marked, the first gets the name and the others fail because it then exists.

#### How do I copy into a folder that is not open in the other panel?

Replace the target with any path. Relative paths start in the active panel's folder, `~` is
your home folder. The folder has to exist unless you copy a single item (see above).

#### Does copying keep dates and permissions?

A file's permission bits and modification date are kept (the copy is made with the system's
file copy, and dated as the original). A file copied out of an archive keeps the date it has in the archive. A folder the copy makes gets its original's permission bits and date once everything is in it: a private folder copied into a shared place stays private, a read-only one stays read-only. Until then it is readable by you alone, so nobody sees a private folder's files while they are copied. A folder that is already there and copied into keeps its own. In a shared folder whose new folders take its group (set-group-ID), the copied folders keep that, so the team can still use them. On Windows a folder gets the access rights of the place it is copied to, as the system gives them, and the time of copying. Symbolic links stay
links.

On macOS a file, whatever its size, keeps the ACL entries of its own too, set once the copy has its
name; those it inherited from its folder are not copied, as the copy inherits from the folder it goes
into. A copy whose entries cannot be set is yours alone (`600`), but on a disk that keeps no ACLs
(FAT, some shares) it has its permissions and no ACL. A folder's own ACL is not copied. A folder copied into one that gives what is made in it an
entry against deleting (`everyone deny delete`, handed down) gets that entry once it has its name. On FreeBSD, the other
BSDs, illumos and Linux a copy has no ACL but what the folder it goes into gives it. On ZFS it keeps every
entry that folder hands down, as with `cp`, before its original's permission bits: who the folder keeps
out cannot read the copy either, and who it lets in can, also when the original was private. The same holds for what comes
out of an archive, a commit or a cloud storage, for split and joined files, and for a new archive. An archive that is
changed keeps its own access rules instead ([What changes, and how safely](archives.md#what-changes-and-how-safely)),
and a move takes the file's own permissions along. A folder that hands down an entry against deleting
(`everyone@:delete:fd:deny`) can be copied into as any other, and a copy that is stopped or fails leaves
nothing there; the finished copy cannot be deleted either, by **Ctrl+Z** neither, until that entry is
taken off it. The entries are set aside for the moment a copy gets its name: after a crash right then it
is whole but yours alone (`700`), without them.

#### Can I copy files into a zip?

Yes. Open the zip with **Enter** in the other panel and press **F5**, or type the zip's path as
the target. The files are added; a name that is already there is refused. See
[Archives as folders](archives.md).

#### Can I stop a copy that is running?

Yes: **Esc** on the progress line in the terminal app, **Stop** (or **Esc** while it has the
focus) in the desktop app. The file it was on is removed, what was copied stays, and **Ctrl+Z**
takes that away again. See [Stopping it](#stopping-it).

#### The app crashed during a copy. Is a half copy left in the target?

As a rule only until the next start of either app. A copy is written under a passing name
(`.photos.coxswain-tmp-…`) that becomes the real name only when it is whole, and each run notes
the folders it writes such names in and which passing folders it made. The next start removes
what a run that ended without finishing left there: names of its own, of that run, never a file
of yours. A disk that is not there at that start is looked at again at a later one.

A passing **folder** with something in it goes only when Coxswain can show that it is the very
folder it made and that no one else can have put anything in it. Where it cannot, the folder
stays and a notice says so once, with its path and size: *An earlier run ended before a copy was
finished and left it in …*. That is so:

- on a network share, and on a FAT, exFAT or NTFS disk outside Windows, where the owners shown are not the real ones;
- on a Mac disk that ignores ownership (*Ignore ownership on this volume* in Finder's Get Info, usual for external disks);
- on Windows, when anyone but you, SYSTEM and Administrators may write to it, as in a folder made right under `D:\`, and on every disk that is not NTFS or ReFS (a FAT or exFAT stick, a network drive);
- on ZFS on FreeBSD, NetBSD and illumos, when the folder copied into hands down an ACL that lets others add files, and on UFS there when it hands any ACL down;
- after a crash of version 3.4.0 or older, which did not note which folder it made.

Update both apps together. After a newer app crashed, one of version 3.4.0 or older cannot read its note of
what it was writing, and deletes the note when it starts: the unfinished copy can then stay, hidden, with no
notice.

When another folder is now at the place of the one copied into, nothing in it is touched: whatever has such
a name there is named in the notice. On FAT and exFAT disks, NTFS disks outside Windows and network shares, which can give a folder
a new number each time, half-copied files and empty passing folders are removed there too.

A copy that fails while the app runs takes its passing folder away at once, also on Windows and on the
disks above that cannot tell whose a folder is. The exception is a folder that others may have put
something in, on a disk that can tell: it stays, and the error names it. On ZFS (FreeBSD, NetBSD,
illumos) that is a failed copy into a folder that hands down an ACL that lets others add files; on
UFS there, into one that hands any ACL down. A copy that succeeds leaves nothing.

Its name starts with a dot, so show hidden files (**Alt+.**) to see it. Look into it, then delete
it like any folder. The terminal app shows the notice in its status line, the desktop app under
*Settings → Overview → What's new*.

#### Why does the copy seem to do nothing for a while?

The panels are read again when the copy ends. Meanwhile the status line shows the item it is
on and how many there are (in the desktop app with a progress bar of the items); a single large
file on a slow disk takes as long as the disk needs.

---
[← Previous: Files](README.md) · [Next: Move and rename (F6) →](move-and-rename.md)
